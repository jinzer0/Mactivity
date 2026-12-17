//! Session telemetry delivery. Native collection and projection stay on one worker.
use crate::dashboard_model::{ClockError, DashboardSample};
use control::{Control, ControlState};
use delivery::{Mailbox, Publisher};
use mactivity::sampling::{Cancellation, SampleInterval, Tick, Worker};
use std::{io, sync::Arc, time::Instant};

#[path = "live/control.rs"]
mod control;
pub use control::{LiveSession, ShutdownError};
#[path = "live/delivery.rs"]
mod delivery;
pub use delivery::LiveUpdate;
use delivery::Updates;
#[path = "live/kit.rs"]
mod kit;
#[path = "live/native.rs"]
mod native;
pub use kit::LiveBinding;

/// Every destination borrows the same completed immutable projection.
pub type SharedSample = Arc<Result<DashboardSample, ClockError>>;

#[derive(Clone, Copy, Default)]
struct SessionOptions {
    advanced: bool,
    #[cfg(debug_assertions)]
    step: Option<crate::fixtures::FixtureStep>,
}
impl SessionOptions {
    fn take(&mut self) -> Self {
        let options = *self;
        #[cfg(debug_assertions)]
        {
            self.step = None;
        }
        options
    }
}

/// One foundation worker and a single coalescing receiver per window session.
pub struct LiveFeed {
    session: LiveSession,
    updates: Updates,
}
impl LiveFeed {
    pub fn start(interval: impl Into<SampleInterval>) -> io::Result<Self> {
        let mut source = native::NativeSampler::default();
        Self::spawn(interval, move |tick, cancel, options| {
            source.sample(tick, cancel, options)
        })
    }
    #[cfg(debug_assertions)]
    pub fn start_fixture(
        interval: impl Into<SampleInterval>,
        kind: crate::fixtures::FixtureKind,
    ) -> io::Result<Self> {
        let mut source = crate::fixtures::FixtureStream::new(kind);
        Self::spawn(interval, move |tick, _, options| {
            if let Some(step) = options.step {
                source.set_next(step);
            }
            source.sample(tick.stamp)
        })
    }
    #[cfg(test)]
    pub fn session(&self) -> &LiveSession {
        &self.session
    }
    #[cfg(test)]
    pub async fn next(&mut self) -> Option<LiveUpdate> {
        self.updates.next().await
    }
    fn spawn(
        interval: impl Into<SampleInterval>,
        mut collect: impl FnMut(
            Tick,
            &Cancellation,
            SessionOptions,
        ) -> Result<DashboardSample, ClockError>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        let mailbox = Arc::new(Mailbox::default());
        let sender = Publisher(Arc::clone(&mailbox));
        // Full projections already share a 900-second trend history. Retaining
        // another full projection in Worker on every tick would pin many copies
        // of that history vector; its retained scheduling receipts are unit values.
        let worker = Worker::start(interval, move |tick, cancel| {
            let Some(options) = sender.options(tick.stamp.epoch) else {
                return;
            };
            let result = collect(tick, cancel, options);
            if cancel.cancelled() {
                return;
            }
            sender.publish(
                mactivity::metrics::Stamp {
                    at: Instant::now(),
                    epoch: tick.stamp.epoch,
                },
                Arc::new(result),
            );
        })?;
        Ok(Self {
            session: LiveSession(Arc::new(Control {
                state: std::sync::Mutex::new(ControlState {
                    worker: Some(worker),
                    joined: None,
                }),
                joined: std::sync::Condvar::new(),
                mailbox: Arc::clone(&mailbox),
            })),
            updates: Updates { mailbox },
        })
    }
}

#[cfg(test)]
#[path = "live/health_tests.rs"]
mod health_tests;
#[cfg(test)]
#[path = "live/kit_tests.rs"]
mod kit_tests;
#[cfg(test)]
#[path = "live/lifecycle_tests.rs"]
pub(crate) mod lifecycle_tests;
