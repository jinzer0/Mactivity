use super::visual::{
    COLLECTION_HEIGHT, Metrics, compact_fact, fact, fact_with_value, heading, hint, missing,
    number, scalar, section, system, transfer, transfer_rate,
};
use crate::dashboard_model::{DashboardSample, Resource, current_value};
use gpui_kit::component::{
    Selectable,
    button::{Button, ButtonVariants},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::{LogicalIoScale, Owner},
    metrics::{Missing, Observation, Unit},
    system::{TransferScope, Volume},
};
use std::time::{Duration, Instant};

pub(super) fn page(sample: Option<&DashboardSample>, m: Metrics, allows_motion: bool) -> Div {
    let mut volumes = section(m, "볼륨 여유 공간");
    let mut devices = section(m, "물리 장치 I/O");
    match system(sample) {
        Observation::Measured(native)
        | Observation::Partial {
            subtotal: native, ..
        } => {
            match &native.volumes.default {
                Observation::Measured(v) => volumes = volumes.child(volume(m, v, true)),
                Observation::Partial { reason, .. } | Observation::Missing(reason) => {
                    volumes = volumes.child(fact(m, "시동 데이터 볼륨", missing(*reason)));
                }
            }
            for v in &native.volumes.detail {
                if !matches!(&native.volumes.default, Observation::Measured(d) if d.id == v.id) {
                    volumes = volumes.child(volume(m, v, false));
                }
            }
            let mut count = 0;
            for t in &native.transfers {
                if let TransferScope::PhysicalDevice(id) = t.incoming.scope {
                    devices = devices.child(transfer(
                        m,
                        TransferScope::PhysicalDevice(id),
                        Some(t),
                        sample,
                    ));
                    count += 1;
                }
            }
            if count == 0 {
                devices = devices.child(hint(m, "표시할 물리 장치 측정값 없음"));
            }
        }
        Observation::Missing(reason) => {
            volumes = volumes.child(hint(m, missing(reason)));
            devices = devices.child(hint(m, missing(reason)));
        }
    }
    v_flex()
        .gap_4()
        .child(volumes.child(hint(
            m,
            "같은 컨테이너를 공유하는 볼륨은 합산하지 않습니다.",
        )))
        .child(devices)
        .child(LogicalIo::new(sample, m, allows_motion))
}

const DIRECTIONS: [(&str, &str); 2] = [("logical-read", "읽기"), ("logical-write", "쓰기")];
const SELECTION_TINT: Duration = Duration::from_millis(180);

struct Selection {
    owner: Option<Owner>,
    tint_at: Option<Instant>,
    _visibility: Subscription,
}

struct ProcessIo {
    id: String,
    label: String,
    rates: [Observation<f64>; 2],
}

