use super::*;

#[derive(Clone, Default)]
pub(super) struct Fixture(pub(super) Rc<RefCell<Os>>);

#[derive(Default)]
pub(super) struct Os {
    pub(super) login: i32,
    pub(super) reject_login: bool,
    pub(super) authorization: i32,
    pub(super) deny_authorization: bool,
    pub(super) unavailable: Option<i32>,
    pub(super) item: Option<(u64, String, bool)>,
    pub(super) delegate: Option<u64>,
    replies: Vec<(u64, i32)>,
    registrations: Vec<bool>,
    prompts: usize,
    notifications: Vec<NotificationId>,
}

impl Fixture {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn reply(&self) -> u64 {
        let (id, code) = self.0.borrow_mut().replies.remove(0);
        emit(id, code, 0);
        id
    }

    pub(super) fn writes(&self) -> (Vec<bool>, usize, Vec<NotificationId>) {
        let os = self.0.borrow();
        (
            os.registrations.clone(),
            os.prompts,
            os.notifications.clone(),
        )
    }
}

impl Native for Fixture {
    fn show_menu(&self, id: u64, presentation: MenuPresentation<'_>) -> Result<(), PlatformError> {
        let mut os = self.0.borrow_mut();
        if os.item.is_some() {
            return Err(PlatformError::InUse);
        }
        os.item = Some((id, presentation.title.to_owned(), presentation.mini_open));
        Ok(())
    }

    fn update_menu(
        &self,
        id: u64,
        presentation: MenuPresentation<'_>,
    ) -> Result<(), PlatformError> {
        let mut os = self.0.borrow_mut();
        let item = os
            .item
            .as_mut()
            .filter(|item| item.0 == id)
            .ok_or(PlatformError::Unavailable)?;
        item.1 = presentation.title.to_owned();
        item.2 = presentation.mini_open;
        Ok(())
    }

    fn remove_menu(&self, id: u64) {
        let mut os = self.0.borrow_mut();
        if os.item.as_ref().is_some_and(|item| item.0 == id) {
            os.item = None;
        }
    }

    fn login_status(&self) -> Reply {
        let os = self.0.borrow();
        Reply(os.unavailable.unwrap_or(os.login))
    }

    fn set_login_enabled(&self, enabled: bool) -> Reply {
        let mut os = self.0.borrow_mut();
        if let Some(code) = os.unavailable {
            return Reply(code);
        }
        if os.reject_login {
            return Reply(-8);
        }
        os.registrations.push(enabled);
        os.login = if enabled { 2 } else { 0 };
        Reply(os.login)
    }

    fn submit_notification(
        &self,
        id: u64,
        command: NotificationCommand<'_>,
    ) -> Result<(), PlatformError> {
        let mut os = self.0.borrow_mut();
        if let Some(code) = os.unavailable {
            return Reply(code).unit();
        }
        let code = match command {
            NotificationCommand::Query => os.authorization,
            NotificationCommand::Authorize => {
                os.prompts += 1;
                os.authorization = if os.deny_authorization { 1 } else { 2 };
                os.authorization
            }
            NotificationCommand::Send(notification) => {
                if os.authorization == 2 {
                    os.notifications.push(notification.id);
                    0
                } else {
                    -8
                }
            }
        };
        os.replies.push((id, code));
        Ok(())
    }

    fn listen_for_notification_clicks(&self, id: u64) -> Result<(), PlatformError> {
        let mut os = self.0.borrow_mut();
        if os.delegate.is_some() {
            return Err(PlatformError::InUse);
        }
        os.delegate = Some(id);
        Ok(())
    }

    fn stop_listening_for_notification_clicks(&self, id: u64) {
        let mut os = self.0.borrow_mut();
        if os.delegate == Some(id) {
            os.delegate = None;
        }
    }
}
