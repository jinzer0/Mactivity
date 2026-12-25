use super::MonitorSession;
use crate::{
    dashboard::{MenuChange, MenuSettings, mini},
    preferences::diagnosis::{MenuMetric, StoreStatus},
};
use gpui_kit::App;
use mactivity::mac_status::{MacStatus, MenuAction, MenuPresentation, PlatformError};
use std::io;

const MENU_UNAVAILABLE: &str =
    "메뉴 막대를 사용할 수 없습니다. Dashboard를 닫으면 측정을 종료합니다.";
const RESTORE_FAILED: &str = "Dashboard를 열지 못해 메뉴 막대 항목을 유지합니다.";

pub(in crate::runtime) struct Menu {
    native: Option<Result<MacStatus, PlatformError>>,
    installed: bool,
    metric: MenuMetric,
    persistent: bool,
    save_pending: bool,
    save_failed: bool,
    message: Option<&'static str>,
    #[cfg(all(test, debug_assertions))]
    pub(in crate::runtime) fake: Option<crate::runtime::resident_tests::FakeMenu>,
}

impl Menu {
    pub(in crate::runtime) fn new(persistent: bool) -> Self {
        Self {
            native: Some(MacStatus::new()),
            installed: false,
            metric: MenuMetric::default(),
            persistent,
            save_pending: false,
            save_failed: false,
            message: None,
            #[cfg(all(test, debug_assertions))]
            fake: None,
        }
    }

    fn native(&mut self) -> Result<&mut MacStatus, PlatformError> {
        self.native
            .as_mut()
            .ok_or(PlatformError::Unavailable)?
            .as_mut()
            .map_err(|error| *error)
    }

    fn remove(&mut self) {
        if std::mem::take(&mut self.installed) {
            #[cfg(all(test, debug_assertions))]
            if let Some(fake) = &mut self.fake {
                fake.remove();
                return;
            }
            if let Ok(native) = self.native() {
                native.remove_menu();
            }
        }
    }

    pub(in crate::runtime) fn dashboard_restored(&mut self) {
        if self.message == Some(RESTORE_FAILED) {
            self.message = None;
        }
    }

    pub(in crate::runtime) fn finish(&mut self) {
        self.remove();
        self.native = None;
    }
}

impl MonitorSession {
    /// App-lifetime macOS service owner, available even if the menu is disabled.
    pub(crate) fn mac_status(&mut self) -> Result<&mut MacStatus, PlatformError> {
        self.resident.menu.native()
    }

    pub(crate) fn restore_menu(cx: &mut App) {
        let monitor = cx.global_mut::<Self>();
        if !monitor.resident.menu.persistent {
            return;
        }
        match monitor.binding.session().diagnosis() {
            Ok(snapshot) => {
                monitor.resident.menu.metric = snapshot.preferences.menu_metric;
                monitor.resident.menu.save_failed =
                    matches!(snapshot.status, StoreStatus::Failed(_));
                if snapshot.preferences.show_menu {
                    Self::install_menu(cx);
                }
            }
            Err(_) => monitor.resident.menu.save_failed = true,
        }
        Self::report_menu_settings(cx);
    }

    pub(in crate::runtime) fn menu_settings(&self) -> MenuSettings {
        let menu = &self.resident.menu;
        MenuSettings::new(menu.installed, menu.metric, self.resident.can_stay_open)
            .with_feedback(menu.message, menu.save_failed)
    }

    pub(in crate::runtime) fn settings_opened(cx: &mut App) {
        let monitor = cx.global_mut::<Self>();
        let menu = &mut monitor.resident.menu;
        if menu.save_pending {
            let status = monitor
                .binding
                .session()
                .diagnosis()
                .map(|snapshot| snapshot.status);
            menu.save_pending = matches!(status, Ok(StoreStatus::Saving));
            menu.save_failed = matches!(status, Ok(StoreStatus::Failed(_)) | Err(_));
        }
        Self::report_menu_settings(cx);
    }

