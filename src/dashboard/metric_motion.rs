use super::{
    core_motion::{Fill, fraction},
    visual::scalar,
};
use mactivity::metrics::Observation;
use std::time::{Duration, Instant};

const RECOVERY: Duration = Duration::from_millis(120);

#[derive(Clone, Copy)]
pub(super) struct MetricMotion {
    pub(super) arc: Option<f32>,
    pub(super) opacity: f32,
    pub(super) moving: bool,
}

impl Default for MetricMotion {
    fn default() -> Self {
        Self {
            arc: None,
            opacity: 1.,
            moving: false,
        }
    }
}

#[derive(Default)]
pub(super) struct MetricTransition {
    fill: Option<Fill>,
    recovery: RecoveryFade,
}

impl MetricTransition {
    pub(super) fn update(&mut self, reading: Observation<f64>, now: Instant, duration: Duration) {
        let measured = matches!(reading, Observation::Measured(value) if value.is_finite());
        let Some(target) = scalar(reading).map(fraction) else {
            *self = Self::default();
            return;
        };
        if measured
            && self.recovery.measured
            && let Some(fill) = &mut self.fill
        {
            fill.retarget(target, now, duration);
        } else {
            self.fill = Some(Fill::Still(target));
        }
        self.recovery.update(measured, now, !duration.is_zero());
    }

    pub(super) fn at(&self, now: Instant) -> MetricMotion {
        let (arc, moving) = self.fill.as_ref().map_or((None, false), |fill| {
            let (value, moving) = fill.at(now);
            (Some(value), moving)
        });
        let recovery = self.recovery.opacity(now);
        MetricMotion {
            arc,
            opacity: recovery.unwrap_or(1.),
            moving: moving || recovery.is_some(),
        }
    }
}

#[derive(Default)]
pub(super) struct RecoveryFade {
    measured: bool,
    started: Option<Instant>,
}

impl RecoveryFade {
    pub(super) fn update(&mut self, measured: bool, now: Instant, animate: bool) {
        if !measured || !animate {
            self.started = None;
        } else if !self.measured {
            self.started = Some(now);
        }
        self.measured = measured;
    }

    pub(super) fn opacity(&self, now: Instant) -> Option<f32> {
        self.started
            .and_then(|at| progress(at, now, RECOVERY))
            .map(|t| 1. - 0.24 * (1. - t).powi(2))
    }
}

pub(super) fn progress(start: Instant, now: Instant, duration: Duration) -> Option<f32> {
    let elapsed = now.saturating_duration_since(start);
    (elapsed < duration).then(|| elapsed.as_secs_f32() / duration.as_secs_f32())
}

#[cfg(test)]
mod tests {
    use super::MetricTransition;
    use mactivity::metrics::{Missing, Observation};
    use std::time::{Duration, Instant};

    #[test]
    fn recovered_value_starts_at_real_geometry_and_only_appears_once() {
        let at = Instant::now();
        let mut motion = MetricTransition::default();
        let duration = Duration::from_millis(180);
        motion.update(Observation::Measured(72.), at, duration);
        let first = motion.at(at);
        assert_eq!(first.arc, Some(0.72));
        assert!(first.opacity < 1.);
        let next = at + Duration::from_millis(80);
        let opacity = motion.at(next).opacity;
        motion.update(Observation::Measured(40.), next, duration);
        assert_eq!(motion.at(next).opacity, opacity);
        assert_eq!(motion.at(next).arc, first.arc);
        let settled = next + duration;
        let end = motion.at(settled);
        assert_eq!(end.arc, Some(0.4));
        assert_eq!(end.opacity, 1.);
        assert!(!end.moving);

        motion.update(
            Observation::Missing(Missing::Unavailable),
            settled,
            duration,
        );
        assert!(motion.at(settled).arc.is_none());
        motion.update(Observation::Measured(80.), settled, duration);
        assert_eq!(motion.at(settled).arc, Some(0.8));
        assert!(motion.at(settled).opacity < 1.);
    }
}
