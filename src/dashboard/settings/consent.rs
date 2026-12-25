use super::{Metrics, SettingsEvent, SettingsHandler, heading, hint};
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

    pub(crate) const fn with_record_feedback(mut self, feedback: &'static str) -> Self {
        self.record_feedback = feedback;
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

    pub(super) fn render(self, m: Metrics, on_event: Option<&SettingsHandler>) -> Div {
        let panel = v_flex()
            .gap_3()
            .p_3()
            .rounded(m.radius)
            .bg(m.surface)
            .child(heading("시작, 알림 및 기록"));
        let Some(on_event) = on_event else {
            return panel.child(hint(
                m,
                "로그인 시 열기 · 지속 부하 알림 · 24시간 급등 요약 저장",
            ));
        };
        let login_state = match self.login {
            Ok(LoginStatus::Disabled) => "꺼짐",
            Ok(LoginStatus::Enabled) => "활성",
            Ok(LoginStatus::RequiresApproval) => {
                "승인 대기 · 시스템 설정의 로그인 항목에서 Mactivity를 허용하세요."
            }
            Ok(LoginStatus::NotFound) => "로그인 항목을 찾을 수 없습니다. 앱 설치를 확인하세요.",
            Err(PlatformError::NotAppBundle) => "설치된 Mactivity 앱에서만 사용할 수 있습니다.",
            Err(PlatformError::UnsupportedOs) => "이 macOS 버전에서는 사용할 수 없습니다.",
            Err(_) => "로그인 상태를 확인하지 못했습니다. 설정을 다시 열어 확인하세요.",
        };
        let on_login = on_event.clone();
        let on_notify = on_event.clone();
        let on_retry = on_event.clone();
        let on_record = on_event.clone();
        let on_clear = on_event.clone();
        panel
            .when(self.simulated, |d| {
                d.child(notice(m, "diagnosis-simulated", "QA 모의 설정 · 실제 로그인, 권한 및 알림은 바뀌지 않습니다."))
            })
            .child(v_flex().gap_1()
                .child(Switch::new("login-at-startup").small().label("로그인 시 열기")
                    .checked(matches!(self.login, Ok(LoginStatus::Enabled | LoginStatus::RequiresApproval)))
                    .disabled(!matches!(self.login, Ok(LoginStatus::Disabled | LoginStatus::Enabled | LoginStatus::RequiresApproval)))
                    .on_change(move |v, window, cx| on_login(&SettingsEvent::Consent(ConsentChange::Login(*v)), window, cx)))
                .child(hint(m, "로그인하면 일반 실행과 같은 Dashboard를 엽니다."))
                .child(notice(m, "login-status", login_state))
                .when(self.login_change_failed, |d| {
                    d.child(notice(m, "login-change-error", "로그인 항목을 변경하지 못했습니다. 시스템 설정을 확인하거나 다시 시도하세요."))
                }))
            .child(v_flex().gap_1()
                .child(Switch::new("notify-sustained").small().label("지속 부하 알림")
                    .checked(self.notify)
                    .disabled(!self.alert_available && !self.notify)
                    .on_change(move |v, window, cx| on_notify(&SettingsEvent::Consent(ConsentChange::Notify(*v)), window, cx)))
                .child(hint(m, "높은 CPU 사용률 또는 메모리 압력이 30초 이상 이어질 때만 알립니다. 알림에 앱 이름은 넣지 않습니다."))
                .child(notice(m, "alert-status", self.alert_feedback))
                .when(self.alert_retry, |d| {
                    d.child(Button::new("retry-alert-disable").outline().small().label("알림 끄기 다시 저장")
                        .on_click(move |_, window, cx| on_retry(&SettingsEvent::Consent(ConsentChange::RetryAlertOptOut), window, cx)))
                })
                .children(self.simulated_alert_button(on_event)))
            .child(v_flex().gap_1()
                .child(Switch::new("record-spikes").small().label("24시간 급등 요약 저장")
                    .checked(self.record == Some(true)).disabled(self.record.is_none())
                    .on_change(move |v, window, cx| on_record(&SettingsEvent::Consent(ConsentChange::Record(*v)), window, cx)))
                .child(hint(m, "켜진 뒤의 급등 시각·자원·수치·지속 시간과 상위 앱 3개의 이름·수치만 이 Mac에 보관합니다. 앱이 꺼져 있으면 다음 실행 때 만료분을 정리합니다."))
                .child(hint(m, "저장을 끄면 기존 요약도 삭제합니다. 기록 삭제는 요약만 지우고 저장 선택과 최근 15분 실시간 기록은 유지합니다."))
                .child(notice(m, "record-status", self.record_feedback))
                .child(Button::new("clear-spike-summaries").outline().small().label("기록 삭제")
                    .disabled(self.record.is_none()).on_click(move |_, window, cx| on_clear(&SettingsEvent::Consent(ConsentChange::Clear), window, cx))))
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
