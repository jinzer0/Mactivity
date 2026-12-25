//! App-lifetime telemetry and preferences. Only the attachment belongs to a window.
mod consent;
#[cfg(all(test, debug_assertions))]
mod consent_tests;
pub(crate) mod diagnosis;
mod interval;
mod resident;
#[cfg(all(test, debug_assertions))]
mod resident_tests;

use crate::{
    DashboardOpener, IntervalConfig,
    dashboard::{DashboardEvent, DashboardView},
    dashboard_model::WindowState,
    live::{LiveBinding, LiveFeed, SharedSample},
    open_dashboard_at,
};
pub(crate) use consent::ConsentBootstrap;
use gpui_kit::{AnyWindowHandle, App, BorrowAppContext, Entity, Global, Subscription, WeakEntity};
use interval::Persistence;
use mactivity::sampling::SampleInterval;
use std::{io, sync::Arc};

struct Dashboard {
    handle: AnyWindowHandle,
    view: WeakEntity<DashboardView>,
    _events: Subscription,
}

pub(crate) struct MonitorSession {
    pub(crate) binding: LiveBinding,
    // Only a usable status item, never the user's preference, can keep us alive.
    pub(crate) status_item: Option<io::Result<()>>,
    open: DashboardOpener,
    dashboard: Option<Dashboard>,
    browsing: WindowState,
    resident: resident::Resident,
    latest: Option<SharedSample>,
    interval: SampleInterval,
    persistence: Option<io::Result<Persistence>>,
    diagnosis: Option<io::Result<gpui_kit::Task<()>>>,
    #[cfg(debug_assertions)]
    fixture_directory: Option<diagnosis::FixtureDirectory>,
    consent: consent::Consent,
    save_failed: bool,
    closing: bool,
    _lifecycle: [Subscription; 2],
}

impl Global for MonitorSession {}

impl MonitorSession {
    pub(crate) fn bind(feed: LiveFeed, mut config: Option<IntervalConfig>, cx: &mut App) -> Self {
        let binding = feed.bind_app(cx, |update, cx| {
            cx.update_global::<Self, _>(|monitor, cx| {
                monitor.latest = update.into_sample();
                if let Some(view) = monitor.view() {
                    view.update(cx, |view, cx| match &monitor.latest {
                        Some(sample) => view.update_snapshot(Arc::clone(sample), cx),
                        None => view.clear_snapshot(cx),
                    });
                }
            });
            Self::refresh_resident(cx);
            Self::drain_alerts(cx);
        });
        let closed = cx.on_window_closed(|cx, id| {
            let monitor = cx.global_mut::<Self>();
            if monitor.closing {
                return;
            }
            if monitor.resident.closed_mini(id) {
                Self::refresh_resident(cx);
            } else if monitor
                .dashboard
                .as_ref()
                .is_some_and(|dashboard| dashboard.handle.window_id() == id)
            {
                monitor.dashboard = None;
                monitor.binding.session().cancel_history();
                if !monitor.resident.can_stay_open || !matches!(monitor.status_item, Some(Ok(()))) {
                    Self::request_quit(cx);
                } else {
                    Self::refresh_menu(cx);
                }
            }
        });
        let quit = cx.on_app_quit(|cx| {
            cx.global_mut::<Self>().finish();
            std::future::ready(())
        });
        #[cfg(debug_assertions)]
        let mut fixture_directory = None;
        let (consent, fixture_store) = if cx.has_global::<ConsentBootstrap>() {
            let bootstrap = cx.global_mut::<ConsentBootstrap>();
            #[cfg(debug_assertions)]
            if let Some(Ok(store)) = &mut bootstrap.store {
                fixture_directory = store.fixture.take();
            }
            (
                consent::Consent::new(Some(bootstrap)),
                bootstrap.store.take(),
            )
        } else {
            (consent::Consent::new(None), None)
        };
        let persistent_diagnosis = config.is_some() || fixture_store.is_some();
        let diagnosis = config
            .as_mut()
            .and_then(|config| config.diagnosis.take())
            .or(fixture_store)
            .map(|store| store.and_then(|store| store.bind(binding.session(), cx)));
        #[cfg(debug_assertions)]
        let can_stay_open = config.is_some() || binding.session().is_cpu40();
        #[cfg(not(debug_assertions))]
        let can_stay_open = true;
        Self {
            binding,
            diagnosis,
            #[cfg(debug_assertions)]
            fixture_directory,
            consent,
            status_item: None,
            resident: resident::Resident::new(can_stay_open, persistent_diagnosis),
            open: config.as_ref().map_or(open_dashboard_at, |c| c.open),
            dashboard: None,
            browsing: WindowState::default(),
            latest: None,
            interval: config.as_ref().map(|c| c.interval).unwrap_or_default(),
            persistence: config.map(Persistence::start),
            save_failed: false,
            closing: false,
            _lifecycle: [closed, quit],
        }
    }

