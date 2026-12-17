use super::{APP_GPU, GPU_NS};
use crate::metrics::{Method, Observation, ProcessId, Reading, Stamp, Unit, Window};

// sys/resource.h through rusage_info_v6 has no GPU execution counter.
// Mach's task_gpu_utilisation has no documented ns unit in task_info.h.
// The stamp dates the gap, not an observation of idle GPU time.
pub(super) fn counter(id: ProcessId, stamp: Stamp) -> Reading<u64, ProcessId> {
    Reading {
        source: GPU_NS.into(),
        method: Method::Observed,
        unit: Unit::Nanoseconds,
        scope: id,
        window: Window::Point(stamp),
        value: Observation::Missing(APP_GPU),
    }
}
