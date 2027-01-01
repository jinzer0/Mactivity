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
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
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

pub(super) fn expose_selection(button: &mut Button, selected: bool) {
    ButtonSelection(button).aria_selected(selected);
}

impl DashboardView {
    pub(super) fn app_sort(&self, resource: Resource, m: Metrics, cx: &mut Context<Self>) -> Div {
        let current = self.state.sort_mode(resource);
        h_flex()
            .flex_wrap()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .bg(m.track)
            .children(
                [
                    (
                        SortMode::Fixed,
                        "app-sort-fixed",
                        "기존 순서",
                        "목록 순서 유지",
                    ),
                    (SortMode::Usage, "app-sort-usage", "사용량순", "사용량순"),
                    (SortMode::Name, "app-sort-name", "이름순", "이름순"),
                ]
                .map(|(mode, id, label, description)| {
                    let selected = current == mode;
                    let mut button = Button::new(id)
                        .ghost()
                        .xsmall()
                        .selected(selected)
                        .label(label)
                        .accessibility_label(description)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.set_sort_mode(resource, mode);
                            this.app_scroll.set_offset(Point::default());
                            cx.notify();
                        }));
                    expose_selection(&mut button, selected);
                    button
                }),
            )
    }

    pub(super) fn app_pin(&self, owner: &Owner, cx: &mut Context<Self>) -> Button {
        let owner = owner.clone();
        let pinned = self.state.is_pinned(&owner);
        let label = if pinned {
            "맨 위 고정 해제"
        } else {
            "맨 위에 고정"
        };
        let mut button = Button::new("app-pin")
            .outline()
            .xsmall()
            .selected(pinned)
            .icon(Icon::new(IconName::Pin).size_3())
            .label(if pinned { "고정 해제" } else { "고정" })
            .tooltip(label)
            .accessibility_label(label);
        expose_selection(&mut button, pinned);
        button.on_click(cx.listener(move |this, _, _, cx| {
            if this.state.is_pinned(&owner) {
                this.state.unpin(&owner);
            } else {
                this.state.pin(owner.clone());
            }
            cx.notify();
        }))
    }
}

pub(super) fn app_totals(
    m: Metrics,
    resource: Resource,
    app: &AppPresentation,
    sample: &DashboardSample,
) -> Div {
    use mactivity::metrics::Observation;
    let activity = app.activity();
    let usage = activity.usage();
    let stamp = sample.stamp();
    let cpu = activity.value(Resource::Cpu);
    let memory = current_value(&usage.footprint, stamp);
    let read = current_value(&usage.read, stamp);
    let write = current_value(&usage.written, stamp);
    let rate = |value| match value {
        Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => {
            transfer_rate(Observation::Measured(n))
        }
        Observation::Missing(_) => "—".into(),
    };
    let cpu = (
        "app-total-cpu",
        "CPU",
        measurement_text(cpu, percent),
        cpu.map(|_| ()),
    );
    let memory = (
        "app-total-memory",
        "메모리",
        measurement_text(memory, megabytes),
        memory.map(|_| ()),
    );
    let primary = match resource {
        Resource::Gpu => Some((
            "app-total-gpu",
            "GPU 실행 시간",
            activity.text(resource),
            activity.value(resource).map(|_| ()),
        )),
        Resource::Cpu | Resource::Ram => None,
    };
    let primary_state = primary.as_ref().map(|(_, _, _, state)| *state);
    let (first, second) = if resource == Resource::Ram {
        (memory, cpu)
    } else {
        (cpu, memory)
    };
    let other_totals = [
        first,
        second,
        ("app-total-read", "읽기", rate(read), read.map(|_| ())),
        ("app-total-write", "쓰기", rate(write), write.map(|_| ())),
    ];
    let shared = match other_totals[0].3 {
        Observation::Partial { reason, .. }
            if other_totals
                .iter()
                .map(|(_, _, _, state)| *state)
                .chain(primary_state)
                .all(|state| state == other_totals[0].3) =>
        {
            Some(reason)
        }
        _ => None,
    };
    let total_label = match app.owner() {
        Owner::App(_) => "소속 프로세스 합계",
        Owner::System => "시스템 프로세스 합계",
        Owner::Unassigned => "소속 미확인 프로세스 합계",
    };
    v_flex()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(m.border)
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(hint(m, total_label).font_weight(FontWeight::SEMIBOLD))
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
            h_flex().flex_wrap().gap_x_4().gap_y_2().children(
                primary
                    .into_iter()
                    .chain(other_totals)
                    .map(|(id, label, text, state)| {
                        let value = with_reason(state, text.clone());
                        let visible = if shared.is_some() {
                            text
                        } else {
                            value.clone()
                        };
                        metric_cell(m, label, measured_value(number(visible), id, label, value))
                    }),
            ),
        )
}

pub(super) fn metric_cell(
    m: Metrics,
    label: impl Into<SharedString>,
    value: impl IntoElement,
) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(hint(m, label))
        .child(div().text_sm().line_height(relative(1.2)).child(value))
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