    fn view(&self) -> Option<Entity<DashboardView>> {
        self.dashboard.as_ref()?.view.upgrade()
    }

    pub(crate) fn latest(&self) -> Option<&SharedSample> {
        self.latest
            .as_ref()
            .filter(|sample| self.binding.is_current(sample))
    }

    pub(crate) fn show_dashboard(cx: &mut App) -> bool {
        let monitor = cx.global::<Self>();
        if monitor.closing {
            return false;
        }
        if let Some(dashboard) = &monitor.dashboard {
            cx.activate(true);
            return dashboard
                .handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok();
        }
        let interval = monitor.interval;
        let advanced = monitor.binding.advanced();
        let Some((handle, view)) = (monitor.open)(cx, interval, advanced) else {
            return false;
        };
        let events = cx.subscribe(&view, |_, event, cx| Self::on_event(*event, cx));
        cx.update_global::<Self, _>(|monitor, cx| {
            monitor.dashboard = Some(Dashboard {
                handle,
                view: view.downgrade(),
                _events: events,
            });
            monitor.resident.menu.dashboard_restored();
            view.update(cx, |view, cx| {
                view.share_browsing_with(&monitor.browsing);
                view.report_menu(monitor.menu_settings(), cx);
                if let Some(sample) = monitor.latest() {
                    view.update_snapshot(Arc::clone(sample), cx);
                }
                view.report_save(interval, monitor.save_failed, cx);
            });
        });
        cx.activate(true);
        Self::refresh_menu(cx);
        Self::report_consent(cx);
        true
    }

    fn on_event(event: DashboardEvent, cx: &mut App) {
        match event {
            DashboardEvent::AdvancedSensors(enabled) => {
                cx.global::<Self>().binding.session().set_advanced(enabled)
            }
            DashboardEvent::IntervalChanged(interval) => {
                cx.update_global::<Self, _>(|monitor, cx| {
                    monitor.interval = interval;
                    monitor.binding.session().set_interval(interval);
                    let failed = match &mut monitor.persistence {
                        Some(Ok(store)) => store.save(interval, cx).is_err(),
                        Some(Err(_)) => true,
                        None => false,
                    };
                    monitor.report_save(interval, failed, cx);
                });
            }
            DashboardEvent::MenuChanged(change) => Self::change_menu(change, cx),
            DashboardEvent::ConsentChanged(change) => Self::change_consent(change, cx),
            DashboardEvent::SettingsOpened => {
                Self::settings_opened(cx);
                Self::refresh_consent(cx);
            }
            #[cfg(all(test, debug_assertions))]
            DashboardEvent::ActivityChanged(_) => {}
        }
    }

    fn report_save(&mut self, interval: SampleInterval, failed: bool, cx: &mut App) {
        if self.interval == interval && !self.closing {
            self.save_failed = failed;
            if let Some(view) = self.view() {
                view.update(cx, |view, cx| view.report_save(interval, failed, cx));
            }
        }
    }

    pub(crate) fn request_quit(cx: &mut App) {
        if cx.has_global::<Self>() {
            let monitor = cx.global_mut::<Self>();
            let dashboard = monitor.dashboard.as_ref().map(|dashboard| dashboard.handle);
            let mini = monitor.resident.mini_handle();
            if !monitor.finish() {
                return;
            }
            for handle in [dashboard, mini].into_iter().flatten() {
                if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
                    eprintln!("Mactivity 창을 닫을 수 없습니다: {error}");
                }
            }
        }
        cx.quit();
    }

    // Native termination can bypass the menu, and GPUI bounds quit futures to
    // 200 ms. Leave no awaited gap between cancellation, writer drain and join.
    pub(crate) fn finish(&mut self) -> bool {
        if self.closing {
            return false;
        }
        self.closing = true;
        self.binding.session().cancel();
        self.consent.finish(self.binding.session());
        self.status_item = None;
        self.resident.finish();
        self.dashboard = None;
        self.latest = None;
        if let Some(Err(error)) = self.diagnosis.take() {
            eprintln!("Mactivity 진단 기록을 열 수 없습니다: {error}");
        }
        if let Err(error) = self.binding.session().finish_store() {
            eprintln!("Mactivity 진단 기록을 저장할 수 없습니다: {error}");
        }
        // AppKit can terminate without unwinding main. Clean up here, after
        // the writer has joined and can no longer recreate the directory.
        #[cfg(debug_assertions)]
        drop(self.fixture_directory.take());
        if let Some(store) = self.persistence.take()
            && let Err(error) = store.and_then(Persistence::finish)
        {
            eprintln!("Mactivity 갱신 간격을 저장할 수 없습니다: {error}");
        }
        self.binding.shutdown();
        true
    }
}
