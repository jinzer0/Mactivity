use super::*;
use mactivity::system::{MemoryPressure, PressureReading, SystemScope};
use std::time::Instant;

mod discharge;
mod load;
mod query;
pub(super) use load::{Insights, LoadTracker};
pub use load::{LoadEvent, NotificationCooldown};
pub use query::{HISTORY_SPAN, HistoryIndex, HistoryView};

/// Identity of one publication, independent of the clocks of its producers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SampleKey {
    epoch: u64,
    sequence: u64,
}

impl SampleKey {
    pub(super) const fn new(epoch: u64, sequence: u64) -> Self {
        Self { epoch, sequence }
    }

    pub const fn epoch(self) -> u64 {
        self.epoch
    }

    pub const fn sequence(self) -> u64 {
        self.sequence
    }
}

/// One complete measurement. CPU is device percent; RAM is footprint bytes.
#[derive(Debug)]
#[non_exhaustive]
pub struct HistoricalLeader<T> {
    pub app: Arc<AppIdentity>,
    pub value: T,
    pub window: Window,
}

/// Only the three leaders retain identities; partial groups become counts by reason.
#[derive(Debug)]
#[non_exhaustive]
pub struct HistoricalRanking<T> {
    pub leaders: Vec<HistoricalLeader<T>>,
    pub unit: Unit,
    pub status: LeaderStatus,
    pub system: Observation<T>,
    pub unassigned: Observation<T>,
    pub partial: Vec<(Missing, usize)>,
    pub missing: Vec<(Missing, usize)>,
}

impl<T> HistoricalRanking<T> {
    fn capture(
        ranking: AppRanking<T>,
        unit: Unit,
        window: impl Fn(&Owner) -> Option<Window>,
    ) -> Self {
        let mut partial = Vec::new();
        for bound in ranking.partial {
            match partial
                .iter_mut()
                .find(|(reason, _)| *reason == bound.reason)
            {
                Some((_, count)) => *count += 1,
                None => partial.push((bound.reason, 1)),
            }
        }
        let leaders = ranking
            .leaders
            .into_iter()
            .filter_map(|entry| {
                Some(HistoricalLeader {
                    window: window(&entry.app.owner)?,
                    app: entry.app,
                    value: entry.value,
                })
            })
            .collect();
        Self {
            leaders,
            unit,
            status: ranking.status,
            system: ranking.system,
            unassigned: ranking.unassigned,
            partial,
            missing: ranking.missing,
        }
    }
}

/// Shared by the graph, the cursor and any events from this publication.
/// The individual windows, not the publication stamp, describe acquisition.
pub struct HistoricalSample {
    key: SampleKey,
    stamp: Stamp,
    wall_time: SystemTime,
    cpu: TrendDatum,
    ram: TrendDatum,
    pressure: PressureReading,
    used_bytes: Observation<u64>,
    physical_bytes: Observation<u64>,
    cpu_ranking: HistoricalRanking<f64>,
    ram_ranking: HistoricalRanking<u64>,
    skipped: [usize; 3],
}

