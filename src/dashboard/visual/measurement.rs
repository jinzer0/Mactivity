use super::{TracePlot, with_reason};
use crate::dashboard_model::{Resource, compact};
use mactivity::metrics::{Missing, Observation};

pub(in crate::dashboard) fn percent(value: f64) -> String {
    compact(value, "%")
}

pub(in crate::dashboard) fn megabytes(bytes: u64) -> String {
    compact(bytes as f64 / 1_000_000., " MB")
}

pub(in crate::dashboard) fn resource_percent(
    resource: Resource,
    value: Observation<f64>,
) -> (&'static str, Observation<f64>, String) {
    let value = match value {
        Observation::Measured(n) | Observation::Partial { subtotal: n, .. }
            if !(0. ..=100.).contains(&n) =>
        {
            Observation::Missing(Missing::Unavailable)
        }
        value => value,
    };
    let label = match (resource, value) {
        // CpuDelta omits unmatched cores from both tick sums, not just the numerator.
        (Resource::Cpu, Observation::Partial { subtotal, .. }) => {
            return (
                "측정된 코어 사용률",
                value,
                with_reason(value, percent(subtotal)),
            );
        }
        (Resource::Cpu, _) => "전체 CPU 사용률",
        (Resource::Gpu, _) => "GPU 장치 사용률",
        (Resource::Ram, _) => "메모리 사용률",
    };
    (label, value, observed(value, percent))
}

impl TracePlot {
    pub(in crate::dashboard) fn measured(value: Observation<f64>) -> Option<f64> {
        match value {
            Observation::Measured(n) => n.is_finite().then_some(n),
            Observation::Partial { .. } | Observation::Missing(_) => None,
        }
    }
}

pub(in crate::dashboard) fn observed<T: Copy>(
    value: Observation<T>,
    display: impl FnOnce(T) -> String,
) -> String {
    let text = match value {
        Observation::Measured(n) => display(n),
        Observation::Partial { subtotal, .. } => {
            let text = display(subtotal);
            if text.starts_with('<') {
                format!("측정분 {text}")
            } else {
                format!("{text} 이상")
            }
        }
        Observation::Missing(_) => "—".into(),
    };
    with_reason(value, text)
}

pub(in crate::dashboard) fn memory_capacity(
    used: Observation<u64>,
    physical: Observation<u64>,
) -> String {
    let gb = |n| n as f64 / 1_000_000_000.;
    match (used, physical) {
        (Observation::Measured(used), Observation::Measured(physical)) => {
            format!(
                "{} / {}",
                compact(gb(used), ""),
                compact(gb(physical), " GB")
            )
        }
        _ => {
            let display = |n| compact(gb(n), " GB");
            format!(
                "{} / {}",
                observed(used, display),
                observed(physical, display)
            )
        }
    }
}

pub(in crate::dashboard) fn measurement_text<T: Copy>(
    value: Observation<T>,
    display: impl FnOnce(T) -> String,
) -> String {
    match value {
        Observation::Measured(value)
        | Observation::Partial {
            subtotal: value, ..
        } => display(value),
        Observation::Missing(_) => "—".into(),
    }
}
