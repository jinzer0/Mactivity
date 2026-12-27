use super::{
    ClockError, DashboardSample, SessionOptions, SharedSample,
    events::{Consent, Events},
};
use crate::dashboard_model::{
    DashboardStream,
    history::{HISTORY_SPAN, HistoryIndex},
};
use mactivity::metrics::Stamp;
#[cfg(test)]
use std::time::Duration;
use std::{
    future::poll_fn,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
    time::Instant,
};
/// A reset clears a displayed pre-wake sample; a sample replaces it atomically.
pub struct LiveUpdate {
    stamp: Stamp,
    sample: Option<SharedSample>,
}
impl LiveUpdate {
    pub fn epoch(&self) -> u64 {
        self.stamp.epoch
    }
    pub fn sample(&self) -> Option<&SharedSample> {
        self.sample.as_ref()
    }
    pub(super) fn started_at(&self) -> Instant {
        self.stamp.at
    }
    pub fn into_sample(self) -> Option<SharedSample> {
        self.sample
    }
}

#[derive(Default)]
pub(super) struct State {
    stream: DashboardStream,
    pub(super) history: HistoryIndex,
    pub(super) request: u64,
    pub(super) events: Events,
    pub(super) epoch: u64,
    pub(super) closed: bool,
    pub(super) sleeping: bool,
    pub(super) options: SessionOptions,
    pending: Option<LiveUpdate>,
    waiter: Option<Waker>,
}

impl State {
    pub(super) fn invalidate_query(&mut self) {
        self.request = self.request.wrapping_add(1);
    }

    fn reset_history(&mut self) {
        self.invalidate_query();
        self.stream = DashboardStream::default();
        self.history = HistoryIndex::default();
        self.events.reset();
    }

    fn active(&self, epoch: u64) -> bool {
        !self.closed && !self.sleeping && self.epoch == epoch
    }

    fn record(&mut self, sample: &DashboardSample, consent: Consent) {
        if self.history.record(sample) {
            self.events.observe(sample, consent);
        }
    }
}

#[derive(Default)]
pub(super) struct Mailbox(Mutex<State>);
impl Mailbox {
    // Only the worker projects. Park its stream between sweeps so sleep and
    // cancellation can release the model's references even on a 10s interval.
    pub(super) fn project(
        &self,
        epoch: u64,
        run: impl FnOnce(&mut DashboardStream) -> Result<DashboardSample, ClockError>,
    ) -> Result<DashboardSample, ClockError> {
        let mut stream = {
            let mut state = self.lock();
            if !state.active(epoch) {
                return Err(ClockError::OldEpoch);
            }
            std::mem::take(&mut state.stream)
        };
        let result = run(&mut stream);
        let mut state = self.lock();
        if !state.active(epoch) {
            return Err(ClockError::OldEpoch);
        }
        state.stream = stream;
        result
    }

    #[cfg(debug_assertions)]
    pub(super) fn record_example(&self, sample: &DashboardSample, consent: Consent) {
        let mut state = self.lock();
        if state.active(sample.stamp().epoch) {
            state.record(sample, consent);
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn reschedule(&self) -> Notification {
        Notification(self.lock().waiter.take())
    }
    #[cfg(test)]
    pub(super) fn publish(&self, stamp: Stamp, sample: SharedSample) {
        self.deliver(stamp, sample, None);
    }

    /// Reports whether a successful projection with apps was published.
    pub(super) fn deliver(
        &self,
        stamp: Stamp,
        sample: SharedSample,
        consent: Option<Consent>,
    ) -> bool {
        let (waiter, delivered_apps) = {
            let mut state = self.lock();
            if !state.active(stamp.epoch) {
                return false;
            }
            let delivered_apps = if let Ok(current) = sample.as_ref() {
                if current.stamp().epoch != stamp.epoch {
                    return false;
                }
                let consent = consent.unwrap_or_else(|| state.events.consent());
                state.record(current, consent);
                !current.apps().is_empty()
            } else {
                false
            };
            state.pending = Some(LiveUpdate {
                stamp,
                sample: Some(sample),
            });
            (state.waiter.take(), delivered_apps)
        };
        if let Some(waiter) = waiter {
            waiter.wake();
        }
        delivered_apps
    }
    pub(super) fn reset(&self, epoch: u64) -> Notification {
        let waiter = {
            let mut state = self.lock();
            if state.closed {
                return Notification(None);
            }
            state.epoch = epoch;
            state.reset_history();
            state.pending = Some(LiveUpdate {
                stamp: Stamp {
                    at: Instant::now(),
                    epoch,
                },
                sample: None,
            });
            state.waiter.take()
        };
        Notification(waiter)
    }
    pub(super) fn close(&self) -> Notification {
        let waiter = {
            let mut state = self.lock();
            state.closed = true;
            state.reset_history();
            state.pending = None;
            state.waiter.take()
        };
        Notification(waiter)
    }
    fn poll_next(&self, now: Instant, cx: &mut Context<'_>) -> Poll<Option<LiveUpdate>> {
        let mut state = self.lock();
        if state.closed {
            return Poll::Ready(None);
        }
        if let Some(mut update) = state.pending.take() {
            if now.saturating_duration_since(update.stamp.at) > HISTORY_SPAN {
                update.sample = None;
            }
            return Poll::Ready(Some(update));
        }
        if !state
            .waiter
            .as_ref()
            .is_some_and(|waiter| waiter.will_wake(cx.waker()))
        {
            state.waiter = Some(cx.waker().clone());
        }
        Poll::Pending
    }
}

// Waking happens after the lifecycle owner releases its worker lock.
pub(super) struct Notification(Option<Waker>);
impl Drop for Notification {
    fn drop(&mut self) {
        if let Some(waiter) = self.0.take() {
            waiter.wake();
        }
    }
}

pub(super) struct Publisher(pub(super) Arc<Mailbox>);
impl Publisher {
    pub(super) fn options(&self, epoch: u64) -> Option<SessionOptions> {
        let mut state = self.0.lock();
        if !state.active(epoch) {
            return None;
        }
        let mut options = state.options.take();
        options.consent = state.events.consent();
        Some(options)
    }
    #[cfg(test)]
    pub(super) fn publish(&self, stamp: Stamp, sample: SharedSample) {
        self.0.publish(stamp, sample);
    }
}
impl Drop for Publisher {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// One main-thread consumer. The binding owns the live deadline, not the queue.
pub(super) struct Updates {
    pub(super) mailbox: Arc<Mailbox>,
}
impl Updates {
    pub async fn next(&mut self) -> Option<LiveUpdate> {
        poll_fn(|cx| self.mailbox.poll_next(Instant::now(), cx)).await
    }
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
