use super::{Metrics, SettingsControls, SettingsEvent, SettingsHandler, heading, hint};
use gpui_kit::component::{Disableable, Sizable, button::Button, switch::Switch, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::mac_status::{LoginStatus, PlatformError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsentChange {
    Login(bool),
    Notify(bool),
    RetryAlertOptOut,
    Record(bool),
    Clear,
    #[cfg(debug_assertions)]
    OpenSimulatedAlert,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConsentSettings {
    login: Result<LoginStatus, PlatformError>,
    login_change_failed: bool,
    notify: bool,
    alert_available: bool,
    alert_feedback: &'static str,
    alert_retry: bool,
    record: Option<bool>,
    record_feedback: &'static str,
    can_clear: bool,
    simulated: bool,
    simulated_alert: bool,
}

impl ConsentSettings {
    pub(crate) const fn new(
        login: Result<LoginStatus, PlatformError>,
        login_change_failed: bool,
        record: Option<bool>,
    ) -> Self {
        Self {
            login,
            login_change_failed,
            notify: false,
            alert_available: false,
            alert_feedback: "",
            alert_retry: false,
            record,
            record_feedback: "",
            can_clear: false,
            simulated: false,
            simulated_alert: false,
        }
    }

    pub(crate) const fn with_alert(
        mut self,
        notify: bool,
        available: bool,
        feedback: &'static str,
    ) -> Self {
        self.notify = notify;
        self.alert_available = available;
        self.alert_feedback = feedback;
        self
    }

    pub(crate) const fn with_record_status(
        mut self,
        feedback: &'static str,
        can_clear: bool,
    ) -> Self {
        self.record_feedback = feedback;
        self.can_clear = can_clear;
        self
    }

    pub(crate) const fn with_alert_retry(mut self, retry: bool) -> Self {
        self.alert_retry = retry;
        self
    }

    #[cfg(debug_assertions)]
    pub(crate) const fn simulated(mut self, alert: bool) -> Self {
        self.simulated = true;
        self.simulated_alert = alert;
        self
    }

    pub(super) fn render(self, m: Metrics, controls: Option<&SettingsControls>) -> Div {
        let panel = v_flex()
            .gap_3()
            .p_3()
            .rounded(m.radius)
            .bg(m.surface)
            .child(heading("로그인, 알림 및 기록"));
        let Some(controls) = controls else {
            return panel.child(hint(m, "로그인 시 열기 · 사용량 알림 · 높은 사용량 기록"));
        };
        let on_event = &controls.on_event;
        let login_state = match self.login {
            Ok(LoginStatus::Disabled | LoginStatus::Enabled) => "",
            Ok(LoginStatus::RequiresApproval) => "시스템 설정 → 로그인 항목에서 허용하세요.",
            Ok(LoginStatus::NotFound) => "로그인 항목 없음 · 앱 설치 상태 확인",
            Err(PlatformError::NotAppBundle) => "설치한 앱에서 사용 가능",
            Err(PlatformError::UnsupportedOs) => "이 macOS 버전에서 지원하지 않음",
            Err(_) => "상태 확인 실패 · 설정 다시 열기",
        };
        let on_login = on_event.clone();
        let on_notify = on_event.clone();
        let on_retry = on_event.clone();
        let on_record = on_event.clone();
        let on_clear = on_event.clone();
        let clear = controls.clear.clone();
        panel
            .when(self.simulated, |d| {
                d.child(notice(
                    m,
                    "diagnosis-simulated",
                    "QA 모의 설정 · 시스템 변경 없음",
                ))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Switch::new("login-at-startup")
                            .small()
                            .label("로그인 시 열기")
                            .checked(matches!(
                                self.login,
                                Ok(LoginStatus::Enabled | LoginStatus::RequiresApproval)
                            ))
                            .disabled(!matches!(
                                self.login,
                                Ok(LoginStatus::Disabled
                                    | LoginStatus::Enabled
                                    | LoginStatus::RequiresApproval)
                            ))
                            .on_change(move |v, window, cx| {
                                on_login(
                                    &SettingsEvent::Consent(ConsentChange::Login(*v)),
                                    window,
                                    cx,
                                )
                            }),
                    )
                    .when(!login_state.is_empty(), |d| {
                        d.child(notice(m, "login-status", login_state))
                    })
                    .when(self.login_change_failed, |d| {
                        d.child(notice(m, "login-change-error", "변경 실패 · 다시 시도"))
                    }),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Switch::new("notify-sustained")
                            .small()
                            .label("사용량이 계속 높을 때 알림")
                            .checked(self.notify)
                            .disabled(!self.alert_available && !self.notify)
                            .on_change(move |v, window, cx| {
                                on_notify(
                                    &SettingsEvent::Consent(ConsentChange::Notify(*v)),
                                    window,
                                    cx,
                                )
                            }),
                    )
                    .when(!self.alert_feedback.is_empty(), |d| {
                        d.child(notice(m, "alert-status", self.alert_feedback))
                    })
                    .when(self.alert_retry, |d| {
                        d.child(
                            Button::new("retry-alert-disable")
                                .outline()
                                .small()
                                .label("알림 끄기 다시 시도")
                                .on_click(move |_, window, cx| {
                                    on_retry(
                                        &SettingsEvent::Consent(ConsentChange::RetryAlertOptOut),
                                        window,
                                        cx,
                                    )
                                }),
                        )
                    })
                    .children(self.simulated_alert_button(on_event)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Switch::new("record-spikes")
                            .small()
                            .label("높은 사용량 기록 저장")
                            .checked(self.record == Some(true))
                            .disabled(self.record.is_none())
                            .on_change(move |v, window, cx| {
                                on_record(
                                    &SettingsEvent::Consent(ConsentChange::Record(*v)),
                                    window,
                                    cx,
                                )
                            }),
                    )
                    .child(hint(
                        m,
                        "이 Mac에만 24시간 저장합니다. 저장을 끄면 저장된 기록이 삭제됩니다.",
                    ))
                    .when(!self.record_feedback.is_empty(), |d| {
                        d.child(notice(m, "record-status", self.record_feedback))
                    })
                    .child(
                        Button::new("clear-spike-summaries")
                            .outline()
                            .small()
                            .label("저장된 기록 삭제…")
                            .track_focus(&clear.trigger)
                            .disabled(!self.can_clear)
                            .on_click(move |_, window, cx| {
                                clear.open(on_clear.clone(), window, cx);
                            }),
                    ),
            )
    }

    fn simulated_alert_button(self, handler: &SettingsHandler) -> Option<Button> {
        #[cfg(debug_assertions)]
        if self.simulated_alert {
            let handler = handler.clone();
            return Some(
                Button::new("open-simulated-alert")
                    .outline()
                    .small()
                    .label("마지막 모의 알림 열기")
                    .on_click(move |_, window, cx| {
                        handler(
                            &SettingsEvent::Consent(ConsentChange::OpenSimulatedAlert),
                            window,
                            cx,
                        )
                    }),
            );
        }
        let _ = handler;
        None
    }
}

fn notice(m: Metrics, id: &'static str, text: &'static str) -> impl IntoElement {
    hint(m, text)
        .id(id)
        .role(Role::Status)
        .aria_label(text)
        .test_support()
}
