use super::{
    Metrics, SettingsControls, SettingsEvent, SettingsHandler, hint, section, setting_toggle,
    status,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable, Icon, Sizable, button::Button, h_flex, v_flex};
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
        let login_state = match self.login {
            Ok(LoginStatus::Disabled | LoginStatus::Enabled) => "",
            Ok(LoginStatus::RequiresApproval) => "시스템 설정 → 로그인 항목에서 허용하세요.",
            Ok(LoginStatus::NotFound) => "로그인 항목 없음 · 앱 설치 상태 확인",
            Err(PlatformError::NotAppBundle) => "설치한 앱에서 사용 가능",
            Err(PlatformError::UnsupportedOs) => "이 macOS 버전에서 지원하지 않음",
            Err(_) => "상태 확인 실패 · 설정 다시 열기",
        };
        let startup = section(m, IconName::LogIn, "시작")
            .child(setting_toggle(
                m,
                controls,
                "login-at-startup",
                "로그인 시 열기",
                matches!(
                    self.login,
                    Ok(LoginStatus::Enabled | LoginStatus::RequiresApproval)
                ),
                !matches!(
                    self.login,
                    Ok(LoginStatus::Disabled
                        | LoginStatus::Enabled
                        | LoginStatus::RequiresApproval)
                ),
                |value| SettingsEvent::Consent(ConsentChange::Login(value)),
            ))
            .when(!login_state.is_empty(), |d| {
                d.child(status(m, "login-status", login_state))
            })
            .when(self.login_change_failed, |d| {
                d.child(status(
                    m,
                    "login-change-error",
                    "로그인 설정을 변경하지 못했습니다. 다시 시도하세요.",
                ))
            });
        let data = section(m, IconName::Bell, "알림과 기록")
            .when(self.simulated, |d| {
                d.child(status(
                    m,
                    "diagnosis-simulated",
                    "QA 모의 설정 · 시스템 변경 없음",
                ))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(setting_toggle(
                        m,
                        controls,
                        "notify-sustained",
                        "사용량이 계속 높을 때 알림",
                        self.notify,
                        !self.alert_available && !self.notify,
                        |value| SettingsEvent::Consent(ConsentChange::Notify(value)),
                    ))
                    .child(hint(m, "CPU 사용률이나 메모리 압력이 30초 이상 높을 때 알립니다. macOS 알림 권한이 필요합니다."))
                    .when(!self.alert_feedback.is_empty(), |d| {
                        d.child(status(m, "alert-status", self.alert_feedback))
                    })
                    .children(controls.filter(|_| self.alert_retry || self.simulated_alert).map(|controls| {
                        v_flex()
                            .gap_1()
                            .when(self.alert_retry, |row| {
                                let on_retry = controls.on_event.clone();
                                row.child(controls.reveal(
                                    "retry-alert",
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
                                ))
                            })
                            .children(self.simulated_alert_button(&controls.on_event).map(|button| {
                                controls.reveal("simulated-alert", button)
                            }))
                    })),
            )
            .child(
                v_flex()
                    .gap_1()
                    .border_t_1()
                    .border_color(m.border)
                    .pt_2()
                    .child(setting_toggle(
                        m,
                        controls,
                        "record-spikes",
                        "높은 사용량 기록 저장",
                        self.record == Some(true),
                        self.record.is_none(),
                        |value| SettingsEvent::Consent(ConsentChange::Record(value)),
                    ))
                    .child(hint(
                        m,
                        "CPU 사용률이나 메모리 압력이 30초 이상 높으면 발생 시각, 측정값, 상위 앱의 이름과 사용량을 이 Mac에만 최대 24시간 보관합니다.",
                    ))
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(Icon::new(IconName::TriangleAlert).size_3().text_color(m.caution))
                            .child(hint(m, "저장을 끄면 기록이 삭제됩니다.")),
                    )
                    .when(!self.record_feedback.is_empty(), |d| {
                        d.child(status(m, "record-status", self.record_feedback))
                    })
                    .child(h_flex().pt_1().child(if let Some(controls) = controls {
                        let on_clear = controls.on_event.clone();
                        let clear = controls.clear.clone();
                        controls.reveal(
                            "clear",
                            Button::new("clear-spike-summaries")
                                .outline()
                                .small()
                                .label("저장된 기록 삭제…")
                                .track_focus(&clear.trigger)
                                .disabled(!self.can_clear)
                                .on_click(move |_, window, cx| {
                                    clear.open(on_clear.clone(), window, cx);
                                }),
                        ).into_any_element()
                    } else {
                        div().h_6().px_2().text_sm().text_color(m.muted)
                            .child("저장된 기록 삭제…").into_any_element()
                    })),
            );
        v_flex().min_w_0().gap_3().child(startup).child(data)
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
