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

pub(super) fn page(sample: Option<&DashboardSample>, m: Metrics) -> Div {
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
        .child(LogicalIo::new(sample, m))
}

const DIRECTIONS: [(&str, &str); 2] = [("logical-read", "읽기"), ("logical-write", "쓰기")];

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
}

impl LogicalIo {
    fn new(sample: Option<&DashboardSample>, metrics: Metrics) -> Self {
        Self {
            metrics,
            apps: sample.ok_or(Missing::Pending).and_then(Self::project),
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
        let selected = window.use_keyed_state("storage-owner", cx, |_, _| None::<Owner>);
        let body = section(m, "앱별 논리 I/O").child(hint(
            m,
            "프로세스가 요청한 읽기·쓰기입니다. 물리 장치 전송량 및 저장 용량과는 별개입니다.",
        ));
        let apps = match self.apps {
            Ok(apps) if apps.is_empty() => return body.child(hint(m, "표시할 앱 없음")),
            Ok(apps) => apps,
            Err(reason) => return body.child(hint(m, missing(reason))),
        };
        let owner = selected.read(cx).clone();
        let mut inspector = None;
        let rows = apps.into_iter().map(|app| {
            let active = owner.as_ref() == Some(&app.owner);
            if active {
                inspector = Some(process_inspector(m, app.name.clone(), app.processes));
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
                .on_click(move |_, _, cx| {
                    state.update(cx, |selected, cx| {
                        if selected.as_ref() != Some(&app.owner) {
                            *selected = Some(app.owner.clone());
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

fn process_inspector(m: Metrics, name: SharedString, processes: Vec<ProcessIo>) -> Div {
    section(m, "프로세스별 논리 I/O")
        .min_w_0()
        .flex_1()
        .child(heading(name.clone()).truncate())
        .child(
            v_flex()
                .id("storage-process-inspector")
                .role(Role::Group)
                .aria_label(name)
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
