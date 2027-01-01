use super::MonitorSession;
use crate::{
    IntervalConfig,
    dashboard::MenuChange,
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    initialize,
    live::LiveFeed,
    open_dashboard_at,
    preferences::diagnosis::{DiagnosisStore, MenuMetric},
    start_monitor,
    tests::IntervalSandbox,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Global, TestAppContext, Window, test::TestWindowExt,
};
use mactivity::{mac_status::MenuAction, metrics::Stamp, sampling::SampleInterval};
use std::{
    cell::Cell,
    io,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

mod edges;
mod native;
pub(super) use native::FakeMenu;

#[derive(Default)]
struct DashboardGate(bool);
impl Global for DashboardGate {}

fn drive(cx: &mut TestAppContext, h: AnyWindowHandle, command: impl FnOnce(&mut Window, &mut App)) {
    frame(cx, h, command);
    cx.run_until_parked();
}

fn frame(cx: &mut TestAppContext, h: AnyWindowHandle, command: impl FnOnce(&mut Window, &mut App)) {
    cx.update_window(h, |_, window, cx| {
        window.render_frame(cx);
        command(window, cx);
    })
    .unwrap();
}

fn start(
    cx: &mut TestAppContext,
    config: Option<IntervalConfig>,
    menu: &FakeMenu,
    start: impl FnOnce(SampleInterval) -> io::Result<LiveFeed>,
) -> AnyWindowHandle {
    cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        cx.set_global(DashboardGate::default());
        assert!(start_monitor(cx, config, start));
        cx.global_mut::<MonitorSession>().resident.menu.fake = Some(menu.clone());
        cx.windows()[0]
    })
}

