use super::delivery::{LiveUpdate, Mailbox};
use mactivity::sampling::{SampleInterval, Worker};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownError {
    CollectorPanicked,
}
impl std::fmt::Display for ShutdownError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the telemetry collector panicked")
    }
}
impl std::error::Error for ShutdownError {}

pub(super) struct ControlState {
    pub(super) worker: Option<Worker<()>>,
    pub(super) joined: Option<Result<(), ShutdownError>>,
}
pub(super) struct Control {
    pub(super) state: Mutex<ControlState>,
    pub(super) joined: Condvar,
    pub(super) mailbox: Arc<Mailbox>,
}
impl Control {
    fn lock(&self) -> MutexGuard<'_, ControlState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Cheap lifecycle commands. The worker alone owns adapters and sensor connections.
#[derive(Clone)]
pub struct LiveSession(pub(super) Arc<Control>);
impl LiveSession {
    pub fn set_interval(&self, interval: SampleInterval) {
        let notification = {
            let control = self.0.lock();
            let Some(worker) = &control.worker else {
                return;
            };
            worker.set_interval(interval);
            self.0.mailbox.reschedule()
        };
        drop(notification);
    }
    pub(crate) fn interval(&self) -> SampleInterval {
        self.0
            .lock()
            .worker
            .as_ref()
            .map_or_else(SampleInterval::default, Worker::interval)
    }

    pub fn sleep(&self) {
        let notification;
        {
            let control = self.0.lock();
            let epoch = {
                let mut state = self.0.mailbox.lock();
                if state.closed || state.sleeping {
                    return;
                }
                state.sleeping = true;
                if let Some(worker) = &control.worker {
                    worker.sleep();
                }
                state.epoch
            };
            notification = self.0.mailbox.reset(epoch);
        }
        drop(notification);
    }
    pub fn wake(&self) {
        self.restart(|_| {});
    }
    fn restart(&self, configure: impl FnOnce(&mut super::SessionOptions)) {
        let notification;
        {
            let control = self.0.lock();
            let epoch = {
                let state = self.0.mailbox.lock();
                if state.closed {
                    return;
                }
                state.epoch.wrapping_add(1)
            };
            notification = self.0.mailbox.reset(epoch);
            self.refresh_store();
            let mut state = self.0.mailbox.lock();
            configure(&mut state.options);
            state.sleeping = false;
            if let Some(worker) = &control.worker {
                worker.wake();
            }
        }
        drop(notification);
    }
    /// Applies on the next scheduled tick; enabling sensors never runs native I/O here.
    pub fn set_advanced(&self, enabled: bool) {
        self.0.mailbox.lock().options.advanced = enabled;
    }
    #[cfg(debug_assertions)]
    pub fn set_fixture_step(&self, step: crate::fixtures::FixtureStep) {
        let mut state = self.0.mailbox.lock();
        state.options.step = Some(step);
        state.options.sustained = false;
    }
    #[cfg(debug_assertions)]
    pub(crate) fn is_cpu40(&self) -> bool {
        self.0.mailbox.lock().options.cpu40
    }
    #[cfg(debug_assertions)]
    pub(crate) fn sustained_example(&self) {
        if self.is_cpu40() {
            // Use the worker's own epoch so old queries and sample IDs cannot
            // alias the new timeline, which begins 32 seconds in the past.
            self.restart(|options| {
                options.step = None;
                options.sustained = true;
            });
        }
    }
    pub fn cancel(&self) {
        let notification;
        {
            let control = self.0.lock();
            notification = self.0.mailbox.close();
            if let Some(worker) = &control.worker {
                worker.cancel();
            }
        }
        drop(notification);
    }
    pub(super) fn accepts(&self, update: &LiveUpdate) -> bool {
        let state = self.0.mailbox.lock();
        !state.closed
            && state.epoch == update.epoch()
            && (!state.sleeping || update.sample().is_none())
    }
    /// Cancels, purges, and joins once. Concurrent callers wait for the same result.
    /// GUI commands should use the binding's quit method.
    ///
    /// # Errors
    /// Returns `CollectorPanicked` if the collector thread unwound.
    pub fn shutdown(&self) -> Result<(), ShutdownError> {
        self.cancel();
        let worker = {
            let mut state = self.0.lock();
            loop {
                if let Some(result) = state.joined {
                    return result;
                }
                if let Some(worker) = state.worker.take() {
                    break worker;
                }
                state = self
                    .0
                    .joined
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let result = worker
            .shutdown()
            .map_err(|_| ShutdownError::CollectorPanicked);
        self.0.lock().joined = Some(result);
        self.0.joined.notify_all();
        result
    }
}
