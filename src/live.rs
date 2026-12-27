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
#[path = "live/delivery/events.rs"]
pub(crate) mod events;
#[path = "live/kit.rs"]
mod kit;
#[path = "live/native.rs"]
mod native;
#[path = "live/delivery/query.rs"]
pub(crate) mod query;
pub(crate) use kit::Interruption;
pub use kit::LiveBinding;

/// Every destination borrows the same completed immutable projection.
pub type SharedSample = Arc<Result<DashboardSample, ClockError>>;

#[derive(Clone, Copy, Default)]
struct SessionOptions {
    advanced: bool,
    consent: events::Consent,
    #[cfg(debug_assertions)]
    step: Option<crate::fixtures::FixtureStep>,
    #[cfg(debug_assertions)]
    cpu40: bool,
    #[cfg(debug_assertions)]
    sustained: bool,
}
impl SessionOptions {
    fn take(&mut self) -> Self {
        let options = *self;
        #[cfg(debug_assertions)]
        {
            self.step = None;
            self.sustained = false;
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
        let mailbox = Arc::new(Mailbox::default());
        Self::spawn_on(
            Arc::clone(&mailbox),
            interval,
            native::QaAppSamples::opt_in(),
            move |tick, cancel, options| {
                let frame = source.collect(tick, cancel, options);
                mailbox.project(tick.stamp.epoch, |stream| stream.present(frame))
            },
        )
    }
    #[cfg(debug_assertions)]
    pub fn start_fixture(
        interval: impl Into<SampleInterval>,
        kind: crate::fixtures::FixtureKind,
    ) -> io::Result<Self> {
        let mut source = crate::fixtures::FixtureStream::new(kind);
        let mailbox = Arc::new(Mailbox::default());
        mailbox.lock().options.cpu40 = kind == crate::fixtures::FixtureKind::Cpu40;
        Self::spawn_on(
            Arc::clone(&mailbox),
            interval,
            None,
            move |tick, _, options| {
                mailbox.project(tick.stamp.epoch, |stream| {
                    if options.sustained {
                        return source.sustained(stream, tick.stamp, |sample| {
                            mailbox.record_example(sample, options.consent);
                        });
                    }
                    if let Some(step) = options.step {
                        source.set_next(step);
                    }
                    source.sample_in(stream, tick.stamp)
                })
            },
        )
    }
    #[cfg(test)]
    pub fn session(&self) -> &LiveSession {
        &self.session
    }
    #[cfg(test)]
    pub async fn next(&mut self) -> Option<LiveUpdate> {
        self.updates.next().await
    }
    #[cfg(test)]
    fn spawn(
        interval: impl Into<SampleInterval>,
        collect: impl FnMut(Tick, &Cancellation, SessionOptions) -> Result<DashboardSample, ClockError>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        Self::spawn_on(Arc::new(Mailbox::default()), interval, None, collect)
    }

    fn spawn_on(
        mailbox: Arc<Mailbox>,
        interval: impl Into<SampleInterval>,
        mut qa_samples: Option<native::QaAppSamples>,
        mut collect: impl FnMut(
            Tick,
            &Cancellation,
            SessionOptions,
        ) -> Result<DashboardSample, ClockError>
        + Send
        + 'static,
    ) -> io::Result<Self> {
        let sender = Publisher(Arc::clone(&mailbox));
        // Keep scheduling receipts, not 60-second projections. The delivery
        // index records one shared frame per successful worker publication.
        let worker = Worker::start(interval, move |tick, cancel| {
            let Some(options) = sender.options(tick.stamp.epoch) else {
                return;
            };
            let result = collect(tick, cancel, options);
            if cancel.cancelled() {
                return;
            }
            // Projection finishes after the native sweep. A long sweep must
            // not acquire a new freshness window when it finally completes.
            let delivered_apps =
                sender
                    .0
                    .deliver(tick.stamp, Arc::new(result), Some(options.consent));
            if let Some(progress) = &mut qa_samples
                && progress
                    .observe(delivered_apps, Instant::now(), io::stderr().lock())
                    .is_err()
            {
                // A partially written diagnostic cannot resume with a trusted count.
                qa_samples = None;
            }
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

#[cfg(all(test, debug_assertions))]
#[path = "live/freshness_tests.rs"]
mod freshness_tests;
#[cfg(test)]
#[path = "live/health_tests.rs"]
mod health_tests;
#[cfg(test)]
#[path = "live/kit_tests.rs"]
mod kit_tests;
#[cfg(test)]
#[path = "live/lifecycle_tests.rs"]
pub(crate) mod lifecycle_tests;
