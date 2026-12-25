mod dispatch;

use super::{MonitorSession, Platform};
use crate::{
    dashboard_model::{
        Resource,
        history::{NotificationCooldown, SampleKey},
    },
    live::{LiveSession, events::Alert},
};
use gpui_kit::{App, BorrowAppContext};
use mactivity::mac_status::{
    NotificationAuthorization as Authorization, NotificationId, NotificationRequest, PlatformError,
};
use std::{collections::hash_map::RandomState, hash::BuildHasher, rc::Rc, time::Instant};

#[derive(Clone, Copy)]
pub(super) enum AuthorizationCheck {
    Refresh,
    Enable,
    Prompt,
}

struct PendingCheck {
    token: Rc<()>,
    _request: Option<NotificationRequest>,
}

struct SentAlert {
    id: NotificationId,
    key: SampleKey,
    state: SendState,
}

enum SendState {
    Pending {
        _request: Option<NotificationRequest>,
    },
    Delivered,
}

#[derive(Default)]
pub(super) struct AlertDelivery {
    pending: Option<PendingCheck>,
    authorization: Option<Result<Authorization, PlatformError>>,
    queued: Vec<Alert>,
    sent: Vec<SentAlert>,
    cooldown: NotificationCooldown,
    id_namespace: RandomState,
    serial: u64,
    send_failed: bool,
}

impl AlertDelivery {
    pub(super) fn invalidate(&mut self, session: &LiveSession) {
        session.set_alert_permission(false);
        self.pending = None;
        self.send_failed = false;
        self.discard_pending();
    }

    pub(super) fn finish(&mut self, session: &LiveSession) {
        self.invalidate(session);
        self.sent.clear();
    }

    fn discard_pending(&mut self) {
        self.queued.clear();
        self.sent
            .retain(|sent| matches!(sent.state, SendState::Delivered));
    }

    pub(super) fn feedback(
        &self,
        platform: &Platform,
        enabled: bool,
        failed: bool,
    ) -> &'static str {
        if failed {
            return "알림 설정을 저장하지 못했습니다. 다시 시도하세요.";
        }
        if let Some(error) = platform.alert_error() {
            return match error {
                PlatformError::NotAppBundle => {
                    "설치된 Mactivity 앱에서만 알림을 사용할 수 있습니다."
                }
                _ => "이 실행에서 알림을 사용할 수 없습니다. 앱을 다시 열어 확인하세요.",
            };
        }
        if self.pending.is_some() {
            return "macOS 알림 권한을 확인하고 있습니다.";
        }
        match (self.authorization, enabled) {
            (Some(Ok(Authorization::Denied)) | Some(Err(PlatformError::Denied)), _) => {
                "macOS 알림 권한이 꺼져 있습니다. 시스템 설정 → 알림에서 Mactivity를 허용하세요."
            }
            (Some(Err(_)), _) => "macOS 알림 권한을 읽지 못했습니다. 설정을 다시 열어 확인하세요.",
            (_, true) if self.send_failed => {
                "알림을 보내지 못했습니다. macOS 알림 설정을 확인하세요."
            }
            (Some(Ok(Authorization::Authorized | Authorization::Provisional)), true) => {
                "켜짐 · macOS 알림 권한 있음"
            }
            (None | Some(Ok(Authorization::NotDetermined)), true) => "켜짐 · macOS 알림 권한 필요",
            (_, false) => "알림 꺼짐",
        }
    }

    fn prune(&mut self, session: &LiveSession, now: Instant) {
        self.sent
            .retain(|sent| session.retains_alert_sample(sent.key, now));
    }

    fn new_id(&mut self, resource: Resource) -> Option<NotificationId> {
        let bit = match resource {
            Resource::Cpu => 0,
            Resource::Ram => 1,
            Resource::Gpu => return None,
        };
        loop {
            self.serial = self.serial.checked_add(1)?;
            let id = NotificationId((self.id_namespace.hash_one(self.serial) & !1) | bit);
            if self.sent.iter().all(|sent| sent.id != id) {
                return Some(id);
            }
        }
    }
}

impl MonitorSession {
    pub(in crate::runtime) fn drain_alerts(cx: &mut App) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let now = cx.background_executor().now();
        let monitor = cx.global_mut::<Self>();
        let session = monitor.binding.session();
        let delivery = &mut monitor.consent.alert;
        delivery.prune(session, now);
        delivery
            .queued
            .retain(|alert| session.accepts_alert(alert, now));
        delivery.queued.extend(session.take_alerts(now));
        if !delivery.queued.is_empty() {
            Self::request_authorization(AuthorizationCheck::Refresh, cx);
        }
    }

    pub(super) fn request_authorization(check: AuthorizationCheck, cx: &mut App) {
        cx.update_global::<Self, _>(|monitor, cx| {
            let consent = &mut monitor.consent;
            if consent.alert.pending.is_some() || consent.platform.alert_error().is_some() {
                return;
            }
            let token = Rc::new(());
            let identity = Rc::clone(&token);
            let prompt = matches!(check, AuthorizationCheck::Prompt);
            match consent.platform.authorize(prompt, cx, move |result, cx| {
                Self::authorization_reply(&identity, check, result, cx);
            }) {
                Ok(request) => {
                    consent.alert.pending = Some(PendingCheck {
                        token,
                        _request: request,
                    });
                }
                Err(error) => {
                    consent.alert.authorization = Some(Err(error));
                    consent.alert.discard_pending();
                    monitor.binding.session().set_alert_permission(false);
                }
            }
        });
        Self::report_consent(cx);
    }

    fn authorization_reply(
        token: &Rc<()>,
        check: AuthorizationCheck,
        result: Result<Authorization, PlatformError>,
        cx: &mut App,
    ) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let monitor = cx.global_mut::<Self>();
        let consent = &mut monitor.consent;
        if !consent
            .alert
            .pending
            .as_ref()
            .is_some_and(|pending| Rc::ptr_eq(&pending.token, token))
        {
            return;
        }
        consent.alert.pending = None;
        consent.alert.authorization = Some(result);
        if matches!(check, AuthorizationCheck::Enable)
            && result == Ok(Authorization::NotDetermined)
            && consent.notify
        {
            Self::request_authorization(AuthorizationCheck::Prompt, cx);
            return;
        }
        let authorized = matches!(
            result,
            Ok(Authorization::Authorized | Authorization::Provisional)
        );
        monitor
            .binding
            .session()
            .set_alert_permission(authorized && consent.notify);
        if !authorized || !consent.notify {
            consent.alert.discard_pending();
        } else {
            Self::dispatch_alerts(cx);
        }
        Self::report_consent(cx);
    }
}
