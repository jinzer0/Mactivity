use super::{SessionOptions, SharedSample};
use mactivity::metrics::Stamp;
use std::{
    future::poll_fn,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

const RETENTION: Duration = Duration::from_secs(900);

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
    pub fn into_sample(self) -> Option<SharedSample> {
        self.sample
    }
}

#[derive(Default)]
pub(super) struct State {
    pub(super) epoch: u64,
    pub(super) closed: bool,
    pub(super) sleeping: bool,
    pub(super) options: SessionOptions,
    pending: Option<LiveUpdate>,
    waiter: Option<Waker>,
}

#[derive(Default)]
pub(super) struct Mailbox(Mutex<State>);
impl Mailbox {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn publish(&self, stamp: Stamp, sample: SharedSample) {
        let waiter = {
            let mut state = self.lock();
            if state.closed || state.sleeping || stamp.epoch != state.epoch {
                return;
            }
            state.pending = Some(LiveUpdate {
                stamp,
                sample: Some(sample),
            });
            state.waiter.take()
        };
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
    pub(super) fn reset(&self, epoch: u64) -> Notification {
        let waiter = {
            let mut state = self.lock();
            if state.closed {
                return Notification(None);
            }
            state.epoch = epoch;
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
            if now.saturating_duration_since(update.stamp.at) > RETENTION {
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
        if state.closed || state.sleeping || state.epoch != epoch {
            return None;
        }
        Some(state.options.take())
    }
    pub(super) fn publish(&self, stamp: Stamp, sample: SharedSample) {
        self.0.publish(stamp, sample);
    }
}
impl Drop for Publisher {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// One main-thread consumer. Waiting registers a waker and runs no timer.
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
