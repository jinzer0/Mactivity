use super::{TracePlot, scalar, with_reason};
use crate::dashboard_model::{Resource, compact};
use mactivity::metrics::{Missing, Observation};

pub(in crate::dashboard) fn percent(value: f64) -> String {
    compact(value, "%")
}

const BYTES_PER_MB: u64 = 1_000_000;
// macOS uses binary multiples with MB and GB labels for memory.
const BYTES_PER_MIB: u64 = 1 << 20;
const BYTES_PER_GIB: u64 = 1 << 30;

pub(super) fn transfer_axis_range(peak_mb_per_sec: f32) -> String {
    if peak_mb_per_sec == 0. {
        "0.00 MB/s".into()
    } else if peak_mb_per_sec < 0.01 {
        format!(
            "0–{}",
            small_transfer_rate(f64::from(peak_mb_per_sec) * BYTES_PER_MB as f64)
        )
    } else {
        format!("0.00–{peak_mb_per_sec:.2} MB/s")
    }
}

pub(in crate::dashboard) fn transfer_rate(bytes_per_sec: Observation<f64>) -> String {
    let value = match bytes_per_sec {
        Observation::Measured(n) | Observation::Partial { subtotal: n, .. }
            if !n.is_finite() || n < 0. =>
        {
            Observation::Missing(Missing::Unavailable)
        }
        value => value,
    };
    let text = match scalar(value) {
        Some(rate) if rate > 0. && rate < 10_000. => small_transfer_rate(rate),
        Some(rate) => format!("{:.2} MB/s", rate / BYTES_PER_MB as f64),
        None => "—".into(),
    };
    with_reason(value, text)
}

fn small_transfer_rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec < 1_000. {
        compact(bytes_per_sec, " B/s")
    } else {
        compact(bytes_per_sec / 1_000., " kB/s")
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

#[test]
fn transfer_reading_distinguishes_idle_tiny_partial_and_missing_rates() {
    use super::transfer_rate;
    use Observation::{Measured, Partial};

    for (rate, label) in [
        (Measured(0.), "0.00 MB/s"),
        (Measured(125.), "125 B/s"),
        (Measured(2_500.), "2.5 kB/s"),
        (Measured(10_000.), "0.01 MB/s"),
        (Measured(2_500_000.), "2.50 MB/s"),
        (
            Partial {
                subtotal: 0.01,
                reason: Missing::PermissionDenied,
            },
            "<0.1 B/s · 일부 측정: 권한 없음",
        ),
        (Observation::Missing(Missing::Stale), "— · 갱신 지연"),
        (Measured(-1.), "— · 측정 불가"),
        (Measured(f64::NAN), "— · 측정 불가"),
    ] {
        assert_eq!(transfer_rate(rate), label);
    }
}

pub(in crate::dashboard) fn memory_size(bytes: u64) -> String {
    if bytes >= BYTES_PER_GIB {
        compact(bytes as f64 / BYTES_PER_GIB as f64, " GB")
    } else {
        compact(bytes as f64 / BYTES_PER_MIB as f64, " MB")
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
            if used >= BYTES_PER_GIB && physical >= BYTES_PER_GIB =>
        {
            format!(
                "{} / {}",
                compact(used as f64 / BYTES_PER_GIB as f64, ""),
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
