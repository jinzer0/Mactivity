#[path = "tests/alert_retry.rs"]
mod alert_retry;
#[path = "tests/fallback.rs"]
mod fallback;
#[path = "tests/restart_warning.rs"]
mod restart_warning;

use super::*;
use crate::live::LiveSession;
use gpui_kit::{AnyWindowHandle, Window, px, size};
use std::{fs, path::Path};

struct Setup<Publish> {
    window: AnyWindowHandle,
    session: LiveSession,
    sim: Simulated,
    samples: Samples,
    publish: Publish,
    receipts: mpsc::Receiver<()>,
}

fn start(
    cx: &mut TestAppContext,
    path: &Path,
) -> Setup<impl Fn(mactivity::metrics::Stamp, crate::live::SharedSample) + use<>> {
    cx.executor().allow_parking();
    let clock = Arc::new(AtomicU64::new(0));
    let seconds = clock.clone();
    let (changed, receipts) = mpsc::channel();
    let prepared = Prepared::open_with(
        path.parent().unwrap(),
        move || SystemTime::UNIX_EPOCH + UTC + Duration::from_secs(seconds.load(Ordering::SeqCst)),
        move || changed.send(()).unwrap(),
    )
    .unwrap();
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let sim = Simulated::default();
    sim.set_authorization(Authorization::Authorized);
    let (window, base) = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        cx.set_global(ConsentBootstrap::testing(sim.clone()));
        let config = IntervalConfig::load_opened(Ok((path.to_owned(), prepared)));
        assert!(start_monitor(cx, Some(config), |_| Ok(feed)));
        cx.global_mut::<MonitorSession>().resident.menu.fake = Some(FakeMenu::default());
        (
            cx.windows()[0],
            cx.background_executor().now() - Duration::from_secs(120),
        )
    });
    cx.run_until_parked();
    let samples = Samples {
        clock,
        stream: DashboardStream::default(),
        fixture: FixtureStream::new(FixtureKind::Cpu40),
        base,
        next: 0,
    };
    Setup {
        window,
        session,
        sim,
        samples,
        publish,
        receipts,
    }
}

fn next_write(cx: &mut TestAppContext, receipts: &mpsc::Receiver<()>) {
    receipts.recv_timeout(WAIT).expect("writer completion");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn diagnosis_enable_save_failure_is_shown_in_open_alert_settings(cx: &mut TestAppContext) {
    check_enable_save_failure(cx, "notify-sustained", |window| {
        window.try_find("alert-status").is_some_and(|status| {
            status.visible()
                && status
                    .label()
                    .is_some_and(|label| label.contains("저장하지 못했습니다."))
        })
    });
}

#[gpui_kit::test]
fn diagnosis_enable_save_failure_is_shown_in_open_menu_settings(cx: &mut TestAppContext) {
    check_enable_save_failure(cx, "menu-bar-visible", |window| {
        window
            .try_find("menu-bar-save-error")
            .is_some_and(|status| status.visible())
    });
}

fn check_enable_save_failure(
    cx: &mut TestAppContext,
    setting: &'static str,
    has_save_error: impl Fn(&Window) -> bool,
) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let Setup {
        window, receipts, ..
    } = start(cx, &path);
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    drive(cx, window, |window, _| {
        assert_eq!(window.find(setting).checked(), Some(false));
        assert_eq!(window.find("record-spikes").checked(), Some(false));
        assert!(!has_save_error(window));
    });

    fs::create_dir(dir.join(".diagnosis-v1.tmp")).unwrap();
    click_setting(cx, window, setting);
    next_write(cx, &receipts);
    assert!(!dir.join("diagnosis-v1").try_exists().unwrap());

    drive(cx, window, |window, _| {
        assert!(window.find("interval-settings").visible());
        assert_eq!(window.find("record-spikes").checked(), Some(false));
        assert!(has_save_error(window), "{setting}: missing save error");
        assert!(window.try_find("record-status").is_none());
    });
    // Saving the other field also persists the original choice.
    fs::remove_dir(dir.join(".diagnosis-v1.tmp")).unwrap();
    let other = if setting == "notify-sustained" {
        "menu-bar-visible"
    } else {
        "notify-sustained"
    };
    click_setting(cx, window, other);
    next_write(cx, &receipts);
    drive(cx, window, |window, _| {
        assert!(!has_save_error(window));
        assert_eq!(window.find(setting).checked(), Some(true));
    });
    cx.update(MonitorSession::request_quit);
    let reopened = DiagnosisStore::start(dir, SystemTime::now, || {}).unwrap();
    let saved = reopened.snapshot().unwrap().preferences;
    reopened.shutdown().unwrap();
    assert!(saved.notify && saved.show_menu && !saved.record_spikes);
}

