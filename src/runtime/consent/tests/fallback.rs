use super::{Setup, UTC, WAIT, click_setting, drive, next_write, start};
use crate::{
    live::LiveSession,
    preferences::diagnosis::{
        DiagnosisPreferences, DiagnosisStore, SpikeMeasurement, SpikeReading, SpikeSummary,
        SpikeValue,
    },
    runtime::MonitorSession,
    tests::IntervalSandbox,
};
use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext, px, size, test::TestWindowExt};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, SystemTime},
};

#[path = "fallback/recovery11.rs"]
mod recovery11;
#[path = "fallback/recovery15.rs"]
mod recovery15;

const RETAINED_MEASUREMENTS: [SpikeMeasurement; 2] = [
    SpikeMeasurement::Measured(SpikeValue::CpuPercent(90.)),
    SpikeMeasurement::Measured(SpikeValue::RamBytes(8_000_000_000)),
];

fn seed_recording(dir: &Path, measurements: &[SpikeMeasurement]) {
    let now = SystemTime::UNIX_EPOCH + UTC;
    let (changed, saved) = mpsc::channel();
    let store = DiagnosisStore::start(dir, move || now, move || changed.send(()).unwrap()).unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..DiagnosisPreferences::default()
        })
        .unwrap();
    saved.recv_timeout(WAIT).expect("recording consent saved");
    let recording = store.snapshot().unwrap().recording.unwrap();
    for &measurement in measurements {
        let reading = SpikeReading {
            first_at: now,
            measurement,
            sustained_seconds: 30,
        };
        let summary = SpikeSummary::new(reading, &[]).unwrap();
        assert!(store.append(&recording, summary).unwrap());
    }
    store.shutdown().unwrap();
}

fn with_unreadable_file<T>(unreadable: &Path, run: impl FnOnce() -> T) -> T {
    let mode = fs::metadata(unreadable).unwrap().permissions();
    fs::set_permissions(unreadable, fs::Permissions::from_mode(0o200)).unwrap();
    let result = run();
    fs::set_permissions(unreadable, mode).unwrap();
    result
}

fn start_with_unreadable_file(
    cx: &mut TestAppContext,
    path: &Path,
    unreadable: &Path,
) -> (AnyWindowHandle, LiveSession) {
    let setup = with_unreadable_file(unreadable, || start(cx, path));
    cx.simulate_window_resize(setup.window, size(px(1100.), px(1100.)));
    (setup.window, setup.session)
}

fn start_with_unreadable_settings(
    cx: &mut TestAppContext,
    sandbox: &IntervalSandbox,
    measurements: &[SpikeMeasurement],
) -> (AnyWindowHandle, PathBuf, Vec<u8>) {
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    seed_recording(dir, measurements);
    let settings = dir.join("diagnosis-v1");
    let before = fs::read(&settings).unwrap();
    let (window, _) = start_with_unreadable_file(cx, &path, &settings);
    (window, settings, before)
}

#[gpui_kit::test]
fn unreadable_settings_require_reopening_instead_of_retry(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let (window, settings, before) = start_with_unreadable_settings(cx, &sandbox, &[]);
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    drive(cx, window, |window, _| {
        let clear = window.find("clear-spike-summaries");
        assert!(clear.visible());
        assert_eq!(
            clear.disabled(),
            Some(true),
            "clear cannot succeed until preferences are reloaded"
        );
        assert_eq!(window.find("record-spikes").disabled(), Some(true));
        assert_eq!(window.find("notify-sustained").disabled(), Some(true));
        let notice = window.find("record-status");
        assert!(notice.visible());
        assert!(
            notice
                .label()
                .is_some_and(|s| s.contains("앱을 다시 여세요."))
        );
    });
    cx.update(MonitorSession::request_quit);
    assert_eq!(fs::read(&settings).unwrap(), before);
}

fn spike_summary_statuses(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
) -> [(&'static str, Option<String>); 2] {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        [("cmd-2", "CPU"), ("cmd-4", "RAM")].map(|(shortcut, resource)| {
            window.press(shortcut, cx);
            assert_eq!(window.find("view-title").label(), Some(resource));
            window.click("spike-summaries", cx);
            let status = window.find("spike-summary-status");
            assert!(status.visible(), "{resource}");
            assert!(window.find_all("spike-reading").is_empty(), "{resource}");
            (resource, status.label().map(str::to_owned))
        })
    })
    .unwrap()
}

#[gpui_kit::test]
fn recovery7_unreadable_settings_spike_status(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let (window, settings, before) =
        start_with_unreadable_settings(cx, &sandbox, &RETAINED_MEASUREMENTS);
    let statuses = spike_summary_statuses(cx, window);
    cx.update(MonitorSession::request_quit);
    assert_eq!(fs::read(&settings).unwrap(), before);
    assert!(
        statuses.iter().all(|(_, label)| label
            .as_deref()
            .is_some_and(|text| text.contains("앱을 다시 여세요.") && !text.contains("저장 실패"))),
        "summary must distinguish unreadable settings: {statuses:?}"
    );
}