impl HistoricalSample {
    pub(super) fn capture(sample: &DashboardSample) -> Self {
        let stamp = sample.stamp;
        let cpu = TrendKey::Resource(Resource::Cpu);
        let ram = TrendKey::Resource(Resource::Ram);
        let (cpu, ram, used_bytes, physical_bytes) = match sample.system() {
            Observation::Measured(native)
            | Observation::Partial {
                subtotal: native, ..
            } => {
                let memory = &native.system.memory;
                let bytes = |reading: &Reading<u64, SystemScope>| {
                    if reading.unit == Unit::Bytes {
                        sample.in_sweep(current_value(reading, stamp))
                    } else {
                        Observation::Missing(Missing::Unavailable)
                    }
                };
                let percent = |key, reading| {
                    let mut datum = TrendDatum::reading(key, reading, stamp);
                    datum.value = match sample.in_sweep(datum.value) {
                        Observation::Measured(n) | Observation::Partial { subtotal: n, .. }
                            if datum.unit != Unit::Percent || !(0.0..=100.0).contains(&n) =>
                        {
                            Observation::Missing(Missing::Unavailable)
                        }
                        value => value,
                    };
                    datum
                };
                (
                    percent(cpu, &native.system.cpu.aggregate),
                    percent(ram, &memory.used_percent),
                    bytes(&memory.used),
                    bytes(&memory.physical),
                )
            }
            Observation::Missing(reason) => (
                TrendDatum::gap(cpu, stamp, reason),
                TrendDatum::gap(ram, stamp, reason),
                Observation::Missing(reason),
                Observation::Missing(reason),
            ),
        };
        Self {
            key: sample.key,
            stamp,
            wall_time: sample.wall_time,
            cpu,
            ram,
            pressure: sample.pressure_reading(),
            used_bytes,
            physical_bytes,
            cpu_ranking: HistoricalRanking::capture(sample.cpu_ranking(), Unit::Percent, |owner| {
                Some(sample.app(owner)?.activity.usage.cpu.window)
            }),
            ram_ranking: HistoricalRanking::capture(sample.ram_ranking(), Unit::Bytes, |owner| {
                Some(sample.app(owner)?.activity.usage.footprint.window)
            }),
            skipped: sample.skipped,
        }
    }

    pub const fn key(&self) -> SampleKey {
        self.key
    }

    pub const fn stamp(&self) -> Stamp {
        self.stamp
    }

    pub const fn wall_time(&self) -> SystemTime {
        self.wall_time
    }

    pub const fn cpu_percent(&self) -> Observation<f64> {
        self.cpu.value
    }

    pub const fn cpu_window(&self) -> Window {
        self.cpu.window
    }

    pub const fn ram_percent(&self) -> Observation<f64> {
        self.ram.value
    }

    pub const fn ram_window(&self) -> Window {
        self.ram.window
    }

    pub const fn used_bytes(&self) -> Observation<u64> {
        self.used_bytes
    }

    pub const fn physical_bytes(&self) -> Observation<u64> {
        self.physical_bytes
    }

    pub const fn pressure(&self) -> &PressureReading {
        &self.pressure
    }

    pub const fn cpu_ranking(&self) -> &HistoricalRanking<f64> {
        &self.cpu_ranking
    }

    pub const fn ram_ranking(&self) -> &HistoricalRanking<u64> {
        &self.ram_ranking
    }

    pub const fn skipped(&self) -> [usize; 3] {
        self.skipped
    }
}

impl TrendFrame {
    fn datum(&self, key: &TrendKey) -> Option<&TrendDatum> {
        match key {
            TrendKey::Resource(Resource::Cpu) => Some(&self.sample.cpu),
            TrendKey::Resource(Resource::Ram) => Some(&self.sample.ram),
            TrendKey::Power(PowerPoint::BatteryFlow) => self.battery.as_ref(),
            _ => self.values.iter().find(|d| &d.key == key),
        }
    }
}

impl DashboardSample {
    fn in_sweep<T>(&self, value: Observation<T>) -> Observation<T> {
        match (self.system(), value) {
            (Observation::Partial { reason, .. }, Observation::Measured(subtotal)) => {
                Observation::Partial { subtotal, reason }
            }
            (_, value) => value,
        }
    }

    fn pressure_reading(&self) -> PressureReading {
        match self.system() {
            Observation::Measured(native)
            | Observation::Partial {
                subtotal: native, ..
            } => {
                let mut reading = native.system.memory.pressure.clone();
                reading.value = if is_fresh(reading.window, self.stamp) {
                    self.in_sweep(reading.value)
                } else {
                    Observation::Missing(Missing::Stale)
                };
                reading
            }
            Observation::Missing(reason) => PressureReading {
                source: "",
                method: Method::Observed,
                scope: SystemScope::Memory,
                window: Window::Point(self.stamp),
                value: Observation::Missing(reason),
            },
        }
    }

    pub fn memory_pressure(&self) -> Observation<MemoryPressure> {
        self.pressure_reading().value
    }
}

#[cfg(all(test, debug_assertions))]
mod tests;
