use super::visual::{
    COLLECTION_HEIGHT, Metrics, heading, hint, missing, number, panel, panel_title, system,
    transfer, transfer_rate,
};
use crate::dashboard_model::{DashboardSample, current_value, missing_text};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Selectable, Sizable,
    button::{Button, ButtonVariants},
    collapsible::Collapsible,
    h_flex,
    progress::Progress,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation, Unit},
    system::{TransferScope, Volume},
};
use std::time::{Duration, Instant};

const STARTUP_VOLUME: &str = "시동 디스크";

pub(super) fn page(sample: Option<&DashboardSample>, m: Metrics, allows_motion: bool) -> Div {
    let mut volumes = panel(m).child(panel_title(m, IconName::HardDrive, "여유 공간"));
    let mut devices = panel(m).child(panel_title(m, IconName::Activity, "디스크 읽기·쓰기"));
    match system(sample) {
        Observation::Measured(native)
        | Observation::Partial {
            subtotal: native, ..
        } => {
            volumes = match &native.volumes.default {
                Observation::Measured(v) => {
                    let name = v.display_name.as_deref().unwrap_or(STARTUP_VOLUME);
                    volumes.child(startup_volume(m, v, name))
                }
                Observation::Partial { reason, .. } | Observation::Missing(reason) => volumes
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_x_3()
                            .gap_y_1()
                            .justify_between()
                            .child(heading(STARTUP_VOLUME).text_sm())
                            .child(hint(m, missing(*reason))),
                    ),
            };
            // Only public mount points have display names in the native sample.
            let other_volumes: Vec<_> = native
                .volumes
                .detail
                .iter()
                .filter(|volume| !volume.startup_data && volume.display_name.is_some())
                .cloned()
                .collect();
            if !other_volumes.is_empty() {
                volumes = volumes.child(OtherVolumes {
                    metrics: m,
                    volumes: other_volumes,
                });
            }
            let disks = native
                .transfers
                .iter()
                .filter(|t| matches!(t.incoming.scope, TransferScope::PhysicalDevice(_)));
            let count = disks.clone().count();
            if count == 0 {
                devices = devices.child(hint(m, missing(Missing::Unavailable)));
            } else {
                devices = devices.children(disks.enumerate().map(|(index, disk)| {
                    let title = (count > 1).then(|| format!("디스크 {}", index + 1));
                    transfer(m, disk.incoming.scope.clone(), title, Some(disk), sample)
                }));
            }
        }
        Observation::Missing(reason) => {
            volumes = volumes.child(hint(m, missing(reason)));
            devices = devices.child(hint(m, missing(reason)));
        }
    }
    v_flex()
        .gap_4()
        .when(m.compact, |page| page.gap_3())
        .child(volumes)
        .child(LogicalIo::new(sample, m, allows_motion))
        .child(devices)
}

const DIRECTIONS: [(&str, &str); 2] = [("logical-read", "읽기"), ("logical-write", "쓰기")];
const IO_COLUMN_WIDTH: Rems = Rems(7.);
const PROCESS_IO: &str = "프로세스별 읽기·쓰기";
const SELECTION_TINT: Duration = Duration::from_millis(180);

struct Selection {
    owner: Option<Owner>,
    tint_at: Option<Instant>,
    _visibility: Subscription,
}

struct ProcessIo {
    id: String,
    name: String,
    pid: String,
    rates: [Observation<f64>; 2],
}

struct AppIo {
    owner: Owner,
    name: SharedString,
    rates: [Observation<f64>; 2],
    processes: Vec<ProcessIo>,
}

#[derive(IntoElement)]
struct LogicalIo {
    metrics: Metrics,
    apps: Result<Vec<AppIo>, Missing>,
    allows_motion: bool,
}

impl LogicalIo {
    fn new(sample: Option<&DashboardSample>, metrics: Metrics, allows_motion: bool) -> Self {
        Self {
            metrics,
            apps: sample.ok_or(Missing::Pending).and_then(Self::project),
            allows_motion,
        }
    }

