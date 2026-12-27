use super::{
    RETAINED_MEASUREMENTS, Setup, WAIT, drive, seed_recording, spike_summary_statuses, start,
    with_unreadable_file,
};
use crate::{
    preferences::diagnosis::{StoreFailure, StoreStatus},
    runtime::MonitorSession,
    tests::IntervalSandbox,
};
use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext, px, size, test::TestWindowExt};
use std::{fs, io::ErrorKind, os::unix::fs::PermissionsExt, path::Path};

#[path = "recovery11/alert_write.rs"]
mod alert_write;

fn record_status(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find("record-status")
            .filter(|status| status.visible())
            .and_then(|status| status.label().map(str::to_owned))
    })
    .unwrap()
}

fn reports_access_failure(text: &str) -> bool {
    text.contains("실패")
        && ["접근", "읽기", "조회"]
            .iter()
            .any(|&word| text.contains(word))
}

type PanelStatuses = [(&'static str, Option<String>); 2];
type SummaryPanel = (Option<String>, Vec<String>, Option<String>);

fn open_recovery_views(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
) -> (PanelStatuses, Option<String>) {
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    let panels = spike_summary_statuses(cx, window);
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    (panels, record_status(cx, window))
}

fn restored_panels(cx: &mut TestAppContext, window: AnyWindowHandle) -> [SummaryPanel; 2] {
    cx.update_window(window, |_, window, cx| {
        window.press("escape", cx);
        ["cmd-2", "cmd-4"].map(|shortcut| {
            window.press(shortcut, cx);
            let resource = window.find("view-title").label().map(str::to_owned);
            window.click("spike-summaries", cx);
            let rows: Vec<_> = window
                .find_all("spike-reading")
                .into_iter()
                .filter(|row| row.visible())
                .filter_map(|row| row.label().map(str::to_owned))
                .collect();
            let status = window
                .try_find("spike-summary-status")
                .filter(|status| status.visible())
                .and_then(|status| status.label().map(str::to_owned));
            (resource, rows, status)
        })
    })
    .unwrap()
}

#[gpui_kit::test]
fn recovery11_summary_access_restored(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    seed_recording(dir, &RETAINED_MEASUREMENTS);
    let unreadable = with_unreadable_file(&dir.join("spikes-v1"), || {
        let setup = start(cx, &path);
        let initial = setup.session.diagnosis();
        let (panels, settings) = open_recovery_views(cx, setup.window);
        (setup, initial, panels, settings)
    });
    let (
        Setup {
            window,
            session,
            receipts,
            ..
        },
        initial,
        initial_panels,
        initial_settings,
    ) = unreadable;

    session.wake();
    let completion = receipts.recv_timeout(WAIT);
    cx.run_until_parked();
    let restored = session.diagnosis();
    // Settings stayed open across the writer notification; do not refresh by reopening.
    let settings = record_status(cx, window);
    let panels = restored_panels(cx, window);
    cx.update(MonitorSession::request_quit);

    let initial = initial.unwrap();
    assert!(initial.settings_loaded && initial.preferences.record_spikes);
    assert!(initial.recording.is_none());
    assert!(matches!(
        initial.status,
        StoreStatus::Failed(StoreFailure::Access(error))
            if error.kind() == ErrorKind::PermissionDenied
    ));
    assert!(
        initial_settings
            .as_deref()
            .is_some_and(reports_access_failure)
            && initial_panels
                .iter()
                .all(|(_, status)| status.as_deref().is_some_and(reports_access_failure)),
        "expected an initial access failure in settings and both panels: {initial_settings:?}, {initial_panels:?}"
    );

    completion.expect("summary reload did not notify the session writer's observers");
    let restored = restored.unwrap();
    assert!(
        restored.preferences.record_spikes && restored.recording.is_none(),
        "restoring summary access must preserve saved consent without resuming recording"
    );
    for ((resource, rows, _), (expected_resource, expected_reading)) in
        panels.iter().zip([("CPU", "90%"), ("RAM", "8000 MB")])
    {
        assert_eq!(resource.as_deref(), Some(expected_resource));
        assert!(
            matches!(rows.as_slice(), [reading] if reading.ends_with(expected_reading)),
            "{expected_resource} must show its retained reading: {rows:?}"
        );
    }
    assert!(
        panels
            .iter()
            .all(|(_, _, status)| !status.as_deref().is_some_and(reports_access_failure))
            && !settings.as_deref().is_some_and(reports_access_failure),
        "restored rows must not report access failure: panels={panels:?}, settings={settings:?}"
    );
    assert!(
        settings.as_deref().is_some_and(|text| {
            text.contains("기록")
                && ["중지", "중단", "멈", "정지", "꺼짐"]
                    .iter()
                    .any(|&word| text.contains(word))
        }),
        "settings must make clear that recording is still stopped: {settings:?}"
    );
}

struct RestorePermissions<'a>(&'a Path, fs::Permissions);

impl Drop for RestorePermissions<'_> {
    fn drop(&mut self) {
        if let Err(error) = fs::set_permissions(self.0, self.1.clone()) {
            eprintln!("restore consent sandbox permissions: {error}");
        }
    }
}

