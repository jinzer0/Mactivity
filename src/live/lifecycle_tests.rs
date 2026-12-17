use super::*;
use crate::dashboard_model::{DashboardStream, ProducerFrame, Resource};
use mactivity::{
    metrics::{Missing, Observation, Stamp, Window},
    sampling::{Rate, SampleInterval},
};
use std::{
    future::Future,
    pin::pin,
    sync::mpsc::{self, Receiver},
    task::{Context, Poll, Wake, Waker},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(3);
fn interval(ms: u64) -> SampleInterval {
    SampleInterval::from_millis(ms).expect("supported interval")
}

#[cfg(debug_assertions)]
pub(super) fn next_deadline(session: &LiveSession) -> Instant {
    let decision = {
        let control = session.0.state.lock().unwrap();
        control
            .worker
            .as_ref()
            .expect("bound worker")
            .observe_next_decision()
    };
    decision
        .recv_timeout(LIMIT)
        .expect("worker did not reach a scheduling decision")
        .expect("expected a timed wait, not an immediate start or sleep")
}

struct ReceiverWake(mpsc::Sender<()>);
impl Wake for ReceiverWake {
    fn wake(self: Arc<Self>) {
        if self.0.send(()).is_err() {
            // The bounded test consumer already finished.
        }
    }
}
pub(crate) fn receive(feed: &mut LiveFeed) -> Option<LiveUpdate> {
    receive_with(feed, LIMIT)
}
pub(super) fn receive_with(feed: &mut LiveFeed, limit: Duration) -> Option<LiveUpdate> {
    let (tx, rx) = mpsc::channel();
    let waker = Waker::from(Arc::new(ReceiverWake(tx)));
    let mut cx = Context::from_waker(&waker);
    let mut next = pin!(feed.next());
    loop {
        match next.as_mut().poll(&mut cx) {
            Poll::Ready(update) => return update,
            Poll::Pending => rx.recv_timeout(limit).expect("delivery wake timed out"),
        }
    }
}
fn frame(tick: Tick) -> Result<DashboardSample, ClockError> {
    DashboardStream::default().present(ProducerFrame::new(Stamp {
        at: Instant::now(),
        epoch: tick.stamp.epoch,
    }))
}
struct OnDrop(mpsc::Sender<()>);
impl Drop for OnDrop {
    fn drop(&mut self) {
        if self.0.send(()).is_err() {
            // The bounded test observer already finished.
        }
    }
}
fn expect_closed(receiver: Receiver<()>) {
    receiver.recv_timeout(LIMIT).expect("worker was not joined");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn wake_discards_inflight_work_and_delivers_a_new_epoch_with_fresh_rate_baselines() {
    let (started, ticks) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let (rates_tx, rates_rx) = mpsc::channel();
    let mut rate = Rate::new();
    let mut sequence = 0_u64;
    let mut feed = LiveFeed::spawn(interval(5_000), move |tick, cancel, _| {
        sequence += 1;
        let observed = rate.observe((), tick.stamp, Observation::Measured(sequence));
        started.send(tick).unwrap();
        if sequence == 1 {
            gate.recv_timeout(LIMIT).unwrap();
            rates_tx.send((cancel.cancelled(), observed)).unwrap();
        } else {
            rates_tx.send((cancel.cancelled(), observed)).unwrap();
        }
        frame(tick)
    })
    .unwrap();
    let before = ticks.recv_timeout(LIMIT).unwrap();
    feed.session().wake();
    release.send(()).unwrap();
    let after = ticks.recv_timeout(LIMIT);
    let observations = [rates_rx.recv_timeout(LIMIT), rates_rx.recv_timeout(LIMIT)];
    let update = after.as_ref().ok().map(|_| receive(&mut feed).unwrap());
    feed.session().shutdown().unwrap();
    let after = after.expect("wake did not schedule an immediate new tick");
    assert_eq!(after.stamp.epoch, before.stamp.epoch + 1);
    assert_eq!(after.window, Window::Point(after.stamp));
    for (index, observation) in observations.into_iter().enumerate() {
        let (cancelled, rate) = observation.unwrap();
        assert_eq!(cancelled, index == 0);
        assert_eq!(rate, Observation::Missing(Missing::Pending));
    }
    let update = update.unwrap();
    assert_eq!(update.epoch(), after.stamp.epoch);
    if let Some(snapshot) = update.sample() {
        assert_eq!(
            snapshot.as_ref().as_ref().unwrap().stamp().epoch,
            after.stamp.epoch
        );
    }
}

#[test]
fn shutdown_purges_delivery_joins_once_and_returns_the_same_result_to_later_callers() {
    let (dropped, observed) = mpsc::channel();
    let (started, ticks) = mpsc::channel();
    let guard = OnDrop(dropped);
    let mut feed = LiveFeed::spawn(interval(10_000), move |tick, _, _| {
        let _keep = &guard;
        started.send(tick).unwrap();
        frame(tick)
    })
    .unwrap();
    let first = ticks.recv_timeout(LIMIT).unwrap();
    let sample = receive(&mut feed).unwrap();
    assert!(sample.sample().is_some());
    let session = feed.session().clone();
    let (done, joined) = mpsc::channel();
    #[cfg(debug_assertions)]
    let deadline = next_deadline(&session);
    let shutdown = thread::spawn(move || done.send(session.shutdown()).unwrap());
    assert_eq!(joined.recv_timeout(LIMIT), Ok(Ok(())));
    shutdown.join().unwrap();
    expect_closed(observed);
    assert_eq!(feed.session().shutdown(), Ok(()));
    assert!(receive(&mut feed).is_none());
    assert!(matches!(
        ticks.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    #[cfg(debug_assertions)]
    assert_eq!(deadline, first.stamp.at + Duration::from_millis(10_000));
    assert_eq!(first.interval, interval(10_000));
}

#[test]
fn cancellation_suppresses_a_completed_inflight_projection_before_join() {
    let (started, ready) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut first = true;
    let mut feed = LiveFeed::spawn(interval(5_000), move |tick, cancel, _| {
        if first {
            first = false;
            started.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
            assert!(cancel.cancelled());
        }
        frame(tick)
    })
    .unwrap();
    ready.recv_timeout(LIMIT).unwrap();
    feed.session().cancel();
    release.send(()).unwrap();
    feed.session().shutdown().unwrap();
    assert!(receive(&mut feed).is_none());
}

#[test]
fn sleep_suppresses_delivery_until_wake_resumes_with_a_new_epoch() {
    let (started, ready) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut first = true;
    let mut feed = LiveFeed::spawn(interval(5_000), move |tick, _, _| {
        if first {
            first = false;
            started.send(()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        }
        frame(tick)
    })
    .unwrap();
    ready.recv_timeout(LIMIT).unwrap();
    feed.session().sleep();
    release.send(()).unwrap();
    let sleeping = receive(&mut feed).unwrap();
    feed.session().wake();
    let resumed = receive(&mut feed).unwrap();
    let next = if resumed.sample().is_none() {
        receive(&mut feed).unwrap()
    } else {
        resumed
    };
    feed.session().shutdown().unwrap();
    assert!(sleeping.sample().is_none());
    assert_eq!(next.epoch(), 1);
    assert!(next.sample().is_some());
}

#[test]
fn lifecycle_wake_during_collection_preserves_selection_and_discards_the_old_rate() {
    let (started, ticks) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut rate = Rate::new();
    let mut feed = LiveFeed::spawn(interval(300), move |tick, _, _| {
        let observed = rate.observe((), tick.stamp, Observation::Measured(700));
        started.send((tick, observed)).unwrap();
        if tick.stamp.epoch == 0 {
            gate.recv_timeout(LIMIT).unwrap();
        }
        frame(tick)
    })
    .unwrap();
    let (before, _) = ticks.recv_timeout(LIMIT).unwrap();
    feed.session().sleep();
    let reset = receive(&mut feed).unwrap();
    feed.session().wake();
    release.send(()).unwrap();
    let (after, rate) = ticks.recv_timeout(LIMIT).unwrap();
    let update = receive(&mut feed).unwrap();
    let sample = update
        .into_sample()
        .unwrap_or_else(|| receive(&mut feed).unwrap().into_sample().unwrap());
    feed.session().shutdown().unwrap();
    assert!(reset.sample().is_none());
    assert_eq!(after.stamp.epoch, before.stamp.epoch + 1);
    assert_eq!(after.interval, interval(300));
    assert_eq!(after.window, Window::Point(after.stamp));
    assert_eq!(rate, Observation::Missing(Missing::Pending));
    assert_eq!(
        sample.as_ref().as_ref().unwrap().stamp().epoch,
        after.stamp.epoch
    );
}

#[test]
fn collector_panic_terminates_a_parked_receiver_and_remains_a_join_error() {
    let (dropped, observed) = mpsc::channel();
    let guard = OnDrop(dropped);
    let mut feed = LiveFeed::spawn(interval(5_000), move |_, _, _| {
        let _keep = &guard;
        panic!("intentional collector failure");
    })
    .unwrap();
    expect_closed(observed);
    assert_eq!(
        feed.session().shutdown(),
        Err(ShutdownError::CollectorPanicked)
    );
    assert_eq!(
        feed.session().shutdown(),
        Err(ShutdownError::CollectorPanicked)
    );
    assert!(receive(&mut feed).is_none());
}

#[test]
fn sensor_setting_is_session_local_and_reaches_only_the_sampling_thread() {
    let caller = thread::current().id();
    let (options, received) = mpsc::channel();
    let mut feed = LiveFeed::spawn(interval(5_000), move |tick, _, settings| {
        options
            .send((settings.advanced, thread::current().id()))
            .unwrap();
        frame(tick)
    })
    .unwrap();
    let first = received.recv_timeout(LIMIT).unwrap();
    receive(&mut feed);
    feed.session().set_advanced(true);
    feed.session().wake();
    let second = received.recv_timeout(LIMIT);
    feed.session().shutdown().unwrap();
    assert!(!first.0);
    assert_ne!(first.1, caller);
    let second = second.expect("setting update was not consumed on the next worker tick");
    assert!(second.0);
    assert_eq!(second.1, first.1);

    let mut new_session = LiveFeed::spawn(interval(5_000), move |tick, _, settings| {
        assert!(!settings.advanced, "a new session inherited the opt-in");
        frame(tick)
    })
    .unwrap();
    assert!(receive(&mut new_session).unwrap().sample().is_some());
    new_session.session().shutdown().unwrap();
}

#[test]
fn foundation_history_does_not_retain_another_complete_projection_after_delivery() {
    let mut feed = LiveFeed::spawn(interval(1_000), |tick, _, _| frame(tick)).unwrap();
    let first = receive(&mut feed).unwrap().into_sample().unwrap();
    let weak = Arc::downgrade(&first);
    assert_eq!(
        first.as_ref().as_ref().unwrap().ring(Resource::Cpu).value(),
        Observation::Missing(Missing::Pending)
    );
    drop(first);
    let second = receive(&mut feed).unwrap().into_sample().unwrap();
    feed.session().shutdown().unwrap();
    assert!(weak.upgrade().is_none());
    assert!(second.as_ref().is_ok());
}