    pub(crate) fn change_menu(change: MenuChange, cx: &mut App) {
        if !Self::accepts_command(cx) {
            return;
        }
        match change {
            MenuChange::Visibility(true) => {
                if !Self::install_menu(cx) {
                    return;
                }
            }
            MenuChange::Visibility(false) => {
                if cx.global::<Self>().dashboard.is_none() && !Self::show_dashboard(cx) {
                    cx.global_mut::<Self>().resident.menu.message = Some(RESTORE_FAILED);
                    Self::refresh_menu(cx);
                    Self::report_menu_settings(cx);
                    return;
                }
                let monitor = cx.global_mut::<Self>();
                monitor.resident.menu.remove();
                monitor.status_item = None;
                monitor.resident.menu.message = None;
            }
            MenuChange::Metric(metric) => {
                cx.global_mut::<Self>().resident.menu.metric = metric;
                if !Self::refresh_menu(cx) {
                    return;
                }
            }
        }
        cx.global_mut::<Self>().save_menu_preferences();
        Self::report_menu_settings(cx);
    }

    pub(in crate::runtime) fn refresh_menu(cx: &mut App) -> bool {
        if !cx.global::<Self>().resident.menu.installed {
            return true;
        }
        Self::install_menu(cx)
    }

    fn install_menu(cx: &mut App) -> bool {
        let context = (!cx.global::<Self>().resident.menu.installed).then(|| cx.to_async());
        let monitor = cx.global_mut::<Self>();
        let metric = monitor.resident.menu.metric;
        let sample = monitor
            .latest()
            .and_then(|sample| sample.as_ref().as_ref().ok());
        let (value, reason) = mini::metric_value(sample, metric);
        let title = format!("{} {value}", mini::metric_name(metric));
        let restore_failed =
            monitor.dashboard.is_none() && monitor.resident.menu.message == Some(RESTORE_FAILED);
        let detail = if restore_failed {
            Some(RESTORE_FAILED)
        } else {
            reason
        };
        let presentation = MenuPresentation {
            title: &title,
            detail,
            mini_open: monitor.resident.mini_handle().is_some(),
        };
        let result = monitor.render_status_item(presentation, context);
        match result {
            Ok(()) => {
                monitor.resident.menu.installed = true;
                monitor.status_item = Some(Ok(()));
                monitor.resident.menu.message = restore_failed.then_some(RESTORE_FAILED);
                true
            }
            Err(error) => {
                let was_installed = monitor.resident.menu.installed;
                monitor.resident.menu.remove();
                monitor.status_item = Some(Err(io::Error::other(format!("{error:?}"))));
                monitor.resident.menu.message = Some(MENU_UNAVAILABLE);
                if was_installed {
                    monitor.save_menu_preferences();
                }
                if monitor.dashboard.is_none() && !Self::show_dashboard(cx) {
                    Self::request_quit(cx);
                } else {
                    Self::report_menu_settings(cx);
                }
                false
            }
        }
    }

    fn render_status_item(
        &mut self,
        presentation: MenuPresentation<'_>,
        context: Option<gpui_kit::AsyncApp>,
    ) -> Result<(), PlatformError> {
        let action = context.map(|context| {
            move |action| {
                // AppKit queues this callback outside an App/Window borrow.
                context.update(|cx| Self::native_menu_action(action, cx));
            }
        });
        #[cfg(all(test, debug_assertions))]
        if let Some(fake) = &mut self.resident.menu.fake {
            return match action {
                Some(action) => fake.show(presentation, action),
                None => fake.update(presentation),
            };
        }
        let native = self.mac_status()?;
        match action {
            Some(action) => native.show_menu(presentation, action),
            None => native.update_menu(presentation),
        }
    }

    fn native_menu_action(action: MenuAction, cx: &mut App) {
        if !Self::accepts_command(cx) || !cx.global::<Self>().resident.menu.installed {
            return;
        }
        match action {
            MenuAction::OpenDashboard => Self::open_dashboard_command(cx),
            MenuAction::ToggleMini => Self::toggle_mini(cx),
            MenuAction::OpenSettings => Self::show_settings(cx),
            MenuAction::Quit => Self::request_quit(cx),
        }
    }

    fn save_menu_preferences(&mut self) {
        let menu = &mut self.resident.menu;
        if menu.persistent {
            let session = self.binding.session();
            let submitted = session.diagnosis().and_then(|snapshot| {
                let mut preferences = snapshot.preferences;
                preferences.show_menu = menu.installed;
                preferences.menu_metric = menu.metric;
                session.set_diagnosis_preferences(preferences)
            });
            menu.save_pending = submitted.is_ok();
            menu.save_failed = submitted.is_err();
        }
    }

    fn report_menu_settings(cx: &mut App) {
        let monitor = cx.global::<Self>();
        let settings = monitor.menu_settings();
        if let Some(view) = monitor.view() {
            view.update(cx, |view, cx| view.report_menu(settings, cx));
        }
    }
}
