use super::visual::{scalar, system};
use crate::dashboard_model::DashboardSample;
use mactivity::metrics::{CoreId, Observation};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct CoreMotion {
    fills: BTreeMap<CoreId, Fill>,
    epoch: Option<u64>,
}

impl CoreMotion {
    pub(super) fn update(
        &mut self,
        sample: Option<&DashboardSample>,
        now: Instant,
        duration: Duration,
    ) {
        let epoch = sample.map(|sample| sample.stamp().epoch);
        if self.epoch != epoch {
            self.fills.clear();
            self.epoch = epoch;
        }
        let native = match system(sample) {
            Observation::Measured(native)
            | Observation::Partial {
                subtotal: native, ..
            } => native,
            Observation::Missing(_) => {
                self.fills.clear();
                return;
            }
        };
        let cores = &native.system.cpu.cores;
        self.fills
            .retain(|id, _| cores.iter().any(|core| core.busy.scope == *id));
        for core in cores {
            let id = core.busy.scope;
            let Some(value) = scalar(core.busy.value) else {
                self.fills.remove(&id);
                continue;
            };
            let to = fraction(value);
            let fill = self.fills.entry(id).or_insert(Fill::Still(to));
            fill.retarget(to, now, duration);
        }
    }

    pub(super) fn at(&self, id: CoreId, value: f64, now: Instant) -> (f32, bool) {
        self.fills
            .get(&id)
            .map_or_else(|| (fraction(value), false), |fill| fill.at(now))
    }
}

pub(super) fn fraction(value: f64) -> f32 {
    (value.clamp(0., 100.) / 100.) as f32
}

pub(super) enum Fill {
    Still(f32),
    Moving {
        from: f32,
        to: f32,
        start: Instant,
        duration: Duration,
    },
}

impl Fill {
    pub(super) fn retarget(&mut self, to: f32, now: Instant, duration: Duration) {
        if duration.is_zero() {
            *self = Self::Still(to);
        } else if (self.target() - to).abs() > f32::EPSILON {
            let (from, _) = self.at(now);
            *self = Self::Moving {
                from,
                to,
                start: now,
                duration,
            };
        }
    }

    fn target(&self) -> f32 {
        match *self {
            Self::Still(value) | Self::Moving { to: value, .. } => value,
        }
    }

    pub(super) fn at(&self, now: Instant) -> (f32, bool) {
        match *self {
            Self::Still(value) => (value, false),
            Self::Moving {
                from,
                to,
                start,
                duration,
            } => {
                let elapsed = now.saturating_duration_since(start);
                if elapsed >= duration {
                    return (to, false);
                }
                let t = elapsed.as_secs_f32() / duration.as_secs_f32();
                let progress = t * t * (3. - 2. * t);
                (from + (to - from) * progress, true)
            }
        }
    }
}
