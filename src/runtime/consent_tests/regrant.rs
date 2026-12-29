use super::{
    Authorization, ConsentBootstrap, DashboardStream, Duration, FakeMenu, FixtureKind,
    FixtureStream, IntervalConfig, IntervalSandbox, LiveFeed, MonitorSession, Prepared, Samples,
    Simulated, SystemTime, TestAppContext, TestWindowExt, UTC, WAIT, click_setting, drive,
    initialize, start_monitor,
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc,
};

#[gpui_kit::test]
fn recovery10_permission_regrant(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let directory = path.parent().unwrap();
    let clock = Arc::new(AtomicU64::new(0));
    let seconds = Arc::clone(&clock);
    let (changed, receipts) = mpsc::channel();
    let prepared = Prepared::open_with(
        directory,
        move || SystemTime::UNIX_EPOCH + UTC + Duration::from_secs(seconds.load(Ordering::SeqCst)),
        move || changed.send(()).unwrap(),
    )
    .unwrap();
    let config = IntervalConfig::load_opened(Ok((path.clone(), prepared)));
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let sim = Simulated::default();
    sim.set_authorization(Authorization::Authorized);
    let window = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        cx.set_global(ConsentBootstrap::testing(sim.clone()));
        assert!(start_monitor(cx, Some(config), |_| Ok(feed)));
        cx.global_mut::<MonitorSession>().resident.menu.fake = Some(FakeMenu::default());
        cx.windows()[0]
    });
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    click_setting(cx, window, "notify-sustained");
    receipts.recv_timeout(WAIT).expect("alert opt-in save");
    cx.run_until_parked();
    let saved = session.diagnosis().unwrap();
    assert!(
        saved.preferences.notify
            && !saved.notify_save_failed
            && directory.join("diagnosis-v1").is_file(),
        "alert opt-in must be saved before revoking permission"
    );
    drive(cx, window, |window, _| {
        assert_eq!(window.find("notify-sustained").checked(), Some(true));
        assert!(window.try_find("alert-status").is_none());
    });

    let mut samples = Samples {
        clock,
        stream: DashboardStream::default(),
        fixture: FixtureStream::new(FixtureKind::Cpu40),
        base: cx.update(|cx| cx.background_executor().now()),
        next: 0,
    };
    let mut publish_for = |cx: &mut TestAppContext, seconds, high| {
        let mut event = None;
        for _ in 0..seconds {
            cx.executor().advance_clock(Duration::from_secs(1));
            if let Some(key) = samples.publish(1, high, &publish) {
                assert!(event.replace(key).is_none());
            }
            cx.run_until_parked();
        }
        event
    };

    sim.set_authorization(Authorization::Denied);
    let denied = publish_for(cx, 31, true).expect("sustained CPU event while denied");
    drive(cx, window, |window, _| {
        assert!(
            window
                .find("alert-status")
                .label()
                .is_some_and(|label| label.contains("알림 권한이 없습니다.")),
            "the app must detect the revoked permission"
        );
    });
    assert!(sim.sent().is_empty(), "denied load must not send an alert");
    drive(cx, window, |window, cx| window.press("escape", cx));
    drive(cx, window, |window, _| {
        assert!(window.try_find("notify-sustained").is_none());
    });

    sim.set_authorization(Authorization::Authorized);
    // Normal samples rearm the load detector and span the five-minute cooldown.
    assert!(publish_for(cx, 301, false).is_none());
    assert!(
        sim.sent().is_empty(),
        "regrant must not replay the denied event"
    );
    let fresh = publish_for(cx, 31, true).expect("fresh sustained CPU event after regrant");
    assert_ne!(fresh, denied);
    assert_eq!(sim.prompts(), 0, "regrant must not prompt");
    let sent = sim.sent();
    let [(id, _, _)] = sent.as_slice() else {
        panic!("regranted permission must resume alerts: expected one send, got {sent:?}");
    };
    cx.update(|cx| MonitorSession::notification_clicked(*id, cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| cx
            .global::<MonitorSession>()
            .view()
            .unwrap()
            .read(cx)
            .selected_history_key()),
        Some(fresh),
        "the only delivered notification must open the fresh event, not the denied event"
    );
    cx.update(MonitorSession::request_quit);
}