#[gpui_kit::test]
fn recovery12_staging_access_restored(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    seed_recording(dir, &RETAINED_MEASUREMENTS);
    let settings_path = dir.join("diagnosis-v1");
    let committed = fs::read(&settings_path).unwrap();
    let staging = [dir.join(".spikes-v1.tmp"), dir.join(".diagnosis-v1.tmp")];
    fs::copy(dir.join("spikes-v1"), &staging[0]).unwrap();
    fs::copy(&settings_path, &staging[1]).unwrap();

    let (
        Setup {
            window,
            session,
            receipts,
            ..
        },
        preferences,
    ) = {
        let _restore = RestorePermissions(dir, fs::metadata(dir).unwrap().permissions());
        fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
        let setup = start(cx, &path);
        let initial = setup.session.diagnosis().unwrap();
        assert!(initial.settings_loaded && initial.preferences.record_spikes);
        assert!(initial.recording.is_none());
        assert!(matches!(
            initial.status,
            StoreStatus::Failed(StoreFailure::Access(error))
                if error.kind() == ErrorKind::PermissionDenied
        ));
        let (panels, settings) = open_recovery_views(cx, setup.window);
        assert!(
            settings.as_deref().is_some_and(reports_access_failure)
                && panels
                    .iter()
                    .all(|(_, status)| status.as_deref().is_some_and(reports_access_failure)),
            "blocked staging cleanup must report access failure at startup: panels={panels:?}, settings={settings:?}"
        );
        assert_eq!(fs::read(&settings_path).unwrap(), committed);
        (setup, initial.preferences)
    };

    session.wake();
    receipts
        .recv_timeout(WAIT)
        .expect("staging recovery did not notify the session writer's observers");
    cx.run_until_parked();
    let restored = session.diagnosis().unwrap();
    assert!(restored.settings_loaded && restored.recording.is_none());
    assert_eq!(restored.preferences, preferences);
    assert_eq!(fs::read(&settings_path).unwrap(), committed);

    let settings = record_status(cx, window);
    let panels = restored_panels(cx, window);
    for ((resource, rows, _), (expected_resource, expected_reading)) in
        panels.iter().zip([("CPU", "90%"), ("RAM", "8000 MB")])
    {
        assert_eq!(resource.as_deref(), Some(expected_resource));
        assert!(
            matches!(rows.as_slice(), [reading] if reading.ends_with(expected_reading)),
            "{expected_resource} must show its retained reading: {rows:?}"
        );
    }
    // Quit or another launch must not get credit for removing the stale files.
    let staging_state = staging.each_ref().map(fs::symlink_metadata);
    assert!(
        staging_state
            .iter()
            .all(|state| matches!(state, Err(error) if error.kind() == ErrorKind::NotFound))
            && panels
                .iter()
                .all(|(_, _, status)| !status.as_deref().is_some_and(reports_access_failure))
            && settings
                .as_deref()
                .is_some_and(|status| !reports_access_failure(status)),
        "staging cleanup must recover without stale access failure: staging={staging:?}, state={staging_state:?}, panels={panels:?}, settings={settings:?}"
    );
    cx.update(MonitorSession::request_quit);
}
