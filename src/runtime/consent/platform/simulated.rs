use super::Result;
use gpui_kit::App;
use mactivity::mac_status::{
    LocalNotification, LoginStatus, NotificationAuthorization, NotificationId, PlatformError,
};
use std::{cell::Cell, rc::Rc};
#[cfg(test)]
use std::{cell::RefCell, collections::VecDeque};

#[cfg(test)]
type Reply = Box<dyn FnOnce(&mut App)>;

struct Device {
    login: Cell<LoginStatus>,
    authorization: Cell<NotificationAuthorization>,
    last: Cell<Option<NotificationId>>,
    #[cfg(test)]
    pending: RefCell<Option<VecDeque<Reply>>>,
    #[cfg(test)]
    prompts: Cell<usize>,
    #[cfg(test)]
    sent: RefCell<Vec<(NotificationId, String, String)>>,
}

#[derive(Clone)]
pub(in crate::runtime) struct Simulated(Rc<Device>);

impl Default for Simulated {
    fn default() -> Self {
        Self(Rc::new(Device {
            login: Cell::new(LoginStatus::Disabled),
            authorization: Cell::new(NotificationAuthorization::NotDetermined),
            last: Cell::new(None),
            #[cfg(test)]
            pending: RefCell::default(),
            #[cfg(test)]
            prompts: Cell::default(),
            #[cfg(test)]
            sent: RefCell::default(),
        }))
    }
}

impl Simulated {
    pub(super) fn login(&self, requested: Option<bool>) -> LoginStatus {
        if let Some(enabled) = requested {
            self.0.login.set(if enabled {
                LoginStatus::Enabled
            } else {
                LoginStatus::Disabled
            });
        }
        self.0.login.get()
    }

    pub(in crate::runtime) fn last(&self) -> Option<NotificationId> {
        self.0.last.get()
    }

    pub(super) fn authorize(
        &self,
        prompt: bool,
        cx: &mut App,
        complete: impl FnOnce(Result<NotificationAuthorization>, &mut App) + 'static,
    ) {
        if prompt {
            #[cfg(test)]
            self.0.prompts.set(self.0.prompts.get() + 1);
            if self.0.authorization.get() == NotificationAuthorization::NotDetermined {
                self.0
                    .authorization
                    .set(NotificationAuthorization::Authorized);
            }
        }
        let authorization = self.0.authorization.get();
        self.complete(cx, move |cx| complete(Ok(authorization), cx));
    }

    pub(super) fn send(
        &self,
        notification: LocalNotification<'_>,
        cx: &mut App,
        complete: impl FnOnce(Result<()>, &mut App) + 'static,
    ) {
        let reply = match self.0.authorization.get() {
            NotificationAuthorization::Authorized | NotificationAuthorization::Provisional => {
                self.0.last.set(Some(notification.id));
                #[cfg(test)]
                self.0.sent.borrow_mut().push((
                    notification.id,
                    notification.title.into(),
                    notification.body.into(),
                ));
                Ok(())
            }
            NotificationAuthorization::Denied | NotificationAuthorization::NotDetermined => {
                Err(PlatformError::Denied)
            }
        };
        self.complete(cx, move |cx| complete(reply, cx));
    }

    fn complete(&self, cx: &mut App, complete: impl FnOnce(&mut App) + 'static) {
        #[cfg(test)]
        if let Some(pending) = self.0.pending.borrow_mut().as_mut() {
            pending.push_back(Box::new(complete));
            return;
        }
        cx.defer(complete);
    }
}

#[cfg(test)]
impl Simulated {
    pub(in crate::runtime) fn hold_replies(&self) {
        self.0.pending.replace(Some(VecDeque::new()));
    }

    pub(in crate::runtime) fn reply(&self, cx: &mut App) {
        let reply = self
            .0
            .pending
            .borrow_mut()
            .as_mut()
            .and_then(VecDeque::pop_front)
            .unwrap();
        reply(cx);
    }

    pub(in crate::runtime) fn release_replies(&self) {
        assert!(self.0.pending.take().unwrap().is_empty());
    }

    pub(in crate::runtime) fn set_authorization(&self, value: NotificationAuthorization) {
        self.0.authorization.set(value);
    }

    pub(in crate::runtime) fn prompts(&self) -> usize {
        self.0.prompts.get()
    }

    pub(in crate::runtime) fn sent(&self) -> Vec<(NotificationId, String, String)> {
        self.0.sent.borrow().clone()
    }
}
