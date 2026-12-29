// allow: SIZE_OK — settings modal, paint-only exit, and their interaction regressions.
mod consent;
mod menu;

use super::visual::{Metrics, heading, hint};
use crate::dashboard_model::Resource;
use crate::runtime::MonitorSession;
pub(crate) use consent::{ConsentChange, ConsentSettings};
use gpui_kit::base::{
    FocusTrapElement,
    motion::{Easing, Presence, Transition},
};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    dialog::{DialogEntrance, DialogFooter},
    h_flex,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::sampling::SampleInterval;
pub(crate) use menu::{MenuChange, MenuSettings};
use std::{cell::Cell, rc::Rc, time::Duration};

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

    fn display_label(&self) -> &'static str {
        if self.interval == SampleInterval::default() {
            "1초 (기본)"
        } else {
            self.label
        }
    }

    fn content(&self, selected: bool) -> Div {
        h_flex()
            .w_full()
            .justify_between()
            .gap_2()
            .child(self.display_label())
            .child(
                div()
                    .size_4()
                    .when(selected, |d| d.child(Icon::new(IconName::Check).size_4())),
            )
    }

    fn button(&self, interval: SampleInterval, focus: &FocusHandle) -> Button {
        let selected = self.interval == interval;
        Button::new(self.id)
            .ghost()
            .w_full()
            .track_focus(focus)
            .selected(selected)
            .map(|mut button| {
                ChoiceAccessibility(&mut button).aria_selected(selected);
                button
            })
            .accessibility_label(self.display_label())
            .child(self.content(selected))
    }

    fn exit_row(&self, interval: SampleInterval, cx: &App) -> Div {
        let selected = self.interval == interval;
        h_flex()
            .h_8()
            .w_full()
            .flex_shrink_0()
            .px_2p5()
            .text_sm()
            .line_height(relative(1.25))
            .text_color(cx.theme().secondary_foreground)
            .rounded(cx.theme().radius)
            .when(selected, |d| d.bg(cx.theme().tokens.secondary_active))
            .child(self.content(selected))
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
    AdvancedSensors(bool),
    Dismiss,
    Menu(MenuChange),
    Consent(ConsentChange),
}

pub(super) struct SettingsPresentation {
    metrics: Metrics,
    interval: SampleInterval,
    save_failed: bool,
    advanced: bool,
    menu: Option<MenuSettings>,
    consent: Option<ConsentSettings>,
}

impl SettingsPresentation {
    pub(super) const fn new(metrics: Metrics, interval: SampleInterval, save_failed: bool) -> Self {
        Self {
            metrics,
            interval,
            save_failed,
            advanced: false,
            menu: None,
            consent: None,
        }
    }

    pub(super) const fn with_advanced(mut self, advanced: bool) -> Self {
        self.advanced = advanced;
        self
    }

    pub(super) fn with_menu(mut self, menu: Option<MenuSettings>) -> Self {
        self.menu = menu;
        self
    }

    pub(super) const fn with_consent(mut self, consent: Option<ConsentSettings>) -> Self {
        self.consent = consent;
        self
    }
}

struct OpenSettings {
    previous_focus: Option<WeakFocusHandle>,
    clear: Rc<ClearConfirmation>,
}

struct ClearConfirmation {
    trigger: FocusHandle,
    active: Cell<bool>,
}

impl ClearConfirmation {
    fn open(self: &Rc<Self>, handler: SettingsHandler, window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) || !MonitorSession::can_clear_summaries(cx) {
            return;
        }
        self.active.set(true);
        self.trigger.focus(window, cx);
        let prompt = Rc::clone(self);
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let escape = Rc::clone(&prompt);
            let cancel = Rc::clone(&prompt);
            let delete = Rc::clone(&prompt);
            let handler = Rc::clone(&handler);
            let available = MonitorSession::can_clear_summaries(cx);
            alert
                .centered()
                .entrance(DialogEntrance::None)
                .title("저장된 기록을 모두 삭제할까요?")
                .description(if available {
                    "삭제한 기록은 복구할 수 없습니다. 실시간 기록은 유지됩니다."
                } else {
                    "지금은 삭제할 수 없습니다. 설정에서 저장 상태를 확인하세요."
                })
                // Enter dispatches the dialog's Confirm action, not an explicit Delete.
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, _| escape.active.set(false))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-clear-summaries")
                                .label("취소")
                                .on_click(move |_, window, cx| {
                                    cancel.dismiss(window, cx);
                                }),
                        )
                        .child(
                            Button::new("confirm-clear-summaries")
                                .danger()
                                .label("삭제")
                                .disabled(!available)
                                .on_click(move |_, window, cx| {
                                    if delete.dismiss(window, cx)
                                        && MonitorSession::can_clear_summaries(cx)
                                    {
                                        handler(
                                            &SettingsEvent::Consent(ConsentChange::Clear),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                        ),
                )
        });
    }

    fn dismiss(&self, window: &mut Window, cx: &mut App) -> bool {
        if !self.active.replace(false) {
            return false;
        }
        window.close_dialog(cx);
        true
    }
}

