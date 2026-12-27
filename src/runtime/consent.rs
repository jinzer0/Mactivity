mod alerts;
mod platform;

pub(crate) use platform::ConsentBootstrap;
#[cfg(all(test, debug_assertions))]
pub(super) use platform::Simulated;

use super::{MonitorSession, diagnosis::Prepared};
use crate::{
    dashboard::{ConsentChange, ConsentSettings},
    live::LiveSession,
    preferences::diagnosis::{AlertOptOut, DiagnosisSnapshot, StoreFailure, StoreStatus},
};
use alerts::{AlertDelivery, AuthorizationCheck};
use gpui_kit::App;
use mactivity::mac_status::{LoginStatus, PlatformError};
use platform::Platform;

pub(super) struct Consent {
    platform: Platform,
    login: Result<LoginStatus, PlatformError>,
    login_change_failed: bool,
    notify: bool,
    notify_failed: bool,
    record_failed: bool,
    alert: AlertDelivery,
}

impl Consent {
    pub(super) fn new(bootstrap: Option<&mut ConsentBootstrap>) -> Self {
        let platform = bootstrap
            .and_then(|bootstrap| bootstrap.platform.take())
            .unwrap_or(Platform::Unavailable(PlatformError::Unavailable));
        Self {
            platform,
            login: Err(PlatformError::Unavailable),
            login_change_failed: false,
            notify: false,
            notify_failed: false,
            record_failed: false,
            alert: AlertDelivery::default(),
        }
    }

    fn settings(&self, snapshot: Option<&DiagnosisSnapshot>) -> ConsentSettings {
        const RECORDING_STOPPED: &str = "기록 중지 · 재개하려면 앱 재시작";

        let snapshot = snapshot.filter(|state| state.settings_loaded);
        let record = snapshot.map(|snapshot| snapshot.preferences.record_spikes);
        let opt_out = snapshot.map(|snapshot| &snapshot.alert_opt_out);
        let feedback = match snapshot.map(|snapshot| &snapshot.status) {
            None => "저장 불가 · 앱 다시 열기",
            Some(_) if snapshot.is_some_and(|state| state.recording_restart_risk) => {
                "저장 실패 · 재실행 시 기록이 켜질 수 있음"
            }
            Some(_) if self.record_failed => "변경 실패 · 다시 시도",
            Some(StoreStatus::Saving) if snapshot.is_some_and(|state| state.recording_stopped) => {
                "기록 중지 · 저장 중"
            }
            Some(StoreStatus::Saving) => "저장 중",
            Some(StoreStatus::Ready | StoreStatus::Failed(_))
                if snapshot.is_some_and(|state| state.summaries_restored) =>
            {
                RECORDING_STOPPED
            }
            Some(StoreStatus::Failed(StoreFailure::Write(error))) => {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    "기록 중지 · 저장 실패 · 쓰기 권한 확인"
                } else {
                    "기록 중지 · 저장 실패 · 앱 다시 열기"
                }
            }
            Some(StoreStatus::Ready)
                if record == Some(true)
                    && snapshot.is_some_and(|snapshot| snapshot.recording.is_none()) =>
            {
                match opt_out {
                    Some(AlertOptOut::Saving(_)) => "기록 중지",
                    Some(AlertOptOut::Failed { .. }) => {
                        "기록 중지 · 알림 끄기 설정을 다시 저장하세요."
                    }
                    Some(AlertOptOut::Ready) => RECORDING_STOPPED,
                    None => "",
                }
            }
            Some(StoreStatus::Failed(StoreFailure::Access(_))) => {
                "기록 중지 · 요약 접근 실패 · 앱 다시 열기"
            }
            Some(StoreStatus::Ready) => "",
        };
        let (alert_feedback, retry_opt_out) = match opt_out {
            Some(AlertOptOut::Saving(_)) => ("알림 꺼짐 · 저장 중", false),
            Some(AlertOptOut::Failed {
                restart_risk: true, ..
            }) => ("저장 실패 · 재실행 시 켜질 수 있음", true),
            Some(AlertOptOut::Failed {
                restart_risk: false,
                ..
            }) => ("저장 실패", true),
            Some(AlertOptOut::Ready) | None => (
                self.alert.feedback(
                    &self.platform,
                    self.notify,
                    self.notify_failed || snapshot.is_some_and(|s| s.notify_save_failed),
                ),
                false,
            ),
        };
        let settings = ConsentSettings::new(self.login, self.login_change_failed, record)
            .with_alert(
                self.notify,
                matches!(opt_out, Some(AlertOptOut::Ready | AlertOptOut::Saving(_)))
                    && self.platform.alert_error().is_none(),
                alert_feedback,
            )
            .with_alert_retry(retry_opt_out)
            .with_record_feedback(feedback);
        #[cfg(debug_assertions)]
        if let Some(sim) = self.platform.simulated() {
            return settings.simulated(sim.last().is_some());
        }
        settings
    }

    fn notify_change(&mut self, enabled: bool, session: &LiveSession) {
        self.alert.invalidate(session);
        self.notify = false;
        let result = session.diagnosis().and_then(|snapshot| {
            let mut options = snapshot.preferences;
            options.notify = enabled;
            session.set_diagnosis_preferences(options)
        });
        self.notify_failed = result.is_err();
        self.notify = enabled && result.is_ok();
    }

    fn recording_change(&mut self, enabled: bool, session: &LiveSession) {
        let result = session.diagnosis().and_then(|snapshot| {
            let mut options = snapshot.preferences;
            options.record_spikes = enabled;
            session.set_diagnosis_preferences(options)
        });
        self.record_failed = result.is_err();
    }

    pub(super) fn finish(&mut self, session: &LiveSession) {
        self.alert.finish(session);
        self.platform = Platform::Unavailable(PlatformError::Unavailable);
    }
}

