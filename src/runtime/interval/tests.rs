use super::{MonitorSession, Persistence};
use crate::{
    IntervalConfig, IntervalPersistenceProbe, Launch, launch,
    launch_with_interval_persistence_probe, live::LiveFeed, start_monitor, tests::IntervalSandbox,
};
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
use mactivity::sampling::SampleInterval;
use std::{fs, sync::mpsc, time::Duration};

#[gpui_kit::test]
async fn reselected_interval_ignores_queued_failure_after_success(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    fs::create_dir(&path).unwrap();
    let (release, writer_gate) = mpsc::channel();
    let (write_attempts, attempts) = mpsc::channel();
    let handle = cx.update(|cx| {
        assert!(launch_with_interval_persistence_probe(
            cx,
            &path,
            |_| Ok(LiveFeed::manual().0),
            IntervalPersistenceProbe {
                writer_gate,
                write_attempts,
            },
        ));
        cx.windows()[0]
    });
    release.send(()).unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-,", cx);
        window.click("interval-300", cx);
    })
    .unwrap();
    // Don't yield to feedback yet. The serial writer reaching 500 proves the
    // first 300 failed against the directory and its reply is already queued.
    let next = || attempts.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(next(), 300);
    cx.update_window(handle, |_, window, cx| window.click("interval-500", cx))
        .unwrap();
    assert_eq!(next(), 500);
    fs::remove_dir(&path).unwrap();
    cx.update_window(handle, |_, window, cx| window.click("interval-300", cx))
        .unwrap();

    // Drain the disk writer before letting the last listener read its result.
    let mut store = cx
        .update(|cx| cx.global_mut::<MonitorSession>().persistence.take())
        .unwrap()
        .unwrap();
    let feedback = store.feedback.take().unwrap();
    store.finish().unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"300");
    feedback.await;
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("interval-300").selected(), Some(true));
        assert!(
            window.try_find("interval-save-error").is_none(),
            "the first 300 ms failure was displayed after the final 300 ms save succeeded"
        );
    })
    .unwrap();
    cx.update(|cx| cx.shutdown());
}

#[gpui_kit::test]
fn interval_writer_cannot_overwrite_a_replacement_directory(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let directory = sandbox.path();
    let path = directory.join("interval-ms");
    let mut config = IntervalConfig::load(Ok(path.clone()));
    let _owner = config.diagnosis.take().unwrap().unwrap();
    let mut store = Persistence::start(config).unwrap();
    fs::rename(&directory, directory.with_extension("old")).unwrap();
    fs::create_dir(&directory).unwrap();
    fs::write(&path, b"500").unwrap();

    cx.update(|cx| store.save(SampleInterval::from_millis(300).unwrap(), cx))
        .unwrap();
    let result = store.finish();
    assert_eq!(fs::read(path).unwrap(), b"500");
    assert!(result.is_err());
}

#[gpui_kit::test]
fn interval_writer_keeps_changes_live_only_when_directory_is_replaced_before_start(
    cx: &mut TestAppContext,
) {
    let sandbox = IntervalSandbox::new();
    let directory = sandbox.path();
    let original = directory.with_extension("old");
    fs::create_dir(&directory).unwrap();
    let path = directory.join("interval-ms");
    fs::write(&path, b"2000").unwrap();
    let owner_a = IntervalConfig::for_launch(Ok(path.clone())).unwrap();

    fs::rename(&directory, &original).unwrap();
    fs::create_dir(&directory).unwrap();
    fs::write(&path, b"500").unwrap();
    let owner_b = IntervalConfig::for_launch(Ok(path.clone())).unwrap();
    assert_eq!(owner_b.interval.as_millis(), 500);

    let handle = cx.update(|cx| {
        assert!(launch(cx, Launch::Live, |cx| {
            start_monitor(cx, Some(owner_a), |initial| {
                assert_eq!(initial.as_millis(), 2000);
                Ok(LiveFeed::manual().0)
            })
        }));
        cx.windows()[0]
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-,", cx);
        window.click("interval-300", cx);
    })
    .unwrap();
    let live = cx.update(|cx| cx.global::<MonitorSession>().interval);
    cx.update(MonitorSession::request_quit);
    cx.update(|cx| cx.shutdown());

    assert_eq!(live.as_millis(), 300, "A must apply the choice live");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "500",
        "A must not overwrite B's interval in the replacement directory"
    );
    assert_eq!(
        fs::read_to_string(original.join("interval-ms")).unwrap(),
        "2000",
        "A must not persist the choice in the renamed directory either"
    );
    drop(owner_b);
}