#[gpui_kit::test]
fn recovery8_unreadable_summary_status(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    seed_recording(dir, &RETAINED_MEASUREMENTS);
    let (window, session) = start_with_unreadable_file(cx, &path, &dir.join("spikes-v1"));
    let snapshot = session.diagnosis().unwrap();
    assert!(snapshot.settings_loaded && snapshot.preferences.record_spikes);
    assert!(snapshot.recording.is_none());

    let mut settings = None;
    drive(cx, window, |window, cx| {
        window.press("cmd-,", cx);
        let status = window.find("record-status");
        assert!(status.visible());
        settings = status.label().map(str::to_owned);
        window.press("escape", cx);
    });
    let [cpu, ram] = spike_summary_statuses(cx, window);
    let statuses = [("settings", settings), cpu, ram];

    cx.update(MonitorSession::request_quit);
    assert!(
        statuses
            .iter()
            .all(|(_, label)| label.as_deref().is_some_and(|text| {
                (text.contains("읽") || text.contains("접근"))
                    && !text.contains("쓰기 권한")
                    && !text.contains("저장 실패")
            })),
        "summary read must not report write failure: {statuses:?}"
    );
}

#[gpui_kit::test]
fn recovery3_opt_out_reports_lost_fields(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let settings = dir.join("diagnosis-v1");
    let summaries = dir.join("spikes-v1");
    let fault = dir.join(".diagnosis-v1.tmp");
    let Setup {
        window,
        session,
        mut samples,
        publish,
        receipts,
        ..
    } = start(cx, &path);
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    for setting in ["menu-bar-visible", "notify-sustained", "record-spikes"] {
        click_setting(cx, window, setting);
        next_write(cx, &receipts);
    }
    assert!(samples.publish(31, true, &publish).is_some());
    next_write(cx, &receipts);
    assert_eq!(session.diagnosis().unwrap().summaries.len(), 1);
    assert!(settings.is_file() && summaries.is_file());
    drive(cx, window, |window, _| {
        for setting in ["menu-bar-visible", "notify-sustained", "record-spikes"] {
            assert_eq!(window.find(setting).checked(), Some(true), "{setting}");
        }
        assert!(window.try_find("menu-bar-save-error").is_none());
        assert!(window.try_find("alert-status").is_none());
        assert!(window.try_find("record-status").is_none());
    });

    fs::create_dir(&fault).unwrap();
    click_setting(cx, window, "record-spikes");
    next_write(cx, &receipts);
    assert!(
        !settings.try_exists().unwrap(),
        "fallback must remove stale consent"
    );
    assert!(
        !summaries.try_exists().unwrap(),
        "fallback must erase stored summaries"
    );
    let snapshot = session.diagnosis().unwrap();
    assert!(snapshot.recording.is_none() && snapshot.summaries.is_empty());
    drive(cx, window, |window, _| {
        for setting in ["menu-bar-visible", "notify-sustained"] {
            let control = window.find(setting);
            assert!(control.visible(), "{setting} must remain visible");
            assert_eq!(control.checked(), Some(true), "{setting} must stay on");
        }
        assert_eq!(window.find("record-spikes").checked(), Some(false));
        assert!(window.find("record-status").visible());
        assert!(
            window
                .try_find("menu-bar-save-error")
                .is_some_and(|status| status.visible()),
            "menu-bar-save-error must be visible after recording opt-out deletes the saved settings"
        );
        assert!(
            window.try_find("alert-status").is_some_and(|status| {
                status.visible()
                    && status
                        .label()
                        .is_some_and(|label| label.contains("저장하지 못했습니다."))
            }),
            "alert-status must report the lost notification setting"
        );
    });

    fs::remove_dir(fault).unwrap();
    samples.publish(11, false, &publish);
    assert!(samples.publish(31, true, &publish).is_some());
    cx.run_until_parked();
    assert!(session.diagnosis().unwrap().summaries.is_empty());
    cx.update(MonitorSession::request_quit);
    assert!(
        !settings.try_exists().unwrap(),
        "quit must leave settings absent"
    );
    assert!(
        !summaries.try_exists().unwrap(),
        "a later spike must not recreate summaries"
    );

    let now = SystemTime::UNIX_EPOCH + UTC + Duration::from_secs(samples.next);
    let reopened = DiagnosisStore::start(dir, move || now, || {}).unwrap();
    let snapshot = reopened.snapshot().unwrap();
    reopened.shutdown().unwrap();
    assert_eq!(snapshot.preferences, DiagnosisPreferences::default());
    assert!(snapshot.recording.is_none() && snapshot.summaries.is_empty());
}
