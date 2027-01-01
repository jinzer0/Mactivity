use super::{Setup, UTC, WAIT, drive, fs, mpsc, next_write, start};
use crate::{
    preferences::diagnosis::{
        DiagnosisPreferences, DiagnosisStore, SpikeMeasurement, SpikeReading, SpikeSummary,
        SpikeValue, StoreFailure, StoreStatus,
    },
    runtime::MonitorSession,
    tests::IntervalSandbox,
};
use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext, px, size, test::TestWindowExt};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

fn seed_summaries(path: &Path, [older, younger]: [&SpikeSummary; 2]) -> Vec<u8> {
    let (older_at, younger_at) = (older.reading().first_at, younger.reading().first_at);
    let advanced = Arc::new(AtomicBool::new(false));
    let clock = Arc::clone(&advanced);
    let (changed, receipts) = mpsc::channel();
    let store = DiagnosisStore::start(
        path.parent().unwrap(),
        move || {
            if clock.load(Ordering::SeqCst) {
                younger_at
            } else {
                older_at
            }
        },
        move || changed.send(()).unwrap(),
    )
    .unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..DiagnosisPreferences::default()
        })
        .unwrap();
    receipts
        .recv_timeout(WAIT)
        .expect("recording consent saved");
    let recording = store.snapshot().unwrap().recording.unwrap();

    advanced.store(true, Ordering::SeqCst);
    assert!(store.append(&recording, younger.clone()).unwrap());
    receipts.recv_timeout(WAIT).expect("younger summary saved");
    let retained_file = fs::read(path).unwrap();
    assert!(store.append(&recording, older.clone()).unwrap());
    store.shutdown().unwrap();
    retained_file
}

struct Panel {
    rows: Vec<String>,
    status: Option<String>,
}

fn summary_panels(cx: &mut TestAppContext, window: AnyWindowHandle) -> [Panel; 2] {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        [("cmd-2", "CPU"), ("cmd-4", "RAM")].map(|(shortcut, resource)| {
            window.press(shortcut, cx);
            assert_eq!(window.find("view-title").label(), Some(resource));
            window.click("spike-summaries", cx);
            Panel {
                rows: window
                    .find_all("spike-reading")
                    .into_iter()
                    .filter(|row| row.visible())
                    .map(|row| row.label().expect("visible summary reading").to_owned())
                    .collect(),
                status: window
                    .try_find("spike-summary-status")
                    .filter(|status| status.visible())
                    .and_then(|status| status.label().map(str::to_owned)),
            }
        })
    })
    .unwrap()
}

fn settings_status(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("interval-settings").visible());
        assert_eq!(window.find("record-spikes").checked(), Some(true));
        window
            .try_find("record-status")
            .filter(|status| status.visible())
            .and_then(|status| status.label().map(str::to_owned))
    })
    .unwrap()
}

#[gpui_kit::test]
fn saved_summary_confirmation_expires_with_its_contents(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    super::seed_recording(path.parent().unwrap(), &super::RETAINED_MEASUREMENTS);
    let setup = start(cx, &path);
    let window = setup.window;
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    super::click_setting(cx, window, "clear-spike-summaries");
    drive(cx, window, |window, _| {
        assert!(window.find("confirm-clear-summaries").visible());
    });

    setup.samples.clock.store(24 * 3600, Ordering::SeqCst);
    setup.session.wake();
    next_write(cx, &setup.receipts);
    assert!(setup.session.diagnosis().unwrap().summaries.is_empty());
    drive(cx, window, |window, cx| {
        assert_eq!(window.find("clear-spike-summaries").disabled(), Some(true));
        assert_eq!(
            window.find("confirm-clear-summaries").disabled(),
            Some(true)
        );
        window.press("escape", cx);
        assert!(window.find("interval-settings").visible());
    });
    cx.update(MonitorSession::request_quit);
}

