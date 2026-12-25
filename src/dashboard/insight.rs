use super::{
    DashboardView,
    visual::{Metrics, fact_with_value, hint, number, section, transfer_rate, with_reason},
};
use crate::dashboard_model::{AppPresentation, DashboardSample, Resource, SortMode, current_value};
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
                (SortMode::Fixed, "app-sort-fixed", "순서 고정"),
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
                "관심 앱 해제"
            } else {
                "관심 앱 고정"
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
    let activity = app.activity();
    let usage = activity.usage();
    let stamp = sample.stamp();
    let cpu = with_reason(activity.value(Resource::Cpu), activity.text(Resource::Cpu));
    let memory = with_reason(
        current_value(&usage.footprint, stamp),
        activity.text(Resource::Ram),
    );
    let read = transfer_rate(current_value(&usage.read, stamp));
    let write = transfer_rate(current_value(&usage.written, stamp));
    v_flex()
        .gap_1()
        .child(hint(m, "앱 합계").font_weight(FontWeight::SEMIBOLD))
        .child(
            h_flex().flex_wrap().gap_x_3().gap_y_1().children(
                [
                    ("app-total-cpu", "CPU", cpu),
                    ("app-total-memory", "메모리", memory),
                    ("app-total-read", "논리 읽기", read),
                    ("app-total-write", "논리 쓰기", write),
                ]
                .map(|(id, label, value)| {
                    h_flex()
                        .min_w_0()
                        .flex_wrap()
                        .gap_1()
                        .child(hint(m, label))
                        .child(measured_value(
                            number(value.clone()).text_xs(),
                            id,
                            label,
                            value,
                        ))
                }),
            ),
        )
}

pub(super) fn cpu_duration(m: Metrics, sample: Option<&DashboardSample>) -> Option<Div> {
    let elapsed = sample?.cpu_high_duration()?;
    Some(measured_fact(
        m,
        "cpu-high-duration",
        "CPU 85% 이상 연속",
        format!("{}초", elapsed.as_secs()),
    ))
}

pub(super) fn pressure_text(sample: Option<&DashboardSample>) -> String {
    use mactivity::metrics::{Missing, Observation};
    let pressure = sample.map_or(
        Observation::Missing(Missing::Pending),
        DashboardSample::memory_pressure,
    );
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
        section(m, "배터리 방전 비교")
            .child(measured_fact(
                m,
                "battery-discharge-current",
                "현재 방전",
                format!("{watts:.1} W"),
            ))
            .children(sample.discharge_average_watts().map(|average| {
                measured_fact(
                    m,
                    "battery-discharge-average",
                    "직전 연속 60초 평균",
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
