use super::*;
use crate::dashboard_model::{DashboardStream, ProducerFrame};
use gpui_kit::{Context, IntoElement, Render, TestAppContext, Window, WindowVisibility};
use mactivity::metrics::Stamp;
use mactivity::sampling::SampleInterval;
use std::{sync::mpsc, thread, time::Duration};

#[cfg(debug_assertions)]
#[path = "kit_tests/session.rs"]
mod session;

#[cfg(debug_assertions)]
impl LiveFeed {
    // Publish on the Kit test thread: the virtual scheduler cannot be woken
    // by a real worker. Keep the production mailbox, receiver and binding.
    pub(crate) fn manual() -> (Self, impl Fn(Stamp, SharedSample)) {
        let mailbox = Arc::new(Mailbox::default());
        let session = LiveSession(Arc::new(Control {
            state: std::sync::Mutex::new(ControlState {
                worker: None,
                joined: Some(Ok(())),
            }),
            joined: std::sync::Condvar::new(),
            mailbox: mailbox.clone(),
        }));
        let updates = Updates {
            mailbox: mailbox.clone(),
        };
        (Self { session, updates }, move |stamp, sample| {
            mailbox.publish(stamp, sample);
        })
    }
}

struct View {
    _binding: Option<LiveBinding>,
    latest: Option<SharedSample>,
    delivered_on: Option<thread::ThreadId>,
}
impl View {
    fn new(feed: LiveFeed, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let binding = feed.bind(window, cx, |view: &mut Self, update, _| {
            view.latest = update.into_sample();
            view.delivered_on = Some(thread::current().id());
        });
        Self {
            _binding: Some(binding),
            latest: None,
            delivered_on: None,
        }
    }
}
impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_kit::Empty
    }
}
fn empty(tick: Tick) -> Result<DashboardSample, ClockError> {
    DashboardStream::default().present(ProducerFrame::new(Stamp {
        at: Instant::now(),
        epoch: tick.stamp.epoch,
    }))
}

#[gpui_kit::test]
fn kit_delivery_applies_the_same_immutable_arc_on_the_main_thread(cx: &mut TestAppContext) {
    let mut feed = LiveFeed::spawn(SampleInterval::from_millis(5_000).unwrap(), |tick, _, _| {
        empty(tick)
    })
    .unwrap();
    let session = feed.session().clone();
    let sample = lifecycle_tests::receive(&mut feed)
        .unwrap()
        .into_sample()
        .unwrap();
    let stamp = sample.as_ref().as_ref().unwrap().stamp();
    feed.updates.mailbox.publish(stamp, Arc::clone(&sample));
    let main_thread = thread::current().id();
    let handle = cx.add_window(|window, cx| View::new(feed, window, cx));
    cx.run_until_parked();
    let result = handle
        .read_with(cx, |view, _| {
            (
                view.latest
                    .as_ref()
                    .map(|latest| Arc::ptr_eq(latest, &sample)),
                view.delivered_on,
            )
        })
        .unwrap();
    session.shutdown().unwrap();
    assert_eq!(result, (Some(true), Some(main_thread)));
}

