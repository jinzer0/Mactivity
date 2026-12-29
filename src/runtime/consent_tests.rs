#[path = "consent/tests.rs"]
mod failure;
mod fixture;
mod regrant;

use super::{
    ConsentBootstrap, MonitorSession, consent::Simulated, diagnosis::Prepared,
    resident_tests::FakeMenu,
};
use crate::{
    IntervalConfig,
    dashboard_model::DashboardStream,
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    initialize,
    live::LiveFeed,
    preferences::diagnosis::DiagnosisStore,
    start_monitor,
    tests::IntervalSandbox,
};
use fixture::{Samples, UTC, WAIT, click_setting, drive, exercise_authorization, exercise_erasure};
use gpui_kit::{TestAppContext, test::TestWindowExt};
use mactivity::mac_status::{NotificationAuthorization as Authorization, NotificationId};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime},
};

#[gpui_kit::test]
fn diagnosis_consent_matrix(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let summaries_path = dir.join("spikes-v1");
    let clock = Arc::new(AtomicU64::new(0));
    let seconds = clock.clone();
    let now =
        move || SystemTime::UNIX_EPOCH + UTC + Duration::from_secs(seconds.load(Ordering::SeqCst));
    let (changed, receipts) = mpsc::channel();
    let prepared =
        Prepared::open_with(dir, now.clone(), move || changed.send(()).unwrap()).unwrap();
    let observer = cx.clone();
    let wait = || {
        receipts
            .recv_timeout(WAIT)
            .expect("diagnosis writer completion");
        observer.run_until_parked();
    };
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let sim = Simulated::default();
    let window = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        cx.set_global(ConsentBootstrap::testing(sim.clone()));
        let config = IntervalConfig::load_opened(Ok((path.clone(), prepared)));
        assert!(start_monitor(cx, Some(config), |_| Ok(feed)));
        cx.global_mut::<MonitorSession>().resident.menu.fake = Some(FakeMenu::default());
        cx.windows()[0]
    });
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    drive(cx, window, |window, _| {
        assert!(
            window
                .try_find("notify-sustained")
                .is_some_and(|control| control.checked() == Some(false)),
            "opening Dashboard settings must expose sustained notifications as a separate, off-by-default opt-in"
        );
        assert_eq!(window.find("login-at-startup").checked(), Some(false));
        assert_eq!(window.find("record-spikes").checked(), Some(false));
    });
    assert!(!dir.join("diagnosis-v1").exists());
    assert!(!summaries_path.exists());
    assert_eq!(sim.prompts(), 0);
    assert!(sim.sent().is_empty());
    click_setting(cx, window, "menu-bar-visible");
    wait();
    let preferences = session.diagnosis().unwrap().preferences;
    assert!(preferences.show_menu);
    assert!(!preferences.notify && !preferences.record_spikes);
    click_setting(cx, window, "login-at-startup");
    drive(cx, window, |window, _| {
        assert_eq!(window.find("login-at-startup").checked(), Some(true))
    });
    click_setting(cx, window, "login-at-startup");
    drive(cx, window, |window, _| {
        assert_eq!(window.find("login-at-startup").checked(), Some(false))
    });

    exercise_authorization(cx, window, &sim, wait);
    let mut samples = Samples {
        clock,
        stream: DashboardStream::default(),
        fixture: FixtureStream::new(FixtureKind::Cpu40),
        base: cx.update(|cx| cx.background_executor().now()) - Duration::from_secs(120),
        next: 0,
    };
    samples.fixture.set_next(FixtureStep::RankCrossover);
    assert!(samples.publish(30, true, &publish).is_none()); // elapsed 29
    cx.run_until_parked();
    assert!(sim.sent().is_empty());
    let original = samples.publish(1, true, &publish).unwrap();
    cx.run_until_parked();
    let sent = sim.sent();
    let [(alert, title, body)] = sent.as_slice() else {
        panic!("expected one alert, got {sent:?}");
    };
    assert_eq!(title, "CPU 사용률 높음");
    assert_eq!(body, "30초 동안 높게 유지되었습니다.");
    assert!(
        !summaries_path.exists(),
        "alert consent must not create a disk summary"
    );

    click_setting(cx, window, "open-simulated-alert");
    drive(cx, window, |window, _| {
        assert_eq!(window.find("view-title").label(), Some("CPU"))
    });
    assert_eq!(
        cx.update(|cx| cx
            .global::<MonitorSession>()
            .view()
            .unwrap()
            .read(cx)
            .selected_history_key()),
        Some(original)
    );
    drive(cx, window, |window, cx| {
        window.press("escape", cx);
        window.press("cmd-,", cx);
    });
    click_setting(cx, window, "record-spikes");
    wait();
    drive(cx, window, |window, _| {
        assert_eq!(window.find("clear-spike-summaries").disabled(), Some(true));
    });
    samples.publish(11, false, &publish);
    let second = samples.publish(31, true, &publish).unwrap();
    cx.run_until_parked();
    wait();
    let data = session.diagnosis().unwrap();
    assert_eq!(
        sim.sent().len(),
        1,
        "a second CPU event inside the cooldown must not send"
    );
    assert_eq!(
        data.summaries.len(),
        1,
        "the same cooldown must not affect recording"
    );
    assert_eq!(data.summaries[0].leaders()[0].name, "Editor");
    assert_eq!(
        session.summary_history_key(
            &data.summaries[0],
            samples.base + Duration::from_secs(samples.next)
        ),
        Some(second)
    );

    drive(cx, window, |window, cx| {
        window.press("escape", cx);
        window.click("spike-summaries", cx);
        assert!(
            window
                .try_find(("spike-history", second.sequence()))
                .is_some()
        );
        window.press("cmd-,", cx);
    });
    exercise_erasure(cx, window, (&session, &summaries_path), wait);
    let end = mactivity::metrics::Stamp {
        at: samples.base + Duration::from_secs(samples.next),
        epoch: 0,
    };
    let query = crate::live::query::HistoryQuery {
        resource: crate::dashboard_model::Resource::Cpu,
        end,
        span: Duration::from_secs(120),
        pixels: 300,
        target: crate::live::query::Target::Sample(second),
    };
    let (history, accept) = session.project_history_for_test(query, end.at).unwrap();
    assert!(matches!(
        accept(history, end.at).unwrap().selection,
        crate::live::query::Selection::Found { sample, .. } if sample.key() == second
    ));
    cx.executor().advance_clock(Duration::from_secs(301));
    samples.base += Duration::from_secs(301);
    samples.publish(11, false, &publish);
    assert!(samples.publish(31, true, &publish).is_some());
    cx.run_until_parked();
    wait();
    assert_eq!(
        sim.sent().len(),
        2,
        "one new event reaches both opted-in recipients"
    );
    assert_eq!(session.diagnosis().unwrap().summaries.len(), 1);
    assert!(summaries_path.exists());
    click_setting(cx, window, "record-spikes");
    assert!(session.diagnosis().unwrap().summaries.is_empty());
    wait();
    assert!(!summaries_path.exists());

    cx.executor().advance_clock(Duration::from_secs(901));
    cx.update(|cx| MonitorSession::notification_clicked(*alert, cx));
    drive(cx, window, |window, _| {
        assert!(window.find("alert-history-expired").visible())
    });
    cx.update(|cx| MonitorSession::notification_clicked(NotificationId(1), cx));
    drive(cx, window, |window, _| {
        assert_eq!(window.find("view-title").label(), Some("RAM"));
        assert!(window.find("alert-history-expired").visible());
    });
    sim.set_authorization(Authorization::Denied);
    samples.base += Duration::from_secs(901);
    samples.publish(11, false, &publish);
    assert!(samples.publish(31, true, &publish).is_some());
    cx.run_until_parked();
    assert_eq!(
        sim.sent().len(),
        2,
        "a new event after cooldown must recheck the OS permission before sending"
    );
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    drive(cx, window, |window, _| {
        let status = window.find("alert-status");
        let label = status.label().unwrap();
        assert!(label.contains("알림 권한이 없습니다."));
        assert!(label.contains("시스템 설정 → 알림"));
    });
    assert_eq!(
        sim.prompts(),
        2,
        "reopening settings after revocation must only query"
    );
    assert_eq!(sim.sent().len(), 2);
    cx.update(MonitorSession::request_quit);
    let reopened = DiagnosisStore::start(dir, now, || {}).unwrap();
    let saved = reopened.snapshot().unwrap();
    assert!(!saved.preferences.record_spikes && saved.summaries.is_empty());
    assert!(
        !path.exists(),
        "diagnosis controls must not save the interval"
    );
    reopened.shutdown().unwrap();
}
