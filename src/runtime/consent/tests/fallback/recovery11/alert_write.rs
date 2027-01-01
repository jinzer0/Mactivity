use super::{
    ErrorKind, IntervalSandbox, MonitorSession, RETAINED_MEASUREMENTS, Setup, StoreFailure,
    StoreStatus, drive, fs, record_status, reports_access_failure, restored_panels, seed_recording,
    start, with_unreadable_file,
};
use crate::preferences::diagnosis::AlertOptOut;
use crate::runtime::consent_tests::failure::{click_setting, next_write};
use gpui_kit::{TestAppContext, px, size, test::TestWindowExt};

#[gpui_kit::test]
fn recovery13_alert_write_after_recovery(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    seed_recording(dir, &RETAINED_MEASUREMENTS);
    let Setup {
        window,
        session,
        receipts,
        ..
    } = with_unreadable_file(&dir.join("spikes-v1"), || start(cx, &path));
    let initial = session.diagnosis().unwrap();
    assert!(initial.settings_loaded && initial.preferences.record_spikes);
    assert!(matches!(
        initial.status,
        StoreStatus::Failed(StoreFailure::Access(error))
            if error.kind() == ErrorKind::PermissionDenied
    ));

    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    session.wake();
    next_write(cx, &receipts);
    let recovered = restored_panels(cx, window);
    for ((resource, rows, status), (expected_resource, expected_reading)) in
        recovered.iter().zip([("CPU", "90%"), ("RAM", "7.5 GB")])
    {
        assert_eq!(resource.as_deref(), Some(expected_resource));
        assert!(
            matches!(rows.as_slice(), [reading] if reading.ends_with(expected_reading))
                && !status.as_deref().is_some_and(reports_access_failure),
            "{expected_resource} must recover its original reading before the alert write: {rows:?}, {status:?}"
        );
    }

    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);
    let enabled = session.diagnosis().unwrap();
    assert!(enabled.preferences.notify && !enabled.notify_save_failed);
    assert!(enabled.recording.is_none());

    let settings_path = dir.join("diagnosis-v1");
    let committed = fs::read(&settings_path).unwrap();
    fs::create_dir(dir.join(".diagnosis-v1.tmp")).unwrap();
    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);

    let failed = session.diagnosis().unwrap();
    assert!(matches!(
        failed.alert_opt_out,
        AlertOptOut::Failed {
            restart_risk: true,
            ..
        }
    ));
    assert!(!failed.preferences.notify && failed.preferences.record_spikes);
    assert!(failed.recording.is_none(), "recording must stay stopped");
    assert_eq!(fs::read(&settings_path).unwrap(), committed);
    drive(cx, window, |window, _| {
        assert_eq!(window.find("notify-sustained").checked(), Some(false));
        assert_eq!(window.find("record-spikes").checked(), Some(true));
        let alert = window.find("alert-status");
        assert!(
            alert.visible()
                && alert
                    .label()
                    .is_some_and(|text| text.contains("저장하지 못했습니다."))
        );
        assert!(window.find("retry-alert-disable").visible());
    });
    let settings = record_status(cx, window);
    let panels = restored_panels(cx, window);
    cx.update(MonitorSession::request_quit);

    for ((resource, rows, _), (original_resource, original_rows, _)) in
        panels.iter().zip(&recovered)
    {
        assert_eq!((resource, rows), (original_resource, original_rows));
    }
    assert!(
        panels
            .iter()
            .all(|(_, _, status)| !status.as_deref().is_some_and(reports_access_failure))
            && settings
                .as_deref()
                .is_some_and(|status| !reports_access_failure(status)),
        "alert write failure must not undo summary access: panels={panels:?}, settings={settings:?}"
    );
}

#[gpui_kit::test]
fn recovery14_enable_after_recovery(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    seed_recording(dir, &RETAINED_MEASUREMENTS);
    let settings_path = dir.join("diagnosis-v1");
    let committed = fs::read(&settings_path).unwrap();
    let Setup {
        window,
        session,
        receipts,
        ..
    } = with_unreadable_file(&dir.join("spikes-v1"), || start(cx, &path));
    let initial = session.diagnosis().unwrap();
    assert!(initial.settings_loaded && initial.preferences.record_spikes);
    assert!(!initial.preferences.notify && initial.recording.is_none());
    assert!(matches!(
        initial.status,
        StoreStatus::Failed(StoreFailure::Access(error))
            if error.kind() == ErrorKind::PermissionDenied
    ));

    let reports_summary_failure =
        |text: &str| reports_access_failure(text) || text.contains("저장 실패");
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    session.wake();
    next_write(cx, &receipts);
    assert!(session.diagnosis().unwrap().recording.is_none());
    let recovered_settings = record_status(cx, window);
    assert!(
        recovered_settings.as_deref().is_some_and(|status| {
            status.contains("기록이 중지되었습니다.") && !reports_summary_failure(status)
        }),
        "recording must stay stopped after recovery: {recovered_settings:?}"
    );
    let recovered = restored_panels(cx, window);
    for ((resource, rows, status), (expected_resource, expected_reading)) in
        recovered.iter().zip([("CPU", "90%"), ("RAM", "7.5 GB")])
    {
        assert_eq!(resource.as_deref(), Some(expected_resource));
        assert!(
            matches!(rows.as_slice(), [reading] if reading.ends_with(expected_reading))
                && !status.as_deref().is_some_and(reports_summary_failure),
            "{expected_resource} must recover its original reading before enabling alerts: {rows:?}, {status:?}"
        );
    }

    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    drive(cx, window, |window, _| {
        assert_eq!(window.find("notify-sustained").checked(), Some(false));
        assert_eq!(window.find("record-spikes").checked(), Some(true));
    });
    fs::create_dir(dir.join(".diagnosis-v1.tmp")).unwrap();
    click_setting(cx, window, "notify-sustained");
    next_write(cx, &receipts);

    let failed = session.diagnosis().unwrap();
    assert!(
        failed.notify_save_failed,
        "notification enable must fail to save"
    );
    assert!(failed.preferences.record_spikes && failed.recording.is_none());
    assert_eq!(fs::read(&settings_path).unwrap(), committed);
    drive(cx, window, |window, _| {
        let alert = window.find("alert-status");
        assert!(
            alert.visible()
                && alert
                    .label()
                    .is_some_and(|text| text.contains("저장하지 못했습니다."))
        );
        assert_eq!(window.find("record-spikes").checked(), Some(true));
    });
    let settings = record_status(cx, window);
    let panels = restored_panels(cx, window);
    cx.update(MonitorSession::request_quit);

    for ((resource, rows, _), (original_resource, original_rows, _)) in
        panels.iter().zip(&recovered)
    {
        assert_eq!((resource, rows), (original_resource, original_rows));
    }
    assert!(
        panels
            .iter()
            .all(|(_, _, status)| !status.as_deref().is_some_and(reports_summary_failure))
            && settings.as_deref().is_some_and(|status| {
                status.contains("기록이 중지되었습니다.") && !reports_summary_failure(status)
            }),
        "alert enable failure must not report summary failure: panels={panels:?}, settings={settings:?}"
    );
}
