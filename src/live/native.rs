use super::SessionOptions;
use crate::dashboard_model::ProducerFrame;
use mactivity::{
    apps::AppSampler,
    metrics::Stamp,
    power::PowerAdapter,
    sampling::{Cancellation, Tick},
    system::SystemCollector,
};
use std::{
    io::{self, Write},
    time::Instant,
};

#[derive(Default)]
pub(super) struct QaAppSamples {
    count: u64,
    last_delivery: Option<Instant>,
}
impl QaAppSamples {
    pub(super) fn opt_in() -> Option<Self> {
        (std::env::var_os("MACTIVITY_QA_APP_SAMPLES").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(Self::default)
    }

    pub(super) fn observe(
        &mut self,
        delivered_apps: bool,
        at: Instant,
        mut output: impl Write,
    ) -> io::Result<()> {
        if delivered_apps {
            self.count = self.count.saturating_add(1);
            let gap_ms = self
                .last_delivery
                .replace(at)
                .map_or(0, |last| at.saturating_duration_since(last).as_millis());
            writeln!(output, "MACTIVITY_QA_APP_SAMPLES {} {gap_ms}", self.count)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct NativeSampler {
    system: SystemCollector,
    apps: AppSampler,
    power: PowerAdapter,
}
impl NativeSampler {
    pub(super) fn collect(
        &mut self,
        tick: Tick,
        cancel: &Cancellation,
        options: SessionOptions,
    ) -> ProducerFrame {
        self.system.advanced_sensors = options.advanced;
        self.power.set_advanced(options.advanced);
        let system = self.system.collect_native(tick.stamp, cancel);
        let apps = self.apps.sample(
            Stamp {
                at: Instant::now(),
                epoch: tick.stamp.epoch,
            },
            || cancel.cancelled(),
        );
        let power = self.power.sample(tick.stamp);
        // Only the epoch is common. Every producer retains its real acquisition
        // windows, and the model aligns power to its independently acquired status.
        ProducerFrame::new(Stamp {
            at: Instant::now(),
            epoch: tick.stamp.epoch,
        })
        .with_interval(tick.interval)
        .with_system(system)
        .with_apps(apps)
        .with_power(power)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::Mailbox;
    use mactivity::{
        apps::{AppGroup, AppSnapshot, Owner, Usage},
        metrics::{Method, Missing, Observation, Reading, Unit, Window},
    };
    use std::{sync::Arc, time::Duration};

    #[test]
    fn diagnostic_counts_only_delivered_nonempty_app_samples() {
        let stamp = Stamp {
            at: Instant::now(),
            epoch: 0,
        };
        let mailbox = Mailbox::default();
        let mut progress = QaAppSamples::default();
        let mut output = Vec::new();
        let mut publish = |stamp: Stamp, apps, wake_before_delivery| {
            let projection = mailbox.project(stamp.epoch, |stream| {
                stream.present(ProducerFrame::new(stamp).with_apps(apps))
            });
            if wake_before_delivery {
                assert!(projection.is_ok());
                mailbox.reset(1);
            }
            let delivered_apps = mailbox.deliver(stamp, Arc::new(projection), None);
            progress
                .observe(delivered_apps, stamp.at, &mut output)
                .unwrap();
        };
        let empty = |stamp| AppSnapshot {
            stamp,
            logical_cpus: Ok(1),
            groups: Vec::new(),
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            unreadable_pids: Vec::new(),
        };
        let at = |secs, epoch| Stamp {
            at: stamp.at + Duration::from_secs(secs),
            epoch,
        };
        publish(stamp, Ok(empty(stamp)), false);
        let sample = |stamp| {
            let rate = |unit| Reading {
                source: "fixture".into(),
                scope: Owner::System,
                window: Window::Point(stamp),
                method: Method::Derived,
                value: Observation::Missing(Missing::Pending),
                unit,
            };
            let mut sweep = empty(stamp);
            sweep.groups.push(AppGroup {
                owner: Owner::System,
                members: Vec::new(),
                usage: Usage {
                    cpu: rate(Unit::Percent),
                    gpu: rate(Unit::MillisecondsPerSecond),
                    received: rate(Unit::BytesPerSecond),
                    sent: rate(Unit::BytesPerSecond),
                    footprint: Reading {
                        source: "fixture".into(),
                        scope: Owner::System,
                        window: Window::Point(stamp),
                        method: Method::Observed,
                        value: Observation::Measured(1u64),
                        unit: Unit::Bytes,
                    },
                    read: rate(Unit::BytesPerSecond),
                    written: rate(Unit::BytesPerSecond),
                },
            });
            sweep
        };
        publish(at(1, 0), Ok(sample(at(1, 0))), false);
        publish(at(1, 0), Ok(sample(at(1, 0))), false); // Non-advancing projection.
        publish(at(2, 0), Err(Missing::Stale), false);
        publish(at(7, 0), Ok(sample(at(1, 0))), false); // App data discarded by projection.
        publish(at(8, 0), Ok(sample(at(8, 0))), true); // Wake between projection and publication.
        publish(at(9, 1), Ok(sample(at(9, 1))), false);
        assert_eq!(
            output,
            b"MACTIVITY_QA_APP_SAMPLES 1 0\nMACTIVITY_QA_APP_SAMPLES 2 8000\n"
        );
    }
}
