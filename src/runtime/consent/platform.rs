use super::{MonitorSession, Prepared};
use gpui_kit::{App, AsyncApp, Global};
use mactivity::mac_status::{
    LocalNotification, LoginStatus, MacStatus, NotificationAuthorization, NotificationId,
    NotificationRequest, PlatformError,
};
use std::{cell::RefCell, io, rc::Rc};

#[cfg(debug_assertions)]
mod simulated;
#[cfg(debug_assertions)]
pub(in crate::runtime) use simulated::Simulated;

type Result<T> = std::result::Result<T, PlatformError>;

#[derive(Default)]
enum ClickRoute {
    #[default]
    Starting,
    Pending(NotificationId),
    Active(AsyncApp),
}

pub(super) struct NativeConsent {
    service: MacStatus,
    clicks: Rc<RefCell<ClickRoute>>,
    click_failure: Option<PlatformError>,
}

impl NativeConsent {
    fn before_launch(mut service: MacStatus) -> Self {
        let clicks = Rc::new(RefCell::new(ClickRoute::Starting));
        let route = Rc::clone(&clicks);
        let listener = service.listen_for_notification_clicks(move |id| {
            let cx = {
                let mut route = route.borrow_mut();
                match &*route {
                    ClickRoute::Starting | ClickRoute::Pending(_) => {
                        *route = ClickRoute::Pending(id);
                        return;
                    }
                    ClickRoute::Active(cx) => cx.clone(),
                }
            };
            cx.update(|cx| MonitorSession::notification_clicked(id, cx));
        });
        Self {
            service,
            clicks,
            click_failure: listener.err(),
        }
    }
}

pub(super) enum Platform {
    Unavailable(PlatformError),
    Native(NativeConsent),
    #[cfg(debug_assertions)]
    Simulated(Simulated),
}

/// Staged before the first app callback for a bundle, or with an isolated store
/// for CPU40. Taking it transfers the native callback owner into MonitorSession.
pub(crate) struct ConsentBootstrap {
    pub(super) platform: Option<Platform>,
    pub(in crate::runtime) store: Option<io::Result<Prepared>>,
}

impl Global for ConsentBootstrap {}

impl ConsentBootstrap {
    pub(crate) fn before_launch() -> Self {
        Self {
            platform: Some(match MacStatus::new() {
                Ok(service) => Platform::Native(NativeConsent::before_launch(service)),
                Err(error) => Platform::Unavailable(error),
            }),
            store: None,
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn fixture(store: io::Result<Prepared>) -> Self {
        Self {
            platform: Some(Platform::Simulated(Simulated::default())),
            store: Some(store),
        }
    }

    #[cfg(all(test, debug_assertions))]
    pub(in crate::runtime) const fn testing(device: Simulated) -> Self {
        Self {
            platform: Some(Platform::Simulated(device)),
            store: None,
        }
    }
}

impl Platform {
    pub(super) fn attach(&self, cx: &App) -> Option<NotificationId> {
        match self {
            Self::Native(native) => {
                match native.clicks.replace(ClickRoute::Active(cx.to_async())) {
                    ClickRoute::Pending(id) => Some(id),
                    ClickRoute::Starting | ClickRoute::Active(_) => None,
                }
            }
            Self::Unavailable(_) => None,
            #[cfg(debug_assertions)]
            Self::Simulated(_) => None,
        }
    }

    pub(super) fn login(&self, requested: Option<bool>) -> Result<LoginStatus> {
        match self {
            Self::Unavailable(error) => Err(*error),
            Self::Native(native) => match requested {
                Some(enabled) => native.service.set_login_enabled(enabled),
                None => native.service.login_status(),
            },
            #[cfg(debug_assertions)]
            Self::Simulated(sim) => Ok(sim.login(requested)),
        }
    }

    pub(super) const fn alert_error(&self) -> Option<PlatformError> {
        match self {
            Self::Unavailable(error) => Some(*error),
            Self::Native(native) => native.click_failure,
            #[cfg(debug_assertions)]
            Self::Simulated(_) => None,
        }
    }

    pub(super) fn authorize(
        &self,
        prompt: bool,
        cx: &mut App,
        complete: impl FnOnce(Result<NotificationAuthorization>, &mut App) + 'static,
    ) -> Result<Option<NotificationRequest>> {
        match self {
            Self::Unavailable(error) => Err(*error),
            Self::Native(native) => {
                let cx = cx.to_async();
                let complete = move |result| cx.update(|cx| complete(result, cx));
                if prompt {
                    native.service.request_notification_authorization(complete)
                } else {
                    native.service.notification_authorization(complete)
                }
                .map(Some)
            }
            #[cfg(debug_assertions)]
            Self::Simulated(sim) => {
                sim.authorize(prompt, cx, complete);
                Ok(None)
            }
        }
    }

    pub(super) fn send(
        &self,
        notification: LocalNotification<'_>,
        cx: &mut App,
        complete: impl FnOnce(Result<()>, &mut App) + 'static,
    ) -> Result<Option<NotificationRequest>> {
        match self {
            Self::Unavailable(error) => Err(*error),
            Self::Native(native) => {
                let cx = cx.to_async();
                native
                    .service
                    .send_notification(notification, move |result| {
                        cx.update(|cx| complete(result, cx));
                    })
                    .map(Some)
            }
            #[cfg(debug_assertions)]
            Self::Simulated(sim) => {
                sim.send(notification, cx, complete);
                Ok(None)
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn simulated(&self) -> Option<&Simulated> {
        match self {
            Self::Simulated(sim) => Some(sim),
            Self::Native(_) | Self::Unavailable(_) => None,
        }
    }
}
