// allow: SIZE_OK — settings modal, paint-only exit, and their interaction regressions.
mod consent;
mod menu;

use super::visual::{Metrics, heading, hint, panel, panel_title};
use crate::runtime::MonitorSession;
pub(crate) use consent::{ConsentChange, ConsentSettings};
use gpui_kit::assets::IconName;
use gpui_kit::base::{
    FocusTrapElement,
    motion::{Easing, Presence, Transition},
};
use gpui_kit::component::{
    Disableable, Icon, Selectable, Sizable, WindowExt,
    button::{Button, ButtonCustomVariant, ButtonGroup, ButtonVariants},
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

    fn button(
        &self,
        m: Metrics,
        interval: SampleInterval,
        focus: &FocusHandle,
        cx: &App,
    ) -> Button {
        segment(m, self.id, self.label, self.interval == interval, cx)
            .flex_1()
            .px_1()
            .track_focus(focus)
            .accessibility_label(self.display_label())
    }

    fn exit_row(&self, m: Metrics, interval: SampleInterval) -> Div {
        segment_preview(m, self.label, self.interval == interval).flex_1()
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

        self.scroll.set_offset(Point::default());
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
                scroll: self.scroll.clone(),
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
    scroll: ScrollHandle,
}

impl SettingsControls {
    fn reveal(&self, id: &'static str, child: impl IntoElement) -> RevealOnFocus {
        RevealOnFocus {
            id,
            child: child.into_any_element(),
            scroll: self.scroll.clone(),
        }
    }
}

#[derive(IntoElement)]
struct RevealOnFocus {
    id: &'static str,
    child: AnyElement,
    scroll: ScrollHandle,
}

struct RevealState {
    focus: FocusHandle,
    was_focused: Rc<Cell<bool>>,
}

impl RenderOnce for RevealOnFocus {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            (ElementId::from("settings-reveal"), self.id),
            cx,
            |_, cx| RevealState {
                focus: cx.focus_handle(),
                was_focused: Rc::new(Cell::new(false)),
            },
        );
        let state = state.read(cx);
        let focus = state.focus.clone();
        let was_focused = state.was_focused.clone();
        let scroll = self.scroll;
        // Reveal the newly focused row without pulling it back during wheel scrolling.
        div()
            .track_focus(&state.focus)
            .on_children_prepainted(move |children, window, cx| {
                let focused = focus.contains_focused(window, cx);
                if was_focused.replace(focused) || !focused {
                    return;
                }
                let Some(child) = children.first() else {
                    return;
                };
                let target = child.dilate(px(3.));
                let viewport = scroll.bounds();
                let mut offset = scroll.offset();
                if target.top() < viewport.top() {
                    offset.y += viewport.top() - target.top();
                } else if target.bottom() > viewport.bottom() {
                    offset.y += viewport.bottom() - target.bottom();
                } else {
                    return;
                }
                let focus = focus.clone();
                let scroll = scroll.clone();
                window.defer(cx, move |window, cx| {
                    if focus.contains_focused(window, cx) {
                        scroll.set_offset(offset);
                        window.refresh();
                    }
                });
            })
            .child(self.child)
    }
}

fn section(m: Metrics, icon: IconName, title: &'static str) -> Div {
    panel(m).gap_3().child(section_title(m, icon, title))
}

fn section_title(m: Metrics, icon: IconName, title: &'static str) -> impl IntoElement {
    panel_title(m, icon, title)
        .id(title)
        .role(Role::Heading)
        .aria_label(title)
}

fn segment_tray(m: Metrics) -> Div {
    div().rounded(m.radius).bg(m.surface).p_0p5()
}

fn segment(m: Metrics, id: &'static str, label: &'static str, selected: bool, cx: &App) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(if selected { m.text } else { m.muted })
                .hover(m.track)
                .hover_foreground(m.text)
                .active(m.track),
        )
        .small()
        .selected(selected)
        .when(selected, |button| button.font_weight(FontWeight::SEMIBOLD))
        .map(|mut button| {
            ChoiceAccessibility(&mut button).aria_selected(selected);
            button
        })
        .label(label)
}

