//! Explicit debug-only producer inputs. Ordinary/release collection never uses these.
// allow: SIZE_OK — one deterministic fixture stream for both parallel consumers.
use crate::dashboard_model::{ClockError, DashboardSample, DashboardStream, ProducerFrame};
use mactivity::{
    apps::{AppGroup, AppSnapshot, Owner, ProcessRow, Usage},
    metrics::*,
    power::{Charge, PowerSnapshot, SensorAccess, Supply, SupplyStatus},
    sampling::SampleInterval,
    system::*,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FixtureKind {
    Cpu40,
    #[cfg(test)]
    EighteenCores,
    MissingPower,
    PowerTransitions,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard_model::{Resource, TrendKey};
    use std::{
        collections::HashSet,
        time::{Duration, Instant},
    };

    #[test]
    fn fixture_ring_frames_keep_ram_bytes_and_percent_in_the_same_sample() {
        let base = Instant::now();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        for (ix, percent) in [0, 59, 60, 84, 85, 100].into_iter().enumerate() {
            fixture.set_next(FixtureStep::Rings(Some(percent)));
            let sample = fixture
                .sample(Stamp {
                    at: base + Duration::from_secs(u64::try_from(ix).unwrap()),
                    epoch: 0,
                })
                .unwrap();
            match sample.system() {
                Observation::Measured(n) => {
                    assert_eq!(
                        n.system.memory.used.value,
                        Observation::Measured(u64::from(percent) * 160_000_000)
                    );
                    assert_eq!(
                        n.system.memory.physical.value,
                        Observation::Measured(16_000_000_000)
                    );
                }
                other => panic!("missing fixture memory: {other:?}"),
            }
        }
    }

    #[test]
    fn fixture_unique_processes_and_logical_io_subtotals_match_producer_contract() {
        let base = Instant::now();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let first = fixture.sample(Stamp { at: base, epoch: 0 }).unwrap();
        let ids: HashSet<_> = first
            .apps()
            .iter()
            .flat_map(|app| app.processes())
            .map(|p| p.id())
            .collect();
        assert_eq!(ids.len(), 14);
        let browser = first
            .app(&Owner::App("/Fixture/Browser.app".into()))
            .unwrap();
        let total: f64 = browser
            .processes()
            .iter()
            .map(|p| match p.activity().usage().read.value {
                Observation::Measured(v) => v,
                other => panic!("missing I/O: {other:?}"),
            })
            .sum();
        assert!(
            (total - 200_000.0).abs() < 1e-6,
            "members total {total} must equal the app subtotal"
        );
        fixture.set_next(FixtureStep::DeniedHelper);
        let denied = fixture
            .sample(Stamp {
                at: base + Duration::from_secs(1),
                epoch: 0,
            })
            .unwrap();
        assert_eq!(
            denied
                .app(&Owner::App("/Fixture/Browser.app".into()))
                .unwrap()
                .activity()
                .usage()
                .read
                .value,
            Observation::Partial {
                subtotal: 200_000.0,
                reason: Missing::PermissionDenied
            }
        );
    }

    #[test]
    fn fixture_stream_uses_new_values_on_one_clock_and_keeps_traces_distinct() {
        let base = Instant::now();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        fixture.sample(Stamp { at: base, epoch: 0 }).unwrap();
        let next = fixture
            .sample(Stamp {
                at: base + Duration::from_secs(1),
                epoch: 0,
            })
            .unwrap();
        let values: Vec<_> = Resource::ALL
            .into_iter()
            .map(|r| {
                let trace = next.timeline(&TrendKey::Resource(r));
                (trace.points()[0].value(), trace.points()[1].value())
            })
            .collect();
        assert_eq!(
            values[0],
            (Observation::Measured(40.0), Observation::Measured(42.0))
        );
        assert_eq!(
            values[1],
            (Observation::Measured(25.0), Observation::Measured(24.0))
        );
        assert_eq!(
            values[2],
            (Observation::Measured(50.0), Observation::Measured(50.5))
        );
    }

    #[test]
    fn fixture_transfer_totals_follow_elapsed_clock_for_network_and_storage() {
        let base = Instant::now();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        fixture.sample(Stamp { at: base, epoch: 0 }).unwrap();
        let sample = fixture
            .sample(Stamp {
                at: base + Duration::from_secs(5),
                epoch: 0,
            })
            .unwrap();
        let native = match sample.system() {
            Observation::Measured(n) => n,
            other => panic!("missing transfer fixture: {other:?}"),
        };
        for transfer in &native.transfers {
            let expected = match &transfer.incoming.scope {
                TransferScope::Interface(_) => [30_000_000, 12_500_000],
                TransferScope::PhysicalDevice(_) => [30_000_000, 15_000_000],
            };
            assert_eq!(transfer.cumulative, expected.map(Observation::Measured));
        }
    }
}
impl FixtureKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "cpu40" => Some(Self::Cpu40),
            "missing-power" => Some(Self::MissingPower),
            "power-transitions" => Some(Self::PowerTransitions),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixtureStep {
    Steady,
    RankCrossover,
    DeniedHelper,
    UnreadableHelper,
    Gap,
    ExitAndReuse,
    Rings(Option<u8>),
    MissingConsumption,
    MismatchedPower,
    ChangedConsumptionSource,
    NetworkRouteChanged,
}

/// A diagnosis tick with independent publication, CPU and pressure clocks.
pub struct DiagnosisFixture {
    pub cadence: SampleInterval,
    pub cpu: (Interval, Observation<f64>),
    pub used_bytes: Observation<u64>,
    pub pressure: (Stamp, Observation<MemoryPressure>),
    pub absent_app: Option<Owner>,
}

pub struct FixtureStream {
    kind: FixtureKind,
    step: FixtureStep,
    recovered: bool,
    sequence: u64,
    previous: Option<Stamp>,
    origin: Option<Stamp>,
    display: DashboardStream,
}
impl FixtureStream {
    pub fn new(kind: FixtureKind) -> Self {
        Self {
            kind,
            step: FixtureStep::Steady,
            recovered: false,
            sequence: 0,
            previous: None,
            origin: None,
            display: DashboardStream::default(),
        }
    }
    /// Apply at the next clock tick; the case remains active until replaced.
    pub fn set_next(&mut self, step: FixtureStep) {
        self.step = step;
        self.recovered = false;
    }
    /// The caller supplies the clock; no timer, thread or hardware is created here.
    pub fn sample(&mut self, stamp: Stamp) -> Result<DashboardSample, ClockError> {
        let mut stream = std::mem::take(&mut self.display);
        let result = self.sample_in(&mut stream, stamp);
        self.display = stream;
        result
    }

    pub(crate) fn sample_in(
        &mut self,
        stream: &mut DashboardStream,
        stamp: Stamp,
    ) -> Result<DashboardSample, ClockError> {
        let frame = self.frame(stamp, None);
        let sample = stream.present(frame)?;
        self.sequence = self.sequence.saturating_add(1);
        self.previous = Some(stamp);
        if self.origin.is_none_or(|origin| origin.epoch != stamp.epoch) {
            self.origin = Some(stamp);
        }
        Ok(sample)
    }

    /// Only the recovery crosses the latest-value mailbox. The preceding
    /// observations use the same event/index path and a fresh worker epoch.
    pub(crate) fn sustained(
        &mut self,
        stream: &mut DashboardStream,
        end: Stamp,
        mut publish: impl FnMut(&DashboardSample),
    ) -> Result<DashboardSample, ClockError> {
        use std::time::{Duration, SystemTime};
        *self = Self::new(FixtureKind::Cpu40);
        let utc = SystemTime::now();
        let mut previous = Stamp {
            at: end.at - Duration::from_secs(32),
            ..end
        };
        let initial = self
            .frame(previous, None)
            .with_wall_time(utc - Duration::from_secs(32));
        publish(&stream.present(initial)?);
        self.set_next(FixtureStep::RankCrossover);
        for remaining in (1..=31).rev() {
            let offset = Duration::from_secs(remaining);
            let stamp = Stamp {
                at: end.at - offset,
                ..end
            };
            let input = DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (
                    Interval::between(previous, stamp).ok_or(ClockError::NonAdvancing)?,
                    Observation::Measured(90.0),
                ),
                used_bytes: Observation::Measured(8_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: None,
            };
            let frame = self
                .diagnosis_frame(stamp, input)
                .with_wall_time(utc - offset);
            publish(&stream.present(frame)?);
            previous = stamp;
        }
        self.set_next(FixtureStep::Steady);
        self.recovered = true;
        self.sample_in(stream, end)
    }

    /// Builds a tick for a caller-owned stream without advancing this fixture.
    pub fn diagnosis_frame(&self, stamp: Stamp, input: DiagnosisFixture) -> ProducerFrame {
        self.frame(stamp, Some(input))
    }
}

fn reading<T, S>(scope: S, unit: Unit, stamp: Stamp, value: Observation<T>) -> Reading<T, S> {
    Reading {
        source: "fixture:explicit".into(),
        method: Method::Observed,
        unit,
        scope,
        window: Window::Point(stamp),
        value,
    }
}
fn usage<S: Clone>(scope: S, stamp: Stamp, cpu: Observation<f64>, bytes: u64) -> Usage<S> {
    Usage {
        cpu: reading(scope.clone(), Unit::Percent, stamp, cpu),
        gpu: reading(
            scope.clone(),
            Unit::MillisecondsPerSecond,
            stamp,
            Observation::Missing(Missing::Unsupported),
        ),
        received: reading(
            scope.clone(),
            Unit::BytesPerSecond,
            stamp,
            Observation::Missing(Missing::Unsupported),
        ),
        sent: reading(
            scope.clone(),
            Unit::BytesPerSecond,
            stamp,
            Observation::Missing(Missing::Unsupported),
        ),
        footprint: reading(
            scope.clone(),
            Unit::Bytes,
            stamp,
            Observation::Measured(bytes),
        ),
        read: reading(
            scope.clone(),
            Unit::BytesPerSecond,
            stamp,
            Observation::Measured(0.0),
        ),
        written: reading(
            scope,
            Unit::BytesPerSecond,
            stamp,
            Observation::Measured(0.0),
        ),
    }
}
fn group(owner: Owner, stamp: Stamp, main: f64, bytes: u64, count: i32) -> AppGroup {
    let browser = owner == Owner::App("/Fixture/Browser.app".into());
    let pid_base = match &owner {
        Owner::App(path) if path.ends_with("Browser.app") => 101,
        Owner::App(path) if path.ends_with("Editor.app") => 201,
        Owner::App(_) => 401,
        Owner::System => 501,
        Owner::Unassigned => 301,
    };
    let members = (0..count)
        .map(|ix| {
            let id = ProcessId {
                pid: pid_base + ix,
                start_unix_micros: 1,
            };
            let cpu = if ix == 0 {
                main
            } else if ix == 1 && browser {
                4.0
            } else {
                0.0
            };
            let mut activity = usage(
                id,
                stamp,
                Observation::Measured(cpu),
                if ix == 0 { bytes } else { 0 },
            );
            if ix == 0 {
                activity.read.value = Observation::Measured(200_000.0);
                activity.written.value = Observation::Measured(100_000.0);
            }
            ProcessRow {
                id,
                basename: if ix == 1 && browser {
                    "Renderer Helper".into()
                } else {
                    format!("fixture-process-{}", id.pid)
                },
                path_error: None,
                usage: activity,
            }
        })
        .collect();
    let mut activity = usage(
        owner.clone(),
        stamp,
        Observation::Measured(main + if browser { 4.0 } else { 0.0 }),
        bytes,
    );
    activity.read.value = Observation::Measured(200_000.0);
    activity.written.value = Observation::Measured(100_000.0);
    AppGroup {
        owner: owner.clone(),
        members,
        usage: activity,
    }
}
impl FixtureStream {
    fn frame(&self, stamp: Stamp, diagnosis: Option<DiagnosisFixture>) -> ProducerFrame {
        use Observation::Measured as measured;
        let cadence = diagnosis
            .as_ref()
            .map_or_else(SampleInterval::default, |d| d.cadence);
        let memory = memory_sample(&RawMemory {
            stamp,
            physical: CounterField {
                source: "fixture:physical".into(),
                value: measured(16_000_000_000),
            },
            used: CounterField {
                source: "fixture:used".into(),
                value: measured(8_000_000_000),
            },
            swap: CounterField {
                source: "fixture:swap".into(),
                value: measured(0),
            },
            pressure: measured(MemoryPressure::Normal),
        });
        let (cpu, gpu, used_bytes) = match self.sequence % 6 {
            0 => (40.0, 25.0, 8_000_000_000),
            1 => (42.0, 24.0, 8_080_000_000),
            2 => (38.0, 28.0, 7_920_000_000),
            3 => (43.0, 22.0, 8_160_000_000),
            4 => (41.0, 27.0, 8_000_000_000),
            _ => (40.0, 25.0, 7_840_000_000),
        };
        let mut memory = memory;
        memory.used.value = measured(used_bytes);
        memory.used_percent.value =
            decimal_gigabytes(measured(used_bytes)).map(|gb| 100.0 * gb / 16.0);
        let (core_values, performance): (&[f64], usize) = match self.kind {
            #[cfg(test)]
            FixtureKind::EighteenCores => (
                &[
                    60., 20., 50., 30., 70., 55., 64., 45., 67., 44., 52., 43., 19., 27., 22., 9.,
                    21., 22.,
                ],
                12,
            ),
            _ => (&[60., 20., 50., 30.], 2),
        };
        let mut system = SystemSample {
            cpu: CpuSample {
                cores: core_values
                    .iter()
                    .enumerate()
                    .map(|(id, &v)| CoreActivity {
                        busy: reading(
                            CoreId(id as u32),
                            Unit::Percent,
                            stamp,
                            measured(v + cpu - 40.0),
                        ),
                        tier: Some(if id < performance { "P" } else { "E" }.into()),
                    })
                    .collect(),
                aggregate: reading(SystemScope::Cpu, Unit::Percent, stamp, measured(cpu)),
            },
            gpu: reading(GpuId(1), Unit::Percent, stamp, measured(gpu)),
            memory,
            sensors: vec![
                reading(SensorScope::Cpu, Unit::Celsius, stamp, measured(57.0)),
                reading(
                    SensorScope::Group("fixture-performance".into()),
                    Unit::Hertz,
                    stamp,
                    measured(2_400_000_000.0),
                ),
                reading(
                    SensorScope::Gpu(GpuId(1)),
                    Unit::Celsius,
                    stamp,
                    Observation::Missing(Missing::Unsupported),
                ),
            ],
        };
        let volumes = vec![
            Volume {
                id: VolumeId(1),
                display_name: None,
                container: 1,
                mounted: true,
                startup_data: true,
                capacity_bytes: 1_000_000_000_000,
                available_bytes: 600_000_000_000,
            },
            Volume {
                id: VolumeId(2),
                display_name: Some("작업용 SSD".into()),
                container: 1,
                mounted: true,
                startup_data: false,
                capacity_bytes: 1_000_000_000_000,
                available_bytes: 600_000_000_000,
            },
        ];
        let (interface, display_name) = match self.step {
            FixtureStep::NetworkRouteChanged => ("fixture-en1", "Wi-Fi"),
            _ => ("fixture-en0", "USB Ethernet"),
        };
        let mut network = select_network(&[Interface {
            id: interface.into(),
            kind: InterfaceKind::Physical,
            active: true,
            default_route: true,
            underlying: None,
        }]);
        network
            .display_names
            .insert(interface.into(), display_name.into());
        let elapsed = self
            .origin
            .filter(|origin| origin.epoch == stamp.epoch)
            .map_or(std::time::Duration::ZERO, |origin| {
                stamp.at.saturating_duration_since(origin.at)
            });
        // Keep subsecond clock precision; cumulative fixture counters saturate at u64.
        let transferred = |bytes_per_second: u32| {
            elapsed
                .as_secs()
                .saturating_mul(u64::from(bytes_per_second))
                .saturating_add(
                    u64::from(elapsed.subsec_nanos()) * u64::from(bytes_per_second) / 1_000_000_000,
                )
        };
        let transfers = [
            (
                TransferScope::Interface(interface.into()),
                2_000_000,
                500_000,
            ),
            (TransferScope::PhysicalDevice(7), 2_000_000, 1_000_000),
        ]
        .into_iter()
        .map(|(scope, incoming, outgoing)| TransferSample {
            incoming: reading(
                scope.clone(),
                Unit::BytesPerSecond,
                stamp,
                measured(f64::from(incoming)),
            ),
            outgoing: reading(
                scope,
                Unit::BytesPerSecond,
                stamp,
                measured(f64::from(outgoing)),
            ),
            cumulative: [
                measured(20_000_000u64.saturating_add(transferred(incoming))),
                measured(10_000_000u64.saturating_add(transferred(outgoing))),
            ],
        })
        .collect();
        match self.step {
            FixtureStep::Rings(value) => {
                let percent = value.map_or(Observation::Missing(Missing::Unavailable), |v| {
                    measured(f64::from(v))
                });
                system.cpu.aggregate.value = percent;
                system.gpu.value = percent;
                system.memory.used_percent.value = percent;
                system.memory.used.value = value
                    .map_or(Observation::Missing(Missing::Unavailable), |v| {
                        measured(u64::from(v) * 160_000_000)
                    });
                for core in &mut system.cpu.cores {
                    core.busy.value = percent;
                }
            }
            FixtureStep::Steady
            | FixtureStep::RankCrossover
            | FixtureStep::DeniedHelper
            | FixtureStep::UnreadableHelper
            | FixtureStep::Gap
            | FixtureStep::ExitAndReuse
            | FixtureStep::MissingConsumption
            | FixtureStep::MismatchedPower
            | FixtureStep::ChangedConsumptionSource
            | FixtureStep::NetworkRouteChanged => {}
        }
        if let Some(input) = &diagnosis {
            let window = Window::Interval(input.cpu.0);
            system.cpu.aggregate.window = window;
            system.cpu.aggregate.value = input.cpu.1;
            for core in &mut system.cpu.cores {
                core.busy.window = window;
                core.busy.value = input.cpu.1;
            }
            system.memory.used.value = input.used_bytes;
            system.memory.used_percent.value =
                decimal_gigabytes(input.used_bytes).map(|gb| 100.0 * gb / 16.0);
            system.memory.pressure.window = Window::Point(input.pressure.0);
            system.memory.pressure.value = input.pressure.1;
        }
        let native = NativeSample {
            system,
            volumes: select_volumes(&volumes),
            network,
            transfers,
            started: stamp,
            finished: stamp,
            sensor_attempts: Vec::new(),
            queries: Vec::new(),
        };
        let watts = |point, source: &'static str, value| {
            let mut r = reading(point, Unit::Watts, stamp, measured(value));
            r.source = source.into();
            r
        };
        let mut power = PowerSnapshot {
            sensors: SensorAccess::Connected,
            status: SupplyStatus {
                window: Window::Point(stamp),
                supply: measured(Supply::Adapter),
                present: measured(true),
                charge: measured(Charge::Charging),
                percent: measured(75.0),
            },
            battery: watts(PowerPoint::BatteryFlow, "fixture:battery-terminal", 17.0),
            input: watts(PowerPoint::MacInputDc, "fixture:dc-input", 52.0),
            consumption: watts(PowerPoint::WholeMacConsumption, "fixture:whole-mac", 29.0),
            rating: watts(PowerPoint::AdapterRating, "fixture:adapter-rating", 100.0),
        };
        let mut apps = AppSnapshot {
            stamp,
            logical_cpus: Ok(4),
            groups: vec![
                group(
                    Owner::App("/Fixture/Browser.app".into()),
                    stamp,
                    20.0,
                    1_000_000_000,
                    12,
                ),
                group(
                    Owner::App("/Fixture/Editor.app".into()),
                    stamp,
                    3.0,
                    2_000_000_000,
                    1,
                ),
                group(Owner::Unassigned, stamp, 5.0, 500_000_000, 1),
            ],
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            unreadable_pids: Vec::new(),
        };
        match self.kind {
            FixtureKind::Cpu40 => {}
            #[cfg(test)]
            FixtureKind::EighteenCores => {}
            FixtureKind::MissingPower => {
                power.battery.value = Observation::Missing(Missing::Unavailable);
                power.input.value = Observation::Missing(Missing::PermissionDenied);
                power.consumption.value = Observation::Missing(Missing::Unsupported);
                power.status.charge = measured(Charge::NotCharging);
            }
            FixtureKind::PowerTransitions => match self.sequence % 4 {
                0 => {}
                1 => {
                    power.status.supply = measured(Supply::Battery);
                    power.status.charge = measured(Charge::Discharging);
                    power.battery.value = measured(-12.0);
                    power.input.value = Observation::Missing(Missing::Unavailable);
                    power.rating.value = Observation::Missing(Missing::Unavailable);
                    power.consumption.value = measured(12.0);
                }
                2 => {
                    power.status.charge = measured(Charge::NotCharging);
                    power.battery.value = Observation::Missing(Missing::Unavailable);
                    power.input.value = Observation::Missing(Missing::Unavailable);
                    power.consumption.value = Observation::Missing(Missing::Unsupported);
                }
                _ => {
                    power.status.charge = measured(Charge::Discharging);
                    power.battery.value = measured(-6.0);
                    power.input.value = measured(23.0);
                }
            },
        }
        match self.step {
            FixtureStep::RankCrossover => {
                apps.groups[0].usage.cpu.value = measured(6.0);
                apps.groups[0].members[0].usage.cpu.value = measured(2.0);
                apps.groups[0].usage.footprint.value = measured(3_000_000_000);
                apps.groups[0].members[0].usage.footprint.value = measured(3_000_000_000);
                apps.groups[1].usage.cpu.value = measured(32.0);
                apps.groups[1].members[0].usage.cpu.value = measured(32.0);
                apps.groups[1].usage.footprint.value = measured(800_000_000);
                apps.groups[1].members[0].usage.footprint.value = measured(800_000_000);
                apps.groups.push(group(
                    Owner::App("/Fixture/New.app".into()),
                    stamp,
                    1.0,
                    100_000_000,
                    1,
                ));
            }
            FixtureStep::DeniedHelper => {
                let child = &mut apps.groups[0].members[1].usage;
                child.cpu.value = Observation::Missing(Missing::PermissionDenied);
                child.footprint.value = Observation::Missing(Missing::PermissionDenied);
                child.read.value = Observation::Missing(Missing::PermissionDenied);
                child.written.value = Observation::Missing(Missing::PermissionDenied);
                let app = &mut apps.groups[0].usage;
                app.cpu.value = Observation::Partial {
                    subtotal: 20.0,
                    reason: Missing::PermissionDenied,
                };
                app.footprint.value = Observation::Partial {
                    subtotal: 1_000_000_000,
                    reason: Missing::PermissionDenied,
                };
                app.read.value = Observation::Partial {
                    subtotal: 200_000.0,
                    reason: Missing::PermissionDenied,
                };
                app.written.value = Observation::Partial {
                    subtotal: 100_000.0,
                    reason: Missing::PermissionDenied,
                };
                apps.skipped_denied = 1;
            }
            FixtureStep::UnreadableHelper => {
                let group = &mut apps.groups[0];
                let pid = group.members.remove(1).id.pid;
                group.usage.cpu.value = Observation::Partial {
                    subtotal: 20.0,
                    reason: Missing::PermissionDenied,
                };
                apps.record_skip(pid, Missing::PermissionDenied);
            }
            FixtureStep::ExitAndReuse => {
                let child = &mut apps.groups[0].members[1];
                child.id.start_unix_micros = 2;
                child.usage = usage(child.id, stamp, measured(4.0), 0);
            }
            FixtureStep::MissingConsumption => {
                power.consumption.value = Observation::Missing(Missing::Unsupported)
            }
            FixtureStep::MismatchedPower => {
                if let Some(previous) = self.previous {
                    power.battery.window = Window::Point(previous);
                }
            }
            FixtureStep::ChangedConsumptionSource => {
                power.consumption.source = "fixture:whole-mac-replacement".into()
            }
            FixtureStep::Gap => {
                power.status.supply = Observation::Missing(Missing::Unavailable);
                power.status.charge = Observation::Missing(Missing::Unavailable);
                for reading in [&mut power.battery, &mut power.input, &mut power.consumption] {
                    reading.value = Observation::Missing(Missing::Unavailable);
                }
                return ProducerFrame::new(stamp)
                    .with_interval(cadence)
                    .with_system(Observation::Missing(Missing::Unavailable))
                    .with_apps(Err(Missing::Unavailable))
                    .with_power(power);
            }
            FixtureStep::Steady | FixtureStep::Rings(_) | FixtureStep::NetworkRouteChanged => {}
        }
        if self.recovered {
            let editor = Owner::App("/Fixture/Editor.app".into());
            apps.groups.retain(|group| group.owner != editor);
        }
        if let Some(input) = diagnosis {
            apps.groups
                .retain(|g| input.absent_app.as_ref() != Some(&g.owner));
            let window = Window::Interval(input.cpu.0);
            for group in &mut apps.groups {
                group.usage.cpu.window = window;
                for member in &mut group.members {
                    member.usage.cpu.window = window;
                }
            }
        }
        ProducerFrame::new(stamp)
            .with_interval(cadence)
            .with_system(measured(native))
            .with_apps(Ok(apps))
            .with_power(power)
    }
}
