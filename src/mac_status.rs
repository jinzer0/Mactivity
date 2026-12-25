//! AppKit status item and opt-in macOS services.

mod callbacks;
mod native;
#[cfg(test)]
mod tests;

use callbacks::{Owner, Ticket};
use native::{AppKit, Native, NotificationCommand, Reply};

/// A platform operation did not start or complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformError {
    MainThreadRequired,
    NotAppBundle,
    UnsupportedOs,
    FrameworkUnavailable,
    Unavailable,
    InUse,
    InvalidText,
    Denied,
    OperationFailed,
    UnexpectedReply(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStatus {
    Disabled,
    Enabled,
    RequiresApproval,
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationAuthorization {
    NotDetermined,
    Denied,
    Authorized,
    Provisional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    OpenDashboard,
    ToggleMini,
    OpenSettings,
    Quit,
}

#[derive(Clone, Copy)]
pub struct MenuPresentation<'a> {
    pub title: &'a str,
    pub detail: Option<&'a str>,
    pub mini_open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationId(pub u64);

#[derive(Clone, Copy)]
pub struct LocalNotification<'a> {
    pub id: NotificationId,
    pub title: &'a str,
    pub body: &'a str,
}

/// Keeps an asynchronous result callback alive. Dropping it discards the result;
/// it cannot retract an OS prompt or a submission that already started.
#[must_use = "keep the request alive to receive its result"]
pub struct NotificationRequest {
    _ticket: Ticket,
}

/// Main-thread owner of this app's status item and native callbacks.
pub struct MacStatus {
    native: Box<dyn Native>,
    owner: Owner,
    menu: Option<Ticket>,
    clicks: Option<Ticket>,
}

impl MacStatus {
    /// Checks the main thread without creating an item or changing OS settings.
    ///
    /// # Errors
    /// Returns [`PlatformError::MainThreadRequired`] off the AppKit thread.
    pub fn new() -> Result<Self, PlatformError> {
        AppKit::check_thread()?;
        Self::with_native(AppKit)
    }

    fn with_native(native: impl Native + 'static) -> Result<Self, PlatformError> {
        Ok(Self {
            native: Box::new(native),
            owner: Owner::new()?,
            menu: None,
            clicks: None,
        })
    }

    /// Creates one status item. If already shown, updates it and keeps its handler.
    ///
    /// # Errors
    /// Returns an error if AppKit cannot provide an item or the text contains a NUL.
    pub fn show_menu(
        &mut self,
        presentation: MenuPresentation<'_>,
        action: impl Fn(MenuAction) + 'static,
    ) -> Result<(), PlatformError> {
        if self.menu.is_some() {
            return self.update_menu(presentation);
        }
        let ticket = self.owner.listen(move |code, _| {
            let action_value = match code {
                1 => MenuAction::OpenDashboard,
                2 => MenuAction::ToggleMini,
                3 => MenuAction::OpenSettings,
                4 => MenuAction::Quit,
                _ => return,
            };
            action(action_value);
        })?;
        self.native.show_menu(ticket.id(), presentation)?;
        self.menu = Some(ticket);
        Ok(())
    }

    /// Updates the existing item's title, detail, and mini-window command.
    ///
    /// # Errors
    /// Returns an error if the item is unavailable or the text contains a NUL.
    pub fn update_menu(&self, presentation: MenuPresentation<'_>) -> Result<(), PlatformError> {
        let ticket = self.menu.as_ref().ok_or(PlatformError::Unavailable)?;
        self.native.update_menu(ticket.id(), presentation)
    }

    /// Removes only the status item and action handler owned by this value.
    pub fn remove_menu(&mut self) {
        if let Some(ticket) = self.menu.take() {
            let id = ticket.id();
            drop(ticket);
            self.native.remove_menu(id);
        }
    }

    /// Reads the OS login item state without modifying it.
    ///
    /// # Errors
    /// Returns an error if the app, OS, or service cannot support the query.
    pub fn login_status(&self) -> Result<LoginStatus, PlatformError> {
        self.native.login_status().login()
    }

    /// Changes login launch only when the caller explicitly asks for it.
    ///
    /// # Errors
    /// Returns an error if the service is unavailable, denies, or fails the change.
    pub fn set_login_enabled(&self, enabled: bool) -> Result<LoginStatus, PlatformError> {
        let status = self.login_status()?;
        match (enabled, status) {
            (true, LoginStatus::Enabled | LoginStatus::RequiresApproval)
            | (false, LoginStatus::Disabled) => return Ok(status),
            (_, LoginStatus::NotFound) => return Err(PlatformError::Unavailable),
            (true, LoginStatus::Disabled)
            | (false, LoginStatus::Enabled | LoginStatus::RequiresApproval) => {}
        }
        let actual = self.native.set_login_enabled(enabled).login()?;
        match (enabled, actual) {
            (true, LoginStatus::Enabled | LoginStatus::RequiresApproval)
            | (false, LoginStatus::Disabled) => Ok(actual),
            (_, LoginStatus::NotFound) => Err(PlatformError::Unavailable),
            (true, LoginStatus::Disabled)
            | (false, LoginStatus::Enabled | LoginStatus::RequiresApproval) => {
                Err(PlatformError::OperationFailed)
            }
        }
    }

    /// Reads notification authorization without showing a permission prompt.
    ///
    /// # Errors
    /// Returns an error if the request cannot start; completion runs on the main thread.
    pub fn notification_authorization(
        &self,
        complete: impl FnOnce(Result<NotificationAuthorization, PlatformError>) + 'static,
    ) -> Result<NotificationRequest, PlatformError> {
        self.submit(NotificationCommand::Query, move |reply| {
            complete(reply.authorization())
        })
    }

    /// Explicitly asks the OS for local notification authorization.
    ///
    /// # Errors
    /// Returns an error if the request cannot start; the callback receives the OS result.
    pub fn request_notification_authorization(
        &self,
        complete: impl FnOnce(Result<NotificationAuthorization, PlatformError>) + 'static,
    ) -> Result<NotificationRequest, PlatformError> {
        self.submit(NotificationCommand::Authorize, move |reply| {
            complete(reply.authorization())
        })
    }

    /// Submits one local notification without requesting authorization.
    /// An accepted request is not proof that macOS displayed a banner.
    ///
    /// # Errors
    /// Returns an error if submission cannot start; the callback receives the OS result.
    pub fn send_notification(
        &self,
        notification: LocalNotification<'_>,
        complete: impl FnOnce(Result<(), PlatformError>) + 'static,
    ) -> Result<NotificationRequest, PlatformError> {
        self.submit(NotificationCommand::Send(notification), move |reply| {
            complete(reply.unit())
        })
    }

    fn submit(
        &self,
        command: NotificationCommand<'_>,
        complete: impl FnOnce(Reply) + 'static,
    ) -> Result<NotificationRequest, PlatformError> {
        let ticket = self.owner.once(move |code| complete(Reply(code)))?;
        self.native.submit_notification(ticket.id(), command)?;
        Ok(NotificationRequest { _ticket: ticket })
    }

    /// Installs a callback for clicks on this app's diagnosis notifications.
    /// Install before application launch finishes to handle a cold-start click.
    ///
    /// # Errors
    /// Returns an error if the notification center is unavailable or already has a delegate.
    pub fn listen_for_notification_clicks(
        &mut self,
        clicked: impl Fn(NotificationId) + 'static,
    ) -> Result<(), PlatformError> {
        if self.clicks.is_some() {
            return Err(PlatformError::InUse);
        }
        let ticket = self
            .owner
            .listen(move |_, id| clicked(NotificationId(id)))?;
        self.native.listen_for_notification_clicks(ticket.id())?;
        self.clicks = Some(ticket);
        Ok(())
    }

    /// Removes only this owner's notification click handler.
    pub fn stop_listening_for_notification_clicks(&mut self) {
        if let Some(ticket) = self.clicks.take() {
            let id = ticket.id();
            drop(ticket);
            self.native.stop_listening_for_notification_clicks(id);
        }
    }
}

impl Drop for MacStatus {
    fn drop(&mut self) {
        self.owner.release();
        self.remove_menu();
        self.stop_listening_for_notification_clicks();
    }
}