struct AppIo {
    owner: Owner,
    name: SharedString,
    rates: [Observation<f64>; 2],
    fractions: [Observation<f64>; 2],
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
        // The sampler publishes both logical directions and all owners on one sweep window.
        let scale = LogicalIoScale::new(
            first.activity().usage().read.window,
            apps.iter().map(|app| app.activity().usage()),
        );
        Ok(apps
            .into_iter()
            .map(|app| {
                let usage = app.activity().usage();
                let totals = [&usage.read, &usage.written];
                let fractions = scale.fractions(usage);
                AppIo {
                    owner: app.owner().clone(),
                    name: app.name().to_owned().into(),
                    rates: std::array::from_fn(|i| match fractions[i] {
                        Observation::Missing(reason) => Observation::Missing(reason),
                        _ => current_value(totals[i], sample.stamp()),
                    }),
                    fractions,
                    processes: app
                        .processes()
                        .iter()
                        .map(|process| {
                            let id = process.id();
                            let usage = process.activity().usage();
                            let rates = [&usage.read, &usage.written];
                            ProcessIo {
                                id: format!("storage-process-{}-{}", id.pid, id.start_unix_micros),
                                label: format!("{} · PID {}", process.name(), id.pid),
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
                    tint = Some(m.trace(Resource::Cpu).opacity(0.14 * remaining * remaining));
                }
            }
            if tint.is_none() {
                selected.update(cx, |selection, _| selection.tint_at = None);
            }
        }
        let body = section(m, "앱별 논리 I/O").child(hint(
            m,
            "프로세스가 요청한 읽기·쓰기입니다. 물리 장치 전송량 및 저장 용량과는 별개입니다.",
        ));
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
            let mut button = Button::new(id)
                .ghost()
                .h_auto()
                .w_full()
                .min_w_0()
                .px_2()
                .py_2()
                .selected(active)
                .accessibility_label(app.name.clone())
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .child(heading(app.name).truncate())
                        .children(
                            DIRECTIONS
                                .into_iter()
                                .zip(app.rates.into_iter().zip(app.fractions))
                                .map(|(direction, values)| comparison_bar(m, direction, values)),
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
            ButtonSelection(&mut button).aria_selected(active);
            button
        });
        let list = v_flex()
            .id("logical-io")
            .min_w_0()
            .min_h_0()
            .max_h(COLLECTION_HEIGHT)
            .overflow_y_scroll()
            .flex_1()
            .children(rows);
        body.child(hint(m, "읽기와 쓰기는 각각 같은 눈금으로 비교합니다."))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_4()
                    .min_w_0()
                    .when(m.inspector_stacked(window), |d| {
                        d.flex_col().items_stretch()
                    })
                    .child(list)
                    .child(inspector.unwrap_or_else(|| {
                        section(m, "프로세스별 논리 I/O")
                            .min_w_0()
                            .flex_1()
                            .child(hint(
                                m,
                                if owner.is_some() {
                                    "선택한 앱이 현재 표본에 없습니다."
                                } else {
                                    "앱을 선택하면 프로세스가 표시됩니다."
                                },
                            ))
                    })),
            )
    }
}

fn comparison_bar(
    m: Metrics,
    (id, label): (&'static str, &'static str),
    (rate, fraction): (Observation<f64>, Observation<f64>),
) -> Div {
    let value = transfer_rate(rate);
    let width = scalar(rate).and(scalar(fraction)).unwrap_or_default();
    v_flex()
        .gap_1()
        .child(compact_fact(m, label, value.clone()))
        .child(
            div()
                .h_1()
                .w_full()
                .rounded_full()
                .bg(m.track)
                .overflow_hidden()
                .child(
                    div()
                        .id(id)
                        .role(Role::Label)
                        .aria_label(label)
                        .aria_value(value)
                        .test_support()
                        .h_full()
                        .w(relative(width as f32))
                        .bg(m.trace(Resource::Cpu)),
                ),
        )
}

fn process_inspector(m: Metrics, app: &mut AppIo, tint: Option<Hsla>) -> Div {
    let processes = std::mem::take(&mut app.processes);
    let name = heading(app.name.clone())
        .truncate()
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
    section(m, "프로세스별 논리 I/O")
        .min_w_0()
        .flex_1()
        .child(name)
        .child(
            v_flex()
                .id("storage-process-inspector")
                .role(Role::Group)
                .aria_label(app.name.clone())
                .test_support()
                .min_h_0()
                .max_h(COLLECTION_HEIGHT)
                .overflow_y_scroll()
                .children(processes.into_iter().map(|process| {
                    v_flex()
                        .id(process.id)
                        .role(Role::ListItem)
                        .aria_label(process.label.clone())
                        .test_support()
                        .gap_1()
                        .py_2()
                        .border_b_1()
                        .border_color(m.border)
                        .child(heading(process.label).truncate())
                        .children(
                            DIRECTIONS
                                .into_iter()
                                .zip(process.rates)
                                .map(|((_, label), rate)| {
                                    compact_fact(m, label, transfer_rate(rate))
                                }),
                        )
                })),
        )
}

fn volume(m: Metrics, v: &Volume, startup: bool) -> impl IntoElement {
    let name = if startup {
        "시동 데이터 볼륨".into()
    } else {
        format!("볼륨 {}", v.id.0)
    };
    let capacity = format!(
        "{:.1} / {:.1} GB 남음",
        v.available_bytes as f64 / 1e9,
        v.capacity_bytes as f64 / 1e9,
    );
    fact_with_value(
        m,
        format!("{name} · 컨테이너 {}", v.container),
        number(capacity.clone())
            .text_sm()
            .id("storage-volume-capacity")
            .role(Role::Label)
            .aria_value(capacity)
            .test_support(),
    )
    .id(format!("storage-volume-{}", v.id.0))
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::super::{DashboardView, visual::Metrics};
    use crate::{
        dashboard_model::Resource,
        fixtures::{FixtureKind, FixtureStream},
    };
    use gpui_kit::{
        AppContext, Bounds, ScrollDelta, TestAppContext, WindowBounds, WindowOptions,
        WindowVisibility, point, px, size, test::TestWindowExt,
    };
    use mactivity::metrics::Stamp;
    use std::{sync::Arc, time::Duration};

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
                let accent = Metrics::new(window, cx).trace(Resource::Cpu);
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
        })
        .unwrap();
        clock.advance_clock(Duration::from_millis(180));
        assert_eq!(tint_alpha(cx), None);
        click(cx, BROWSER);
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