#[gpui_kit::test]
fn diagnosis_preference_failure(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let Setup {
        window,
        session,
        sim,
        mut samples,
        publish,
        receipts,
    } = start(cx, &path);
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);
    let original = fs::read(dir.join("diagnosis-v1")).unwrap();
    let fault = dir.join(".diagnosis-v1.tmp");
    fs::create_dir(&fault).unwrap();

    // An old authorized reply must not re-arm after the failed off action.
    assert!(samples.publish(31, true, &publish).is_some());
    sim.hold_replies();
    cx.run_until_parked();
    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);
    cx.update(|cx| sim.reply(cx));
    sim.release_replies();
    assert!(sim.sent().is_empty());
    assert_eq!(fs::read(dir.join("diagnosis-v1")).unwrap(), original);
    drive(cx, window, |window, _| {
        assert_eq!(window.find("notify-sustained").checked(), Some(false));
        assert!(
            window
                .find("alert-status")
                .label()
                .unwrap()
                .contains("앱을 재실행하면 알림이 다시 켜질 수 있습니다."),
            "the alert setting must warn that a failed disable can revert on restart"
        );
        assert!(window.try_find("retry-alert-disable").is_some());
    });
    assert!(!session.diagnosis().unwrap().preferences.notify);

    fs::remove_dir(fault).unwrap();
    click_setting(cx, window, "menu-bar-visible");
    next_write(cx, &receipts);
    drive(cx, window, |window, _| {
        assert!(
            window.try_find("retry-alert-disable").is_some(),
            "an unrelated save must not replace the disable failure"
        );
    });
    samples.publish(11, false, &publish);
    assert!(samples.publish(31, true, &publish).is_some());
    cx.run_until_parked();
    assert!(
        sim.sent().is_empty(),
        "the live off choice survives recovery of the writer"
    );
    click_setting(cx, window, "record-spikes");
    next_write(cx, &receipts);
    assert!(
        session.diagnosis().unwrap().recording.is_some(),
        "explicit summary opt-in must not depend on acknowledging the old alert failure"
    );

    click_setting(cx, window, "retry-alert-disable");
    next_write(cx, &receipts);
    drive(cx, window, |window, _| {
        assert_eq!(window.find("notify-sustained").checked(), Some(false));
        assert!(window.try_find("retry-alert-disable").is_none());
    });
    cx.update(MonitorSession::request_quit);
    let saved = DiagnosisStore::start(dir, SystemTime::now, || {}).unwrap();
    assert!(!saved.snapshot().unwrap().preferences.notify);
    saved.shutdown().unwrap();
}

#[gpui_kit::test]
fn diagnosis_delivered_route(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let Setup {
        window,
        session,
        sim,
        mut samples,
        publish,
        receipts,
    } = start(cx, &sandbox.path());
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);
    let original = samples.publish(31, true, &publish).unwrap();
    cx.run_until_parked();
    let id = sim
        .last()
        .expect("authorized CPU alert reached the platform");

    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);
    click_setting(cx, window, "open-simulated-alert");
    assert_eq!(
        cx.update(|cx| cx
            .global::<MonitorSession>()
            .view()
            .unwrap()
            .read(cx)
            .selected_history_key()),
        Some(original),
        "a delivered click must still reach its original sample after opt-out"
    );

    // Resetting the collection epoch invalidates the link, not the resource fallback.
    session.sleep();
    session.wake();
    cx.run_until_parked();
    cx.update(|cx| MonitorSession::notification_clicked(id, cx));
    drive(cx, window, |window, _| {
        assert_eq!(window.find("view-title").label(), Some("CPU"));
        assert!(window.find("alert-history-expired").visible());
    });
    cx.update(MonitorSession::request_quit);
}
