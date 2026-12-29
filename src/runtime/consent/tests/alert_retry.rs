use super::{UTC, click_setting, drive, next_write};
use crate::{
    IntervalConfig, initialize,
    live::{LiveFeed, LiveSession},
    preferences::diagnosis::{AlertOptOut, StoreStatus},
    runtime::{
        ConsentBootstrap, MonitorSession, consent::Simulated, diagnosis::Prepared,
        resident_tests::FakeMenu,
    },
    start_monitor,
    tests::IntervalSandbox,
};
use gpui_kit::{
    AnyWindowHandle, AppContext, TestAppContext, Window, px, size, test::TestWindowExt,
};
use mactivity::mac_status::NotificationAuthorization;
use std::{fs, path::Path, sync::mpsc, time::SystemTime};

struct Setup {
    window: AnyWindowHandle,
    session: LiveSession,
    receipts: mpsc::Receiver<()>,
    pause_next: mpsc::SyncSender<mpsc::Receiver<()>>,
}

impl Setup {
    fn fail_alert_disable(&self, cx: &mut TestAppContext, fault: &Path) -> mpsc::SyncSender<()> {
        fs::create_dir(fault).unwrap();
        let (release_writer, resume) = mpsc::sync_channel(0);
        self.pause_next.send(resume).unwrap();
        click_setting(cx, self.window, "notify-sustained");
        next_write(cx, &self.receipts);
        release_writer
    }
}

fn start(cx: &mut TestAppContext, path: &Path) -> Setup {
    cx.executor().allow_parking();
    let dir = path.parent().unwrap();
    let (changed, receipts) = mpsc::channel();
    let (pause_next, pauses) = mpsc::sync_channel::<mpsc::Receiver<()>>(1);
    let prepared = Prepared::open_with(
        dir,
        || SystemTime::UNIX_EPOCH + UTC,
        move || {
            // Take the gate before reporting completion so it belongs to this write.
            let pause = pauses.try_recv();
            changed.send(()).unwrap();
            if let Ok(resume) = pause {
                // No store lock is held here. Dropping the sender (also on unwind)
                // lets the writer take its next job.
                assert_eq!(resume.recv(), Err(mpsc::RecvError));
            }
        },
    )
    .unwrap();
    let (feed, _publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let sim = Simulated::default();
    sim.set_authorization(NotificationAuthorization::Authorized);
    let window = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        cx.set_global(ConsentBootstrap::testing(sim));
        let config = IntervalConfig::load_opened(Ok((path.to_owned(), prepared)));
        assert!(start_monitor(cx, Some(config), |_| Ok(feed)));
        cx.global_mut::<MonitorSession>().resident.menu.fake = Some(FakeMenu::default());
        cx.windows()[0]
    });
    cx.run_until_parked();
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    drive(cx, window, |window, cx| window.press("cmd-,", cx));

    for setting in ["record-spikes", "notify-sustained"] {
        click_setting(cx, window, setting);
        next_write(cx, &receipts);
    }
    let enabled = session.diagnosis().unwrap();
    assert!(enabled.preferences.notify && enabled.recording.is_some());
    Setup {
        window,
        session,
        receipts,
        pause_next,
    }
}

fn visible_notice(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .filter(|status| status.visible())
        .and_then(|status| status.label().map(str::to_owned))
}

fn reports_stopped_recording(text: &str) -> bool {
    text.contains("기록")
        && ["중지", "중단", "멈", "정지", "꺼짐"]
            .iter()
            .any(|&word| text.contains(word))
}

#[gpui_kit::test]
fn recovery17_alert_retry_in_progress(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let fault = path.parent().unwrap().join(".diagnosis-v1.tmp");
    let setup = start(cx, &path);
    let release_writer = setup.fail_alert_disable(cx, &fault);
    let Setup {
        window, session, ..
    } = setup;
    let failed = session.diagnosis();
    let retry_visible = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find("retry-alert-disable")
            .is_some_and(|retry| retry.visible())
    });

    fs::remove_dir(fault).unwrap();
    if matches!(retry_visible, Ok(true)) {
        click_setting(cx, window, "retry-alert-disable");
    }
    let active = session.diagnosis();
    let frame = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        (
            visible_notice(window, "alert-status"),
            window.try_find("retry-alert-disable").is_some(),
            visible_notice(window, "record-status"),
        )
    });
    drop(release_writer);
    cx.update(MonitorSession::request_quit);

    let failed = failed.unwrap();
    assert!(
        matches!(failed.alert_opt_out, AlertOptOut::Failed { .. })
            && !failed.preferences.notify
            && failed.preferences.record_spikes
            && failed.recording.is_none(),
        "failed alert off must disarm recording without revoking recording consent: {failed:?}"
    );
    assert!(retry_visible.unwrap(), "failed alert off must offer retry");
    let active = active.unwrap();
    assert!(
        matches!(active.alert_opt_out, AlertOptOut::Saving(_)) && active.recording.is_none(),
        "the settings frame must be observed while alert off is still saving: {active:?}"
    );
    let (alert, retry_present, record) = frame.unwrap();
    assert!(
        alert
            .as_deref()
            .is_some_and(|text| text.contains("저장하고 있습니다.")),
        "settings must show that alert off is saving: {alert:?}"
    );
    assert!(!retry_present, "active retry must hide the retry button");
    assert!(
        record.as_deref().is_some_and(reports_stopped_recording),
        "settings must still show that recording is stopped: {record:?}"
    );
    assert!(
        record
            .as_deref()
            .is_some_and(|text| !text.contains("다시 저장") && !text.contains("다시 시도")),
        "active retry must not ask to retry again: {record:?}"
    );
}