pub(super) struct SettingsPanel {
    open: Option<OpenSettings>,
    scope: FocusHandle,
    choices: [FocusHandle; CHOICES.len()],
    scroll: ScrollHandle,
}

impl SettingsPanel {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            open: None,
            scope: cx.focus_handle(),
            choices: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            scroll: ScrollHandle::new(),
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
            clear: Rc::new(ClearConfirmation {
                trigger: cx.focus_handle().tab_stop(true),
                active: Cell::new(false),
            }),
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
            open.clear.dismiss(window, cx);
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
        Some(SettingsLayer {
            presentation,
            scroll: self.scroll.clone(),
            controls: self.open.as_ref().map(|open| SettingsControls {
                scope: self.scope.clone(),
                choices: self.choices.clone(),
                clear: Rc::clone(&open.clear),
                on_event: Rc::new(on_event),
            }),
        })
    }
}

type SettingsHandler = Rc<dyn Fn(&SettingsEvent, &mut Window, &mut App)>;

struct SettingsControls {
    scope: FocusHandle,
    choices: [FocusHandle; CHOICES.len()],
    clear: Rc<ClearConfirmation>,
    on_event: SettingsHandler,
}

#[derive(IntoElement)]
struct SettingsLayer {
    presentation: SettingsPresentation,
    scroll: ScrollHandle,
    controls: Option<SettingsControls>,
}

