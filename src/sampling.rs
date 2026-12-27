//! One serial collector owns mutable adapters. UI code only handles immutable snapshots.
mod deadline;

use crate::metrics::*;
use deadline::Deadline;
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Rate<K> {
    baseline: Option<(K, Stamp, u64)>,
}
impl<K: Eq> Rate<K> {
    pub const fn new() -> Self {
        Self { baseline: None }
    }
    pub fn reset(&mut self) {
        self.baseline = None;
    }
    /// Delta per elapsed second. A missing/partial cumulative counter is not a subtotal rate.
    pub fn observe(&mut self, id: K, stamp: Stamp, counter: Observation<u64>) -> Observation<f64> {
        let value = match counter {
            Observation::Measured(value) => value,
            Observation::Partial { reason, .. } | Observation::Missing(reason) => {
                self.reset();
                return Observation::Missing(reason);
            }
        };
        let pending = Observation::Missing(Missing::Pending);
        if self.baseline.as_ref().is_some_and(|(_, previous, _)| {
            previous.epoch == stamp.epoch && previous.at >= stamp.at
        }) {
            self.reset();
            return pending;
        }
        let rate = self
            .baseline
            .as_ref()
            .and_then(|(key, previous, old)| {
                if key != &id {
                    return None;
                }
                let interval = Interval::between(*previous, stamp)?;
                let delta = value.checked_sub(*old)?;
                // Subtract as integers first, so a large cumulative total does not erase small deltas.
                Some(delta as f64 / interval.elapsed().as_secs_f64())
            })
            .map_or(pending, Observation::Measured);
        self.baseline = Some((id, stamp, value));
        rate
    }
}
impl<K: Eq> Default for Rate<K> {
    fn default() -> Self {
        Self::new()
    }
}

const RETENTION: Duration = Duration::from_secs(15 * 60);
pub struct History<T> {
    entries: VecDeque<(Instant, T)>,
}
impl<T> History<T> {
    pub const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }
    /// Append once per monotonic tick; late or duplicate completions are ignored.
    pub fn push(&mut self, at: Instant, value: T) {
        if self.entries.back().is_some_and(|(last, _)| at <= *last) {
            return;
        }
        self.expire(at);
        self.entries.push_back((at, value));
    }
    fn expire(&mut self, now: Instant) {
        while self
            .entries
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) > RETENTION)
        {
            self.entries.pop_front();
        }
    }
    /// Advances the retention window on read, even if collection has stalled.
    pub fn entries(&mut self, now: Instant) -> &VecDeque<(Instant, T)> {
        self.expire(now);
        &self.entries
    }
}
impl<T> Default for History<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Foreground,
    Inactive,
}

/// Target time between starts, independent of the measured window and window focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleInterval(u64);

impl SampleInterval {
    /// Reject unknown persisted values rather than rounding to a different choice.
    pub const fn from_millis(ms: u64) -> Option<Self> {
        match ms {
            100 | 300 | 500 | 1_000 | 2_000 | 5_000 | 10_000 => Some(Self(ms)),
            _ => None,
        }
    }

    pub const fn as_millis(self) -> u64 {
        self.0
    }

    pub const fn duration(self) -> Duration {
        Duration::from_millis(self.0)
    }

    fn wait_from(self, last: Instant, now: Instant) -> Duration {
        self.duration()
            .saturating_sub(now.saturating_duration_since(last))
    }
}

impl Default for SampleInterval {
    fn default() -> Self {
        Self(1_000)
    }
}