    fn project(sample: &DashboardSample) -> Result<Vec<AppIo>, Missing> {
        if let Some(reason) = sample.apps_reason() {
            return Err(reason);
        }
        let mut apps: Vec<_> = sample.apps().iter().collect();
        apps.sort_unstable_by(|a, b| a.owner().cmp(b.owner()));
        let Some(first) = apps.first() else {
            return Ok(Vec::new());
        };
        // Both directions and all owners belong to one sampler sweep.
        let sweep = first.activity().usage().read.window;
        Ok(apps
            .into_iter()
            .map(|app| {
                let usage = app.activity().usage();
                let totals = [&usage.read, &usage.written];
                AppIo {
                    owner: app.owner().clone(),
                    name: app.name().to_owned().into(),
                    rates: totals.map(|reading| {
                        if reading.window != sweep {
                            return Observation::Missing(Missing::Stale);
                        }
                        if reading.unit != Unit::BytesPerSecond {
                            return Observation::Missing(Missing::Unavailable);
                        }
                        match reading.value {
                            Observation::Measured(n) | Observation::Partial { subtotal: n, .. }
                                if !n.is_finite() || n < 0. =>
                            {
                                Observation::Missing(Missing::Unavailable)
                            }
                            _ => current_value(reading, sample.stamp()),
                        }
                    }),
                    processes: app
                        .processes()
                        .iter()
                        .map(|process| {
                            let id = process.id();
                            let usage = process.activity().usage();
                            let rates = [&usage.read, &usage.written];
                            ProcessIo {
                                id: format!("storage-process-{}-{}", id.pid, id.start_unix_micros),
                                name: process.name().to_owned(),
                                pid: format!("PID {}", id.pid),
                                rates: std::array::from_fn(|i| {
                                    let reading = rates[i];
                                    match current_value(reading, sample.stamp()) {
                                        gap @ Observation::Missing(_) => gap,
                                        _ if reading.window != totals[i].window => {
                                            Observation::Missing(Missing::Stale)
                                        }
                                        _ if reading.unit != Unit::BytesPerSecond => {
                                            Observation::Missing(Missing::Unavailable)
                                        }
                                        Observation::Measured(n)
                                        | Observation::Partial { subtotal: n, .. }
                                            if !n.is_finite() || n < 0. =>
                                        {
                                            Observation::Missing(Missing::Unavailable)
                                        }
                                        value => value,
                                    }
                                }),
                            }
                        })
                        .collect(),
                }
            })
            .collect())
    }
}

// Match Settings: Button's styled selection and native selected state are separate.
struct ButtonSelection<'a>(&'a mut Button);
impl InteractiveElement for ButtonSelection<'_> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}
impl StatefulInteractiveElement for ButtonSelection<'_> {}

