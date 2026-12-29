use super::{TracePlot, with_reason};
use crate::dashboard_model::{Resource, compact};
use mactivity::metrics::{Missing, Observation};

pub(in crate::dashboard) fn percent(value: f64) -> String {
    compact(value, "%")
}

const BYTES_PER_MB: u64 = 1_000_000;
const BYTES_PER_GB: u64 = 1_000_000_000;

pub(super) fn transfer_axis_range(peak_mb_per_sec: f32) -> String {
    if peak_mb_per_sec == 0. {
        "0.00 MB/s".into()
    } else if peak_mb_per_sec < 0.001 {
        format!("0–{}", compact(f64::from(peak_mb_per_sec) * 1e6, " B/s"))
    } else if peak_mb_per_sec < 0.01 {
        format!("0–{}", compact(f64::from(peak_mb_per_sec) * 1e3, " kB/s"))
    } else {
        format!("0.00–{peak_mb_per_sec:.2} MB/s")
    }
}

#[test]
fn transfer_axis_distinguishes_idle_and_tiny_positive_rate() {
    for (peak, label) in [
        (0., "0.00 MB/s"),
        (0.000_000_01, "0–<0.1 B/s"),
        (0.000_125, "0–125 B/s"),
        (0.002_5, "0–2.5 kB/s"),
        (0.01, "0.00–0.01 MB/s"),
    ] {
        assert_eq!(transfer_axis_range(peak), label);
    }
}

pub(in crate::dashboard) fn memory_size(bytes: u64) -> String {
    if bytes >= BYTES_PER_GB {
        compact(bytes as f64 / BYTES_PER_GB as f64, " GB")
    } else {
        compact(bytes as f64 / BYTES_PER_MB as f64, " MB")
    }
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
        (Resource::Gpu, _) => "Mac 전체 GPU 사용률",
        (Resource::Ram, _) => "메모리 용량 사용률",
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
    match (used, physical) {
        (Observation::Measured(used), Observation::Measured(physical))
            if used >= BYTES_PER_GB && physical >= BYTES_PER_GB =>
        {
            format!(
                "{} / {}",
                compact(used as f64 / BYTES_PER_GB as f64, ""),
                memory_size(physical)
            )
        }
        _ => format!(
            "{} / {}",
            observed(used, memory_size),
            observed(physical, memory_size)
        ),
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