#[gpui_kit::test]
fn recovery18_retry_cancelled(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let fault = path.parent().unwrap().join(".diagnosis-v1.tmp");
    let setup = start(cx, &path);
    let release_writer = setup.fail_alert_disable(cx, &fault);
    let Setup {
        window,
        session,
        receipts,
        ..
    } = setup;
    let failed = session.diagnosis();
    click_setting(cx, window, "retry-alert-disable");
    let retrying = session.diagnosis();
    // Queue ON while the worker is still parked after the first OFF failure.
    click_setting(cx, window, "notify-sustained");
    let cancelled = session.diagnosis();
    let saving_frame = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let notify = window.find("notify-sustained").checked();
        let record = window.find("record-spikes").checked();
        (notify, record, visible_notice(window, "record-status"))
    });
    drop(release_writer);

    next_write(cx, &receipts);
    let settled = session.diagnosis();
    let frame = cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        (
            window.find("notify-sustained").checked(),
            window.find("record-spikes").checked(),
            window.try_find("retry-alert-disable").is_some(),
            visible_notice(window, "record-status"),
        )
    });
    // The completion receipt only signals settlement; the drained store
    // returns the write failure even though the saved alert bit was already ON.
    let shutdown = session.finish_store();
    cx.update(MonitorSession::request_quit);

    let failed = failed.unwrap();
    let AlertOptOut::Failed { error, .. } = &failed.alert_opt_out else {
        panic!("the initial OFF write must fail: {failed:?}");
    };
    assert!(
        !failed.preferences.notify
            && failed.preferences.record_spikes
            && failed.recording.is_none(),
        "the initial OFF failure must stop recording without revoking consent: {failed:?}"
    );
    let retrying = retrying.unwrap();
    assert!(
        !retrying.preferences.notify && matches!(retrying.alert_opt_out, AlertOptOut::Saving(_)),
        "retry must be queued before alert ON: {retrying:?}"
    );
    let cancelled = cancelled.unwrap();
    assert!(
        cancelled.preferences.notify && matches!(cancelled.alert_opt_out, AlertOptOut::Ready),
        "alert ON must cancel the queued OFF retry before releasing the writer: {cancelled:?}"
    );
    assert_eq!(
        shutdown
            .expect_err("the second settings write must fail")
            .kind(),
        error.kind()
    );
    let settled = settled.unwrap();
    assert!(
        settled.preferences.notify
            && settled.preferences.record_spikes
            && !matches!(settled.status, StoreStatus::Saving),
        "the failed write must settle without undoing alert ON or recording consent: {settled:?}"
    );
    let (notify, record, retry_present, notice) = frame.unwrap();
    assert_eq!((notify, record), (Some(true), Some(true)));
    assert!(
        !retry_present
            && !notice.as_deref().is_some_and(|text| {
                text.contains("알림 끄기")
                    && (text.contains("다시 저장") || text.contains("다시 시도"))
            }),
        "settings must not offer to retry cancelled alert OFF: {notice:?}"
    );
    assert!(
        settled.recording.is_some() || notice.as_deref().is_some_and(reports_stopped_recording),
        "stopped recording must not appear active after cancelling alert OFF: {settled:?}, {notice:?}"
    );

    assert!(cancelled.recording.is_none(), "{cancelled:?}");
    assert!(matches!(cancelled.status, StoreStatus::Saving));
    let (notify, record, saving_notice) = saving_frame.unwrap();
    assert_eq!((notify, record), (Some(true), Some(true)));
    assert!(
        saving_notice.as_deref().is_some_and(
            |text| reports_stopped_recording(text) && text.contains("저장하고 있습니다.")
        ),
        "recording must show stopped while saving: {saving_notice:?}"
    );
}
