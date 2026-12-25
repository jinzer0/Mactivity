use super::{ChoiceAccessibility, Metrics, SettingsEvent, SettingsHandler, heading, hint};
use crate::preferences::diagnosis::MenuMetric;
use gpui_kit::component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuChange {
    Visibility(bool),
    Metric(MenuMetric),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct MenuSettings {
    active: bool,
    metric: MenuMetric,
    message: Option<&'static str>,
    save_failed: bool,
    can_stay_open: bool,
}

impl MenuSettings {
    pub(crate) const fn new(active: bool, metric: MenuMetric, can_stay_open: bool) -> Self {
        Self {
            active,
            metric,
            message: None,
            save_failed: false,
            can_stay_open,
        }
    }

    pub(crate) const fn with_feedback(
        mut self,
        message: Option<&'static str>,
        save_failed: bool,
    ) -> Self {
        self.message = message;
        self.save_failed = save_failed;
        self
    }

    pub(super) fn render(self, m: Metrics, on_event: Option<&SettingsHandler>) -> Div {
        let section = v_flex()
            .gap_2()
            .p_3()
            .rounded(m.radius)
            .bg(m.surface)
            .child(heading("메뉴 막대"));
        let Some(on_event) = on_event else {
            return section.child(hint(m, "메뉴 막대에 표시"));
        };
        let change = Rc::clone(on_event);
        section
            .child(
                Switch::new("menu-bar-visible")
                    .label("메뉴 막대에 표시")
                    .small()
                    .checked(self.active)
                    .on_change(move |checked, window, cx| {
                        change(
                            &SettingsEvent::Menu(MenuChange::Visibility(*checked)),
                            window,
                            cx,
                        );
                    }),
            )
            .when(self.can_stay_open, |section| {
                section.child(hint(
                    m,
                    "켜면 Dashboard를 닫아도 측정합니다. ⌘Q로 완전히 종료합니다.",
                ))
            })
            .child(hint(m, "표시 지표"))
            .child(
                h_flex().gap_1().children(
                    [
                        ("menu-metric-cpu", "CPU", MenuMetric::Cpu),
                        ("menu-metric-ram", "RAM", MenuMetric::Memory),
                        ("menu-metric-power", "Mac 소비전력", MenuMetric::Power),
                    ]
                    .map(|(id, label, metric)| {
                        let on_event = Rc::clone(on_event);
                        Button::new(id)
                            .ghost()
                            .small()
                            .label(label)
                            .selected(self.metric == metric)
                            .map(|mut button| {
                                ChoiceAccessibility(&mut button)
                                    .aria_selected(self.metric == metric);
                                button
                            })
                            .on_click(move |_, window, cx| {
                                on_event(
                                    &SettingsEvent::Menu(MenuChange::Metric(metric)),
                                    window,
                                    cx,
                                );
                            })
                    }),
                ),
            )
            .when_some(self.message, |section, text| {
                section.child(menu_notice(m, "menu-bar-error", text))
            })
            .when(self.save_failed, |section| {
                section.child(menu_notice(
                    m,
                    "menu-bar-save-error",
                    "메뉴 막대 설정을 저장하지 못했습니다. 설정을 다시 선택해 보세요.",
                ))
            })
    }
}

fn menu_notice(m: Metrics, id: &'static str, text: &'static str) -> impl IntoElement {
    hint(m, text)
        .id(id)
        .role(Role::Status)
        .aria_label(text)
        .test_support()
}