#[gpui_kit::test]
fn recovery15_expiry_cleanup_status(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let summaries = dir.join("spikes-v1");
    let fault = dir.join(".spikes-v1.tmp");
    let now = SystemTime::UNIX_EPOCH + UTC;
    let older = SpikeSummary::new(
        SpikeReading {
            first_at: now - Duration::from_secs(3600),
            measurement: SpikeMeasurement::Measured(SpikeValue::CpuPercent(90.)),
            sustained_seconds: 30,
        },
        &[],
    )
    .unwrap();
    let younger = SpikeSummary::new(
        SpikeReading {
            first_at: now,
            measurement: SpikeMeasurement::Measured(SpikeValue::RamBytes(8_000_000_000)),
            sustained_seconds: 30,
        },
        &[],
    )
    .unwrap();
    let retained_file = seed_summaries(&summaries, [&older, &younger]);
    let original_file = fs::read(&summaries).unwrap();
    assert_ne!(original_file, retained_file);

    let Setup {
        window,
        session,
        samples,
        receipts,
        ..
    } = start(cx, &path);
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    let initial = session.diagnosis().unwrap();
    assert!(initial.recording.is_some());
    assert_eq!(initial.summaries, [younger.clone(), older]);
    let [initial_cpu, initial_ram] = summary_panels(cx, window);
    assert!(matches!(initial_cpu.rows.as_slice(), [row] if row.ends_with("90%")));
    assert!(matches!(initial_ram.rows.as_slice(), [row] if row.ends_with("7.5 GB")));

    // Block retention cleanup only: both events are committed and no live samples are sent.
    fs::create_dir(&fault).unwrap();
    samples.clock.store(23 * 3600, Ordering::SeqCst);
    session.wake();
    next_write(cx, &receipts);
    let failed = session.diagnosis().unwrap();
    assert!(matches!(
        failed.status,
        StoreStatus::Failed(StoreFailure::Write(_))
    ));
    assert!(
        failed.recording.is_none(),
        "expiry write must stop recording"
    );
    assert_eq!(fs::read(&summaries).unwrap(), original_file);

    let [failed_cpu, failed_ram] = summary_panels(cx, window);
    assert!(
        failed_cpu.rows.is_empty(),
        "expired CPU summary must be hidden"
    );
    assert_eq!(failed_ram.rows, initial_ram.rows);
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    let failed_settings = settings_status(cx, window);
    drive(cx, window, |window, _| {
        assert_eq!(window.find("clear-spike-summaries").disabled(), Some(true));
    });
    let save_failed = |notice: Option<&str>| {
        notice.is_some_and(|text| {
            text.contains("저장 실패로") || text.contains("저장하지 못했습니다.")
        })
    };
    assert!(
        [
            failed_cpu.status.as_deref(),
            failed_ram.status.as_deref(),
            failed_settings.as_deref(),
        ]
        .into_iter()
        .all(save_failed),
        "blocked expiry cleanup must show a save failure in CPU, RAM and settings"
    );

    fs::remove_dir(fault).unwrap();
    session.wake();
    next_write(cx, &receipts);
    assert_eq!(
        fs::read(&summaries).unwrap(),
        retained_file,
        "retry must physically remove only the expired summary before quitting"
    );
    let recovered = session.diagnosis().unwrap();
    assert_eq!(
        recovered.summaries.as_slice(),
        std::slice::from_ref(&younger)
    );
    assert!(
        recovered.preferences.record_spikes && recovered.recording.is_none(),
        "successful expiry cleanup must preserve consent without restarting recording"
    );

    // Observe the writer's notification in settings without reopening them.
    let settings = settings_status(cx, window);
    drive(cx, window, |window, cx| window.press("escape", cx));
    let [cpu, ram] = summary_panels(cx, window);
    cx.update(MonitorSession::request_quit);
    assert!(cpu.rows.is_empty(), "expired CPU summary must stay hidden");
    assert_eq!(ram.rows, initial_ram.rows);
    assert!(
        ![
            cpu.status.as_deref(),
            ram.status.as_deref(),
            settings.as_deref()
        ]
        .into_iter()
        .any(save_failed),
        "successful expiry cleanup must clear stale failure: CPU={:?}, RAM={:?}, settings={settings:?}",
        cpu.status,
        ram.status
    );
    assert!(
        settings
            .as_deref()
            .is_some_and(|text| text.contains("기록이 중지되었습니다.")),
        "settings must still show that recording is stopped: {settings:?}"
    );
}
