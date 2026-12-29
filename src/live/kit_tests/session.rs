use super::*;
use crate::{
    IntervalConfig, MonitorSession,
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    initialize, start_monitor,
    tests::IntervalSandbox,
};
use gpui_kit::{
    AnyWindowHandle, AppContext,
    test::{TestAppContextExt, TestWindowExt},
};
use std::{cell::Cell, rc::Rc};

fn close(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

fn assert_stopped(stopped: mpsc::Receiver<()>) {
    assert_eq!(stopped.try_recv(), Ok(()), "collector not joined");
    assert_eq!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[gpui_kit::test]
async fn diagnosis_session_owner(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let mut starts = 0;
    let (mut feed, stopped) = observed_feed();
    // Consume the first real tick before installing Kit's virtual waker.
    lifecycle_tests::receive(&mut feed).unwrap();
    let session = feed.session().clone();
    let config = IntervalConfig::load(Ok(sandbox.path()));
    let updates = Rc::new(Cell::new(0));
    let count = Rc::clone(&updates);
    let mut handle = cx.update(|cx| {
        initialize(cx);
        cx.observe_new::<crate::DashboardView>(move |_, _, cx| {
            let count = Rc::clone(&count);
            cx.observe(&cx.entity(), move |_, _, _| count.set(count.get() + 1))
                .detach();
        })
        .detach();
        assert!(start_monitor(cx, Some(config), |_| {
            starts += 1;
            Ok(feed)
        }));
        cx.global_mut::<MonitorSession>().status_item = Some(Ok(()));
        cx.windows()[0]
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-,", cx);
        window.click("advanced-sensors", cx);
        window.click("interval-10000", cx);
        window.press("escape", cx);
    })
    .unwrap();

    let mut stream = FixtureStream::new(FixtureKind::Cpu40);
    for value in 61..=63 {
        close(cx, handle);
        assert_eq!(
            stopped.try_recv(),
            Err(mpsc::TryRecvError::Empty),
            "closing a resident dashboard stopped its collector"
        );
        assert_eq!(session.interval().as_millis(), 10_000);
        assert!(session.0.mailbox.lock().options.advanced);
        stream.set_next(FixtureStep::Rings(Some(value)));
        let stamp = Stamp {
            at: Instant::now(),
            epoch: 0,
        };
        session
            .0
            .mailbox
            .publish(stamp, Arc::new(stream.sample(stamp)));
        cx.run_until_parked();
        handle = cx.update(|cx| {
            assert!(start_monitor(cx, None, |_| {
                starts += 1;
                Ok(LiveFeed::manual().0)
            }));
            assert_eq!(cx.windows().len(), 1);
            cx.windows()[0]
        });
        assert_eq!(starts, 1, "reopening started another collector");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("sampling-interval").value(), Some("10초"));
            assert!(
                window
                    .find("cpu-ring")
                    .label()
                    .unwrap()
                    .contains(&format!("{value}%"))
            );
            window.press("cmd-,", cx);
            assert_eq!(window.find("advanced-sensors").checked(), Some(true));
            window.press("escape", cx);
        })
        .unwrap();
    }
    cx.run_until_parked();
    updates.set(0);
    stream.set_next(FixtureStep::Rings(Some(79)));
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    session
        .0
        .mailbox
        .publish(stamp, Arc::new(stream.sample(stamp)));
    cx.run_until_parked();
    assert_eq!(updates.get(), 1, "one update for one new sample");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("cpu-ring").label().unwrap().contains("79%"));
        window.press("cmd-,", cx);
        window.click("advanced-sensors", cx);
        assert_eq!(window.find("advanced-sensors").checked(), Some(false));
    })
    .unwrap();
    assert!(!session.0.mailbox.lock().options.advanced);
    cx.update_window(handle, |_, window, cx| {
        window.click("advanced-sensors", cx);
    })
    .unwrap();
    assert!(session.0.mailbox.lock().options.advanced);
    cx.update_window(handle, |_, window, cx| window.press("cmd-q", cx))
        .unwrap();
    cx.run_until_parked();
    assert_stopped(stopped);
    cx.update(|cx| cx.shutdown());
    assert_eq!(
        std::fs::read_to_string(sandbox.path()).unwrap().trim(),
        "10000"
    );

    for exit in [
        Exit::Close,
        Exit::Unavailable,
        Exit::OpenFailed,
        Exit::Native,
    ] {
        check_exit(&mut cx.new_app(), &sandbox, exit);
    }
    check_save_failure(&mut cx.new_app()).await;
}

#[derive(Clone, Copy)]
enum Exit {
    Close,
    Unavailable,
    OpenFailed,
    Native,
}

fn check_exit(cx: &mut TestAppContext, sandbox: &IntervalSandbox, exit: Exit) {
    let (mut feed, stopped) = observed_feed();
    lifecycle_tests::receive(&mut feed).unwrap();
    let session = feed.session().clone();
    let mut config = IntervalConfig::load(Ok(sandbox.path()));
    if matches!(exit, Exit::OpenFailed) {
        config.open = |_, _, _| None;
    }
    let opened = cx.update(|cx| {
        initialize(cx);
        start_monitor(cx, Some(config), |_| Ok(feed))
    });
    assert_eq!(opened, !matches!(exit, Exit::OpenFailed));
    if opened {
        let handle = cx.update(|cx| cx.windows()[0]);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-,", cx);
            assert_eq!(window.find("advanced-sensors").checked(), Some(false));
            window.press("escape", cx);
        })
        .unwrap();
        match exit {
            Exit::Close => close(cx, handle),
            Exit::Unavailable => {
                cx.update(|cx| {
                    cx.global_mut::<MonitorSession>().status_item =
                        Some(Err(io::Error::other("status item unavailable")));
                });
                close(cx, handle);
            }
            Exit::Native => cx.update(|cx| cx.shutdown()),
            Exit::OpenFailed => unreachable!(),
        }
    }
    assert_stopped(stopped);
    assert!(session.0.mailbox.lock().closed);
    cx.update(|cx| cx.shutdown());
}

async fn check_save_failure(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    std::fs::create_dir(sandbox.path()).unwrap();
    let config = IntervalConfig::load(Ok(sandbox.path()));
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let handle = cx.update(|cx| {
        initialize(cx);
        assert!(start_monitor(cx, Some(config), |_| Ok(feed)));
        cx.global_mut::<MonitorSession>().status_item = Some(Ok(()));
        cx.windows()[0]
    });
    let stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let mut stream = FixtureStream::new(FixtureKind::Cpu40);
    publish(stamp, Arc::new(stream.sample(stamp)));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
        window.press("cmd-,", cx);
        window.click("interval-300", cx);
    })
    .unwrap();
    close(cx, handle);
    // Open synchronously, before the queued reset can replace the old sample.
    session.sleep();
    session.wake();
    let handle = cx.update(|cx| {
        assert!(start_monitor(cx, None, |_| panic!("unexpected restart")));
        cx.windows()[0]
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("sample-status").visible());
        assert_eq!(window.find("sampling-interval").value(), Some("0.3초"));
        window.press("cmd-,", cx);
    })
    .unwrap();
    cx.wait_for(handle, Duration::from_secs(1), |window, _| {
        window
            .try_find("interval-save-error")
            .is_some_and(|error| error.visible())
    })
    .await;
    cx.update(|cx| cx.shutdown());
    assert!(sandbox.path().is_dir());
}
