use super::{MonitorSession, SendState, SentAlert};
use crate::dashboard_model::Resource;
use gpui_kit::{App, BorrowAppContext};
use mactivity::mac_status::{LocalNotification, NotificationId, PlatformError};

impl MonitorSession {
    pub(super) fn dispatch_alerts(cx: &mut App) {
        let now = cx.background_executor().now();
        cx.update_global::<Self, _>(|monitor, cx| {
            let session = monitor.binding.session();
            let consent = &mut monitor.consent;
            let delivery = &mut consent.alert;
            for alert in std::mem::take(&mut delivery.queued) {
                if !consent.notify || !session.accepts_alert(&alert, now) {
                    continue;
                }
                let event = &alert.event;
                let title = match event.resource {
                    Resource::Cpu => "CPU 사용률 높음",
                    Resource::Ram => "메모리 압력 높음",
                    Resource::Gpu => continue,
                };
                if !delivery.cooldown.admit(event, now) {
                    continue;
                }
                let Some(id) = delivery.new_id(event.resource) else {
                    delivery.send_failed = true;
                    continue;
                };
                let body = format!("{}초 동안 높게 유지되었습니다.", event.duration.as_secs());
                let notification = LocalNotification {
                    id,
                    title,
                    body: &body,
                };
                match consent.platform.send(notification, cx, move |result, cx| {
                    Self::notification_sent(id, result, cx);
                }) {
                    Ok(request) => delivery.sent.push(SentAlert {
                        id,
                        key: event.sample.key(),
                        state: SendState::Pending { _request: request },
                    }),
                    Err(error) => {
                        delivery.send_failed = true;
                        if error == PlatformError::Denied {
                            delivery.authorization = Some(Err(error));
                            delivery.discard_pending();
                            session.set_alert_permission(false);
                            break;
                        }
                    }
                }
            }
        });
    }

    fn notification_sent(id: NotificationId, result: Result<(), PlatformError>, cx: &mut App) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let now = cx.background_executor().now();
        let monitor = cx.global_mut::<Self>();
        let session = monitor.binding.session();
        let delivery = &mut monitor.consent.alert;
        delivery.prune(session, now);
        let Some(index) = delivery
            .sent
            .iter()
            .position(|sent| sent.id == id && matches!(sent.state, SendState::Pending { .. }))
        else {
            return;
        };
        delivery.send_failed = result.is_err();
        match result {
            Ok(()) => delivery.sent[index].state = SendState::Delivered,
            Err(PlatformError::Denied) => {
                delivery.authorization = Some(Err(PlatformError::Denied));
                delivery.discard_pending();
                session.set_alert_permission(false);
            }
            Err(_) => {
                delivery.sent.remove(index);
            }
        }
        Self::report_consent(cx);
    }

    pub(in crate::runtime) fn notification_clicked(id: NotificationId, cx: &mut App) {
        if !Self::accepts_consent(cx) {
            return;
        }
        let resource = if id.0 & 1 == 0 {
            Resource::Cpu
        } else {
            Resource::Ram
        };
        let now = cx.background_executor().now();
        let monitor = cx.global_mut::<Self>();
        let delivery = &mut monitor.consent.alert;
        delivery.prune(monitor.binding.session(), now);
        let key = delivery
            .sent
            .iter()
            .find(|sent| sent.id == id && matches!(sent.state, SendState::Delivered))
            .map(|sent| sent.key);
        Self::with_dashboard(cx, |view, window, cx| {
            view.open_alert_history(resource, key, window, cx);
        });
    }
}