#[gpui_kit::test]
fn diagnosis_resident_windows(cx: &mut TestAppContext) {
    // Telemetry is injected on the test thread; isolated preferences intentionally
    // use the real writer and its cross-thread completion wake. Quit joins the
    // writer before we assert what a new app loads from disk.
    cx.executor().allow_parking();
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let mut config = IntervalConfig::load(Ok(path.clone()));
    config.open = |cx, interval, advanced| {
        if cx.global::<DashboardGate>().0 {
            None
        } else {
            open_dashboard_at(cx, interval, advanced)
        }
    };
    let menu = FakeMenu::default();
    let (feed, publish) = LiveFeed::manual();
    let starts = Cell::new(0);
    let first = start(cx, Some(config), &menu, |_| {
        starts.set(starts.get() + 1);
        Ok(feed)
    });
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let stamp = Stamp {
        at: Instant::now() - Duration::from_secs(1),
        epoch: 0,
    };
    publish(stamp, Arc::new(fixture.sample(stamp)));
    cx.run_until_parked();
    drive(cx, first, |window, cx| {
        window.press("cmd-,", cx);
        assert!(
            window
                .try_find("menu-bar-visible")
                .is_some_and(|control| control.checked() == Some(false)),
            "settings must expose menu bar residency as an explicit opt-in, off by default"
        );
        window.click("menu-bar-visible", cx);
    });
    menu.shows("CPU 40%", None, false);
    drive(cx, first, |window, cx| {
        assert_eq!(window.find("menu-bar-visible").checked(), Some(true));
        window.click("menu-metric-ram", cx);
        window.click("interval-500", cx);
        window.click("advanced-sensors", cx);
        window.press("escape", cx);
        window.press("cmd-2", cx);
        window.click("app-sort-name", cx);
        window.click("app-row:/Fixture/Editor.app", cx);
        window.click("app-pin", cx);
        assert_eq!(window.find("app-pin").selected(), Some(true));
        window.press("cmd-shift-m", cx);
    });
    menu.shows("RAM 50%", None, true);
    let mini = cx.update(|cx| {
        assert_eq!(cx.windows().len(), 2);
        cx.windows().into_iter().find(|h| *h != first).unwrap()
    });
    drive(cx, mini, |window, _| {
        assert_eq!(window.find("mini-cpu").value(), Some("40%"));
        assert_eq!(window.find("mini-cpu").label(), Some("Mac 전체 CPU 사용률"));
        assert_eq!(window.find("mini-ram").value(), Some("50%"));
        assert_eq!(window.find("mini-ram").label(), Some("Mac 전체 RAM 사용률"));
        let leader = window.find("mini-cpu-leader:/Fixture/Browser.app");
        assert!(leader.visible());
        assert_eq!(
            leader.label(),
            Some("CPU 앱 1위 · Browser · 24% · 앱 상세 열기")
        );
    });
    drive(cx, first, |window, _| window.remove_window());
    assert_eq!(cx.update(|cx| cx.windows()), [mini]);
    menu.sends(MenuAction::ToggleMini);
    assert!(cx.update(|cx| cx.windows().is_empty()));

    cx.update(|cx| cx.global_mut::<DashboardGate>().0 = true);
    cx.update(|cx| MonitorSession::change_menu(MenuChange::Visibility(false), cx));
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        menu.counts(),
        (1, 0),
        "keep the only route if opening fails"
    );
    cx.update(|cx| cx.global_mut::<DashboardGate>().0 = false);
    menu.sends(MenuAction::OpenSettings);
    let opened = cx.update(|cx| cx.windows()[0]);
    drive(cx, opened, |window, _| {
        assert!(window.find("interval-settings").visible());
    });
    menu.sends(MenuAction::OpenDashboard);
    menu.sends(MenuAction::OpenDashboard);
    cx.update(|cx| {
        assert!(start_monitor(cx, None, |_| {
            starts.set(starts.get() + 1);
            Ok(LiveFeed::manual().0)
        }));
        assert_eq!(cx.windows(), [opened]);
    });
    assert_eq!(starts.get(), 1);
    drive(cx, opened, |window, _| window.remove_window());
    menu.sends(MenuAction::ToggleMini);
    let mini = cx.update(|cx| cx.windows()[0]);
    drive(cx, mini, |window, cx| window.press("cmd-,", cx));
    let settings = cx.update(|cx| {
        assert_eq!(cx.windows().len(), 2);
        cx.windows().into_iter().find(|h| *h != mini).unwrap()
    });
    drive(cx, settings, |window, _| {
        assert!(window.find("interval-settings").visible());
        window.remove_window();
    });
    fixture.set_next(FixtureStep::RankCrossover);
    let crossed = Stamp {
        at: stamp.at + Duration::from_secs(1),
        ..stamp
    };
    publish(crossed, Arc::new(fixture.sample(crossed)));
    cx.run_until_parked();
    menu.shows("RAM 51%", None, true);
    drive(cx, mini, |window, cx| {
        let leader = "mini-cpu-leader:/Fixture/Editor.app";
        let ram_leader = "mini-ram-leader:/Fixture/Browser.app";
        let label = window.find(leader).label().unwrap().to_owned();
        assert_eq!(label.split('·').nth(2).map(str::trim), Some("32%"));
        window.press("tab", cx);
        assert_eq!(window.find(leader).focused(), Some(true));
        window.press("tab", cx);
        assert_eq!(window.find(ram_leader).focused(), Some(true));
        window.press("shift-tab", cx);
        assert_eq!(window.find(leader).focused(), Some(true));
        window.press("enter", cx);
    });
    let reopened = cx.update(|cx| {
        assert_eq!(cx.windows().len(), 2);
        cx.windows().into_iter().find(|h| *h != mini).unwrap()
    });
    let late = menu.callback();
    drive(cx, reopened, |window, cx| {
        assert_eq!(window.find("view-title").label(), Some("CPU"));
        assert_eq!(window.find("process-inspector").label(), Some("Editor"));
        assert!(
            window
                .find("app-row:/Fixture/Editor.app")
                .label()
                .unwrap()
                .contains("32%")
        );
        assert_eq!(window.find("app-sort-name").selected(), Some(true));
        assert_eq!(window.find("app-pin").selected(), Some(true));
        assert_eq!(window.find("sampling-interval").value(), Some("0.5초"));
        window.press("cmd-,", cx);
        assert_eq!(window.find("advanced-sensors").checked(), Some(true));
        window.press("escape", cx);
        window.press("cmd-q", cx);
    });
    late(MenuAction::OpenDashboard);
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert!(cx.update(|cx| cx.global::<MonitorSession>().latest().is_none()));
    assert_eq!(menu.counts(), (1, 1));
    let store = DiagnosisStore::start(path.parent().unwrap(), SystemTime::now, || {}).unwrap();
    let preferences = store.snapshot().unwrap().preferences;
    assert!(preferences.show_menu);
    assert_eq!(preferences.menu_metric, MenuMetric::Memory);
    assert!(!preferences.notify && !preferences.record_spikes);
    store.shutdown().unwrap();

    edges::missing_power(&mut cx.new_app());
    edges::lost_item(&mut cx.new_app());
    edges::creation_failure_and_default_close(&mut cx.new_app());
    edges::restored_opt_in_and_no_window_quit(&mut cx.new_app(), &path);
}