// Legacy launch and fixture callers supply no interval preference.
impl From<Activity> for SampleInterval {
    fn from(_: Activity) -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tick {
    pub stamp: Stamp,
    pub window: Window,
    pub interval: SampleInterval,
}
/// Cooperative stop signal for bounded native probes. Sleep and wake invalidate old ticks.
pub struct Cancellation(AtomicBool);
impl Cancellation {
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(PartialEq, Eq)]
enum Lifecycle {
    Running,
    Sleeping,
    Stopped,
}

struct State<T> {
    interval: SampleInterval,
    lifecycle: Lifecycle,
    epoch: u64,
    token: Arc<Cancellation>,
    last: Option<Stamp>,
    history: History<Arc<T>>,
    #[cfg(any(test, debug_assertions))]
    decision_observer: Option<std::sync::mpsc::Sender<Option<Instant>>>,
}

enum Next {
    Start(Tick),
    Wait(Duration),
    Park,
    Stop,
}

impl<T> State<T> {
    fn new(interval: SampleInterval) -> Self {
        Self {
            interval,
            lifecycle: Lifecycle::Running,
            epoch: 0,
            token: Arc::new(Cancellation(AtomicBool::new(false))),
            last: None,
            history: History::new(),
            #[cfg(any(test, debug_assertions))]
            decision_observer: None,
        }
    }

    fn next_at(&mut self, at: Instant) -> Next {
        match self.lifecycle {
            Lifecycle::Sleeping => return Next::Park,
            Lifecycle::Stopped => return Next::Stop,
            Lifecycle::Running => {}
        }
        let wait = self
            .last
            .map_or(Duration::ZERO, |last| self.interval.wait_from(last.at, at));
        if !wait.is_zero() {
            return Next::Wait(wait);
        }
        let stamp = Stamp {
            at,
            epoch: self.epoch,
        };
        let window = self
            .last
            .replace(stamp)
            .and_then(|last| Interval::between(last, stamp))
            .map_or(Window::Point(stamp), Window::Interval);
        Next::Start(Tick {
            stamp,
            window,
            interval: self.interval,
        })
    }

    fn set_interval(&mut self, interval: SampleInterval) -> bool {
        if self.interval == interval {
            return false;
        }
        self.interval = interval;
        true
    }

    fn sleep(&mut self) {
        if self.lifecycle == Lifecycle::Running {
            self.lifecycle = Lifecycle::Sleeping;
            self.token.0.store(true, Ordering::Release);
        }
    }

    fn wake(&mut self) {
        if self.lifecycle == Lifecycle::Stopped {
            return;
        }
        self.lifecycle = Lifecycle::Running;
        self.token.0.store(true, Ordering::Release);
        self.token = Arc::new(Cancellation(AtomicBool::new(false)));
        self.epoch = self.epoch.wrapping_add(1);
        self.last = None;
        self.history = History::new();
    }