impl RenderOnce for LogicalIo {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = self.metrics;
        let selected = window.use_keyed_state("storage-owner", cx, |window, cx| Selection {
            owner: None,
            tint_at: None,
            _visibility: cx.observe_window_visibility(
                window,
                |selection: &mut Selection, visibility, _, _| {
                    if !visibility.is_visible() {
                        selection.tint_at = None;
                    }
                },
            ),
        });
        let selection = selected.read(cx);
        let owner = selection.owner.clone();
        let tint_at = selection.tint_at;
        let allows_motion = self.allows_motion && window.is_visible();
        let mut tint = None;
        if let Some(start) = tint_at {
            if allows_motion
                && self
                    .apps
                    .as_ref()
                    .is_ok_and(|apps| apps.iter().any(|app| owner.as_ref() == Some(&app.owner)))
            {
                let elapsed = cx
                    .background_executor()
                    .now()
                    .saturating_duration_since(start);
                if elapsed < SELECTION_TINT {
                    let remaining = 1. - elapsed.as_secs_f32() / SELECTION_TINT.as_secs_f32();
                    tint = Some(m.storage.opacity(0.14 * remaining * remaining));
                }
            }
            if tint.is_none() {
                selected.update(cx, |selection, _| selection.tint_at = None);
            }
        }
        let body = panel(m)
            .border_t_1()
            .border_color(m.border)
            .child(panel_title(m, IconName::LayoutDashboard, "앱별 읽기·쓰기"));
        let apps = match self.apps {
            Ok(apps) if apps.is_empty() => return body.child(hint(m, "표시할 앱 없음")),
            Ok(apps) => apps,
            Err(reason) => return body.child(hint(m, missing(reason))),
        };
        let mut inspector = None;
        let rows = apps.into_iter().map(|mut app| {
            let active = owner.as_ref() == Some(&app.owner);
            if active {
                inspector = Some(process_inspector(m, &mut app, tint));
            }
            let id = match &app.owner {
                Owner::App(path) => format!("storage-app:{}", path.display()),
                Owner::System => "storage-app:system".into(),
                Owner::Unassigned => "storage-app:unassigned".into(),
            };
            let state = selected.clone();
            let [read, write] = app.rates.map(transfer_rate);
            let mut button = Button::new(id)
                .ghost()
                .h_auto()
                .w_full()
                .min_w_0()
                .px_2()
                .py_2()
                .when(m.compact, |button| button.py_1p5())
                .selected(active)
                .when(active, |button| button.bg(m.surface))
                .accessibility_label(app.name.clone())
                .child(
                    io_row(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(heading(app.name).text_sm().truncate())
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size_3()
                                    .flex_shrink_0()
                                    .text_color(if active { m.storage } else { m.muted }),
                            ),
                    )
                    .children(
                        DIRECTIONS
                            .into_iter()
                            .zip(app.rates)
                            .map(|(direction, rate)| io_rate(m, direction, rate)),
                    ),
                )
                .on_click(move |_, window, cx| {
                    state.update(cx, |selected, cx| {
                        if selected.owner.as_ref() != Some(&app.owner) {
                            selected.owner = Some(app.owner.clone());
                            selected.tint_at = (allows_motion && window.is_visible())
                                .then(|| cx.background_executor().now());
                            cx.notify();
                        }
                    });
                });
            ButtonSelection(&mut button)
                .aria_selected(active)
                .aria_description(format!("읽기 {read}, 쓰기 {write}"));
            button
        });
        let list = v_flex()
            .id("logical-io")
            .role(Role::Group)
            .aria_label("앱별 읽기·쓰기")
            .test_support()
            .min_w_0()
            .flex_1()
            .child(io_headers(
                m,
                "앱",
                ["logical-read-header", "logical-write-header"],
            ))
            .child(
                v_flex()
                    .id("storage-app-rows")
                    .min_w_0()
                    .min_h_0()
                    .max_h(COLLECTION_HEIGHT)
                    .overflow_y_scroll()
                    .children(rows),
            );
        body.child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .min_w_0()
                .when(m.stacked(window), |d| d.flex_col().items_stretch())
                .child(list)
                .child(inspector.unwrap_or_else(|| {
                    process_panel(m).child(process_header()).child(
                        hint(
                            m,
                            if owner.is_some() {
                                "선택한 앱이 목록에 없습니다. 다른 앱을 선택하세요."
                            } else {
                                "앱을 선택하면 소속 프로세스의 속도를 볼 수 있습니다."
                            },
                        )
                        .p_2(),
                    )
                })),
        )
    }
}

fn io_row(app: Div) -> Div {
    h_flex().w_full().min_w_0().gap_2().items_start().child(app)
}

fn io_headers(m: Metrics, label: &'static str, ids: [&'static str; 2]) -> Div {
    io_row(hint(m, label).flex_1().min_w_0())
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(m.border)
        .children(
            DIRECTIONS
                .into_iter()
                .zip(ids)
                .map(|((_, label), id)| io_column(hint(m, label)).id(id).test_support()),
        )
}

fn io_column(content: Div) -> Div {
    h_flex()
        .w(relative(0.3))
        .max_w(IO_COLUMN_WIDTH)
        .flex_shrink_0()
        .justify_end()
        .child(content.min_w_0().whitespace_normal().text_right())
}