impl RenderOnce for SettingsLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let presence = Presence::new("settings-fade", self.controls.is_some())
            .transition(Transition::new(Duration::from_millis(140)).easing(Easing::EaseInOut))
            .sample(window, cx);
        if !presence.should_render() {
            self.scroll.set_offset(Point::default());
            return Empty.into_any_element();
        }

        let m = self.presentation.metrics;
        let interval = self.presentation.interval;
        let close = if let Some(controls) = &self.controls {
            let on_event = controls.on_event.clone();
            Button::new("close-interval-settings")
                .ghost()
                .small()
                .label("닫기")
                .on_click(move |_, window, cx| on_event(&SettingsEvent::Dismiss, window, cx))
                .into_any_element()
        } else {
            h_flex()
                .h_6()
                .flex_shrink_0()
                .px_2()
                .text_sm()
                .line_height(relative(1.25))
                .text_color(cx.theme().secondary_foreground)
                .child("닫기")
                .into_any_element()
        };
        let choices = v_flex()
            .gap_1()
            .p_3()
            .rounded(m.radius)
            .bg(m.surface)
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(heading("갱신 간격"))
                    .child(close),
            )
            .children(CHOICES.iter().enumerate().map(|(index, choice)| {
                let Some(controls) = &self.controls else {
                    return choice.exit_row(interval, cx).into_any_element();
                };
                let focus = controls.choices[index].clone();
                let on_event = controls.on_event.clone();
                let target = choice.interval;
                choice
                    .button(interval, &focus)
                    .on_click(move |_, window, cx| {
                        focus.focus(window, cx);
                        on_event(&SettingsEvent::Select(target), window, cx);
                    })
                    .into_any_element()
            }))
            .when(self.presentation.save_failed, |d| {
                let text = "갱신 간격을 저장하지 못했습니다.";
                let message = hint(m, text);
                d.child(if self.controls.is_some() {
                    message
                        .id("interval-save-error")
                        .role(Role::Status)
                        .aria_label(text)
                        .test_support()
                        .into_any_element()
                } else {
                    message.into_any_element()
                })
            });
        let choices = if let Some(controls) = &self.controls {
            let focus_order = controls.choices.clone();
            choices
                .id("interval-choices")
                .role(Role::Group)
                .aria_label("갱신 간격")
                .on_key_down(move |event, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    let Some(current) = focus_order.iter().position(|f| f.is_focused(window))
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
                .into_any_element()
        } else {
            choices.into_any_element()
        };
        const SENSOR_LABEL: &str = "온도·전력 추가 측정";
        const SENSOR_RESET: &str = "앱을 종료하면 꺼집니다.";
        let sensors = v_flex()
            .gap_1()
            .p_3()
            .rounded(m.radius)
            .bg(m.surface)
            .child(if let Some(controls) = &self.controls {
                let on_event = controls.on_event.clone();
                Switch::new("advanced-sensors")
                    .label(SENSOR_LABEL)
                    .small()
                    .color(m.trace(Resource::Cpu))
                    .checked(self.presentation.advanced)
                    .on_change(move |checked, window, cx| {
                        on_event(&SettingsEvent::AdvancedSensors(*checked), window, cx);
                    })
                    .into_any_element()
            } else {
                div().text_sm().child(SENSOR_LABEL).into_any_element()
            })
            .child(
                hint(m, SENSOR_RESET)
                    .id("advanced-sensors-reset")
                    .role(Role::Label)
                    .aria_label(SENSOR_RESET)
                    .test_support(),
            );
        let content = v_flex()
            .max_w_96()
            .gap_3()
            .p_4()
            .child(choices)
            .child(sensors)
            .children(self.presentation.menu.map(|menu| {
                menu.render(m, self.controls.as_ref().map(|controls| &controls.on_event))
            }))
            .children(
                self.presentation
                    .consent
                    .map(|consent| consent.render(m, self.controls.as_ref())),
            );
        let layer = v_flex().absolute().inset_0().bg(m.background);
        if let Some(controls) = self.controls {
            layer
                // The panel already owns focus on the first frame, so don't hide it at zero.
                .opacity(presence.progress.max(0.01))
                .id("interval-settings")
                .role(Role::Group)
                .aria_label("설정")
                .test_support()
                .occlude()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .key_context("MactivityIntervalSettings")
                .on_action(move |_: &DismissSettings, window, cx| {
                    (controls.on_event)(&SettingsEvent::Dismiss, window, cx);
                })
                .child(content)
                .focus_trap("interval-settings", &controls.scope)
                .into_any_element()
        } else {
            // Keep the last scroll offset without mounting a scroll hitbox or controls.
            layer
                .opacity(presence.progress)
                .overflow_y_hidden()
                .child(content.relative().top(self.scroll.offset().y))
                .into_any_element()
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{Metrics, SettingsEvent, SettingsPanel, SettingsPresentation, ShowSettings};
    use gpui_kit::{
        AnyWindowHandle, AppContext, Context, FocusHandle, InteractiveElement, IntoElement,
        KeyBinding, ParentElement, Render, Styled, TestAppContext, Window,
        component::button::Button, div, px, size, test::TestWindowExt,
    };
    use mactivity::sampling::SampleInterval;
    use std::{cell::Cell, rc::Rc, time::Duration};

    struct Fixture {
        settings: SettingsPanel,
        underlay: FocusHandle,
        clicks: Rc<Cell<usize>>,
    }

    impl Render for Fixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let interval = SampleInterval::default();
            let clicks = Rc::clone(&self.clicks);
            div()
                .relative()
                .size_full()
                .on_action(cx.listener(move |this, _: &ShowSettings, window, cx| {
                    this.settings.open(interval, window, cx);
                    cx.notify();
                }))
                .child(
                    Button::new("underlay")
                        .label("Underlay")
                        .size_full()
                        .track_focus(&self.underlay)
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                )
                .children(self.settings.render(
                    SettingsPresentation::new(Metrics::new(window, cx), interval, false),
                    cx.listener(|this, event: &SettingsEvent, window, cx| {
                        if let SettingsEvent::Dismiss = event {
                            this.settings.close(&this.underlay, window, cx);
                            cx.notify();
                        }
                    }),
                ))
        }
    }

    fn open(cx: &mut TestAppContext, reduce_motion: bool) -> (AnyWindowHandle, Rc<Cell<usize>>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(reduce_motion);
            SettingsPanel::bind_keys(cx);
            cx.bind_keys([KeyBinding::new("cmd-,", ShowSettings, None)]);
        });
        let clicks = Rc::new(Cell::new(0));
        let window = cx.open_window(size(px(480.), px(420.)), |window, cx| {
            let underlay = cx.focus_handle();
            underlay.focus(window, cx);
            Fixture {
                settings: SettingsPanel::new(cx),
                underlay,
                clicks: Rc::clone(&clicks),
            }
        });
        (window.into(), clicks)
    }

    #[gpui_kit::test]
    fn settings_exit_fade_releases_focus_and_clicks_before_it_finishes(cx: &mut TestAppContext) {
        let (handle, clicks) = open(cx, false);
        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-,", cx);
            assert_eq!(window.find("interval-1000").focused(), Some(true));
            assert!(
                window.simulate_next_frame(cx) > 0,
                "opening should start a visual transition"
            );
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update_window(handle, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            window.click("underlay", cx);
            assert_eq!(clicks.get(), 0, "open modal must occlude the underlay");

            window.press("escape", cx);
            assert_eq!(window.find("underlay").focused(), Some(true));
            assert!(window.try_find("interval-1000").is_none());
            assert!(
                window.simulate_next_frame(cx) > 0,
                "closing should leave a visual transition in flight"
            );
            window.click("underlay", cx);
            assert_eq!(clicks.get(), 1, "the fading panel must not block the click");
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update_window(handle, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.simulate_next_frame(cx), 0);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn settings_reduced_motion_does_not_schedule_open_or_close_frames(cx: &mut TestAppContext) {
        let (handle, _) = open(cx, true);
        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-,", cx);
            assert_eq!(window.find("interval-1000").focused(), Some(true));
            assert_eq!(window.simulate_next_frame(cx), 0);

            window.click("close-interval-settings", cx);
            assert!(window.try_find("interval-settings").is_none());
            assert_eq!(window.find("underlay").focused(), Some(true));
            assert_eq!(window.simulate_next_frame(cx), 0);
        })
        .unwrap();
    }
}