    #[cfg(any(test, debug_assertions))]
    fn report_decision(&mut self, deadline: Option<Instant>) {
        if let Some(observer) = self.decision_observer.take() {
            // The observer may have stopped waiting during test teardown.
            observer.send(deadline).unwrap_or(());
        }
    }
}
struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}
impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn next(&self, deadline: &Deadline) -> Option<(Tick, Arc<Cancellation>)> {
        let mut state = self.lock();
        loop {
            let at = Instant::now();
            match state.next_at(at) {
                Next::Start(tick) => {
                    #[cfg(any(test, debug_assertions))]
                    state.report_decision(None);
                    return Some((tick, Arc::clone(&state.token)));
                }
                Next::Park => {
                    #[cfg(any(test, debug_assertions))]
                    state.report_decision(None);
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                Next::Stop => {
                    #[cfg(any(test, debug_assertions))]
                    state.report_decision(None);
                    return None;
                }
                Next::Wait(wait) => {
                    #[cfg(any(test, debug_assertions))]
                    state.report_decision(at.checked_add(wait));
                    // macOS can coalesce a timed wait past the next short interval.
                    // Keep the interruptible timeout as a fallback. A late timer
                    // after rescheduling merely prompts another next_at check.
                    if state.interval.duration() < Duration::from_secs(1) {
                        deadline.arm(wait);
                    }
                    (state, _) = self
                        .changed
                        .wait_timeout(state, wait)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}

/// Starts immediately, then samples on actual start-to-start deadlines. Overruns
/// never enqueue missed ticks. Collection and publication use a single thread.
pub struct Worker<T> {
    shared: Arc<Shared<T>>,
    handle: Option<thread::JoinHandle<()>>,
}
impl<T: Send + Sync + 'static> Worker<T> {
    pub fn start(
        interval: impl Into<SampleInterval>,
        mut collect: impl FnMut(Tick, &Cancellation) -> T + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new(interval.into())),
            changed: Condvar::new(),
        });
        let owner = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("mactivity-sampler".into())
            .spawn(move || {
                let deadline = Deadline::new(Arc::downgrade(&owner));
                while let Some((tick, token)) = owner.next(&deadline) {
                    let snapshot = collect(tick, &token);
                    let mut state = owner.lock();
                    if !token.cancelled() {
                        state.history.push(tick.stamp.at, Arc::new(snapshot));
                    }
                }
            })?;
        Ok(Self {
            shared,
            handle: Some(handle),
        })
    }
}
impl<T> Worker<T> {
    pub fn set_interval(&self, interval: SampleInterval) {
        let mut state = self.shared.lock();
        if state.set_interval(interval) {
            self.shared.changed.notify_one();
        }
    }
    pub fn interval(&self) -> SampleInterval {
        self.shared.lock().interval
    }
    #[cfg(any(test, debug_assertions))]
    #[doc(hidden)]
    pub fn observe_next_decision(&self) -> std::sync::mpsc::Receiver<Option<Instant>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut state = self.shared.lock();
        state.decision_observer = Some(sender);
        self.shared.changed.notify_one();
        receiver
    }
    /// Interrupt the current sweep and park until an explicit wake or shutdown.
    pub fn sleep(&self) {
        let mut state = self.shared.lock();
        state.sleep();
        self.shared.changed.notify_one();
    }
    /// Invalidate results already in flight and sample immediately. Discard pre-sleep
    /// history: a platform monotonic clock need not include time spent asleep.
    pub fn wake(&self) {
        let mut state = self.shared.lock();
        state.wake();
        self.shared.changed.notify_one();
    }
    pub fn cancel(&self) {
        let mut state = self.shared.lock();
        state.lifecycle = Lifecycle::Stopped;
        state.token.0.store(true, Ordering::Release);
        state.history = History::new();
        self.shared.changed.notify_one();
    }
    pub fn latest(&self) -> Option<Arc<T>> {
        self.shared
            .lock()
            .history
            .entries(Instant::now())
            .back()
            .map(|(_, sample)| Arc::clone(sample))
    }
    pub fn history(&self) -> Vec<(Instant, Arc<T>)> {
        self.shared
            .lock()
            .history
            .entries(Instant::now())
            .iter()
            .cloned()
            .collect()
    }
    fn stop_and_join(&mut self) -> thread::Result<()> {
        self.cancel();
        self.handle.take().map_or(Ok(()), thread::JoinHandle::join)
    }
    /// Returns any panic from the collector. Non-interruptible OS calls must be bounded.
    pub fn shutdown(mut self) -> thread::Result<()> {
        self.stop_and_join()
    }
}
impl<T> Drop for Worker<T> {
    fn drop(&mut self) {
        if self.handle.is_some() && self.stop_and_join().is_err() {
            eprintln!("Mactivity sampling worker panicked during shutdown");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Observation::{Measured, Missing as Gap, Partial};
    use std::sync::mpsc;
    const S: Duration = Duration::from_secs(1);
    fn stamp(base: Instant, s: u32, epoch: u64) -> Stamp {
        Stamp {
            at: base + S * s,
            epoch,
        }
    }

    fn interval(ms: u64) -> SampleInterval {
        SampleInterval::from_millis(ms).expect("supported interval")
    }

    #[test]
    fn cadence_first_run_starts_now_then_waits_one_second() {
        let now = Instant::now();
        let mut state = State::<()>::new(SampleInterval::default());
        let Next::Start(first) = state.next_at(now) else {
            panic!("first collection was deferred");
        };
        assert_eq!(first.stamp.at, now);
        assert_eq!(first.window, Window::Point(first.stamp));
        assert!(matches!(state.next_at(now), Next::Wait(wait) if wait == S));
    }

    #[test]
    fn cadence_reselecting_each_supported_interval_preserves_the_next_start() {
        let base = Instant::now();
        for ms in [100, 300, 500, 1_000, 2_000, 5_000, 10_000] {
            let selected = interval(ms);
            let mut state = State::<()>::new(selected);
            let Next::Start(first) = state.next_at(base) else {
                panic!("no initial tick at {ms} ms");
            };
            let due = base + Duration::from_millis(ms);
            assert!(matches!(
                state.next_at(base + Duration::from_millis(50)),
                Next::Wait(_)
            ));
            assert!(!state.set_interval(selected), "duplicate change at {ms} ms");
            assert!(matches!(
                state.next_at(due - Duration::from_millis(1)),
                Next::Wait(wait) if wait == Duration::from_millis(1)
            ));
            let Next::Start(next) = state.next_at(due) else {
                panic!("missed deadline at {ms} ms");
            };
            assert_eq!(next.interval, selected);
            assert_eq!(
                next.window,
                Window::Interval(Interval::between(first.stamp, next.stamp).unwrap())
            );
        }
    }

    #[test]
    fn cadence_rejects_out_of_range_and_between_choice_milliseconds() {
        for ms in [0, 99, 101, 301, 9_999, 10_001, u64::MAX] {
            assert_eq!(SampleInterval::from_millis(ms), None, "{ms} ms");
        }
    }

    #[test]
    fn deadline_changes_use_the_last_start_and_keep_the_baseline() {
        let base = Instant::now();
        let now = base + Duration::from_millis(200);
        for (initial, target, remaining) in [(1_000, 300, 100), (500, 2_000, 1_800)] {
            let mut state = State::<()>::new(interval(initial));
            let Next::Start(first) = state.next_at(base) else {
                panic!("missing initial tick");
            };
            assert!(state.set_interval(interval(target)));
            assert!(matches!(
                state.next_at(now),
                Next::Wait(wait) if wait == Duration::from_millis(remaining)
            ));
            let due = base + Duration::from_millis(target);
            let Next::Start(next) = state.next_at(due) else {
                panic!("missed rescheduled tick at {target} ms");
            };
            let end = Stamp {
                at: due,
                epoch: first.stamp.epoch,
            };
            assert_eq!(
                next.window,
                Window::Interval(Interval::between(first.stamp, end).unwrap())
            );
            assert_eq!(next.interval, interval(target));
        }
    }

    #[test]
    fn deadline_overdue_change_starts_once_immediately() {
        let base = Instant::now();
        let now = base + Duration::from_millis(200);
        let mut state = State::<()>::new(interval(10_000));
        assert!(matches!(state.next_at(base), Next::Start(_)));
        assert!(state.set_interval(interval(100)));
        assert!(matches!(state.next_at(now), Next::Start(tick) if tick.stamp.at == now));
        assert!(
            matches!(state.next_at(now), Next::Wait(wait) if wait == Duration::from_millis(100))
        );
    }

    #[test]
    fn deadline_overrun_skips_three_missed_ticks_and_reanchors_at_completion() {
        let base = Instant::now();
        let mut state = State::<()>::new(interval(100));
        assert!(matches!(state.next_at(base), Next::Start(_)));
        // The serial collector returns control only after completing the first sweep.
        let done = base + Duration::from_millis(350);
        let Next::Start(next) = state.next_at(done) else {
            panic!("overrun deferred the next sweep");
        };
        assert_eq!(next.stamp.at, done);
        assert!(matches!(
            next.window,
            Window::Interval(span) if span.elapsed() == Duration::from_millis(350)
        ));
        assert!(
            matches!(state.next_at(done), Next::Wait(wait) if wait == Duration::from_millis(100))
        );
        assert!(matches!(
            state.next_at(base + Duration::from_millis(450)),
            Next::Start(_)
        ));
    }

    #[test]
    fn deadline_rate_divides_by_actual_overrun_not_target() {
        let start = stamp(Instant::now(), 0, 0);
        let end = Stamp {
            at: start.at + Duration::from_millis(350),
            ..start
        };
        let mut bytes = Rate::new();
        assert_eq!(
            bytes.observe((), start, Measured(100)),
            Gap(Missing::Pending)
        );
        let Measured(rate) = bytes.observe((), end, Measured(800)) else {
            panic!("missing byte rate after the overrun");
        };
        assert!((rate - 2_000.0).abs() < 1e-9, "{rate} B/s");
    }

    #[test]
    fn lifecycle_sleep_parks_past_deadlines_and_wake_keeps_the_interval() {
        let base = Instant::now();
        let mut state = State::<()>::new(interval(300));
        let Next::Start(before) = state.next_at(base) else {
            panic!("missing pre-sleep tick");
        };
        state.sleep();
        for ms in [300, 5_000, 10_000] {
            assert!(matches!(
                state.next_at(base + Duration::from_millis(ms)),
                Next::Park
            ));
        }
        state.wake();
        let now = base + Duration::from_millis(10_001);
        let Next::Start(after) = state.next_at(now) else {
            panic!("wake did not collect immediately");
        };
        assert_eq!(after.stamp.at, now);
        assert_ne!(after.stamp.epoch, before.stamp.epoch);
        assert_eq!(after.window, Window::Point(after.stamp));
        assert!(
            matches!(state.next_at(now), Next::Wait(wait) if wait == Duration::from_millis(300))
        );
    }

    #[test]
    fn activity_change_recalculates_deadline_from_last_tick_not_event_time() {
        let last = Instant::now();
        let now = last + Duration::from_millis(750);
        assert_eq!(
            interval(5_000).wait_from(last, now),
            Duration::from_millis(4250)
        );
        assert_eq!(
            interval(1_000).wait_from(last, now),
            Duration::from_millis(250)
        );
        assert_eq!(
            interval(5_000).wait_from(last, last + S * 6),
            Duration::ZERO
        );
    }

    #[test]
    fn out_of_order_counter_does_not_rewind_the_next_rate_baseline() {
        let t = Instant::now();
        let mut rate = Rate::new();
        rate.observe((), stamp(t, 3, 0), Measured(300));
        assert_eq!(
            rate.observe((), stamp(t, 1, 0), Measured(150)),
            Gap(Missing::Pending)
        );
        assert_eq!(
            rate.observe((), stamp(t, 4, 0), Measured(330)),
            Gap(Missing::Pending)
        );
        assert_eq!(
            rate.observe((), stamp(t, 5, 0), Measured(350)),
            Measured(20.0)
        );
    }

    #[test]
    fn interval_rejects_nonadvancing_and_cross_wake_pairs() {
        let base = Instant::now();
        let a = stamp(base, 1, 0);
        let b = stamp(base, 3, 0);
        assert_eq!(Interval::between(a, b).map(Interval::elapsed), Some(S * 2));
        for (start, end) in [(a, a), (b, a), (a, stamp(base, 3, 1))] {
            assert_eq!(Interval::between(start, end), None);
        }
    }

    #[test]
    fn scoped_power_requires_matching_window_even_for_measured_zero() {
        let t = Instant::now();
        let now = Window::Point(stamp(t, 1, 0));
        let reading = Reading {
            scope: PowerPoint::BatteryFlow,
            source: "test:terminal".into(),
            method: Method::Observed,
            unit: Unit::Watts,
            window: now,
            value: Measured(0),
        };
        assert_eq!(reading.in_window(now), Measured(&0));
        assert_eq!(
            reading.in_window(Window::Point(stamp(t, 2, 0))),
            Gap(Missing::Stale)
        );
    }

    #[test]
    fn unit_conversion_preserves_partial_zero_and_specific_gap_reasons() {
        use Missing::*;
        assert_eq!(
            Partial {
                subtotal: 0,
                reason: PermissionDenied
            }
            .map(|v| v * 2),
            Partial {
                subtotal: 0,
                reason: PermissionDenied
            }
        );
        assert_eq!(Measured(7).map(|v| v * 2), Measured(14));
        for reason in [
            Pending,
            Disabled,
            Unsupported,
            Unavailable,
            PermissionDenied,
            Stale,
        ] {
            assert_eq!(Gap(reason).map(|v: u32| v * 2), Gap(reason));
        }
    }

    #[test]
    fn rates_use_elapsed_and_start_again_on_rollback_reuse_wake_or_reset() {
        let t = Instant::now();
        let mut r = Rate::new();
        let pending = Gap(Missing::Pending);
        let first = ProcessId {
            pid: 12,
            start_unix_micros: 83,
        };
        let reused = ProcessId {
            start_unix_micros: 84,
            ..first
        };
        for (id, s, e, v, expected) in [
            (first, 0, 0, 100, pending),
            (first, 2, 0, 300, Measured(100.0)),
            (first, 3, 0, 300, Measured(0.0)),
            (first, 4, 0, 18, pending),
            (first, 5, 0, 20, Measured(2.0)),
            (reused, 6, 0, 900, pending),
            (reused, 7, 0, 930, Measured(30.0)),
            (reused, 8, 1, 940, pending),
            (reused, 10, 1, 950, Measured(5.0)),
        ] {
            assert_eq!(r.observe(id, stamp(t, s, e), Measured(v)), expected);
        }
        r.reset();
        assert_eq!(r.observe(reused, stamp(t, 11, 1), Measured(980)), pending);
    }

    #[test]
    fn incomplete_counter_cannot_bridge_a_gap_or_create_a_rate() {
        let t = Instant::now();
        let mut r = Rate::new();
        for (i, v, result) in [
            (0, Measured(10), Gap(Missing::Pending)),
            (
                1,
                Gap(Missing::PermissionDenied),
                Gap(Missing::PermissionDenied),
            ),
            (2, Measured(20), Gap(Missing::Pending)),
            (
                3,
                Partial {
                    subtotal: 21,
                    reason: Missing::Unavailable,
                },
                Gap(Missing::Unavailable),
            ),
            (4, Measured(30), Gap(Missing::Pending)),
            (5, Measured(42), Measured(12.0)),
        ] {
            assert_eq!(r.observe(CoreId(1), stamp(t, i, 0), v), result);
        }
    }

    #[test]
    fn history_expires_by_age_at_insertion_and_without_another_sample() {
        let base = Instant::now();
        let mut h = History::new();
        for i in 0..=901 {
            h.push(base + Duration::from_millis(i), i);
        }
        let boundary = base + S * 900;
        assert_eq!(h.entries(boundary).len(), 902);
        assert_eq!(
            h.entries(boundary + Duration::from_millis(1))
                .front()
                .unwrap()
                .1,
            1
        );
        assert!(h.entries(base + S * 901).is_empty());
        h.push(base + S * 902, 902);
        h.push(base + S * 1803, 1803);
        assert_eq!(h.entries(base + S * 1803).len(), 1);
    }

    #[test]
    fn short_deadline_cannot_override_reschedule_or_sleep() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(interval(100), move |tick, _| tx.send(tick).unwrap()).unwrap();
        let first = rx.recv_timeout(3 * S).unwrap();
        let second = rx.recv_timeout(3 * S).unwrap();
        assert!(second.stamp.at - first.stamp.at >= Duration::from_millis(100));
        assert_eq!(
            second.window,
            Window::Interval(Interval::between(first.stamp, second.stamp).unwrap())
        );

        worker.set_interval(interval(10_000));
        let deadline = worker.observe_next_decision().recv_timeout(3 * S).unwrap();
        let latest = rx.try_iter().last().unwrap_or(second);
        assert_eq!(deadline, Some(latest.stamp.at + 10 * S));
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(200)).unwrap_err(),
            mpsc::RecvTimeoutError::Timeout
        );

