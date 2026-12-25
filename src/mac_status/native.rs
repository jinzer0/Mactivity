use std::{
    ffi::{CString, c_char},
    ptr,
};

use super::{
    LocalNotification, LoginStatus, MenuPresentation, NotificationAuthorization, PlatformError,
};

pub(super) struct Reply(pub(super) i32);

impl Reply {
    fn decode(self) -> Result<i32, PlatformError> {
        match self.0 {
            -1 => Err(PlatformError::MainThreadRequired),
            -2 => Err(PlatformError::NotAppBundle),
            -3 => Err(PlatformError::UnsupportedOs),
            -4 => Err(PlatformError::FrameworkUnavailable),
            -5 => Err(PlatformError::Unavailable),
            -6 => Err(PlatformError::InUse),
            -7 => Err(PlatformError::InvalidText),
            -8 => Err(PlatformError::Denied),
            -9 => Err(PlatformError::OperationFailed),
            value => Ok(value),
        }
    }

    pub(super) fn unit(self) -> Result<(), PlatformError> {
        match self.decode()? {
            0 => Ok(()),
            code => Err(PlatformError::UnexpectedReply(code)),
        }
    }

    pub(super) fn login(self) -> Result<LoginStatus, PlatformError> {
        match self.decode()? {
            0 => Ok(LoginStatus::Disabled),
            1 => Ok(LoginStatus::Enabled),
            2 => Ok(LoginStatus::RequiresApproval),
            3 => Ok(LoginStatus::NotFound),
            code => Err(PlatformError::UnexpectedReply(code)),
        }
    }

    pub(super) fn authorization(self) -> Result<NotificationAuthorization, PlatformError> {
        match self.decode()? {
            0 => Ok(NotificationAuthorization::NotDetermined),
            1 => Ok(NotificationAuthorization::Denied),
            2 => Ok(NotificationAuthorization::Authorized),
            3 => Ok(NotificationAuthorization::Provisional),
            code => Err(PlatformError::UnexpectedReply(code)),
        }
    }
}

pub(super) enum NotificationCommand<'a> {
    Query,
    Authorize,
    Send(LocalNotification<'a>),
}

pub(super) trait Native {
    fn show_menu(&self, id: u64, presentation: MenuPresentation<'_>) -> Result<(), PlatformError>;
    fn update_menu(&self, id: u64, presentation: MenuPresentation<'_>)
    -> Result<(), PlatformError>;
    fn remove_menu(&self, id: u64);
    fn login_status(&self) -> Reply;
    fn set_login_enabled(&self, enabled: bool) -> Reply;
    fn submit_notification(
        &self,
        id: u64,
        command: NotificationCommand<'_>,
    ) -> Result<(), PlatformError>;
    fn listen_for_notification_clicks(&self, id: u64) -> Result<(), PlatformError>;
    fn stop_listening_for_notification_clicks(&self, id: u64);
}

pub(super) struct AppKit;

impl AppKit {
    pub(super) fn check_thread() -> Result<(), PlatformError> {
        Reply(mactivity_status_check_thread()).unit()
    }

    fn render(
        id: u64,
        presentation: MenuPresentation<'_>,
        create: bool,
    ) -> Result<(), PlatformError> {
        let title = text(presentation.title)?;
        let detail = presentation.detail.map(text).transpose()?;
        let detail = detail.as_ref().map_or(ptr::null(), |str| str.as_ptr());
        // SAFETY: bridge.h matches the ABI. ObjC reads title and nullable detail
        // synchronously as C strings, while their Rust allocations are live.
        Reply(unsafe {
            mactivity_status_render(id, title.as_ptr(), detail, presentation.mini_open, create)
        })
        .unit()
    }
}

fn text(value: &str) -> Result<CString, PlatformError> {
    CString::new(value).map_err(|_| PlatformError::InvalidText)
}

impl Native for AppKit {
    fn show_menu(&self, id: u64, presentation: MenuPresentation<'_>) -> Result<(), PlatformError> {
        Self::render(id, presentation, true)
    }

    fn update_menu(
        &self,
        id: u64,
        presentation: MenuPresentation<'_>,
    ) -> Result<(), PlatformError> {
        Self::render(id, presentation, false)
    }

    fn remove_menu(&self, id: u64) {
        mactivity_status_remove(id);
    }

    fn login_status(&self) -> Reply {
        Reply(mactivity_login_status())
    }

    fn set_login_enabled(&self, enabled: bool) -> Reply {
        Reply(mactivity_login_set(enabled))
    }

    fn submit_notification(
        &self,
        id: u64,
        command: NotificationCommand<'_>,
    ) -> Result<(), PlatformError> {
        let reply = match command {
            NotificationCommand::Query => mactivity_notifications_query(id),
            NotificationCommand::Authorize => mactivity_notifications_authorize(id),
            NotificationCommand::Send(notification) => {
                let title = text(notification.title)?;
                let body = text(notification.body)?;
                // SAFETY: bridge.h matches the ABI. ObjC copies these valid C strings
                // before returning; asynchronous completion captures only the numeric id.
                unsafe {
                    mactivity_notifications_send(
                        id,
                        notification.id.0,
                        title.as_ptr(),
                        body.as_ptr(),
                    )
                }
            }
        };
        Reply(reply).unit()
    }

    fn listen_for_notification_clicks(&self, id: u64) -> Result<(), PlatformError> {
        Reply(mactivity_notifications_listen(id)).unit()
    }

    fn stop_listening_for_notification_clicks(&self, id: u64) {
        mactivity_notifications_stop(id);
    }
}

// SAFETY: Each signature is declared in bridge.h. Functions taking only scalar
// arguments check the main thread and, for removal, match the owner token.
unsafe extern "C" {
    safe fn mactivity_status_check_thread() -> i32;
    fn mactivity_status_render(
        id: u64,
        title: *const c_char,
        detail: *const c_char,
        mini_open: bool,
        create: bool,
    ) -> i32;
    safe fn mactivity_status_remove(id: u64);
    safe fn mactivity_login_status() -> i32;
    safe fn mactivity_login_set(enabled: bool) -> i32;
    safe fn mactivity_notifications_query(id: u64) -> i32;
    safe fn mactivity_notifications_authorize(id: u64) -> i32;
    fn mactivity_notifications_send(
        id: u64,
        notification_id: u64,
        title: *const c_char,
        body: *const c_char,
    ) -> i32;
    safe fn mactivity_notifications_listen(id: u64) -> i32;
    safe fn mactivity_notifications_stop(id: u64);
}
