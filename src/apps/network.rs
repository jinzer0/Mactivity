use super::{APP_NETWORK, NET_RX, NET_TX};
use crate::metrics::{Method, Observation, ProcessId, Reading, Stamp, Unit, Window};

pub(super) struct Counters {
    pub(super) received_bytes: Reading<u64, ProcessId>,
    pub(super) sent_bytes: Reading<u64, ProcessId>,
}

// rusage_info_v0..v6 has no process network byte totals. A nettop PID
// summary has not been corroborated for the same instance and interval.
// Date the gaps only; never restamp old totals or substitute interface I/O.
pub(super) fn counters(id: ProcessId, stamp: Stamp) -> Counters {
    let gap = |source: &'static str| Reading {
        source: source.into(),
        method: Method::Observed,
        unit: Unit::Bytes,
        scope: id,
        window: Window::Point(stamp),
        value: Observation::Missing(APP_NETWORK),
    };
    Counters {
        received_bytes: gap(NET_RX),
        sent_bytes: gap(NET_TX),
    }
}