        worker.sleep();
        worker.set_interval(interval(100));
        assert_eq!(
            worker.observe_next_decision().recv_timeout(3 * S).unwrap(),
            None
        );
        assert!(rx.try_recv().is_err());
        worker.wake();
        let resumed = rx.recv_timeout(3 * S).unwrap();
        assert_ne!(latest.stamp.epoch, resumed.stamp.epoch);
        assert_eq!(resumed.window, Window::Point(resumed.stamp));
        worker.shutdown().unwrap();
    }

    #[test]
    fn real_worker_reschedules_one_second_to_five_without_overlap() {
        let (tx, rx) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut starts = 0;
        let worker = Worker::start(interval(1_000), move |tick, _| {
            starts += 1;
            tx.send((tick.stamp.at, tick.window)).unwrap();
            if starts == 1 || starts == 5 {
                gate.recv_timeout(S * 4).unwrap();
            }
        })
        .unwrap();
        let (a, first) = rx.recv_timeout(S * 3).unwrap();
        assert!(matches!(first, Window::Point(_)));
        // Hold the callback across a one-second deadline. No second call may enter.
        assert!(matches!(
            rx.recv_timeout(S + Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        release.send(()).unwrap();
        let (b, _) = rx.recv_timeout(S * 3).unwrap();
        let (c, win) = rx.recv_timeout(S * 3).unwrap();
        assert!((S..S * 3).contains(&(c - b)));
        assert_eq!(
            match win {
                Window::Interval(i) => i.elapsed(),
                Window::Point(_) => Duration::ZERO,
            },
            c - b
        );
        worker.set_interval(interval(5_000));
        let (d, _) = rx.recv_timeout(S * 8).unwrap();
        assert!(
            (S * 5..S * 8).contains(&(d - c)),
            "{a:?}: five-second delta {:?}",
            d - c
        );
        // Shortening the five-second wait must wake the same serial worker.
        worker.set_interval(interval(100));
        let (e, _) = rx.recv_timeout(S * 3).unwrap();
        assert!(e - d >= Duration::from_millis(100));
        let overlap = rx.recv_timeout(Duration::from_millis(350));
        release.send(()).unwrap();
        assert!(matches!(overlap, Err(mpsc::RecvTimeoutError::Timeout)));
        let (f, _) = rx.recv_timeout(S * 3).unwrap();
        assert!(f - e >= Duration::from_millis(350));
        worker.shutdown().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn wake_cancels_inflight_sample_starts_new_baseline_and_quit_joins() {
        let (tx, rx) = mpsc::channel();
        let (gate_tx, gate_rx) = mpsc::channel();
        let worker = Worker::start(interval(5_000), move |tick, cancel| {
            tx.send(tick).unwrap();
            gate_rx.recv_timeout(S * 3).unwrap();
            assert!(cancel.cancelled());
            42
        })
        .unwrap();
        let before = rx.recv_timeout(S * 2).unwrap();
        worker.wake();
        gate_tx.send(()).unwrap();
        let after = rx.recv_timeout(S * 2).unwrap();
        assert_ne!(before.stamp.epoch, after.stamp.epoch);
        assert_eq!(after.window, Window::Point(after.stamp));
        assert!(
            worker.latest().is_none(),
            "stale in-flight sample was published"
        );
        worker.cancel();
        gate_tx.send(()).unwrap();
        worker.shutdown().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn latest_publishes_completed_snapshot_and_drop_interrupts_inactive_wait() {
        let (tx, rx) = mpsc::channel();
        let mut sequence = 0;
        let worker = Worker::start(interval(1_000), move |tick, _| {
            sequence += 1;
            tx.send((sequence, tick.stamp.at)).unwrap();
            sequence
        })
        .unwrap();
        assert_eq!(rx.recv_timeout(S * 3).unwrap().0, 1);
        let (second, at) = rx.recv_timeout(S * 3).unwrap();
        assert_eq!(second, 2);
        let snapshot = worker.latest().unwrap();
        worker.set_interval(interval(10_000));
        let (done, joined) = mpsc::channel();
        let deadline = worker
            .observe_next_decision()
            .recv_timeout(S * 3)
            .expect("worker did not re-evaluate the deadline");
        let shutdown = thread::spawn(move || {
            drop(worker);
            done.send(()).unwrap();
        });
        joined.recv_timeout(S * 2).unwrap();
        shutdown.join().unwrap();
        assert!([1, 2].contains(&*snapshot));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert_eq!(deadline, Some(at + Duration::from_millis(10_000)));
    }
}
