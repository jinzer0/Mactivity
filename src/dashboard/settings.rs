use super::visual::{Metrics, heading, hint};
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::{
    Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::sampling::SampleInterval;
use std::rc::Rc;

gpui_kit::actions!(mactivity_settings, [ShowSettings, DismissSettings]);

struct Choice {
    interval: SampleInterval,
    id: &'static str,
    label: &'static str,
}

// The styled Button exposes its interactivity, but not GPUI's stateful setters.
struct ChoiceAccessibility<'a>(&'a mut Button);

impl InteractiveElement for ChoiceAccessibility<'_> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for ChoiceAccessibility<'_> {}

impl Choice {
    const fn new(ms: u64, id: &'static str, label: &'static str) -> Self {
        let Some(interval) = SampleInterval::from_millis(ms) else {
            panic!("settings choice must be a supported sample interval");
        };
        Self {
            interval,
            id,
            label,
        }
    }

    fn button(&self, interval: SampleInterval, focus: &FocusHandle) -> Button {
        let selected = self.interval == interval;
        let label = if self.interval == SampleInterval::default() {
            "1초 (기본)"
        } else {
            self.label
        };
        Button::new(self.id)
            .ghost()
            .w_full()
            .track_focus(focus)
            .selected(selected)
            .map(|mut button| {
                ChoiceAccessibility(&mut button).aria_selected(selected);
                button
            })
            .accessibility_label(label)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_2()
                    .child(label)
                    .child(
                        div()
                            .size_4()
                            .when(selected, |d| d.child(Icon::new(IconName::Check).size_4())),
                    ),
            )
    }
}

const CHOICES: [Choice; 7] = [
    Choice::new(100, "interval-100", "0.1초"),
    Choice::new(300, "interval-300", "0.3초"),
    Choice::new(500, "interval-500", "0.5초"),
    Choice::new(1000, "interval-1000", "1초"),
    Choice::new(2000, "interval-2000", "2초"),
    Choice::new(5000, "interval-5000", "5초"),
    Choice::new(10000, "interval-10000", "10초"),
];

pub(super) fn interval_label(interval: SampleInterval) -> &'static str {
    CHOICES
        .iter()
        .find(|choice| choice.interval == interval)
        .map_or("—", |choice| choice.label)
}

pub(super) enum SettingsEvent {
    Select(SampleInterval),
    Dismiss,
}

pub(super) struct SettingsPresentation {
    metrics: Metrics,
    interval: SampleInterval,
    save_failed: bool,
}

impl SettingsPresentation {
    pub(super) const fn new(metrics: Metrics, interval: SampleInterval, save_failed: bool) -> Self {
        Self {
            metrics,
            interval,
            save_failed,
        }
    }
}

struct OpenSettings {
    previous_focus: Option<WeakFocusHandle>,
}

pub(super) struct SettingsPanel {
    open: Option<OpenSettings>,
    scope: FocusHandle,
    choices: [FocusHandle; CHOICES.len()],
}

impl SettingsPanel {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            open: None,
            scope: cx.focus_handle(),
            choices: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }

    pub(super) fn bind_keys(cx: &mut App) {
        cx.bind_keys([KeyBinding::new(
            "escape",
            DismissSettings,
            Some("MactivityIntervalSettings"),
        )]);
    }

    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn open(&mut self, interval: SampleInterval, window: &mut Window, cx: &mut App) {
        if self.is_open() {
            return;
        }

        self.open = Some(OpenSettings {
            previous_focus: window.focused(cx).map(|focus| focus.downgrade()),
        });
        let focus = CHOICES
            .iter()
            .zip(&self.choices)
            .find_map(|(choice, focus)| (choice.interval == interval).then_some(focus))
            .unwrap_or(&self.scope);
        focus.focus(window, cx);
    }

    pub(super) fn close(&mut self, fallback: &FocusHandle, window: &mut Window, cx: &mut App) {
        if let Some(open) = self.open.take() {
            let previous = open
                .previous_focus
                .and_then(|focus| focus.upgrade())
                .filter(|focus| focus.is_rendered(window));
            previous.as_ref().unwrap_or(fallback).focus(window, cx);
        }
    }

    pub(super) fn render(
        &self,
        presentation: SettingsPresentation,
        on_event: impl Fn(&SettingsEvent, &mut Window, &mut App) + 'static,
    ) -> Option<impl IntoElement> {
        self.open.as_ref()?;

        let m = presentation.metrics;
        let interval = presentation.interval;
        let on_event = Rc::new(on_event);
        let dismiss = on_event.clone();
        let close = on_event.clone();
        let focus_order = self.choices.clone();
        Some(
            v_flex()
                .id("interval-settings")
                .role(Role::Group)
                .aria_label("설정")
                .test_support()
                .absolute()
                .inset_0()
                .bg(m.background)
                .occlude()
                .overflow_y_scroll()
                .key_context("MactivityIntervalSettings")
                .on_action(move |_: &DismissSettings, window, cx| {
                    dismiss(&SettingsEvent::Dismiss, window, cx);
                })
                .child(
                    v_flex()
                        .max_w_96()
                        .gap_3()
                        .p_4()
                        .child(
                            h_flex()
                                .justify_between()
                                .gap_2()
                                .child(div().text_2xl().font_weight(FontWeight::BOLD).child("설정"))
                                .child(
                                    Button::new("close-interval-settings")
                                        .ghost()
                                        .small()
                                        .label("닫기")
                                        .on_click(move |_, window, cx| {
                                            close(&SettingsEvent::Dismiss, window, cx);
                                        }),
                                ),
                        )
                        .child(
                            v_flex()
                                .id("interval-choices")
                                .role(Role::Group)
                                .aria_label("갱신 간격")
                                .gap_1()
                                .p_3()
                                .rounded(m.radius)
                                .bg(m.surface)
                                .on_key_down(move |event, window, cx| {
                                    if event.keystroke.modifiers.modified() {
                                        return;
                                    }
                                    let Some(current) = focus_order
                                        .iter()
                                        .position(|focus| focus.is_focused(window))
                                    else {
                                        return;
                                    };
                                    let last = focus_order.len() - 1;
                                    let next = match event.keystroke.key.as_str() {
                                        "up" => current.saturating_sub(1),
                                        "down" => (current + 1).min(last),
                                        "home" => 0,
                                        "end" => last,
                                        _ => return,
                                    };
                                    focus_order[next].focus(window, cx);
                                    cx.stop_propagation();
                                })
                                .child(heading("갱신 간격"))
                                .children(CHOICES.iter().zip(&self.choices).map(
                                    |(choice, focus)| {
                                        let activate = on_event.clone();
                                        let target = choice.interval;
                                        let button = choice.button(interval, focus);
                                        let focus = focus.clone();
                                        button.on_click(move |_, window, cx| {
                                            focus.focus(window, cx);
                                            activate(&SettingsEvent::Select(target), window, cx);
                                        })
                                    },
                                ))
                                .when(interval == CHOICES[0].interval, |d| {
                                    d.child(hint(
                                        m,
                                        "0.1초 간격은 CPU 사용량과 배터리 소모를 늘릴 수 있습니다.",
                                    ))
                                })
                                .when(presentation.save_failed, |d| {
                                    d.child(
                                        hint(
                                            m,
                                            "갱신 간격을 저장하지 못해 이 실행에서만 적용됩니다.",
                                        )
                                        .id("interval-save-error")
                                        .role(Role::Status)
                                        .test_support(),
                                    )
                                }),
                        ),
                )
                .focus_trap("interval-settings", &self.scope),
        )
    }
}