fn segment_preview(m: Metrics, label: &'static str, selected: bool) -> Div {
    h_flex()
        .h_6()
        .px_2()
        .justify_center()
        .text_sm()
        .text_color(if selected { m.text } else { m.muted })
        .when(selected, |segment| {
            segment.bg(m.track).font_weight(FontWeight::SEMIBOLD)
        })
        .child(label)
}

fn setting_toggle(
    m: Metrics,
    controls: Option<&SettingsControls>,
    id: &'static str,
    label: &'static str,
    checked: bool,
    disabled: bool,
    event: impl Fn(bool) -> SettingsEvent + 'static,
) -> Div {
    let toggle = if let Some(controls) = controls {
        let on_event = controls.on_event.clone();
        controls
            .reveal(
                id,
                Switch::new(id)
                    .accessibility_label(label)
                    .small()
                    .color(m.accent)
                    .checked(checked)
                    .disabled(disabled)
                    .on_change(move |value, window, cx| on_event(&event(*value), window, cx)),
            )
            .into_any_element()
    } else {
        // Match the native switch geometry while the overlay is paint-only.
        h_flex()
            .w(px(28.))
            .h_4()
            .p(px(2.))
            .rounded_full()
            .bg(if checked { m.accent } else { m.track })
            .when(checked, |track| track.justify_end())
            .opacity(if disabled { 0.5 } else { 1.0 })
            .child(div().size_3().rounded_full().bg(m.surface))
            .into_any_element()
    };
    h_flex()
        .min_h_6()
        .justify_between()
        .gap_3()
        .child(heading(label).text_sm())
        .child(div().flex_shrink_0().child(toggle))
}

