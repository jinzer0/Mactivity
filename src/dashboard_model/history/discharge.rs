use super::*;

impl DashboardSample {
    /// Magnitude at the battery terminal, not simultaneous status or a rail total.
    pub fn discharge_watts(&self) -> Option<f64> {
        discharge(self.history.last()?.battery.as_ref()?)
    }

    pub const fn discharge_average_watts(&self) -> Option<f64> {
        self.insights.discharge_average
    }
}

fn discharge(datum: &TrendDatum) -> Option<f64> {
    match datum.value {
        Observation::Measured(w) if datum.unit == Unit::Watts && w.is_finite() && w < 0.0 => {
            Some(-w)
        }
        Observation::Measured(_) | Observation::Missing(_) | Observation::Partial { .. } => None,
    }
}

/// Each left reading owns the interval up to its successor. Walk the worker's
/// history, not the visible suffix: the oldest contributing point may lie outside it.
pub(super) fn average<'a>(
    mut right: &'a TrendFrame,
    earlier: impl Iterator<Item = &'a TrendFrame>,
) -> Option<f64> {
    let mut next = right.battery.as_ref()?;
    discharge(next)?;
    let mut remaining = TRACE_SPAN;
    let mut joules = 0.0;
    for left in earlier {
        let reading = left.battery.as_ref()?;
        let watts = discharge(reading)?;
        if !right.connects(left, (reading.view(), next.view())) {
            return None;
        }
        let elapsed = window_end(next.window)
            .at
            .duration_since(window_end(reading.window).at);
        joules += watts * elapsed.min(remaining).as_secs_f64();
        remaining = remaining.saturating_sub(elapsed);
        if remaining.is_zero() {
            return Some(joules / TRACE_SPAN.as_secs_f64());
        }
        right = left;
        next = reading;
    }
    None
}