#[gpui_kit::test]
fn cadence_window_events_preserve_every_worker_interval(cx: &mut TestAppContext) {
    // Hold the first sweep: a real worker must never wake Kit's virtual executor.
    let (tx, rx) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let feed = LiveFeed::spawn(SampleInterval::default(), move |tick, _, _| {
        tx.send(tick).unwrap();
        gate.recv_timeout(Duration::from_millis(3_000)).unwrap();
        empty(tick)
    })
    .unwrap();
    let session = feed.session().clone();
    let first = rx.recv_timeout(Duration::from_millis(3_000)).unwrap();
    let handle = cx.add_window(|window, cx| View::new(feed, window, cx));
    let other = cx.add_window(|_, _| View {
        _binding: None,
        latest: None,
        delivered_on: None,
    });
    let mut observed = Vec::new();
    for ms in [100, 300, 500, 1_000, 2_000, 5_000, 10_000] {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        let selected = SampleInterval::from_millis(ms).unwrap();
        session.set_interval(selected);
        let active = session.interval();
        other
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        let focused = handle
            .update(cx, |_, window, _| window.is_window_active())
            .unwrap();
        let blurred = session.interval();
        cx.simulate_window_visibility_change(handle.into(), WindowVisibility::Hidden);
        let hidden = session.interval();
        cx.simulate_window_visibility_change(handle.into(), WindowVisibility::Visible);
        handle
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        observed.push((
            selected,
            focused,
            [active, blurred, hidden, session.interval()],
        ));
    }
    session.cancel();
    release.send(()).unwrap();
    session.shutdown().unwrap();
    cx.run_until_parked();
    assert_eq!(first.interval, SampleInterval::from_millis(1_000).unwrap());
    for (selected, focused, actual) in observed {
        assert!(!focused, "second window did not take focus");
        assert_eq!(actual, [selected; 4]);
    }
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
async fn cadence_saved_start_and_settings_reach_the_bound_worker(cx: &mut TestAppContext) {
    let sandbox = crate::tests::IntervalSandbox::new();
    std::fs::write(sandbox.path(), b"300").unwrap();
    let first = check_bound_worker(
        cx,
        &sandbox.path(),
        &[
            (1_000, "1초"),
            (100, "0.1초"),
            (300, "0.3초"),
            (500, "0.5초"),
            (2_000, "2초"),
            (5_000, "5초"),
            (10_000, "10초"),
        ],
    )
    .await;
    assert_eq!(first.interval, SampleInterval::from_millis(300).unwrap());
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn cadence_reselecting_ten_seconds_preserves_the_bound_worker_deadline(cx: &mut TestAppContext) {
    use gpui_kit::{AppContext, test::TestWindowExt};

    let sandbox = crate::tests::IntervalSandbox::new();
    std::fs::write(sandbox.path(), b"10000").unwrap();
    let (started, ticks) = mpsc::channel();
    let (handle, session) = cx.update(|cx| {
        assert!(crate::launch_with_interval_path(
            cx,
            crate::Launch::Live,
            |initial| {
                let mut feed = LiveFeed::spawn(initial, move |tick, _, _| {
                    started.send(tick).unwrap();
                    empty(tick)
                })?;
                // Finish the real publication before Kit installs its virtual waker.
                let first = lifecycle_tests::receive(&mut feed).unwrap();
                assert!(first.sample().is_some());
                Ok(feed)
            },
            &sandbox.path(),
        ));
        (
            cx.windows()[0],
            cx.global::<crate::MonitorSession>()
                .binding
                .session()
                .clone(),
        )
    });
    let first = ticks.recv_timeout(Duration::from_millis(3_000)).unwrap();
    let due = first.stamp.at + Duration::from_millis(10_000);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-,", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let before = lifecycle_tests::next_deadline(&session);
    let selected = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let choice = window.try_find("interval-10000")?;
            let selected = choice.selected();
            window.click("interval-10000", cx);
            selected
        })
        .unwrap();
    cx.run_until_parked();
    // A fresh locked decision fences the click even when it sent no notification.
    let after = lifecycle_tests::next_deadline(&session);
    let early = ticks.try_recv();
    session.shutdown().unwrap();
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(selected, Some(true), "10s must already be selected");
    assert_eq!(before, due, "worker was not armed at 10s");
    assert_eq!(after, before, "reselection moved the next start");
    assert!(matches!(early, Err(mpsc::TryRecvError::Empty)));
    assert!(matches!(
        ticks.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
async fn cadence_failed_save_keeps_the_live_worker_at_three_hundred_ms(cx: &mut TestAppContext) {
    let sandbox = crate::tests::IntervalSandbox::new();
    std::fs::create_dir(sandbox.path()).unwrap();
    let first = check_bound_worker(cx, &sandbox.path(), &[(300, "0.3초")]).await;
    assert_eq!(first.interval, SampleInterval::from_millis(1_000).unwrap());
    assert!(sandbox.path().is_dir());
}

#[cfg(debug_assertions)]
async fn check_bound_worker(
    cx: &mut TestAppContext,
    path: &std::path::Path,
    choices: &[(u64, &str)],
) -> Tick {
    use gpui_kit::{
        AppContext,
        test::{TestAppContextExt, TestWindowExt},
    };

    let save_error = path.is_dir();
    let (started, ticks) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let (handle, session) = cx.update(|cx| {
        assert!(crate::launch_with_interval_path(
            cx,
            crate::Launch::Live,
            |initial| LiveFeed::spawn(initial, move |tick, _, _| {
                started.send(tick).unwrap();
                gate.recv_timeout(Duration::from_millis(10_000)).unwrap();
                empty(tick)
            }),
            path,
        ));
        (
            cx.windows()[0],
            cx.global::<crate::MonitorSession>()
                .binding
                .session()
                .clone(),
        )
    });
    let first = ticks.recv_timeout(Duration::from_millis(3_000)).unwrap();
    let mut changes = Vec::new();
    for &(ms, label) in choices {
        let applied = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.press("cmd-,", cx);
                let id = format!("interval-{ms}");
                window.try_find(id.clone())?;
                window.click(id.clone(), cx);
                window.click(id, cx);
                Some(())
            })
            .unwrap();
        if applied.is_none() {
            break;
        }
        if save_error {
            cx.wait_for(handle, Duration::from_millis(1_000), |window, _| {
                window
                    .try_find("interval-save-error")
                    .is_some_and(|error| error.visible())
            })
            .await;
        }
        cx.update_window(handle, |_, window, cx| {
            window.press("escape", cx);
            window.press("cmd-3", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let header = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find("sampling-interval")?
                    .value()
                    .map(str::to_owned)
            })
            .unwrap();
        changes.push((ms, label, header, session.interval()));
    }
    session.cancel();
    release.send(()).unwrap();
    session.shutdown().unwrap();
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(changes.len(), choices.len(), "unreachable setting");
    for (ms, label, header, applied) in changes {
        assert_eq!(header.as_deref(), Some(label));
        assert_eq!(applied, SampleInterval::from_millis(ms).unwrap());
    }
    first
}

struct Closed(mpsc::Sender<()>);
impl Drop for Closed {
    fn drop(&mut self) {
        if self.0.send(()).is_err() {
            // The bounded observer already finished.
        }
    }
}
fn observed_feed() -> (LiveFeed, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let guard = Closed(tx);
    let feed = LiveFeed::spawn(
        SampleInterval::from_millis(5_000).unwrap(),
        move |tick, _, _| {
            let _retain = &guard;
            empty(tick)
        },
    )
    .unwrap();
    (feed, rx)
}

#[gpui_kit::test]
fn closing_the_bound_window_cancels_and_joins_its_worker(cx: &mut TestAppContext) {
    let (feed, dropped) = observed_feed();
    let session = feed.session().clone();
    let handle = cx.add_window(|window, cx| View::new(feed, window, cx));
    handle
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let closed = dropped.recv_timeout(Duration::from_secs(3));
    session.shutdown().unwrap();
    assert!(closed.is_ok(), "closing the window left its worker running");
}

#[gpui_kit::test]
fn native_app_shutdown_joins_before_the_quit_hook_returns(cx: &mut TestAppContext) {
    let (feed, dropped) = observed_feed();
    let session = feed.session().clone();
    cx.add_window(|window, cx| View::new(feed, window, cx));
    cx.update(|cx| cx.shutdown());
    let closed = dropped.try_recv();
    session.shutdown().unwrap();
    assert!(
        closed.is_ok(),
        "native shutdown returned before joining the collector"
    );
}
