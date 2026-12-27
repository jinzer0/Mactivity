mod menu;

use super::MonitorSession;
use crate::{dashboard::mini::MiniView, dashboard_model::Resource};
use gpui_kit::{AnyWindowHandle, App, Context, WeakEntity, Window, WindowId};
use mactivity::apps::Owner;

pub(super) struct Resident {
    pub(super) can_stay_open: bool,
    pub(super) menu: menu::Menu,
    mini: Option<MiniWindow>,
}

struct MiniWindow {
    handle: AnyWindowHandle,
    view: WeakEntity<MiniView>,
}

impl Resident {
    pub(super) fn new(can_stay_open: bool, persistent: bool) -> Self {
        Self {
            can_stay_open,
            menu: menu::Menu::new(persistent),
            mini: None,
        }
    }

    pub(super) fn mini_handle(&self) -> Option<AnyWindowHandle> {
        self.mini.as_ref().map(|window| window.handle)
    }

    pub(super) fn closed_mini(&mut self, id: WindowId) -> bool {
        if self
            .mini_handle()
            .is_some_and(|handle| handle.window_id() == id)
        {
            self.mini = None;
            true
        } else {
            false
        }
    }

    pub(super) fn finish(&mut self) {
        self.mini = None;
        self.menu.finish();
    }
}

impl MonitorSession {
    pub(crate) fn collection_status(&self) -> Option<&'static str> {
        self.interruption.map(|reason| reason.message())
    }

    pub(super) fn present(
        &self,
        view: &mut crate::DashboardView,
        cx: &mut Context<crate::DashboardView>,
    ) {
        if let Some(sample) = self.latest() {
            view.update_snapshot(std::sync::Arc::clone(sample), cx);
        } else {
            view.clear_live(self.interruption, cx);
        }
    }

    pub(crate) fn toggle_mini(cx: &mut App) {
        if !Self::accepts_command(cx) {
            return;
        }
        if let Some(handle) = cx.global::<Self>().resident.mini_handle() {
            if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
                eprintln!("Mactivity 미니 창을 닫을 수 없습니다: {error}");
            }
        } else if let Some((handle, view)) = MiniView::open(cx) {
            cx.global_mut::<Self>().resident.mini = Some(MiniWindow {
                handle,
                view: view.downgrade(),
            });
            cx.activate(true);
            Self::refresh_menu(cx);
        }
    }

    pub(crate) fn open_dashboard_command(cx: &mut App) {
        Self::with_dashboard(cx, |view, window, cx| view.open_overview(window, cx));
    }

    pub(crate) fn show_settings(cx: &mut App) {
        Self::with_dashboard(cx, |view, window, cx| view.open_settings(window, cx));
    }

    pub(crate) fn open_leader(resource: Resource, owner: Owner, cx: &mut App) {
        Self::with_dashboard(cx, |view, window, cx| {
            view.open_mini_leader(resource, owner, window, cx);
        });
    }

    pub(crate) fn with_dashboard(
        cx: &mut App,
        update: impl FnOnce(&mut crate::DashboardView, &mut Window, &mut Context<crate::DashboardView>),
    ) {
        if !Self::accepts_command(cx) || !Self::show_dashboard(cx) {
            return;
        }
        let monitor = cx.global::<Self>();
        let Some(dashboard) = &monitor.dashboard else {
            return;
        };
        if let Some(view) = dashboard.view.upgrade()
            && let Err(error) = dashboard.handle.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| update(view, window, cx))
            })
        {
            eprintln!("Mactivity Dashboard를 열 수 없습니다: {error}");
        }
    }

    pub(super) fn refresh_resident(cx: &mut App) {
        if let Some(mini) = &cx.global::<Self>().resident.mini
            && let Some(view) = mini.view.upgrade()
        {
            view.update(cx, |_, cx| cx.notify());
        }
        Self::refresh_menu(cx);
    }

    pub(super) fn accepts_command(cx: &App) -> bool {
        cx.has_global::<Self>() && !cx.global::<Self>().closing
    }
}
