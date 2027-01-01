use super::{
    Metrics, SettingsControls, SettingsEvent, heading, hint, section, segment, segment_preview,
    segment_tray, setting_toggle, status,
};
use crate::preferences::diagnosis::MenuMetric;
use gpui_kit::assets::IconName;
use gpui_kit::component::{button::ButtonGroup, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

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

    pub(super) fn render(self, m: Metrics, controls: Option<&SettingsControls>, cx: &App) -> Div {
        let options = [
            ("menu-metric-cpu", "CPU", MenuMetric::Cpu),
            ("menu-metric-ram", "RAM", MenuMetric::Memory),
            ("menu-metric-power", "Mac 소비전력", MenuMetric::Power),
        ];
        let options = if let Some(controls) = controls {
            controls
                .reveal(
                    "menu-metric",
                    segment_tray(m).child(ButtonGroup::new("menu-metric-segments").children(
                        options.map(|(id, label, metric)| {
                            let on_event = controls.on_event.clone();
                            segment(m, id, label, self.metric == metric, cx)
                                .flex_1()
                                .on_click(move |_, window, cx| {
                                    on_event(
                                        &SettingsEvent::Menu(MenuChange::Metric(metric)),
                                        window,
                                        cx,
                                    );
                                })
                        }),
                    )),
                )
                .into_any_element()
        } else {
            segment_tray(m)
                .child(h_flex().children(options.map(|(_, label, metric)| {
                    segment_preview(m, label, self.metric == metric).flex_1()
                })))
                .into_any_element()
        };

        section(m, IconName::PanelTop, "메뉴 막대")
            .child(
                v_flex()
                    .gap_1()
                    .child(setting_toggle(
                        m,
                        controls,
                        "menu-bar-visible",
                        "메뉴 막대에 표시",
                        self.active,
                        false,
                        |checked| SettingsEvent::Menu(MenuChange::Visibility(checked)),
                    ))
                    .when(self.can_stay_open, |row| {
                        row.child(hint(m, "켜면 창을 모두 닫아도 계속 측정합니다."))
                    }),
            )
            .child(
                v_flex()
                    .gap_2()
                    .border_t_1()
                    .border_color(m.border)
                    .pt_2()
                    .child(heading("표시할 항목").text_sm())
                    .child(options)
                    .when(self.metric == MenuMetric::Power, |row| {
                        row.child(hint(
                            m,
                            "Mac 소비전력은 추가 측정으로 값을 읽을 수 있을 때 표시됩니다.",
                        ))
                    }),
            )
            .when_some(self.message, |section, text| {
                section.child(status(m, "menu-bar-error", text))
            })
            .when(self.save_failed, |section| {
                section.child(status(
                    m,
                    "menu-bar-save-error",
                    "메뉴 막대 설정을 저장하지 못했습니다.",
                ))
            })
    }
}