impl MonitorSession {
    pub(crate) fn start_consent(cx: &mut App) {
        let click = {
            let monitor = cx.global_mut::<Self>();
            monitor.consent.notify = monitor
                .binding
                .session()
                .diagnosis()
                .is_ok_and(|snapshot| snapshot.preferences.notify);
            monitor.consent.login = monitor.consent.platform.login(None);
            cx.global::<Self>().consent.platform.attach(cx)
        };
        Self::request_authorization(AuthorizationCheck::Refresh, cx);
        if let Some(id) = click {
            Self::notification_clicked(id, cx);
        }
    }

    pub(super) fn refresh_consent(cx: &mut App) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let consent = &mut cx.global_mut::<Self>().consent;
        consent.login = consent.platform.login(None);
        consent.login_change_failed = false;
        Self::request_authorization(AuthorizationCheck::Refresh, cx);
        Self::report_consent(cx);
    }

    pub(super) fn change_consent(change: ConsentChange, cx: &mut App) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let monitor = cx.global_mut::<Self>();
        let session = monitor.binding.session();
        let consent = &mut monitor.consent;
        match change {
            ConsentChange::Login(enabled) => match consent.platform.login(Some(enabled)) {
                Ok(status) => {
                    consent.login = Ok(status);
                    consent.login_change_failed = false;
                }
                Err(_) => {
                    consent.login = consent.platform.login(None);
                    consent.login_change_failed = true;
                }
            },
            ConsentChange::Notify(enabled) => {
                if enabled && consent.platform.alert_error().is_some() {
                    return;
                }
                consent.notify_change(enabled, session);
                if consent.notify {
                    Self::request_authorization(AuthorizationCheck::Enable, cx);
                }
            }
            ConsentChange::RetryAlertOptOut => {
                consent.notify_failed = session.retry_alert_opt_out().is_err();
            }
            ConsentChange::Record(enabled) => consent.recording_change(enabled, session),
            ConsentChange::Clear => consent.record_failed = session.clear_summaries().is_err(),
            #[cfg(debug_assertions)]
            ConsentChange::OpenSimulatedAlert => {
                if let Some(id) = consent
                    .platform
                    .simulated()
                    .and_then(platform::Simulated::last)
                {
                    Self::notification_clicked(id, cx);
                }
            }
        }
        Self::report_consent(cx);
    }

    pub(super) fn accepts_consent(cx: &App) -> bool {
        cx.has_global::<Self>() && !cx.global::<Self>().closing
    }

    pub(super) fn report_consent(cx: &mut App) {
        let monitor = cx.global::<Self>();
        if let Some(view) = monitor.view() {
            let snapshot = monitor.binding.session().diagnosis().ok();
            let settings = monitor.consent.settings(snapshot.as_ref());
            let menu = monitor.menu_settings(snapshot.as_ref().is_some_and(|s| s.menu_save_failed));
            view.update(cx, |view, cx| {
                view.report_consent(settings, cx);
                view.report_menu(menu, cx);
            });
        }
    }
}
