//! Units, measurement points and identity are producer data, not display heuristics.
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    pub at: Instant,
    /// Worker-local generation. A wake invalidates all previous counter baselines.
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interval {
    start: Stamp,
    end: Stamp,
}

impl Interval {
    pub fn between(start: Stamp, end: Stamp) -> Option<Self> {
        (start.epoch == end.epoch && end.at > start.at).then_some(Self { start, end })
    }
    pub fn elapsed(self) -> Duration {
        self.end.at - self.start.at
    }
    pub const fn start(self) -> Stamp {
        self.start
    }
    pub const fn end(self) -> Stamp {
        self.end
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Missing {
    Pending,
    Unavailable,
    Unsupported,
    PermissionDenied,
    Disabled,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Observation<T> {
    Measured(T),
    Partial { subtotal: T, reason: Missing },
    Missing(Missing),
}

impl<T> Observation<T> {
    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> Observation<U> {
        match self {
            Self::Measured(v) => Observation::Measured(convert(v)),
            Self::Partial { subtotal, reason } => Observation::Partial {
                subtotal: convert(subtotal),
                reason,
            },
            Self::Missing(reason) => Observation::Missing(reason),
        }
    }
    pub fn as_ref(&self) -> Observation<&T> {
        match self {
            Self::Measured(v) => Observation::Measured(v),
            Self::Partial { subtotal, reason } => Observation::Partial {
                subtotal,
                reason: *reason,
            },
            Self::Missing(reason) => Observation::Missing(*reason),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Window {
    Point(Stamp),
    Interval(Interval),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    Watts,
    Percent,
    Bytes,
    BytesPerSecond,
    Celsius,
    Hertz,
    Nanoseconds,
    MillisecondsPerSecond,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerPoint {
    BatteryFlow,
    MacInputDc,
    WholeMacConsumption,
    AdapterRating,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method {
    Observed,
    Derived,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading<T, S> {
    /// Native field/channel or derivation inputs, not just the subsystem name.
    pub source: Cow<'static, str>,
    pub method: Method,
    pub unit: Unit,
    pub scope: S,
    pub window: Window,
    pub value: Observation<T>,
}

impl<T, S> Reading<T, S> {
    pub fn in_window(&self, window: Window) -> Observation<&T> {
        if self.window == window {
            self.value.as_ref()
        } else {
            Observation::Missing(Missing::Stale)
        }
    }
}

pub type PowerReading = Reading<f64, PowerPoint>;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CoreId(pub u32);
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ProcessId {
    pub pid: i32,
    pub start_unix_micros: u64,
}

#[derive(Clone, Debug)]
pub struct CoreActivity {
    pub busy: Reading<f64, CoreId>,
    pub tier: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ProcessCounters {
    pub id: ProcessId,
    pub stamp: Stamp,
    /// Cumulative CPU of this instance alone; never child-inclusive.
    pub cpu_ns: CounterField,
    /// Instantaneous footprint, not a cumulative rate input.
    pub footprint_bytes: CounterField,
    pub read_bytes: CounterField,
    pub written_bytes: CounterField,
    pub gpu_ns: Reading<u64, ProcessId>,
    pub received_bytes: Reading<u64, ProcessId>,
    pub sent_bytes: Reading<u64, ProcessId>,
}

/// Raw per-instance field. Unit is fixed by its `ProcessCounters` field.
#[derive(Clone, Debug)]
pub struct CounterField {
    pub source: Cow<'static, str>,
    pub value: Observation<u64>,
}
