use super::*;
use crate::dashboard_model::missing_text;
use mactivity::metrics::Missing;
use std::path::Path;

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
