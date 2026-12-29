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
use std::{
    collections::hash_map::RandomState,
    hash::BuildHasher,
    rc::Rc,
    time::{Duration, Instant},
};

const PERMISSION_RECHECK: Duration = Duration::from_secs(20);

#[derive(Clone, Copy)]
pub(super) enum AuthorizationCheck {
    Refresh,
    Recover,
    Enable,
    Prompt,
}

struct PendingCheck {
    token: Rc<()>,
    check: AuthorizationCheck,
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
    last_check: Option<Instant>,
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
                PlatformError::NotAppBundle => "설치한 Mactivity 앱에서 알림을 켜세요.",
                _ => "알림을 사용할 수 없습니다. 앱을 다시 여세요.",
            };
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| !matches!(pending.check, AuthorizationCheck::Recover))
        {
            return "알림 권한을 확인하고 있습니다.";
        }
        match (self.authorization, enabled) {
            (Some(Ok(Authorization::Denied)) | Some(Err(PlatformError::Denied)), _) => {
                "알림 권한이 없습니다. 시스템 설정 → 알림에서 Mactivity를 허용하세요."
            }
            (Some(Err(_)), _) => "알림 권한을 확인하지 못했습니다. 설정을 다시 여세요.",
            (_, true) if self.send_failed => {
                "알림을 보내지 못했습니다. 시스템 설정 → 알림에서 Mactivity의 알림을 확인하세요."
            }
            (Some(Ok(Authorization::Authorized | Authorization::Provisional)), true) => "",
            (None | Some(Ok(Authorization::NotDetermined)), true) => {
                "알림 권한을 요청하려면 알림을 껐다 다시 켜세요."
            }
            (_, false) => "",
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
        let consent = &mut monitor.consent;
        let delivery = &mut consent.alert;
        delivery.prune(session, now);
        delivery
            .queued
            .retain(|alert| session.accepts_alert(alert, now));
        delivery.queued.extend(session.take_alerts(now));
        if !delivery.queued.is_empty() {
            Self::request_authorization(AuthorizationCheck::Refresh, cx);
        } else if consent.notify
            && monitor.latest.is_some()
            && delivery.pending.is_none()
            && !matches!(
                delivery.authorization,
                Some(Ok(Authorization::Authorized | Authorization::Provisional))
            )
            && delivery
                .last_check
                .is_none_or(|at| now.saturating_duration_since(at) >= PERMISSION_RECHECK)
            && consent.platform.alert_error().is_none()
        {
            // A denied event never enters the mailbox. Re-arm on live updates
            // instead of holding an event across a possible permission change.
            Self::request_authorization(AuthorizationCheck::Recover, cx);
        }
    }

    pub(super) fn request_authorization(check: AuthorizationCheck, cx: &mut App) {
        let now = cx.background_executor().now();
        let report = cx.update_global::<Self, _>(|monitor, cx| {
            let consent = &mut monitor.consent;
            if consent.alert.pending.is_some() || consent.platform.alert_error().is_some() {
                return false;
            }
            consent.alert.last_check = Some(now);
            let token = Rc::new(());
            let identity = Rc::clone(&token);
            let prompt = matches!(check, AuthorizationCheck::Prompt);
            match consent.platform.authorize(prompt, cx, move |result, cx| {
                Self::authorization_reply(&identity, result, cx);
            }) {
                Ok(request) => {
                    consent.alert.pending = Some(PendingCheck {
                        token,
                        check,
                        _request: request,
                    });
                    !matches!(check, AuthorizationCheck::Recover)
                }
                Err(error) => {
                    consent.alert.authorization = Some(Err(error));
                    consent.alert.discard_pending();
                    monitor.binding.session().set_alert_permission(false);
                    true
                }
            }
        });
        if report {
            Self::report_consent(cx);
        }
    }

    fn authorization_reply(
        token: &Rc<()>,
        result: Result<Authorization, PlatformError>,
        cx: &mut App,
    ) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let monitor = cx.global_mut::<Self>();
        let consent = &mut monitor.consent;
        let Some(pending) = consent
            .alert
            .pending
            .as_ref()
            .filter(|pending| Rc::ptr_eq(&pending.token, token))
        else {
            return;
        };
        let check = pending.check;
        consent.alert.pending = None;
        let changed = consent.alert.authorization != Some(result);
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
        if changed || !matches!(check, AuthorizationCheck::Recover) {
            Self::report_consent(cx);
        }
    }
}
