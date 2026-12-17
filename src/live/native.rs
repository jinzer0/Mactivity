use super::SessionOptions;
use crate::dashboard_model::{ClockError, DashboardSample, DashboardStream, ProducerFrame};
use mactivity::{
    apps::AppSampler,
    metrics::Stamp,
    power::PowerAdapter,
    sampling::{Cancellation, Tick},
    system::SystemCollector,
};
use std::time::Instant;

#[derive(Default)]
pub(super) struct NativeSampler {
    system: SystemCollector,
    apps: AppSampler,
    power: PowerAdapter,
    stream: DashboardStream,
}
impl NativeSampler {
    pub(super) fn sample(
        &mut self,
        tick: Tick,
        cancel: &Cancellation,
        options: SessionOptions,
    ) -> Result<DashboardSample, ClockError> {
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
        self.stream.present(
            ProducerFrame::new(Stamp {
                at: Instant::now(),
                epoch: tick.stamp.epoch,
            })
            .with_interval(tick.interval)
            .with_system(system)
            .with_apps(apps)
            .with_power(power),
        )
    }
}
