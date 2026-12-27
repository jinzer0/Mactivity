use super::LiveFeed;
use crate::{
    MonitorSession,
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    initialize, start_monitor,
};
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
use mactivity::{metrics::Stamp, sampling::SampleInterval};
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

impl LiveFeed {
    // Keep the real interval owner, but publish only from the virtual scheduler's
    // thread. Release the in-flight sweep after cancellation so it cannot race us.
    pub(crate) fn gated_cpu40() -> (Self, impl Fn(Stamp, super::SharedSample), impl FnOnce()) {
        let (started, ready) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let feed = Self::spawn(SampleInterval::default(), move |tick, _, _| {
            started.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(10)).unwrap();
            FixtureStream::new(FixtureKind::Cpu40).sample(tick.stamp)
        })
        .unwrap();
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let session = feed.session().clone();
        let mailbox = Arc::clone(&session.0.mailbox);
        mailbox.lock().options.cpu40 = true;
        let finish = move || {
            session.cancel();
            release.send(()).unwrap();
            session.shutdown().unwrap();
        };
        (
            feed,
            move |stamp, sample| mailbox.publish(stamp, sample),
            finish,
        )
    }
}

#[gpui_kit::test]
fn open_windows_expire_silent_delayed_and_closed_feeds_and_resume(cx: &mut TestAppContext) {
    let (feed, deliver, finish) = LiveFeed::gated_cpu40();
    let session = feed.session().clone();
    let dashboard = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        assert!(start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    cx.update_window(dashboard, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-,", cx);
        window.click("interval-10000", cx);
        window.press("escape", cx);
        window.press("cmd-shift-m", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(session.interval().as_millis(), 10_000);
    let mini = cx.update(|cx| cx.windows().into_iter().find(|h| *h != dashboard).unwrap());
    let readings = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let (cpu, status) = cx
            .update_window(dashboard, |_, window, cx| {
                window.render_frame(cx);
                let ring = window.find("cpu-ring");
                assert!(ring.visible());
                let cpu = ring.label().unwrap().split_whitespace().nth(1).unwrap();
                let status = window
                    .try_find("sample-status")
                    .is_some_and(|s| s.visible());
                (cpu.to_owned(), status)
            })
            .unwrap();
        let mini_cpu = cx
            .update_window(mini, |_, window, cx| {
                window.render_frame(cx);
                window.find("mini-cpu").value().unwrap().to_owned()
            })
            .unwrap();
        (cpu, status, mini_cpu)
    };
    let clock = cx.executor();
    let publish = |stamp: Stamp, percent| {
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        fixture.set_next(FixtureStep::Rings(Some(percent)));
        let delivery = Stamp {
            at: clock.now(),
            ..stamp
        };
        deliver(delivery, Arc::new(fixture.sample(stamp)));
    };

    let first = Stamp {
        at: clock.now(),
        epoch: 0,
    };
    publish(first, 40);
    let initial = readings(cx);
    clock.advance_clock(Duration::from_secs(7));
    let slow = readings(cx);
    clock.advance_clock(Duration::from_millis(3_500));
    let collecting = readings(cx);
    clock.advance_clock(Duration::from_millis(500));
    let expired = readings(cx);
    clock.advance_clock(Duration::from_secs(14));
    let silent = readings(cx);
    // The next scheduled measurement took 15s to arrive. A new delivery
    // timestamp must not turn the old measurement into a live one.
    let second = Stamp {
        at: first.at + Duration::from_secs(10),
        ..first
    };
    publish(second, 52);
    let delayed = readings(cx);
    let resumed = Stamp {
        at: clock.now(),
        ..first
    };
    publish(resumed, 63);
    let recovered = readings(cx);
    clock.advance_clock(Duration::from_secs(1));
    let before_sleep = Stamp {
        at: clock.now(),
        ..first
    };
    session.sleep();
    session.wake();
    publish(before_sleep, 84);
    let old_epoch = readings(cx);
    let after_wake = Stamp {
        at: clock.now(),
        epoch: 1,
    };
    publish(after_wake, 71);
    let awake = readings(cx);
    clock.advance_clock(Duration::from_millis(10_001));
    let before_next = readings(cx);
    let next = Stamp {
        at: clock.now(),
        ..after_wake
    };
    publish(next, 82);
    let refreshed = readings(cx);
    clock.advance_clock(Duration::from_secs(7));
    cx.update_window(dashboard, |_, window, cx| {
        window.press("cmd-,", cx);
        window.click("interval-1000", cx);
        window.press("escape", cx);
    })
    .unwrap();
    let shortened = readings(cx);
    publish(
        Stamp {
            at: clock.now(),
            ..next
        },
        71,
    );
    let resumed_fast = readings(cx);
    finish();
    let closed = readings(cx);

    let live = |value: &str| (value.to_owned(), false, value.to_owned());
    assert_eq!(initial, live("40%"));
    assert_eq!(slow, live("40%"), "7s is fresh on a 10s interval");
    assert_eq!(recovered, live("63%"), "same-epoch delivery resumed");
    assert_eq!(awake, live("71%"), "new epoch resumed");
    assert_eq!(refreshed, live("82%"));
    assert_eq!(resumed_fast, live("71%"));
    assert_eq!(
        [collecting, before_next],
        [live("40%"), live("71%")],
        "dashboard and mini during the next sweep at 10.5s and 10.001s"
    );
    assert_eq!(
        [expired, shortened],
        std::array::from_fn(|_| ("—".to_owned(), true, "—".to_owned())),
        "expire at 11s or immediately on shortening to 1s"
    );
    assert_eq!(
        [silent, delayed, old_epoch, closed],
        std::array::from_fn(|_| ("—".to_owned(), true, "—".to_owned())),
        "open windows must clear stale CPU: silent, delayed, old epoch, closed \
         (dashboard CPU, status visible, mini CPU)"
    );
}

#[gpui_kit::test]
fn terminal_close_replaces_live_cpu_detail_with_unavailable(cx: &mut TestAppContext) {
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let dashboard = cx.update(|cx| {
        initialize(cx);
        cx.set_reduce_motion(true);
        assert!(start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    let stamp = Stamp {
        at: cx.executor().now(),
        epoch: 0,
    };
    publish(
        stamp,
        Arc::new(FixtureStream::new(FixtureKind::Cpu40).sample(stamp)),
    );
    cx.run_until_parked();
    cx.update_window(dashboard, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("cpu-ring").label().unwrap().contains("40%"));
    })
    .unwrap();
    session.cancel();
    cx.run_until_parked();
    cx.update_window(dashboard, |_, win, cx| {
        win.press("cmd-2", cx);
        assert_eq!(
            win.find("sample-status").label(),
            Some(super::Interruption::Stopped.message())
        );
        assert_eq!(win.find("cpu-device-usage").value(), Some("— · 측정 불가"));
    })
    .unwrap();
    cx.update(MonitorSession::request_quit);
}