fn status(m: Metrics, id: &'static str, text: &'static str) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Status)
        .aria_label(text)
        .test_support()
        .items_start()
        .gap_2()
        .border_l_1()
        .border_color(m.border)
        .pl_2()
        .child(Icon::new(IconName::Info).size_3().text_color(m.muted))
        .child(hint(m, text).min_w_0())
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
            .transition(Transition::new(Duration::from_millis(180)).easing(Easing::EaseInOut))
            .sample(window, cx);
        if !presence.should_render() {
            self.scroll.set_offset(Point::default());
            return Empty.into_any_element();
        }

        let m = self.presentation.metrics;
        let interval = self.presentation.interval;
        let close = if let Some(controls) = &self.controls {
            let on_event = controls.on_event.clone();
            controls
                .reveal(
                    "close",
                    Button::new("close-interval-settings")
                        .outline()
                        .small()
                        .label("닫기")
                        .on_click(move |_, window, cx| {
                            on_event(&SettingsEvent::Dismiss, window, cx)
                        }),
                )
                .into_any_element()
        } else {
            h_flex()
                .h_6()
                .flex_shrink_0()
                .rounded(m.radius)
                .border_1()
                .border_color(m.border)
                .px_2()
                .text_sm()
                .line_height(relative(1.25))
                .text_color(m.text)
                .child("닫기")
                .into_any_element()
        };
        let choices = if let Some(controls) = &self.controls {
            let buttons = ButtonGroup::new("interval-segments").w_full().children(
                CHOICES
                    .iter()
                    .zip(&controls.choices)
                    .map(|(choice, focus)| {
                        let focus = focus.clone();
                        let on_event = controls.on_event.clone();
                        let target = choice.interval;
                        choice
                            .button(m, interval, &focus, cx)
                            .on_click(move |_, window, cx| {
                                focus.focus(window, cx);
                                on_event(&SettingsEvent::Select(target), window, cx);
                            })
                    }),
            );
            let focus_order = controls.choices.clone();
            controls
                .reveal(
                    "intervals",
                    segment_tray(m)
                        .id("interval-choices")
                        .role(Role::Group)
                        .aria_label("갱신 간격")
                        .on_key_down(move |event, window, cx| {
                            if event.keystroke.modifiers.modified() {
                                return;
                            }
                            let Some(current) =
                                focus_order.iter().position(|f| f.is_focused(window))
                            else {
                                return;
                            };
                            let last = focus_order.len() - 1;
                            let next = match event.keystroke.key.as_str() {
                                "left" | "up" => current.saturating_sub(1),
                                "right" | "down" => (current + 1).min(last),
                                "home" => 0,
                                "end" => last,
                                _ => return,
                            };
                            focus_order[next].focus(window, cx);
                            cx.stop_propagation();
                        })
                        .child(buttons),
                )
                .into_any_element()
        } else {
            segment_tray(m)
                .child(h_flex().children(CHOICES.iter().map(|choice| choice.exit_row(m, interval))))
                .into_any_element()
        };
        const SENSOR_LABEL: &str = "온도·전력 추가 측정";
        const SENSOR_RESET: &str = "앱을 종료하면 꺼집니다.";
        let measurement = panel(m)
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(section_title(m, IconName::Activity, "측정"))
                    .child(close),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(heading("갱신 간격").text_sm())
                            .child(hint(m, "기본 1초")),
                    )
                    .child(choices)
                    .child(hint(m, "측정을 시작하는 목표 간격입니다. 실제 간격은 달라질 수 있습니다."))
                    .when(self.presentation.save_failed, |section| {
                        section.child(status(m, "interval-save-error", "갱신 간격을 저장하지 못했습니다."))
                    }),
            )
            .child(
                v_flex()
                    .gap_1()
                    .border_t_1()
                    .border_color(m.border)
                    .pt_2()
                    .child(setting_toggle(
                        m,
                        self.controls.as_ref(),
                        "advanced-sensors",
                        SENSOR_LABEL,
                        self.presentation.advanced,
                        false,
                        SettingsEvent::AdvancedSensors,
                    ))
                    .child(hint(
                        m,
                        "온도, 현재 클럭, 추가 전력값을 읽습니다. 기기와 macOS 버전에 따라 일부 값을 읽지 못할 수 있습니다.",
                    ))
                    .child(
                        hint(m, SENSOR_RESET)
                            .id("advanced-sensors-reset")
                            .role(Role::Label)
                            .aria_label(SENSOR_RESET)
                            .test_support(),
                    ),
            );
        let choices_and_menu = v_flex().min_w_0().gap_4().child(measurement).children(
            self.presentation
                .menu
                .map(|menu| menu.render(m, self.controls.as_ref(), cx)),
        );
        let consent = self
            .presentation
            .consent
            .map(|consent| consent.render(m, self.controls.as_ref()));
        let wide = window.viewport_size().width >= window.rem_size() * 48.;
        let sections = match consent {
            Some(consent) if wide => h_flex()
                .items_start()
                .gap_5()
                .child(choices_and_menu.flex_1())
                .child(consent.flex_1().pl_5().border_l_1().border_color(m.border))
                .into_any_element(),
            consent => v_flex()
                .gap_3()
                .child(choices_and_menu)
                .children(consent)
                .into_any_element(),
        };
        let content = v_flex()
            .w_full()
            .max_w(rems(62.))
            .mx_auto()
            .py_3()
            .px(if window.viewport_size().width >= window.rem_size() * 45. {
                rems(1.5)
            } else {
                rems(0.75)
            })
            .when(wide, |content| content.px_7())
            .child(sections);
        let slide = px(8. * (1. - presence.progress));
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
                .child(content.relative().top(slide))
                .focus_trap("interval-settings", &controls.scope)
                .into_any_element()
        } else {
            // Keep the last scroll offset without mounting a scroll hitbox or controls.
            layer
                .opacity(presence.progress)
                .overflow_y_hidden()
                .child(content.relative().top(self.scroll.offset().y + slide))
                .into_any_element()
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{Metrics, SettingsEvent, SettingsPanel, SettingsPresentation, ShowSettings};
    use gpui_kit::{
        AnyWindowHandle, AppContext, Bounds, Context, FocusHandle, InteractiveElement, IntoElement,
        KeyBinding, ParentElement, Render, ScrollDelta, Styled, TestAppContext, Window,
        WindowBounds, WindowOptions, component::button::Button, div, point, px, size,
        test::TestWindowExt,
    };
    use mactivity::sampling::SampleInterval;
    use std::{cell::Cell, rc::Rc, time::Duration};

    struct Fixture {
        settings: SettingsPanel,
        underlay: FocusHandle,
        clicks: Rc<Cell<usize>>,
        consent: Option<super::ConsentSettings>,
        interval: SampleInterval,
    }

    impl Render for Fixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let interval = self.interval;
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
                .children(
                    self.settings.render(
                        SettingsPresentation::new(Metrics::new(window, cx), interval, false)
                            .with_consent(self.consent),
                        cx.listener(|this, event: &SettingsEvent, window, cx| {
                            match event {
                                SettingsEvent::Select(interval) => this.interval = *interval,
                                SettingsEvent::Dismiss => {
                                    this.settings.close(&this.underlay, window, cx);
                                }
                                _ => return,
                            }
                            cx.notify();
                        }),
                    ),
                )
        }
    }

    fn open(cx: &mut TestAppContext, reduce_motion: bool) -> (AnyWindowHandle, Rc<Cell<usize>>) {
        open_sized(cx, reduce_motion, size(px(480.), px(420.)), None)
    }

    fn open_sized(
        cx: &mut TestAppContext,
        reduce_motion: bool,
        bounds: gpui_kit::Size<gpui_kit::Pixels>,
        consent: Option<super::ConsentSettings>,
    ) -> (AnyWindowHandle, Rc<Cell<usize>>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(reduce_motion);
            SettingsPanel::bind_keys(cx);
            cx.bind_keys([KeyBinding::new("cmd-,", ShowSettings, None)]);
        });
        let clicks = Rc::new(Cell::new(0));
        let (window, _) = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        bounds,
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| {
                        let underlay = cx.focus_handle();
                        underlay.focus(window, cx);
                        Fixture {
                            settings: SettingsPanel::new(cx),
                            underlay,
                            clicks: Rc::clone(&clicks),
                            consent,
                            interval: SampleInterval::default(),
                        }
                    })
                },
            )
            .unwrap()
        });
        (window, clicks)
    }

    #[gpui_kit::test]
    fn settings_keyboard_reveals_recording_in_a_short_window(cx: &mut TestAppContext) {
        let consent = super::ConsentSettings::new(
            Ok(mactivity::mac_status::LoginStatus::Disabled),
            false,
            Some(false),
        )
        .with_alert(false, true, "");
        let (handle, _) = open_sized(cx, true, size(px(350.), px(280.)), Some(consent));
        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-,", cx);
            let viewport = window.find("interval-settings").bounds();
            let last_interval = window.find("interval-10000").bounds();
            assert!(last_interval.right() <= viewport.right());
            window.press("left", cx);
            assert_eq!(window.find("interval-500").focused(), Some(true));
            window.press("space", cx);
            assert_eq!(window.find("interval-500").selected(), Some(true));
            window.press("right", cx);
            assert_eq!(window.find("interval-1000").focused(), Some(true));
            for _ in 0..12 {
                if window.find("record-spikes").focused() == Some(true) {
                    break;
                }
                window.press("tab", cx);
            }
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let recording = window.find("record-spikes");
            assert_eq!(recording.focused(), Some(true));
            let viewport = window.find("interval-settings").bounds();
            assert!(recording.bounds().top() >= viewport.top());
            assert!(recording.bounds().bottom() <= viewport.bottom());

            window.scroll(
                "interval-settings",
                ScrollDelta::Pixels(point(px(0.), viewport.size.height)),
                cx,
            );
            window.render_frame(cx);
            let recording = window.find("record-spikes");
            assert_eq!(recording.focused(), Some(true));
            assert!(recording.bounds().bottom() > viewport.bottom());

            window.press("escape", cx);
            assert_eq!(window.find("underlay").focused(), Some(true));
        })
        .unwrap();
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
