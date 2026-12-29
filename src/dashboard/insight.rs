use super::{
    DashboardView,
    visual::{
        Metrics, fact_with_value, hint, measurement_text, megabytes, number, percent, section,
        transfer_rate, with_reason,
    },
};
use crate::dashboard_model::{
    AppPresentation, DashboardSample, Resource, SortMode, current_value, missing_text,
};
use gpui_kit::component::{Icon, IconName, Selectable, Sizable, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{apps::Owner, system::MemoryPressure};

#[cfg(all(test, debug_assertions))]
mod tests;

// Button::selected styles the control; GPUI's native state is separate.
struct ButtonSelection<'a>(&'a mut Button);

impl InteractiveElement for ButtonSelection<'_> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for ButtonSelection<'_> {}

fn selection_button(id: &'static str, label: &'static str, selected: bool) -> Button {
    let mut button = Button::new(id)
        .outline()
        .xsmall()
        .selected(selected)
        .accessibility_label(label)
        .child(
            h_flex()
                .gap_1()
                .child(
                    div()
                        .size_4()
                        .when(selected, |d| d.child(Icon::new(IconName::Check).size_4())),
                )
                .child(label),
        );
    ButtonSelection(&mut button).aria_selected(selected);
    button
}

impl DashboardView {
    pub(super) fn app_sort(&self, resource: Resource, cx: &mut Context<Self>) -> Div {
        let current = self.state.sort_mode(resource);
        h_flex().flex_wrap().gap_1().children(
            [
                (SortMode::Fixed, "app-sort-fixed", "목록 순서 유지"),
                (SortMode::Usage, "app-sort-usage", "사용량순"),
                (SortMode::Name, "app-sort-name", "이름순"),
            ]
            .map(|(mode, id, label)| {
                selection_button(id, label, current == mode).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.state.set_sort_mode(resource, mode);
                        this.app_scroll.set_offset(Point::default());
                        cx.notify();
                    },
                ))
            }),
        )
    }

    pub(super) fn app_pin(&self, owner: &Owner, cx: &mut Context<Self>) -> Button {
        let owner = owner.clone();
        let pinned = self.state.is_pinned(&owner);
        selection_button(
            "app-pin",
            if pinned {
                "맨 위 고정 해제"
            } else {
                "맨 위에 고정"
            },
            pinned,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.state.is_pinned(&owner) {
                this.state.unpin(&owner);
            } else {
                this.state.pin(owner.clone());
            }
            cx.notify();
        }))
    }
}

pub(super) fn app_totals(m: Metrics, app: &AppPresentation, sample: &DashboardSample) -> Div {
    use mactivity::metrics::Observation;
    let activity = app.activity();
    let usage = activity.usage();
    let stamp = sample.stamp();
    let cpu = activity.value(Resource::Cpu);
    let memory = current_value(&usage.footprint, stamp);
    let read = current_value(&usage.read, stamp);
    let write = current_value(&usage.written, stamp);
    let states = [
        cpu.map(|_| ()),
        memory.map(|_| ()),
        read.map(|_| ()),
        write.map(|_| ()),
    ];
    let shared = match states[0] {
        Observation::Partial { reason, .. } if states.iter().all(|s| *s == states[0]) => {
            Some(reason)
        }
        _ => None,
    };
    let rate = |value| match value {
        Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => {
            transfer_rate(Observation::Measured(n))
        }
        Observation::Missing(_) => "—".into(),
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(hint(m, "앱 합계").font_weight(FontWeight::SEMIBOLD))
                .children(shared.map(|reason| {
                    let status = format!("일부 측정 · {}", missing_text(reason));
                    hint(m, status.clone())
                        .id("app-total-status")
                        .role(Role::Status)
                        .aria_label(status)
                        .test_support()
                })),
        )
        .child(
            h_flex().flex_wrap().gap_x_3().gap_y_1().children(
                [
                    ("app-total-cpu", "CPU", measurement_text(cpu, percent)),
                    (
                        "app-total-memory",
                        "메모리",
                        measurement_text(memory, megabytes),
                    ),
                    ("app-total-read", "읽기", rate(read)),
                    ("app-total-write", "쓰기", rate(write)),
                ]
                .into_iter()
                .zip(states)
                .map(|((id, label, text), state)| {
                    let value = with_reason(state, text.clone());
                    let visible = if shared.is_some() {
                        text
                    } else {
                        value.clone()
                    };
                    h_flex()
                        .min_w_0()
                        .flex_wrap()
                        .gap_1()
                        .child(hint(m, label))
                        .child(measured_value(number(visible).text_xs(), id, label, value))
                }),
            ),
        )
}

pub(super) fn cpu_duration(m: Metrics, sample: Option<&DashboardSample>) -> Option<Div> {
    let elapsed = sample?.cpu_high_duration()?;
    Some(measured_fact(
        m,
        "cpu-high-duration",
        "CPU 85% 이상 유지",
        format!("{}초", elapsed.as_secs()),
    ))
}

pub(super) fn pressure_text(pressure: mactivity::metrics::Observation<MemoryPressure>) -> String {
    use mactivity::metrics::Observation;
    let text = match pressure {
        Observation::Measured(pressure)
        | Observation::Partial {
            subtotal: pressure, ..
        } => match pressure {
            MemoryPressure::Normal => "낮음",
            MemoryPressure::Warning => "상승",
            MemoryPressure::Critical => "높음",
        },
        Observation::Missing(_) => "—",
    };
    with_reason(pressure, text.into())
}

pub(super) fn discharge_comparison(m: Metrics, sample: &DashboardSample) -> Option<Div> {
    let watts = sample.discharge_watts()?;
    Some(
        section(m, "배터리 방전")
            .child(measured_fact(
                m,
                "battery-discharge-current",
                "현재",
                format!("{watts:.1} W"),
            ))
            .children(sample.discharge_average_watts().map(|average| {
                measured_fact(
                    m,
                    "battery-discharge-average",
                    "최근 60초 평균",
                    format!("{average:.1} W"),
                )
            })),
    )
}

pub(super) fn measured_fact(
    m: Metrics,
    id: &'static str,
    label: &'static str,
    text: String,
) -> Div {
    fact_with_value(
        m,
        label,
        measured_value(number(text.clone()).text_sm(), id, label, text),
    )
}

pub(super) fn measured_value(
    element: Div,
    id: &'static str,
    label: &'static str,
    text: String,
) -> impl IntoElement {
    element
        .id(id)
        .role(Role::Label)
        .aria_label(label)
        .aria_value(text)
        .test_support()
}
