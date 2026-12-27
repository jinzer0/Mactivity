use super::{Setup, WAIT, click_setting, drive, next_write, start};
use crate::{runtime::MonitorSession, tests::IntervalSandbox};
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

struct RestorePermissions<'a>(&'a Path, fs::Permissions);

impl Drop for RestorePermissions<'_> {
    fn drop(&mut self) {
        if let Err(error) = fs::set_permissions(self.0, self.1.clone()) {
            eprintln!("restore consent sandbox permissions: {error}");
        }
    }
}

#[gpui_kit::test]
fn recovery8_off_restart_warning(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let settings = dir.join("diagnosis-v1");
    let Setup {
        window,
        session,
        receipts,
        ..
    } = start(cx, &path);
    cx.simulate_window_resize(window, size(px(1100.), px(1100.)));
    drive(cx, window, |window, cx| window.press("cmd-,", cx));
    click_setting(cx, window, "record-spikes");
    next_write(cx, &receipts);
    assert!(session.diagnosis().unwrap().recording.is_some());
    drive(cx, window, |window, _| {
        assert_eq!(window.find("record-spikes").checked(), Some(true));
    });
    let enabled_settings = fs::read(&settings).unwrap();

    // Deny both staging a replacement and removing the saved opt-in.
    let receipt = {
        let _restore = RestorePermissions(dir, fs::metadata(dir).unwrap().permissions());
        fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
        click_setting(cx, window, "record-spikes");
        receipts.recv_timeout(WAIT)
    };
    receipt.expect("recording opt-out writer completion");
    cx.run_until_parked();

    let (settings_open, checked, warning) = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let settings_open = window.find("interval-settings").visible();
            let checked = window.find("record-spikes").checked();
            let warning = window
                .try_find("record-status")
                .filter(|status| status.visible())
                .and_then(|status| status.label().map(str::to_owned));
            (settings_open, checked, warning)
        })
        .unwrap();
    let disarmed = session.diagnosis().unwrap().recording.is_none();
    let saved_settings = fs::read(&settings).unwrap();
    cx.update(MonitorSession::request_quit);

    assert_eq!(
        saved_settings, enabled_settings,
        "saved opt-in was replaced"
    );
    assert!(settings_open, "settings must remain open");
    assert_eq!(checked, Some(false), "recording switch must turn off");
    assert!(disarmed, "recording must stop in the current session");
    assert!(
        warning.as_deref().is_some_and(|text| {
            (text.contains("재실행") || text.contains("다시 열"))
                && (text.contains("켜") || text.contains("재개"))
        }),
        "failed off must disclose restart"
    );
}
