use super::*;
use crate::dashboard_model::missing_text;
use mactivity::metrics::Missing;
use std::path::Path;

#[gpui_kit::test]
fn diagnosis_cached_interval(cx: &mut TestAppContext) {
    let menu = FakeMenu::default();
    // CPU40 supports residency without starting either settings writer.
    let first = start(cx, None, &menu, |interval| {
        LiveFeed::start_fixture(interval, FixtureKind::Cpu40)
    });
    // Render synchronously until cancellation: polling delivery would let a
    // real sampler tick wake Kit's scheduler or replace the cached sample.
    frame(cx, first, |window, cx| {
        window.press("cmd-,", cx);
        window.click("interval-10000", cx);
        window.click("menu-bar-visible", cx);
    });
    frame(cx, first, |window, _| window.remove_window());
    assert!(cx.update(|cx| cx.windows().is_empty()));

    let cached = |ms, epoch| {
        let stamp = Stamp {
            at: Instant::now() - Duration::from_millis(ms),
            epoch,
        };
        Arc::new(FixtureStream::new(FixtureKind::Cpu40).sample(stamp))
    };
    cx.update(|cx| {
        let monitor = cx.global_mut::<MonitorSession>();
        assert_eq!(monitor.binding.session().interval().as_millis(), 10_000);
        monitor.latest = Some(cached(7_000, 0));
    });
    menu.sends(MenuAction::OpenDashboard);
    let reopened = cx.update(|cx| cx.windows()[0]);
    frame(cx, reopened, |window, cx| {
        assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
        window.press("cmd-shift-m", cx);
    });
    let mini = cx.update(|cx| cx.windows().into_iter().find(|h| *h != reopened).unwrap());
    frame(cx, mini, |window, _| {
        assert_eq!(window.find("mini-cpu").value(), Some("40%"));
    });

    cx.update(|cx| {
        let binding = &cx.global::<MonitorSession>().binding;
        let session = binding.session();
        assert!(!binding.is_current(&cached(10_001, 0)));
        assert!(!binding.is_current(&cached(7_000, 1)));
        session.set_interval(SampleInterval::from_millis(1_000).unwrap());
        assert!(binding.is_current(&cached(4_000, 0)));
        assert!(!binding.is_current(&cached(5_001, 0)));
        session.sleep();
        assert!(!binding.is_current(&cached(0, 0)));
        session.wake();
        assert!(binding.is_current(&cached(0, 1)));
        session.cancel();
        assert!(!binding.is_current(&cached(0, 1)));
    });
    cx.run_until_parked();
    cx.update(MonitorSession::request_quit);
}

pub(super) fn missing_power(cx: &mut TestAppContext) {
    let menu = FakeMenu::default();
    let (feed, publish) = LiveFeed::manual();
    let first = start(cx, None, &menu, |_| Ok(feed));
    let mut fixture = FixtureStream::new(FixtureKind::MissingPower);
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    publish(stamp, Arc::new(fixture.sample(stamp)));
    cx.run_until_parked();
    drive(cx, first, |window, cx| {
        window.press("cmd-,", cx);
        window.click("menu-metric-power", cx);
        window.click("menu-bar-visible", cx);
        window.press("escape", cx);
    });
    menu.shows(
        "Mac 소비전력 —",
        Some(missing_text(Missing::Unsupported)),
        false,
    );
    assert!(cx.update(|cx| {
        cx.global::<MonitorSession>()
            .binding
            .session()
            .diagnosis()
            .is_err()
    }));
    drive(cx, first, |window, _| window.remove_window());
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(
        menu.counts(),
        (1, 1),
        "non-resident fixtures still quit on close"
    );
}

pub(super) fn lost_item(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let menu = FakeMenu::default();
    let (feed, publish) = LiveFeed::manual();
    let config = IntervalConfig::load(Ok(sandbox.path()));
    let first = start(cx, Some(config), &menu, |_| Ok(feed));
    drive(cx, first, |window, cx| {
        window.press("cmd-,", cx);
        window.click("menu-bar-visible", cx);
    });
    drive(cx, first, |window, _| window.remove_window());
    assert!(cx.update(|cx| cx.windows().is_empty()));
    menu.lose_item();
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    publish(
        stamp,
        Arc::new(FixtureStream::new(FixtureKind::Cpu40).sample(stamp)),
    );
    cx.run_until_parked();
    let forced = cx.update(|cx| cx.windows()[0]);
    assert_eq!(menu.counts(), (1, 1));
    drive(cx, forced, |window, cx| {
        window.press("cmd-,", cx);
        assert!(window.find("menu-bar-error").visible());
        assert_eq!(window.find("menu-bar-visible").checked(), Some(false));
        window.remove_window();
    });
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

pub(super) fn creation_failure_and_default_close(cx: &mut TestAppContext) {
    let menu = FakeMenu::default();
    menu.fail_create();
    let first = start(cx, None, &menu, |_| Ok(LiveFeed::manual().0));
    drive(cx, first, |window, cx| {
        window.press("cmd-,", cx);
        window.click("menu-bar-visible", cx);
    });
    drive(cx, first, |window, cx| {
        assert_eq!(window.find("menu-bar-visible").checked(), Some(false));
        assert!(window.find("menu-bar-error").visible());
        window.press("escape", cx);
        window.press("cmd-shift-m", cx);
    });
    assert_eq!(cx.update(|cx| cx.windows().len()), 2);
    drive(cx, first, |window, _| window.remove_window());
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

struct BootMenu(FakeMenu);
impl Global for BootMenu {}

pub(super) fn restored_opt_in_and_no_window_quit(cx: &mut TestAppContext, path: &Path) {
    // Inject just the AppKit side before the production attachment restores preferences.
    let mut config = IntervalConfig::load(Ok(path.to_owned()));
    config.open = |cx, interval, advanced| {
        let menu = cx.global::<BootMenu>().0.clone();
        cx.global_mut::<MonitorSession>().resident.menu.fake = Some(menu);
        open_dashboard_at(cx, interval, advanced)
    };
    let menu = FakeMenu::default();
    let (feed, _) = LiveFeed::manual();
    // The existing session-owner test exercises a joinable collector. This
    // scenario checks settings restoration and the platform's zero-window route.
    let first = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        cx.set_global(BootMenu(menu.clone()));
        assert!(start_monitor(cx, Some(config), |_| Ok(feed)));
        cx.windows()[0]
    });
    menu.shows("RAM —", Some(missing_text(Missing::Pending)), false);
    drive(cx, first, |window, _| window.remove_window());
    assert!(cx.update(|cx| cx.windows().is_empty()));
    cx.update(|cx| MonitorSession::change_menu(MenuChange::Visibility(false), cx));
    let restored = cx.update(|cx| cx.windows()[0]);
    assert_eq!(menu.counts(), (1, 1));
    drive(cx, restored, |window, cx| {
        window.press("cmd-,", cx);
        assert_eq!(window.find("menu-bar-visible").checked(), Some(false));
        window.click("menu-bar-visible", cx);
    });
    drive(cx, restored, |window, _| window.remove_window());
    assert!(cx.update(|cx| cx.windows().is_empty()));
    menu.sends(MenuAction::Quit);
    assert!(cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(menu.counts(), (2, 2));
}