fn io_rate(
    m: Metrics,
    (id, label): (&'static str, &'static str),
    rate: Observation<f64>,
) -> impl IntoElement {
    let value = transfer_rate(rate);
    let content = match rate {
        Observation::Measured(_) => number(value.clone()).text_xs(),
        Observation::Missing(_) => hint(m, value.clone()),
        Observation::Partial { subtotal, reason } => v_flex()
            .gap_1()
            .child(number(transfer_rate(Observation::Measured(subtotal))).text_xs())
            .child(hint(m, format!("일부 측정 · {}", missing_text(reason)))),
    };
    io_column(content)
        .id(id)
        .role(Role::Label)
        .aria_label(label)
        .aria_value(value)
        .test_support()
}

fn process_inspector(m: Metrics, app: &mut AppIo, tint: Option<Hsla>) -> Div {
    let processes = std::mem::take(&mut app.processes);
    let name = heading(app.name.clone())
        .text_sm()
        .truncate()
        .min_w_0()
        .px_2()
        .id("storage-detail-name")
        .test_support()
        .when_some(tint, |name, tint| {
            name.relative().rounded_sm().bg(tint).child(
                canvas(
                    |bounds, window, _| {
                        if window.is_visible() && window.content_mask().bounds.intersects(&bounds) {
                            window.request_animation_frame();
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
        });
    let has_processes = !processes.is_empty();
    let inspector = v_flex()
        .id("storage-process-inspector")
        .role(Role::Group)
        .aria_label(app.name.clone())
        .test_support()
        .min_h_0()
        .max_h(COLLECTION_HEIGHT)
        .overflow_y_scroll()
        .when(!has_processes, |d| {
            d.child(hint(m, "표시할 프로세스 없음").p_2())
        })
        .children(processes.into_iter().map(|process| {
            io_row(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(heading(process.name.clone()).text_sm().truncate())
                    .child(hint(m, process.pid.clone())),
            )
            .id(process.id)
            .role(Role::ListItem)
            .aria_label(format!("{} · {}", process.name, process.pid))
            .test_support()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(m.border)
            .children(
                [("process-read", "읽기"), ("process-write", "쓰기")]
                    .into_iter()
                    .zip(process.rates)
                    .map(|(direction, rate)| io_rate(m, direction, rate)),
            )
        }));
    process_panel(m)
        .child(process_header().child(name))
        .when(has_processes, |d| {
            d.child(io_headers(
                m,
                "프로세스",
                ["process-read-header", "process-write-header"],
            ))
        })
        .child(inspector)
}

fn process_panel(m: Metrics) -> Div {
    v_flex()
        .min_w_0()
        .flex_1()
        .pt_2()
        .border_t_1()
        .border_color(m.border)
}

fn process_header() -> Div {
    h_flex()
        .min_w_0()
        .justify_between()
        .gap_2()
        .px_2()
        .py_1()
        .child(heading(PROCESS_IO).text_sm().flex_shrink_0())
}

fn disk_size(bytes: u64) -> String {
    // Decimal units. Round once from bytes; keep the second decimal for small
    // values (e.g. 1.25 TB) and never round a nonzero remainder down to 0 GB.
    let bytes = u128::from(bytes);
    let mut divisor = 1;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        if bytes < 1000 * divisor {
            break;
        }
        divisor *= 1000;
        unit = next;
    }
    let scale = if bytes < 10 * divisor { 100 } else { 10 };
    let rounded = (bytes * scale + divisor / 2) / divisor;
    let whole = rounded / scale;
    let fraction = (rounded % scale) * (100 / scale);
    let digits = format!("{whole}.{fraction:02}");
    format!(
        "{} {unit}",
        digits.trim_end_matches('0').trim_end_matches('.')
    )
}

fn startup_volume(m: Metrics, v: &Volume, name: &str) -> impl IntoElement {
    let available = disk_size(v.available_bytes);
    let total = disk_size(v.capacity_bytes);
    let capacity = format!("{total} 중 {available} 남음");
    let label = if name == STARTUP_VOLUME {
        name.to_owned()
    } else {
        format!("{STARTUP_VOLUME} · {name}")
    };
    v_flex()
        .id(format!("storage-volume-{}", v.id.0))
        .min_w_0()
        .gap_2()
        .py_2()
        .child(
            h_flex()
                .id("storage-volume-capacity")
                .role(Role::Label)
                .aria_label(label)
                .aria_value(capacity)
                .test_support()
                .gap_2()
                .min_w_0()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(heading(name.to_owned()).text_sm().truncate())
                        .child(hint(
                            m,
                            if name == STARTUP_VOLUME {
                                format!("전체 {total}")
                            } else {
                                format!("{STARTUP_VOLUME} · 전체 {total}")
                            },
                        )),
                )
                .child(
                    h_flex()
                        .items_baseline()
                        .flex_shrink_0()
                        .gap_2()
                        .child(number(available).text_3xl().line_height(relative(1.1)))
                        .child(hint(m, "남음")),
                ),
        )
        .when(v.capacity_bytes > 0, |d| {
            let percent = (100. * v.available_bytes as f64 / v.capacity_bytes as f64) as f32;
            d.child(
                Progress::new("storage-free-space")
                    .large()
                    .value(percent)
                    .color(m.storage)
                    .accessibility_label("시동 디스크 여유 공간"),
            )
        })
}

#[derive(IntoElement)]
struct OtherVolumes {
    metrics: Metrics,
    volumes: Vec<Volume>,
}

impl RenderOnce for OtherVolumes {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = self.metrics;
        let expanded = window.use_keyed_state("storage-other-volumes-expanded", cx, |_, _| false);
        let open = *expanded.read(cx);
        let disclosure = Collapsible::new().open(open).gap_2().items_start().child(
            Button::new("storage-other-volumes")
                .ghost()
                .xsmall()
                .icon(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .label("다른 볼륨")
                .aria_expanded(open)
                .on_click(move |_, window, cx| {
                    expanded.update(cx, |open, _| *open = !*open);
                    window.refresh();
                }),
        );
        if !open {
            return disclosure;
        }

        disclosure.content(
            v_flex()
                .w_full()
                .min_w_0()
                .child(
                    volume_line(hint(m, "볼륨"))
                        .py_1()
                        .child(capacity_columns(hint(m, "남은 공간"), hint(m, "전체 용량"))),
                )
                .children(self.volumes.iter().filter_map(|volume| {
                    let name = volume.display_name.clone()?;
                    Some(volume_row(m, volume, name))
                }))
                .child(hint(
                    m,
                    "같은 APFS 컨테이너의 볼륨은 여유 공간을 공유할 수 있습니다.",
                )),
        )
    }
}

fn volume_line(name: Div) -> Div {
    h_flex()
        .min_w_0()
        .gap_2()
        .px_2()
        .child(name.flex_1().min_w_0().truncate())
}

fn capacity_columns(available: Div, total: Div) -> Div {
    h_flex()
        .min_w_0()
        .w(relative(0.57))
        .max_w(rems(16.))
        .flex_shrink_0()
        .gap_2()
        .children([available, total].map(|value| value.flex_1().min_w_0().text_right()))
}

fn volume_row(m: Metrics, v: &Volume, name: String) -> impl IntoElement {
    let available = disk_size(v.available_bytes);
    let total = disk_size(v.capacity_bytes);
    let capacity = format!("{total} 중 {available} 남음");
    volume_line(heading(name.clone()).text_sm())
        .id(format!("storage-volume-{}", v.id.0))
        .py_2()
        .border_t_1()
        .border_color(m.border)
        .child(
            capacity_columns(number(available).text_sm(), number(total).text_sm())
                .id("storage-volume-capacity")
                .role(Role::Label)
                .aria_label(name)
                .aria_value(capacity)
                .test_support(),
        )
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::super::{DashboardView, visual::Metrics};
    use crate::fixtures::{FixtureKind, FixtureStream};
    use gpui_kit::{
        AppContext, Bounds, ScrollDelta, TestAppContext, WindowBounds, WindowOptions,
        WindowVisibility, point, px, size, test::TestWindowExt,
    };
    use mactivity::metrics::Stamp;
    use std::{sync::Arc, time::Duration};

    #[test]
    fn details_storage_keeps_small_free_space_distinct_from_zero() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1, "1 B"),
            (1_500, "1.5 KB"),
            (32_700_000, "32.7 MB"),
            (1_250_000_000_000, "1.25 TB"),
            (u64::MAX, "18.4 EB"),
        ] {
            assert_eq!(super::disk_size(bytes), expected);
        }
    }

    #[gpui_kit::test]
    fn details_storage_defaults_to_startup_disk_and_discloses_named_volumes(
        cx: &mut TestAppContext,
    ) {
        use crate::dashboard::tests::{open, publish};
        let (handle, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-7", cx);
            window.render_frame(cx);
            let startup = window
                .within("storage-volume-1")
                .find("storage-volume-capacity");
            assert!(startup.visible());
            assert_eq!(startup.label(), Some("시동 디스크"));
            assert_eq!(startup.value(), Some("1 TB 중 600 GB 남음"));
            assert_eq!(window.find_all("storage-volume-capacity").len(), 1);
            let gauge = window.find("storage-free-space");
            assert!(gauge.visible());
            let bounds = gauge.bounds().scale(window.scale_factor());
            let ink = Metrics::new(window, cx).storage;
            let painted = window.painted_quads().into_iter().any(|quad| {
                quad.background
                    .as_solid()
                    .is_some_and(|color| color.a > 0. && color.alpha(1.) == ink.alpha(1.))
                    && bounds.contains(&quad.bounds.center())
                    && (quad.bounds.size.width.0 - bounds.size.width.0 * 0.60).abs() <= 1.
            });
            assert!(painted, "no 60% fill painted in {bounds:?}");

            window.click("storage-other-volumes", cx);
            let peer = window
                .within("storage-volume-2")
                .find("storage-volume-capacity");
            assert!(peer.visible());
            assert_eq!(peer.label(), Some("작업용 SSD"));
            assert_eq!(peer.value(), Some("1 TB 중 600 GB 남음"));
            window.click("storage-other-volumes", cx);
            assert_eq!(window.find_all("storage-volume-capacity").len(), 1);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn details_storage_keyboard_selection_keeps_processes_reachable_at_minimum_width(
        cx: &mut TestAppContext,
    ) {
        use crate::dashboard::tests::{open, publish};
        const BROWSER: &str = "storage-app:/Fixture/Browser.app";
        const EDITOR: &str = "storage-app:/Fixture/Editor.app";
        let (handle, view, mut fixture, at) = open(cx);
        cx.simulate_window_resize(handle, size(px(720.), px(600.)));
        publish(cx, &view, &mut fixture, at);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-7", cx);
            for _ in 0..10 {
                if window.find(BROWSER).focused() == Some(true) {
                    break;
                }
                window.press("tab", cx);
            }
            assert_eq!(window.find(BROWSER).focused(), Some(true));
            window.press("enter", cx);
            assert_eq!(window.find(BROWSER).selected(), Some(true));
            assert_eq!(window.find(BROWSER).focused(), Some(true));
            let inspector = window.find("storage-process-inspector");
            assert_eq!(inspector.label(), Some("Browser"));
            assert!(inspector.bounds().top() >= window.find("logical-io").bounds().bottom());
            let read = window.within("storage-process-101-1").find("process-read");
            assert_eq!(read.value(), Some("0.20 MB/s"));
            assert!(
                read.visible(),
                "read {:?}, inspector {:?}, app list {:?}",
                read.bounds(),
                inspector.bounds(),
                window.find("logical-io").bounds(),
            );
            assert!(read.bounds().right() <= inspector.bounds().right());

            window.press("tab", cx);
            assert_eq!(window.find(EDITOR).focused(), Some(true));
            window.press("space", cx);
            assert_eq!(window.find(EDITOR).selected(), Some(true));
            assert_eq!(window.find(BROWSER).selected(), Some(false));
            assert_eq!(
                window.find("storage-process-inspector").label(),
                Some("Editor")
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn logical_io_tint_only_starts_for_a_different_app_selection(cx: &mut TestAppContext) {
        const BROWSER: &str = "storage-app:/Fixture/Browser.app";
        const EDITOR: &str = "storage-app:/Fixture/Editor.app";
        let (handle, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            DashboardView::bind_keys(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1100.), px(900.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| DashboardView::new(window, cx)),
            )
            .unwrap()
        });
        let clock = cx.executor();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let mut publish = |cx: &TestAppContext| {
            let result = fixture.sample(Stamp {
                at: clock.now(),
                epoch: 1,
            });
            cx.update(|cx| view.update(cx, |v, cx| v.update_snapshot(Arc::new(result), cx)));
        };
        publish(cx);
        let tint_alpha = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let title = window.try_find("storage-detail-name")?;
                let bounds = title.bounds().scale(window.scale_factor());
                let accent = Metrics::new(window, cx).storage;
                window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| quad.bounds.intersects(&bounds))
                    .filter_map(|quad| quad.background.as_solid())
                    .find(|color| color.a > 0. && color.alpha(1.) == accent.alpha(1.))
                    .map(|color| color.a / accent.a)
            })
            .unwrap()
        };
        let click = |cx: &mut TestAppContext, id| {
            cx.update_window(handle, |_, window, cx| window.click(id, cx))
                .unwrap();
        };

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-7", cx);
            window.scroll(
                "view-title",
                ScrollDelta::Pixels(point(px(0.), px(-1200.))),
                cx,
            );
            for (id, expected) in [
                ("logical-read", "0.20 MB/s"),
                ("logical-write", "0.10 MB/s"),
            ] {
                let header = window.find(format!("{id}-header")).bounds();
                for app in [BROWSER, EDITOR] {
                    let cell = window.within(app).find(id);
                    assert_eq!(cell.value(), Some(expected));
                    assert_eq!(cell.bounds().right(), header.right());
                    assert_eq!(cell.bounds().left(), header.left());
                }
            }
        })
        .unwrap();
        clock.advance_clock(Duration::from_millis(180));
        assert_eq!(tint_alpha(cx), None);
        click(cx, BROWSER);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(BROWSER).selected(), Some(true));
            assert_eq!(
                window.find("storage-process-inspector").label(),
                Some("Browser")
            );
            assert!(window.find("storage-process-101-1").visible());
        })
        .unwrap();
        assert_eq!(
            tint_alpha(cx),
            Some(0.14),
            "first selection must tint the name"
        );

        clock.advance_clock(Duration::from_millis(90));
        publish(cx);
        click(cx, BROWSER);
        assert_eq!(
            tint_alpha(cx),
            Some(0.035),
            "a sample and a same-app click must not restart the tint"
        );
        clock.advance_clock(Duration::from_millis(90));
        publish(cx);
        click(cx, BROWSER);
        assert_eq!(tint_alpha(cx), None, "an expired tint must not replay");
        click(cx, EDITOR);
        assert_eq!(tint_alpha(cx), Some(0.14), "a different app must tint once");

        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-,", cx);
            assert!(window.find("interval-settings").visible());
            window.press("escape", cx);
            assert!(window.try_find("interval-settings").is_none());
        })
        .unwrap();
        assert_eq!(
            tint_alpha(cx),
            None,
            "dismissed Settings must not replay the tint"
        );

        click(cx, BROWSER);
        assert_eq!(tint_alpha(cx), Some(0.14));
        cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
        cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
        assert_eq!(
            tint_alpha(cx),
            None,
            "a newly visible window must not replay the tint"
        );

        cx.update(|cx| cx.set_reduce_motion(true));
        click(cx, EDITOR);
        assert_eq!(tint_alpha(cx), None, "Reduce Motion must suppress the tint");
        cx.update(|cx| cx.set_reduce_motion(false));
        assert_eq!(
            tint_alpha(cx),
            None,
            "enabling motion must not replay a selection"
        );
    }
}
