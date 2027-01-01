//! System telemetry: native observations retain identity, source, scope and time.
// allow: SIZE_OK — the assigned boundary is one adapter file plus its contract tests.
use crate::{
    metrics::*,
    sampling::{Cancellation, Rate},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct CoreTicks {
    pub id: CoreId,
    pub tier: Option<String>,
    pub user: u64,
    pub system: u64,
    pub nice: u64,
    pub idle: u64,
}

#[derive(Clone, Debug)]
pub struct RawCpuSnapshot {
    pub stamp: Stamp,
    pub cores: Vec<CoreTicks>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemScope {
    Cpu,
    Memory,
}

#[derive(Clone, Debug)]
pub struct CpuSample {
    pub cores: Vec<CoreActivity>,
    pub aggregate: Reading<f64, SystemScope>,
}

#[derive(Default)]
pub struct CpuDelta {
    previous: Option<RawCpuSnapshot>,
}

fn pending<T, S>(scope: S, unit: Unit, window: Window) -> Reading<T, S> {
    Reading {
        source: "no matching native observation".into(),
        method: Method::Derived,
        unit,
        scope,
        window,
        value: Observation::Missing(Missing::Pending),
    }
}

impl CpuDelta {
    /// Requires fresh baselines after reset, wake, missing ticks or changed IDs.
    pub fn reset(&mut self) {
        self.previous = None;
    }

    /// Pair raw host tick counters by CoreId; emit cores in stable ID order.
    pub fn observe(&mut self, raw: &RawCpuSnapshot) -> CpuSample {
        let interval = self
            .previous
            .as_ref()
            .and_then(|old| Interval::between(old.stamp, raw.stamp));
        let window = interval.map_or(Window::Point(raw.stamp), Window::Interval);
        let old: BTreeMap<_, _> = self
            .previous
            .as_ref()
            .into_iter()
            .flat_map(|s| &s.cores)
            .map(|c| (c.id, c))
            .collect();
        let current: BTreeMap<_, _> = raw.cores.iter().map(|c| (c.id, c)).collect();
        let mut busy_sum = 0u128;
        let mut total_sum = 0u128;
        let mut incomplete = false;
        let cores = current
            .values()
            .map(|core| {
                let delta = interval
                    .and_then(|_| old.get(&core.id))
                    .and_then(|previous| {
                        let user = core.user.checked_sub(previous.user)?;
                        let system = core.system.checked_sub(previous.system)?;
                        let nice = core.nice.checked_sub(previous.nice)?;
                        let idle = core.idle.checked_sub(previous.idle)?;
                        let busy = u128::from(user) + u128::from(system) + u128::from(nice);
                        let total = busy + u128::from(idle);
                        (total > 0).then_some((busy, total))
                    });
                let mut reading = pending(core.id, Unit::Percent, window);
                reading.source = "host_processor_info:PROCESSOR_CPU_LOAD_INFO".into();
                reading.value = match delta {
                    Some((busy, total)) => {
                        busy_sum += busy;
                        total_sum += total;
                        Observation::Measured(100.0 * busy as f64 / total as f64)
                    }
                    None => {
                        incomplete = true;
                        Observation::Missing(Missing::Pending)
                    }
                };
                CoreActivity {
                    busy: reading,
                    tier: core.tier.clone(),
                }
            })
            .collect();
        let mut aggregate = pending(SystemScope::Cpu, Unit::Percent, window);
        aggregate.source = "host_processor_info:PROCESSOR_CPU_LOAD_INFO".into();
        if total_sum > 0 {
            let percent = 100.0 * busy_sum as f64 / total_sum as f64;
            aggregate.value = if incomplete {
                Observation::Partial {
                    subtotal: percent,
                    reason: Missing::Pending,
                }
            } else {
                Observation::Measured(percent)
            };
        }
        // An out-of-order snapshot invalidates, rather than rewinds, the baseline.
        self.previous = if self
            .previous
            .as_ref()
            .is_some_and(|p| p.stamp.epoch == raw.stamp.epoch && p.stamp.at >= raw.stamp.at)
        {
            None
        } else {
            Some(raw.clone())
        };
        CpuSample { cores, aggregate }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryPressure {
    Normal,
    Warning,
    Critical,
}

#[derive(Clone, Debug)]
pub struct RawMemory {
    pub stamp: Stamp,
    pub physical: CounterField,
    pub used: CounterField,
    pub swap: CounterField,
    pub pressure: Observation<MemoryPressure>,
}

#[derive(Clone, Debug)]
pub struct PressureReading {
    pub source: &'static str,
    pub method: Method,
    pub scope: SystemScope,
    pub window: Window,
    pub value: Observation<MemoryPressure>,
}

#[derive(Clone, Debug)]
pub struct MemorySample {
    pub physical: Reading<u64, SystemScope>,
    pub used: Reading<u64, SystemScope>,
    pub swap: Reading<u64, SystemScope>,
    pub used_percent: Reading<f64, SystemScope>,
    pub pressure: PressureReading,
}

pub fn memory_sample(raw: &RawMemory) -> MemorySample {
    let window = Window::Point(raw.stamp);
    let bytes = |field: &CounterField| Reading {
        source: field.source.clone(),
        method: Method::Observed,
        unit: Unit::Bytes,
        scope: SystemScope::Memory,
        window,
        value: field.value,
    };
    let percent = match (raw.used.value, raw.physical.value) {
        (Observation::Missing(reason) | Observation::Partial { reason, .. }, _)
        | (_, Observation::Missing(reason) | Observation::Partial { reason, .. }) => {
            Observation::Missing(reason)
        }
        (_, Observation::Measured(0)) => Observation::Missing(Missing::Unavailable),
        (Observation::Measured(used), Observation::Measured(physical)) => {
            Observation::Measured(100.0 * used as f64 / physical as f64)
        }
    };
    let mut used_percent = pending(SystemScope::Memory, Unit::Percent, window);
    used_percent.source = format!("{} / {}", raw.used.source, raw.physical.source).into();
    used_percent.value = percent;
    let mut used = bytes(&raw.used);
    used.method = Method::Derived;
    MemorySample {
        physical: bytes(&raw.physical),
        used,
        swap: bytes(&raw.swap),
        used_percent,
        // Native pressure is categorical; it is not a percentage or a byte count.
        pressure: PressureReading {
            source: "sysctl:kern.memorystatus_vm_pressure_level",
            method: Method::Observed,
            scope: SystemScope::Memory,
            window,
            value: raw.pressure,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub id: VolumeId,
    /// A public mount's single display component, never a mount path.
    pub display_name: Option<String>,
    pub container: u64,
    pub mounted: bool,
    pub startup_data: bool,
    pub capacity_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug)]
pub struct VolumeSelection {
    pub default: Observation<Volume>,
    pub detail: Vec<Volume>,
}

pub fn select_volumes(volumes: &[Volume]) -> VolumeSelection {
    let detail: Vec<_> = volumes.iter().filter(|v| v.mounted).cloned().collect();
    let mut candidates = detail.iter().filter(|v| v.startup_data);
    let default = match (candidates.next(), candidates.next()) {
        (Some(v), None) => Observation::Measured(v.clone()),
        _ => Observation::Missing(Missing::Unavailable),
    };
    VolumeSelection { default, detail }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterfaceKind {
    Physical,
    Tunnel,
    Loopback,
}

#[derive(Clone, Debug)]
pub struct Interface {
    pub id: String,
    pub kind: InterfaceKind,
    pub active: bool,
    pub default_route: bool,
    pub underlying: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NetworkSelection {
    /// Exactly one verified physical source, or a reason; never physical + VPN.
    pub default: Observation<String>,
    pub detail: Vec<String>,
    /// Localized metadata keyed by BSD identity, independent of rate baselines.
    pub display_names: BTreeMap<String, String>,
}

pub fn select_network(interfaces: &[Interface]) -> NetworkSelection {
    let active: Vec<_> = interfaces
        .iter()
        .filter(|i| i.active && i.kind != InterfaceKind::Loopback)
        .collect();
    let defaults: BTreeSet<_> = active
        .iter()
        .filter(|i| i.default_route)
        .filter_map(|i| match i.kind {
            InterfaceKind::Physical => Some(i.id.clone()),
            InterfaceKind::Tunnel => i.underlying.as_ref().and_then(|id| {
                active
                    .iter()
                    .find(|p| p.id == *id && p.kind == InterfaceKind::Physical)
                    .map(|p| p.id.clone())
            }),
            InterfaceKind::Loopback => None,
        })
        .collect();
    let unresolved = active.iter().any(|i| {
        i.default_route
            && i.kind == InterfaceKind::Tunnel
            && !i.underlying.as_ref().is_some_and(|id| {
                active
                    .iter()
                    .any(|p| p.id == *id && p.kind == InterfaceKind::Physical)
            })
    });
    NetworkSelection {
        default: if defaults.len() == 1 && !unresolved {
            defaults.into_iter().next().map_or(
                Observation::Missing(Missing::Unavailable),
                Observation::Measured,
            )
        } else {
            Observation::Missing(Missing::Unavailable)
        },
        detail: active.iter().map(|i| i.id.clone()).collect(),
        display_names: BTreeMap::new(),
    }
}

#[derive(Clone, Debug)]
pub struct BlockDevice {
    pub id: u64,
    pub physical: bool,
    pub parent: Option<u64>,
}

pub fn physical_devices(devices: &[BlockDevice]) -> Vec<u64> {
    devices
        .iter()
        .filter(|d| d.physical && d.parent.is_none())
        .map(|d| d.id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferScope {
    PhysicalDevice(u64),
    Interface(String),
}

#[derive(Clone, Debug)]
pub struct RawTransfer {
    pub scope: TransferScope,
    pub stamp: Stamp,
    /// Storage read / network receive, cumulative bytes.
    pub incoming: CounterField,
    /// Storage write / network send, cumulative bytes.
    pub outgoing: CounterField,
}

#[derive(Clone, Debug)]
pub struct TransferSample {
    pub incoming: Reading<f64, TransferScope>,
    pub outgoing: Reading<f64, TransferScope>,
    pub cumulative: [Observation<u64>; 2],
}

#[derive(Default)]
pub struct TransferDelta {
    incoming: Rate<(TransferScope, std::borrow::Cow<'static, str>)>,
    outgoing: Rate<(TransferScope, std::borrow::Cow<'static, str>)>,
    previous: Option<(TransferScope, Stamp)>,
}

impl TransferDelta {
    pub fn reset(&mut self) {
        self.incoming.reset();
        self.outgoing.reset();
        self.previous = None;
    }

    /// Rates retain bytes/s internally and the actual observation interval.
    pub fn observe(&mut self, raw: &RawTransfer) -> TransferSample {
        let window = self
            .previous
            .as_ref()
            .filter(|(id, _)| id == &raw.scope)
            .and_then(|(_, stamp)| Interval::between(*stamp, raw.stamp))
            .map_or(Window::Point(raw.stamp), Window::Interval);
        let incoming = self.incoming.observe(
            (raw.scope.clone(), raw.incoming.source.clone()),
            raw.stamp,
            raw.incoming.value,
        );
        let outgoing = self.outgoing.observe(
            (raw.scope.clone(), raw.outgoing.source.clone()),
            raw.stamp,
            raw.outgoing.value,
        );
        self.previous = Some((raw.scope.clone(), raw.stamp));
        let reading = |field: &CounterField, value| Reading {
            source: field.source.clone(),
            method: Method::Derived,
            unit: Unit::BytesPerSecond,
            scope: raw.scope.clone(),
            window,
            value,
        };
        TransferSample {
            incoming: reading(&raw.incoming, incoming),
            outgoing: reading(&raw.outgoing, outgoing),
            cumulative: [raw.incoming.value, raw.outgoing.value],
        }
    }
}

pub fn decimal_megabytes_per_second(bytes_per_second: Observation<f64>) -> Observation<f64> {
    bytes_per_second.map(|v| v / 1_000_000.0)
}

pub fn decimal_gigabytes(bytes: Observation<u64>) -> Observation<f64> {
    bytes.map(|v| v as f64 / 1_000_000_000.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuId(pub u64);

pub fn gpu_sample(
    readings: &[Reading<f64, GpuId>],
    id: GpuId,
    window: Window,
) -> Reading<f64, GpuId> {
    match readings.iter().find(|r| r.scope == id) {
        Some(r) => {
            let mut r = r.clone();
            if r.window != window {
                r.value = Observation::Missing(Missing::Stale);
                r.window = window;
            }
            r
        }
        None => {
            let mut r = pending(id, Unit::Percent, window);
            r.method = Method::Observed;
            r.value = Observation::Missing(Missing::Unsupported);
            r
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SensorScope {
    Cpu,
    Core(CoreId),
    Group(String),
    Gpu(GpuId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorKind {
    Temperature,
    CurrentClock,
    RatedClock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorUnit {
    Celsius,
    Megahertz,
    Hertz,
}

#[derive(Clone, Debug)]
pub struct RawSensor {
    pub scope: SensorScope,
    pub kind: SensorKind,
    pub unit: SensorUnit,
    pub source: &'static str,
    pub method: Method,
    pub window: Window,
    pub value: Observation<f64>,
}

#[derive(Clone, Debug)]
pub struct SensorRequest {
    pub scope: SensorScope,
    pub kind: SensorKind,
    pub window: Window,
}

/// Normalize native units, retain exact scope/source, reject mismatching windows.
pub fn sensor_sample(
    readings: &[RawSensor],
    request: SensorRequest,
    enabled: bool,
) -> Reading<f64, SensorScope> {
    let unit = match request.kind {
        SensorKind::Temperature => Unit::Celsius,
        SensorKind::CurrentClock | SensorKind::RatedClock => Unit::Hertz,
    };
    let mut result = pending(request.scope.clone(), unit, request.window);
    result.method = Method::Observed;
    result.value = Observation::Missing(Missing::Unsupported);
    if !enabled {
        result.value = Observation::Missing(Missing::Disabled);
        return result;
    }
    if let Some(raw) = readings
        .iter()
        .find(|s| s.scope == request.scope && s.kind == request.kind)
    {
        result.source = raw.source.into();
        result.method = raw.method;
        result.value = if raw.window != request.window {
            Observation::Missing(Missing::Stale)
        } else {
            match (request.kind, raw.unit) {
                (SensorKind::Temperature, SensorUnit::Celsius)
                | (SensorKind::CurrentClock | SensorKind::RatedClock, SensorUnit::Hertz) => {
                    raw.value
                }
                (SensorKind::CurrentClock | SensorKind::RatedClock, SensorUnit::Megahertz) => {
                    raw.value.map(|v| v * 1_000_000.0)
                }
                _ => Observation::Missing(Missing::Unavailable),
            }
        };
    }
    result
}

/// Display only the actual sensor scope and observed value, or an em dash.
pub fn sensor_text(reading: &Reading<f64, SensorScope>) -> String {
    match reading.value {
        Observation::Measured(v) => match reading.unit {
            Unit::Celsius => format!("{v:.0}°C"),
            Unit::Hertz => {
                let prefix = match reading.scope {
                    SensorScope::Group(_) => "그룹 ",
                    _ => "",
                };
                format!("{prefix}{:.1} GHz", v / 1_000_000_000.0)
            }
            _ => "—".into(),
        },
        Observation::Partial { .. } | Observation::Missing(_) => "—".into(),
    }
}

#[derive(Clone, Debug)]
pub struct RawSystemSnapshot {
    pub cpu: RawCpuSnapshot,
    pub memory: RawMemory,
    pub gpu: Vec<Reading<f64, GpuId>>,
    pub sensors: Vec<RawSensor>,
}

#[derive(Clone, Debug)]
pub struct SystemSample {
    pub cpu: CpuSample,
    pub gpu: Reading<f64, GpuId>,
    pub memory: MemorySample,
    pub sensors: Vec<Reading<f64, SensorScope>>,
}

#[derive(Default)]
pub struct SystemCollector {
    /// Session-local opt-in. Native baseline collection must not depend on it.
    pub advanced_sensors: bool,
    cpu: CpuDelta,
    transfers: Vec<(TransferScope, TransferDelta)>,
    native_clock: Option<native::ClockSnapshot>,
    native_temperature: native::TemperatureSession,
    native_tiers: Option<Vec<Option<&'static str>>>,
}

impl SystemCollector {
    /// Read-only native entry point. The worker supplies its cancellation token.
    pub fn collect_native(
        &mut self,
        stamp: Stamp,
        cancel: &Cancellation,
    ) -> Observation<NativeSample> {
        let started = Stamp {
            at: std::time::Instant::now(),
            epoch: stamp.epoch,
        };
        let mut native = match native::acquire(started, self, cancel) {
            Ok(raw) => raw,
            Err(reason) => {
                self.cpu.reset();
                self.transfers.clear();
                self.native_clock = None;
                return Observation::Missing(reason);
            }
        };
        if let Some(clock) = native.clock.take() {
            native
                .system
                .sensors
                .extend(native::clock_sensors(self.native_clock.as_ref(), &clock));
            self.native_clock = Some(clock);
        } else {
            self.native_clock = None;
        }
        let mut system = match self.observe(&native.system, cancel) {
            Observation::Measured(system) => system,
            Observation::Missing(reason) | Observation::Partial { reason, .. } => {
                return Observation::Missing(reason);
            }
        };
        if let Some(reason) = native.queries.iter().find_map(|q| match q.outcome {
            Observation::Missing(reason)
                if q.source == "host_processor_info:PROCESSOR_CPU_LOAD_INFO" =>
            {
                Some(reason)
            }
            _ => None,
        }) {
            system.cpu.aggregate.value = Observation::Missing(reason);
        }
        self.transfers
            .retain(|(scope, _)| native.transfers.iter().any(|t| &t.scope == scope));
        let mut transfers = Vec::with_capacity(native.transfers.len());
        for raw in &native.transfers {
            if cancel.cancelled() {
                self.cpu.reset();
                self.transfers.clear();
                return Observation::Missing(Missing::Stale);
            }
            let index = match self
                .transfers
                .iter()
                .position(|(scope, _)| scope == &raw.scope)
            {
                Some(i) => i,
                None => {
                    self.transfers
                        .push((raw.scope.clone(), TransferDelta::default()));
                    self.transfers.len() - 1
                }
            };
            transfers.push(self.transfers[index].1.observe(raw));
        }
        Observation::Measured(NativeSample {
            system,
            volumes: select_volumes(&native.volumes),
            network: native.network,
            transfers,
            started,
            finished: Stamp {
                at: std::time::Instant::now(),
                epoch: stamp.epoch,
            },
            sensor_attempts: std::mem::take(&mut native.sensor_attempts),
            queries: native.queries,
        })
    }

    pub fn observe(
        &mut self,
        raw: &RawSystemSnapshot,
        cancel: &Cancellation,
    ) -> Observation<SystemSample> {
        if cancel.cancelled() {
            self.cpu.reset();
            self.native_clock = None;
            self.transfers.clear();
            return Observation::Missing(Missing::Stale);
        }
        let window = Window::Point(raw.cpu.stamp);
        let gpu_id = raw.gpu.first().map_or(GpuId(0), |g| g.scope);
        let mut requests = vec![
            (SensorScope::Cpu, SensorKind::Temperature),
            (SensorScope::Cpu, SensorKind::CurrentClock),
            (SensorScope::Gpu(gpu_id), SensorKind::Temperature),
            (SensorScope::Gpu(gpu_id), SensorKind::CurrentClock),
        ];
        for sensor in &raw.sensors {
            if !requests.contains(&(sensor.scope.clone(), sensor.kind)) {
                requests.push((sensor.scope.clone(), sensor.kind));
            }
        }
        Observation::Measured(SystemSample {
            cpu: self.cpu.observe(&raw.cpu),
            gpu: gpu_sample(
                &raw.gpu,
                gpu_id,
                raw.gpu.first().map_or(window, |g| g.window),
            ),
            memory: memory_sample(&raw.memory),
            sensors: requests
                .into_iter()
                .map(|(scope, kind)| {
                    let sensor_window = raw
                        .sensors
                        .iter()
                        .find(|s| s.scope == scope && s.kind == kind)
                        .map_or(window, |s| s.window);
                    sensor_sample(
                        &raw.sensors,
                        SensorRequest {
                            scope,
                            kind,
                            window: sensor_window,
                        },
                        self.advanced_sensors,
                    )
                })
                .collect(),
        })
    }
}

#[derive(Debug)]
pub struct NativeSample {
    pub system: SystemSample,
    pub volumes: VolumeSelection,
    pub network: NetworkSelection,
    pub transfers: Vec<TransferSample>,
    pub started: Stamp,
    pub finished: Stamp,
    pub sensor_attempts: Vec<String>,
    /// Query success is not a claim that the queried metric was available.
    pub queries: Vec<NativeQuery>,
}

#[derive(Debug)]
pub struct NativeQuery {
    pub source: &'static str,
    pub window: Window,
    pub outcome: Observation<()>,
}

mod native {
    use super::*;
    use crate::power::Smc;
    use std::{
        ffi::{CStr, c_char, c_void},
        mem::size_of,
        ptr,
        time::{Duration, Instant},
    };

    type Ref = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: Ref);
        fn CFGetTypeID(value: Ref) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        safe fn CFDataGetTypeID() -> usize;
        fn CFDataGetLength(data: Ref) -> isize;
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
        fn CFStringGetCString(value: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFNumberGetValue(value: Ref, kind: isize, result: *mut c_void) -> u8;
        fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> Ref;
        fn IOServiceGetMatchingServices(port: u32, matching: Ref, iterator: *mut u32) -> i32;
        fn IOIteratorNext(iterator: u32) -> u32;
        fn IOObjectRelease(object: u32) -> i32;
        fn IORegistryEntryFromPath(port: u32, path: *const c_char) -> u32;
        fn IORegistryEntryGetChildIterator(
            entry: u32,
            plane: *const c_char,
            iterator: *mut u32,
        ) -> i32;
        fn IORegistryEntryGetRegistryEntryID(entry: u32, id: *mut u64) -> i32;
        fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: Ref,
            allocator: Ref,
            options: u32,
        ) -> Ref;
        fn IORegistryEntryGetParentEntry(entry: u32, plane: *const c_char, parent: *mut u32)
        -> i32;
        fn IOObjectConformsTo(object: u32, class: *const c_char) -> u32;
    }
    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyValue(store: Ref, key: Ref) -> Ref;
        fn SCNetworkInterfaceCopyAll() -> Ref;
        fn SCNetworkInterfaceGetBSDName(interface: Ref) -> Ref;
        fn SCNetworkInterfaceGetLocalizedDisplayName(interface: Ref) -> Ref;
        fn SCNetworkInterfaceGetInterface(interface: Ref) -> Ref;
    }
    unsafe extern "C" {
        fn mach_host_self() -> u32;
        static mach_task_self_: u32;
        fn mach_port_deallocate(task: u32, name: u32) -> i32;
        fn host_page_size(host: u32, size: *mut u32) -> i32;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    // Create/Copy results are owned; dictionary/array Get results remain borrowed
    // until their parent is dropped. No native reference escapes acquire().
    struct Cf(Ref);
    impl Cf {
        fn owned(value: Ref) -> Option<Self> {
            std::ptr::NonNull::new(value.cast_mut()).map(|p| Self(p.as_ptr()))
        }
        fn string(text: &CStr) -> Option<Self> {
            // SAFETY: CStr is terminated, UTF-8 CF encoding; allocator NULL means default.
            Self::owned(unsafe {
                CFStringCreateWithCString(ptr::null(), text.as_ptr(), 0x0800_0100)
            })
        }
    }
    impl Drop for Cf {
        fn drop(&mut self) {
            // SAFETY: self owns exactly one non-null Create/Copy reference.
            unsafe { CFRelease(self.0) };
        }
    }
    struct Io(u32);
    impl Drop for Io {
        fn drop(&mut self) {
            // SAFETY: each Io owns a distinct nonzero returned send right.
            unsafe { IOObjectRelease(self.0) };
        }
    }
    fn text(value: Ref) -> Option<String> {
        // SAFETY: all nonnull values come from CF APIs and their owner is live.
        unsafe {
            if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
                return None;
            }
            let mut buffer = [0u8; 256];
            if CFStringGetCString(value, buffer.as_mut_ptr().cast(), 256, 0x0800_0100) == 0 {
                return None;
            }
            let end = buffer.iter().position(|&b| b == 0)?;
            std::str::from_utf8(&buffer[..end]).ok().map(str::to_owned)
        }
    }
    fn number(value: Ref) -> Option<f64> {
        // SAFETY: runtime type check precedes the CFNumber conversion into f64.
        unsafe {
            if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
                return None;
            }
            let mut result = 0.0f64;
            (CFNumberGetValue(value, 13, (&mut result as *mut f64).cast()) != 0
                && result.is_finite())
            .then_some(result)
        }
    }
    fn integer(value: Ref) -> Option<u64> {
        // SAFETY: type check and signed range check preserve integer counter precision.
        unsafe {
            if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
                return None;
            }
            let mut result = 0i64;
            if CFNumberGetValue(value, 4, (&mut result as *mut i64).cast()) == 0 {
                return None;
            }
            u64::try_from(result).ok()
        }
    }
    fn get(dict: Ref, name: &CStr) -> Ref {
        let Some(key) = Cf::string(name) else {
            return ptr::null();
        };
        // SAFETY: Get returns a borrowed child; callers keep dict alive throughout use.
        unsafe {
            if dict.is_null() || CFGetTypeID(dict) != CFDictionaryGetTypeID() {
                return ptr::null();
            }
            CFDictionaryGetValue(dict, key.0)
        }
    }
    fn property(entry: &Io, name: &CStr) -> Option<Cf> {
        let key = Cf::string(name)?;
        // SAFETY: entry/key remain live; Create returns a retained reference.
        Cf::owned(unsafe { IORegistryEntryCreateCFProperty(entry.0, key.0, ptr::null(), 0) })
    }
    fn id(entry: &Io) -> Option<u64> {
        let mut id = 0;
        // SAFETY: live entry, valid output pointer.
        (unsafe { IORegistryEntryGetRegistryEntryID(entry.0, &mut id) } == 0).then_some(id)
    }
    fn services(class: &CStr) -> Result<Option<Io>, Missing> {
        // SAFETY: class is terminated. GetMatchingServices consumes the dictionary,
        // including on failure; only returned nonzero iterators are owned here.
        unsafe {
            let matching = IOServiceMatching(class.as_ptr());
            if matching.is_null() {
                return Err(Missing::Unavailable);
            }
            let mut iterator = 0;
            let status = IOServiceGetMatchingServices(0, matching, &mut iterator);
            if status != 0 {
                return Err(io_reason(status));
            }
            Ok((iterator != 0).then(|| Io(iterator)))
        }
    }
    fn io_reason(code: i32) -> Missing {
        match code as u32 {
            0xe000_02c1 | 0xe000_02e2 => Missing::PermissionDenied,
            0xe000_02c7 => Missing::Unsupported,
            _ => Missing::Unavailable,
        }
    }
    struct Budget<'a> {
        cancel: &'a Cancellation,
        start: Instant,
    }
    impl Budget<'_> {
        fn call<T>(&self, operation: impl FnOnce() -> T) -> Result<T, Missing> {
            // This prevents starting the next call. It cannot interrupt an OS
            // RPC that has already entered the kernel or another service.
            self.check()?;
            Ok(operation())
        }

        fn check(&self) -> Result<(), Missing> {
            if self.cancel.cancelled() {
                Err(Missing::Stale)
            } else if self.start.elapsed() >= Duration::from_millis(750) {
                Err(Missing::Unavailable)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn cancellation_and_expired_budget_prevent_the_next_native_call() {
        use crate::sampling::{Activity, Worker};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let owned = Arc::clone(&calls);
        let (entered, ready) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(Activity::Inactive, move |_, cancel| {
            let expired = Budget {
                cancel,
                start: Instant::now() - Duration::from_secs(1),
            };
            let expired_result = expired.call(|| owned.fetch_add(1, Ordering::SeqCst));
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(3)).unwrap();
            let cancelled = Budget {
                cancel,
                start: Instant::now(),
            };
            let cancelled_result = cancelled.call(|| owned.fetch_add(1, Ordering::SeqCst));
            tx.send((expired_result, cancelled_result)).unwrap();
        })
        .unwrap();
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.cancel();
        release.send(()).unwrap();
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.shutdown().unwrap();
        assert_eq!(result, (Err(Missing::Unavailable), Err(Missing::Stale)));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
    fn source_result<T>(result: Result<T, Missing>) -> Result<Observation<T>, Missing> {
        match result {
            Ok(value) => Ok(Observation::Measured(value)),
            Err(Missing::Stale) => Err(Missing::Stale),
            Err(reason) => Ok(Observation::Missing(reason)),
        }
    }
    fn query<T>(
        source: &'static str,
        result: Result<T, Missing>,
        queries: &mut Vec<NativeQuery>,
    ) -> Result<Observation<T>, Missing> {
        let result = source_result(result)?;
        queries.push(NativeQuery {
            source,
            window: Window::Point(Stamp {
                at: Instant::now(),
                epoch: 0,
            }),
            outcome: result.as_ref().map(|_| ()),
        });
        Ok(result)
    }
    #[test]
    fn source_failure_is_a_field_gap_but_cancellation_aborts_publication() {
        assert_eq!(
            source_result::<u64>(Err(Missing::PermissionDenied)),
            Ok(Observation::Missing(Missing::PermissionDenied))
        );
        assert_eq!(
            source_result::<u64>(Err(Missing::Unsupported)),
            Ok(Observation::Missing(Missing::Unsupported))
        );
        assert_eq!(
            source_result::<u64>(Err(Missing::Stale)),
            Err(Missing::Stale)
        );
        assert_eq!(source_result(Ok(0u64)), Ok(Observation::Measured(0)));
    }
    fn each_service(
        class: &CStr,
        budget: &Budget<'_>,
        visit: impl FnMut(&Io) -> Result<(), Missing>,
    ) -> Result<(), Missing> {
        budget.check()?;
        let Some(iterator) = services(class)? else {
            return Ok(());
        };
        each_entry(iterator, budget, visit)
    }
    fn each_entry(
        iterator: Io,
        budget: &Budget<'_>,
        mut visit: impl FnMut(&Io) -> Result<(), Missing>,
    ) -> Result<(), Missing> {
        for _ in 0..128 {
            budget.check()?;
            // SAFETY: live iterator; Next returns a separately owned right.
            let next = unsafe { IOIteratorNext(iterator.0) };
            if next == 0 {
                return Ok(());
            }
            visit(&Io(next))?;
        }
        Err(Missing::Unavailable)
    }
    fn field(source: &'static str, value: Option<u64>) -> CounterField {
        CounterField {
            source: source.into(),
            value: value.map_or(
                Observation::Missing(Missing::Unavailable),
                Observation::Measured,
            ),
        }
    }
    fn sysctl_bytes(name: &CStr, bytes: &mut [u8]) -> Result<(), Missing> {
        let mut size = bytes.len();
        // SAFETY: fixed writable byte buffer and length; no write to the sysctl.
        let status = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut size,
                ptr::null_mut(),
                0,
            )
        };
        if status == 0 && size == bytes.len() {
            Ok(())
        } else {
            Err(match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EPERM | libc::EACCES) => Missing::PermissionDenied,
                Some(libc::ENOENT | libc::ENOTSUP) => Missing::Unsupported,
                _ => Missing::Unavailable,
            })
        }
    }
    fn sysctl_u64(name: &CStr) -> Observation<u64> {
        let mut bytes = [0; 8];
        match sysctl_bytes(name, &mut bytes) {
            Ok(()) => Observation::Measured(u64::from_ne_bytes(bytes)),
            Err(reason) => Observation::Missing(reason),
        }
    }
    struct Host(u32);
    impl Drop for Host {
        fn drop(&mut self) {
            // SAFETY: mach_host_self supplied one send right; task_self is borrowed.
            unsafe { mach_port_deallocate(mach_task_self_, self.0) };
        }
    }
    struct HostBuffer {
        data: *mut i32,
        count: u32,
    }
    impl Drop for HostBuffer {
        fn drop(&mut self) {
            if !self.data.is_null() {
                // SAFETY: Mach allocated count integer_t elements. Deallocate the
                // VM allocation, never adopt it into a Rust allocator container.
                unsafe {
                    libc::vm_deallocate(
                        mach_task_self_,
                        self.data.addr(),
                        self.count as usize * size_of::<i32>(),
                    )
                };
            }
        }
    }
    fn processor_info(flavor: i32, budget: &Budget<'_>) -> Result<(HostBuffer, u32), Missing> {
        budget.check()?;
        // SAFETY: scalar mach_host_self has no preconditions; owned below.
        let host = Host(unsafe { mach_host_self() });
        let mut processors = 0;
        let mut buffer = HostBuffer {
            data: ptr::null_mut(),
            count: 0,
        };
        // SAFETY: output pointers are valid; buffer is deallocated on every path.
        let status = unsafe {
            libc::host_processor_info(
                host.0,
                flavor,
                &mut processors,
                &mut buffer.data,
                &mut buffer.count,
            )
        };
        if status != 0 {
            #[cfg(test)]
            println!(
                "native processor query: flavor={flavor:#x} kern_return={status} returned_count={}",
                buffer.count
            );
            return Err(match status {
                2 => Missing::PermissionDenied,
                4 | 46 => Missing::Unsupported,
                _ => Missing::Unavailable,
            });
        }
        if buffer.data.is_null()
            || processors == 0
            || processors > 1024
            || buffer.count > processors * 12
        {
            return Err(Missing::Unavailable);
        }
        Ok((buffer, processors))
    }
    fn logical_tiers(
        count: usize,
        levels: [&str; 2],
        clusters: &[(usize, u8)],
    ) -> Vec<Option<&'static str>> {
        let mut tiers = vec![None; count];
        for &(id, cluster) in clusters {
            let Some(tier) = tiers.get_mut(id) else {
                continue;
            };
            // The registry's P cluster is Super on M/P chips, Performance on E/P.
            *tier = match (levels, cluster) {
                (["Super", "Performance"], b'M') | (["Performance", "Efficiency"], b'P') => {
                    Some("P")
                }
                (["Super", "Performance"], b'P') => Some("S"),
                (["Performance", "Efficiency"], b'E') => Some("E"),
                _ => None,
            };
        }
        tiers
    }

    #[test]
    fn logical_tiers_follow_registry_ids_and_performance_names() {
        for (levels, clusters, expected) in [
            (
                ["Super", "Performance"],
                [(3, b'M'), (0, b'P'), (2, b'?'), (99, b'P')],
                [Some("S"), None, None, Some("P")],
            ),
            (
                ["Performance", "Efficiency"],
                [(2, b'E'), (0, b'P'), (1, b'?'), (99, b'E')],
                [Some("P"), None, Some("E"), None],
            ),
            (
                ["Unknown", "Unknown"],
                [(0, b'P'), (1, b'M'), (2, b'?'), (99, b'E')],
                [None; 4],
            ),
        ] {
            assert_eq!(logical_tiers(4, levels, &clusters), expected, "{levels:?}");
        }
    }

    fn cluster_type(data: &Cf) -> Option<u8> {
        // SAFETY: Cf owns a non-null, live property; check its type before data access.
        if unsafe { CFGetTypeID(data.0) } != CFDataGetTypeID() {
            return None;
        }
        // SAFETY: the property is CFData. Accept a single letter with optional NUL.
        let len = usize::try_from(unsafe { CFDataGetLength(data.0) }).ok()?;
        if !matches!(len, 1 | 2) {
            return None;
        }
        // SAFETY: the CFData owner remains live while we borrow its internal bytes.
        let bytes = unsafe { CFDataGetBytePtr(data.0) };
        // SAFETY: CFData guarantees len readable bytes, with len checked above.
        match unsafe { std::slice::from_raw_parts(bytes, len) } {
            [code] | [code, 0] => Some(*code),
            _ => None,
        }
    }

    fn discover_tiers(
        count: usize,
        budget: &Budget<'_>,
    ) -> Result<Vec<Option<&'static str>>, Missing> {
        budget.check()?;
        // SAFETY: default main port and terminated path; own the nonzero send right.
        let root = unsafe { IORegistryEntryFromPath(0, c"IODeviceTree:/cpus".as_ptr()) };
        if root == 0 {
            return Ok(Vec::new());
        }
        let root = Io(root);
        let mut iterator = 0;
        budget.check()?;
        // SAFETY: live root, terminated plane, writable output; success transfers ownership.
        let status = unsafe {
            IORegistryEntryGetChildIterator(root.0, c"IODeviceTree".as_ptr(), &mut iterator)
        };
        if status != 0 || iterator == 0 {
            return Ok(Vec::new());
        }
        let mut clusters = Vec::with_capacity(count);
        each_entry(Io(iterator), budget, |entry| {
            let id = budget.call(|| property(entry, c"logical-cpu-id"))?;
            let Some(id) = id
                .and_then(|n| integer(n.0))
                .and_then(|n| usize::try_from(n).ok())
            else {
                return Ok(());
            };
            let cluster = budget.call(|| property(entry, c"cluster-type"))?;
            if let Some(code) = cluster.as_ref().and_then(cluster_type) {
                clusters.push((id, code));
            }
            Ok(())
        })?;
        let top = budget.call(|| identity("hw.perflevel0.name"))?;
        let next = budget.call(|| identity("hw.perflevel1.name"))?;
        Ok(logical_tiers(count, [&top, &next], &clusters))
    }

    fn cpu(
        stamp: Stamp,
        budget: &Budget<'_>,
        cached_tiers: &mut Option<Vec<Option<&'static str>>>,
    ) -> Result<RawCpuSnapshot, Missing> {
        let (buffer, processors) = processor_info(2, budget)?;
        if buffer.count != processors * 4 {
            return Err(Missing::Unavailable);
        }
        // SAFETY: successful Mach result owns count initialized integer_t elements.
        let ticks =
            unsafe { std::slice::from_raw_parts(buffer.data.cast::<u32>(), buffer.count as usize) };
        let stamp = Stamp {
            at: Instant::now(),
            ..stamp
        };
        // Cache even absent metadata for this session. Only cancellation invalidates ticks.
        let tiers = match cached_tiers {
            Some(tiers) => tiers,
            None => cached_tiers.insert(match discover_tiers(ticks.len() / 4, budget) {
                Ok(tiers) => tiers,
                Err(Missing::Stale) => return Err(Missing::Stale),
                Err(_) => Vec::new(),
            }),
        };
        let (records, _) = ticks.as_chunks::<4>();
        let cores = records
            .iter()
            .enumerate()
            .map(|(index, t)| CoreTicks {
                id: CoreId(index as u32),
                tier: tiers.get(index).copied().flatten().map(str::to_owned),
                user: u64::from(t[0]),
                system: u64::from(t[1]),
                idle: u64::from(t[2]),
                nice: u64::from(t[3]),
            })
            .collect();
        Ok(RawCpuSnapshot { stamp, cores })
    }
    fn memory(stamp: Stamp, budget: &Budget<'_>) -> Result<RawMemory, Missing> {
        budget.check()?;
        let physical = CounterField {
            source: "sysctl:hw.memsize".into(),
            value: sysctl_u64(c"hw.memsize"),
        };
        budget.check()?;
        // SAFETY: all-zero vm_statistics64 is valid; kernel writes at most count ints.
        let mut stats = unsafe { std::mem::zeroed::<libc::vm_statistics64>() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: host right is owned and output buffer has the declared count.
        let host = Host(unsafe { mach_host_self() });
        let status = unsafe {
            libc::host_statistics64(
                host.0,
                libc::HOST_VM_INFO64,
                (&mut stats as *mut libc::vm_statistics64).cast(),
                &mut count,
            )
        };
        budget.check()?;
        let mut page = 0;
        // SAFETY: valid host and scalar output.
        let page_status = unsafe { host_page_size(host.0, &mut page) };
        #[cfg(test)]
        println!(
            "native VM ABI: status={status} returned_count={count} supplied_count={} page_status={page_status} page_bytes={page}",
            libc::HOST_VM_INFO64_COUNT
        );
        let used = if status == 0 && page_status == 0 {
            used_memory_bytes(&stats, count, page)
        } else {
            None
        };
        budget.check()?;
        // xsw_usage = three u64 byte counts, u32 page size, boolean_t encrypted.
        let mut swap = [0; 32];
        let swap_value = match sysctl_bytes(c"vm.swapusage", &mut swap) {
            Ok(()) => Observation::Measured(u64::from_ne_bytes(
                swap[16..24].try_into().map_err(|_| Missing::Unavailable)?,
            )),
            Err(reason) => Observation::Missing(reason),
        };
        budget.check()?;
        let mut pressure = [0; 4];
        let pressure = match sysctl_bytes(c"kern.memorystatus_vm_pressure_level", &mut pressure) {
            Ok(()) => match i32::from_ne_bytes(pressure) {
                1 => Observation::Measured(MemoryPressure::Normal),
                2 => Observation::Measured(MemoryPressure::Warning),
                4 => Observation::Measured(MemoryPressure::Critical),
                _ => Observation::Missing(Missing::Unavailable),
            },
            Err(reason) => Observation::Missing(reason),
        };
        Ok(RawMemory {
            stamp: Stamp {
                at: Instant::now(),
                ..stamp
            },
            physical,
            used: field(
                "host_statistics64:(internal+wire+compressor-purgeable)*host_page_size",
                used,
            ),
            swap: CounterField {
                source: "sysctl:vm.swapusage".into(),
                value: swap_value,
            },
            pressure,
        })
    }
    fn used_memory_bytes(stats: &libc::vm_statistics64, count: u32, page: u32) -> Option<u64> {
        // XNU negotiates structure revisions: only the initialized prefix through
        // internal_page_count is required, never the SDK's latest total size.
        let required = ((std::mem::offset_of!(libc::vm_statistics64, internal_page_count)
            + size_of::<u32>())
            / size_of::<i32>()) as u32;
        if count < required || page == 0 {
            return None;
        }
        (u64::from(stats.internal_page_count)
            + u64::from(stats.wire_count)
            + u64::from(stats.compressor_page_count))
        .checked_sub(u64::from(stats.purgeable_count))
        .and_then(|p| p.checked_mul(u64::from(page)))
    }
    #[test]
    fn memory_accepts_initialized_vm_prefix_from_older_kernel() {
        // SAFETY: vm_statistics64 consists entirely of zero-valid integer fields.
        let mut stats = unsafe { std::mem::zeroed::<libc::vm_statistics64>() };
        stats.internal_page_count = 100;
        stats.wire_count = 30;
        stats.compressor_page_count = 20;
        stats.purgeable_count = 10;
        let required = ((std::mem::offset_of!(libc::vm_statistics64, internal_page_count)
            + size_of::<u32>())
            / size_of::<i32>()) as u32;
        assert_eq!(used_memory_bytes(&stats, required, 16_384), Some(2_293_760));
        assert_eq!(used_memory_bytes(&stats, required - 1, 16_384), None);
    }
    fn volume_id(stat: &libc::statfs) -> VolumeId {
        const {
            assert!(size_of::<libc::fsid_t>() == size_of::<[u32; 2]>());
        }
        // SAFETY: the SDK fsid_t is two initialized 32-bit integers; libc keeps
        // fields private. Copy its representation without creating an alias.
        let words = unsafe {
            ptr::read_unaligned((&stat.f_fsid as *const libc::fsid_t).cast::<[u32; 2]>())
        };
        VolumeId((u64::from(words[0]) << 32) | u64::from(words[1]))
    }
    fn display_name(mut name: String) -> Option<String> {
        // Keep one line and prevent bidi overrides from disguising an adjacent ID.
        name.retain(|ch| {
            !ch.is_control()
                && !matches!(ch, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        });
        let name = name.trim();
        (!matches!(name, "" | "." | "..")).then(|| name.to_owned())
    }

    fn volume_name(mount: &[u8]) -> Option<String> {
        let path = CStr::from_bytes_until_nul(mount).ok()?.to_str().ok()?;
        let name = path.strip_prefix("/Volumes/")?;
        if name.contains('/') {
            return None;
        }
        display_name(name.to_owned())
    }

    #[test]
    fn volume_names_only_expose_a_single_safe_public_mount_component() {
        assert_eq!(
            volume_name("/Volumes/ 작업\n용\u{202e} SSD \0tail".as_bytes()).as_deref(),
            Some("작업용 SSD")
        );
        for path in [
            "/System/Volumes/Data\0",
            "/Users/person/private\0",
            "/private/Volumes/docs\0",
            "/Volumes/docs/private\0",
            "/Volumes/..\0",
            "/Volumes/\n\0",
            "/Volumes/unterminated",
        ] {
            assert_eq!(volume_name(path.as_bytes()), None, "{path:?}");
        }
        assert_eq!(volume_name(b"/Volumes/\xff\0"), None);
    }

    fn volume(stat: &libc::statfs, startup_data: bool) -> Option<Volume> {
        let block = u64::from(stat.f_bsize);
        let id = volume_id(stat);
        // No container identifier is fabricated from a filesystem ID. Zero means
        // unresolved here; selection never aggregates volumes by this field.
        Some(Volume {
            id,
            display_name: volume_name(&stat.f_mntonname.map(i8::cast_unsigned)),
            container: 0,
            mounted: true,
            startup_data,
            capacity_bytes: stat.f_blocks.checked_mul(block)?,
            available_bytes: stat.f_bavail.checked_mul(block)?,
        })
    }
    fn volumes(budget: &Budget<'_>) -> Result<Vec<Volume>, Missing> {
        budget.check()?;
        // SAFETY: statfs contains only integer/char fields; output is owned here.
        let mut data = unsafe { std::mem::zeroed::<libc::statfs>() };
        let data_ok = unsafe { libc::statfs(c"/System/Volumes/Data".as_ptr(), &mut data) } == 0;
        budget.check()?;
        // getfsstat MNT_NOWAIT copies cached records, never traverses mount paths.
        let mut records: Vec<libc::statfs> = Vec::with_capacity(128);
        let bytes = (records.capacity() * size_of::<libc::statfs>()) as i32;
        // SAFETY: spare capacity is writable for bytes; set_len only after returned count.
        let count = unsafe { libc::getfsstat(records.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
        if count < 0 || count as usize > records.capacity() {
            return Err(Missing::Unavailable);
        }
        unsafe { records.set_len(count as usize) };
        let mut result: Vec<_> = records
            .iter()
            .filter_map(|stat| {
                let is_data = data_ok && volume_id(stat) == volume_id(&data);
                volume(stat, is_data)
            })
            .collect();
        if data_ok
            && !result.iter().any(|v| v.startup_data)
            && let Some(v) = volume(&data, true)
        {
            result.push(v);
        }
        Ok(result)
    }
    fn disks(stamp: Stamp, budget: &Budget<'_>) -> Result<Vec<RawTransfer>, Missing> {
        let mut result = Vec::new();
        // IOBlockStorageDriver instances below IOBlockStorageDevice represent
        // hardware driver counters, not synthesized APFS media/partitions.
        each_service(c"IOBlockStorageDriver", budget, |entry| {
            budget.check()?;
            let mut parent = 0;
            // SAFETY: live entry, output parent receives its own right.
            if unsafe { IORegistryEntryGetParentEntry(entry.0, c"IOService".as_ptr(), &mut parent) }
                != 0
                || parent == 0
            {
                return Ok(());
            }
            let parent = Io(parent);
            budget.check()?;
            // SAFETY: both native right and class string remain live.
            if unsafe { IOObjectConformsTo(parent.0, c"IOBlockStorageDevice".as_ptr()) } == 0 {
                return Ok(());
            }
            budget.check()?;
            let protocol = property(&parent, c"Protocol Characteristics");
            let interconnect = protocol
                .as_ref()
                .and_then(|p| text(get(p.0, c"Physical Interconnect")));
            if !physical_protocol(interconnect.as_deref()) {
                return Ok(());
            }
            let Some(device_id) = budget.call(|| id(&parent))? else {
                return Ok(());
            };
            if result
                .iter()
                .any(|t: &RawTransfer| t.scope == TransferScope::PhysicalDevice(device_id))
            {
                return Ok(());
            }
            budget.check()?;
            let stats = property(entry, c"Statistics");
            let read = stats
                .as_ref()
                .and_then(|s| integer(get(s.0, c"Bytes (Read)")));
            let written = stats
                .as_ref()
                .and_then(|s| integer(get(s.0, c"Bytes (Write)")));
            result.push(RawTransfer {
                scope: TransferScope::PhysicalDevice(device_id),
                stamp: Stamp {
                    at: Instant::now(),
                    ..stamp
                },
                incoming: field("IOBlockStorageDriver:Statistics:Bytes (Read)", read),
                outgoing: field("IOBlockStorageDriver:Statistics:Bytes (Write)", written),
            });
            Ok(())
        })?;
        Ok(result)
    }
    fn physical_protocol(protocol: Option<&str>) -> bool {
        matches!(
            protocol,
            Some(
                "PCI-Express"
                    | "ATA"
                    | "SATA"
                    | "SAS"
                    | "ATAPI"
                    | "USB"
                    | "FireWire"
                    | "Secure Digital"
                    | "SCSI Parallel Interface"
                    | "Fibre Channel Interface"
            )
        )
    }

    pub(super) struct ClockTicks {
        id: CoreId,
        active_mach: u64,
        cycles: u64,
    }
    pub(super) struct ClockSnapshot {
        stamp: Stamp,
        ticks: Vec<ClockTicks>,
        numer: u32,
        denom: u32,
    }
    pub(super) fn clock_sensors(
        previous: Option<&ClockSnapshot>,
        current: &ClockSnapshot,
    ) -> Vec<RawSensor> {
        let interval = previous.and_then(|p| Interval::between(p.stamp, current.stamp));
        current.ticks.iter().map(|tick| {
            let delta = previous.filter(|p| p.numer == current.numer && p.denom == current.denom)
                .and_then(|p| p.ticks.iter().find(|t| t.id == tick.id && t.cycles > 0))
                .and_then(|p| Some((tick.cycles.checked_sub(p.cycles)?, tick.active_mach.checked_sub(p.active_mach)?)));
            let value = if tick.cycles == 0 {
                Observation::Missing(Missing::Unsupported)
            } else if let (Some(_), Some((cycles, active))) = (interval, delta) {
                if active > 0 && current.numer > 0 && current.denom > 0 && cycles > 0 {
                    Observation::Measured(cycles as f64 * 1_000_000_000.0 * f64::from(current.denom) / (active as f64 * f64::from(current.numer)))
                } else { Observation::Missing(Missing::Unavailable) }
            } else { Observation::Missing(Missing::Pending) };
            RawSensor { scope: SensorScope::Core(tick.id), kind: SensorKind::CurrentClock, unit: SensorUnit::Hertz,
                source: "host_processor_info:PROCESSOR_CPU_COUNTERS_INFO:cycles/active_mach_time",
                method: Method::Derived, window: interval.map_or(Window::Point(current.stamp), Window::Interval), value }
        }).collect()
    }
    #[test]
    fn core_cycle_clock_uses_active_mach_time_and_never_invents_zero_clock() {
        let t = Instant::now();
        let previous = ClockSnapshot {
            stamp: fixtures::stamp(t, 0, 0),
            numer: 125,
            denom: 3,
            ticks: vec![
                ClockTicks {
                    id: CoreId(2),
                    active_mach: 1,
                    cycles: 10,
                },
                ClockTicks {
                    id: CoreId(9),
                    active_mach: 1,
                    cycles: 0,
                },
            ],
        };
        let current = ClockSnapshot {
            stamp: fixtures::stamp(t, 5, 0),
            numer: 125,
            denom: 3,
            ticks: vec![
                ClockTicks {
                    id: CoreId(9),
                    active_mach: 24_000_001,
                    cycles: 0,
                },
                ClockTicks {
                    id: CoreId(2),
                    active_mach: 24_000_001,
                    cycles: 2_400_000_010,
                },
            ],
        };
        let result = clock_sensors(Some(&previous), &current);
        assert_eq!(result.len(), 2);
        let core = result
            .iter()
            .find(|s| s.scope == SensorScope::Core(CoreId(2)))
            .unwrap();
        fixtures::close(core.value, 2_400_000_000.0);
        assert_eq!(core.unit, SensorUnit::Hertz);
        assert!(
            matches!(core.window, Window::Interval(i) if i.elapsed() == Duration::from_secs(5))
        );
        assert_eq!(
            result
                .iter()
                .find(|s| s.scope == SensorScope::Core(CoreId(9)))
                .unwrap()
                .value,
            Observation::Missing(Missing::Unsupported)
        );
        assert!(
            clock_sensors(None, &current)
                .iter()
                .all(|s| matches!(s.value, Observation::Missing(_)))
        );
    }

    #[test]
    fn native_block_class_alone_does_not_prove_physical_hardware() {
        assert!(physical_protocol(Some("PCI-Express")));
        assert!(!physical_protocol(Some("Virtual Interface")));
        assert!(!physical_protocol(None));
    }
    fn network(
        stamp: Stamp,
        budget: &Budget<'_>,
    ) -> Result<(NetworkSelection, Vec<RawTransfer>), Missing> {
        let mut physical = BTreeSet::new();
        each_service(c"IOEthernetInterface", budget, |entry| {
            if let Some(name) = property(entry, c"BSD Name").and_then(|p| text(p.0)) {
                physical.insert(name);
            }
            Ok(())
        })?;
        let mut defaults = BTreeSet::new();
        for name in [c"State:/Network/Global/IPv4", c"State:/Network/Global/IPv6"] {
            budget.check()?;
            if let Some(key) = Cf::string(name) {
                // SAFETY: NULL store is permitted; Copy returns a retained property.
                if let Some(global) =
                    Cf::owned(unsafe { SCDynamicStoreCopyValue(ptr::null(), key.0) })
                    && let Some(name) = text(get(global.0, c"PrimaryInterface"))
                {
                    defaults.insert(name);
                }
            }
        }
        let mut underlying = BTreeMap::new();
        let mut names = BTreeMap::new();
        budget.check()?;
        // SAFETY: CopyAll returns a retained CFArray of borrowed SC interface refs.
        if let Some(all) = Cf::owned(unsafe { SCNetworkInterfaceCopyAll() })
            && unsafe { CFGetTypeID(all.0) == CFArrayGetTypeID() }
        {
            let count = unsafe { CFArrayGetCount(all.0) }.min(128);
            for index in 0..count {
                budget.check()?;
                // SAFETY: array is live and index is in range. Get methods
                // return borrowed references valid while all is live.
                let root = unsafe { CFArrayGetValueAtIndex(all.0, index) };
                let name = text(unsafe { SCNetworkInterfaceGetBSDName(root) });
                if let Some(id) = &name {
                    // SAFETY: CopyAll keeps this SCNetworkInterface alive. Get returns a
                    // borrowed nullable CFString; text copies it before the array drops.
                    let value = budget
                        .call(|| unsafe { SCNetworkInterfaceGetLocalizedDisplayName(root) })?;
                    if let Some(label) = text(value).and_then(display_name)
                        && label != *id
                    {
                        names.insert(id.clone(), label);
                    }
                }
                let mut layer = root;
                for _ in 0..8 {
                    budget.check()?;
                    layer = unsafe { SCNetworkInterfaceGetInterface(layer) };
                    if layer.is_null() {
                        break;
                    }
                    let device = text(unsafe { SCNetworkInterfaceGetBSDName(layer) });
                    if let (Some(name), Some(device)) = (&name, device)
                        && physical.contains(&device)
                    {
                        underlying.insert(name.clone(), device);
                        break;
                    }
                }
            }
        }
        budget.check()?;
        // Bound sysctl to 1 MiB and one attempt, using 64-bit counters to avoid
        // the 32-bit if_data counters returned by getifaddrs.
        let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
        let mut data = vec![0u8; 1024 * 1024];
        let mut length = data.len();
        // SAFETY: mib and byte buffer have the exact lengths passed to sysctl.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                6,
                data.as_mut_ptr().cast(),
                &mut length,
                ptr::null_mut(),
                0,
            )
        } != 0
            || length > data.len()
        {
            return Err(Missing::Unavailable);
        }
        data.truncate(length);
        let observed = Stamp {
            at: Instant::now(),
            ..stamp
        };
        let mut interfaces = Vec::new();
        let mut transfers = Vec::new();
        let mut offset = 0;
        while offset + 4 <= data.len() && interfaces.len() < 128 {
            budget.check()?;
            let message_len = usize::from(u16::from_ne_bytes([data[offset], data[offset + 1]]));
            if message_len < 4 || offset + message_len > data.len() {
                return Err(Missing::Unavailable);
            }
            if data[offset + 3] == libc::RTM_IFINFO2 as u8 {
                if message_len < size_of::<libc::if_msghdr2>() {
                    return Err(Missing::Unavailable);
                }
                // SAFETY: length checked, read_unaligned handles packed route messages.
                let header = unsafe {
                    ptr::read_unaligned(data.as_ptr().add(offset).cast::<libc::if_msghdr2>())
                };
                let mut name = [0i8; libc::IF_NAMESIZE];
                budget.check()?;
                // SAFETY: if_indextoname writes at most IF_NAMESIZE terminated bytes.
                if !unsafe { libc::if_indextoname(u32::from(header.ifm_index), name.as_mut_ptr()) }
                    .is_null()
                {
                    let bytes: Vec<_> = name
                        .iter()
                        .take_while(|&&b| b != 0)
                        .map(|&b| b as u8)
                        .collect();
                    if let Ok(name) = String::from_utf8(bytes) {
                        let kind = if header.ifm_flags & libc::IFF_LOOPBACK != 0 {
                            InterfaceKind::Loopback
                        } else if physical.contains(&name) {
                            InterfaceKind::Physical
                        } else {
                            InterfaceKind::Tunnel
                        };
                        let active = header.ifm_flags & (libc::IFF_UP | libc::IFF_RUNNING)
                            == libc::IFF_UP | libc::IFF_RUNNING;
                        interfaces.push(Interface {
                            id: name.clone(),
                            kind,
                            active,
                            default_route: defaults.contains(&name),
                            underlying: underlying.get(&name).cloned(),
                        });
                        if active && kind != InterfaceKind::Loopback {
                            transfers.push(RawTransfer {
                                scope: TransferScope::Interface(name),
                                stamp: observed,
                                incoming: field(
                                    "sysctl:NET_RT_IFLIST2:if_data64.ifi_ibytes",
                                    Some(header.ifm_data.ifi_ibytes),
                                ),
                                outgoing: field(
                                    "sysctl:NET_RT_IFLIST2:if_data64.ifi_obytes",
                                    Some(header.ifm_data.ifi_obytes),
                                ),
                            });
                        }
                    }
                }
            }
            offset += message_len;
        }
        let mut selection = select_network(&interfaces);
        names.retain(|id, _| selection.detail.contains(id));
        selection.display_names = names;
        Ok((selection, transfers))
    }
    // Component thermal zones verified on Mac17,8. Keys are case-sensitive.
    const CPU_THERMAL_ZONES: &[&[u8; 4]] = &[
        b"Tp00", b"Tp04", b"Tp08", b"Tp0C", b"Tp0G", b"Tp0K", b"Tp0O", b"Tp0R", b"Tp0U", b"Tp0X",
        b"Tp0a", b"Tp0d", b"Tp0g", b"Tp0j", b"Tp0m", b"Tp0p", b"Tp0u", b"Tp0y",
    ];
    const GPU_THERMAL_ZONES: &[&[u8; 4]] = &[
        b"Tg0U", b"Tg0X", b"Tg0d", b"Tg0g", b"Tg0j", b"Tg1Y", b"Tg1c",
    ];

    pub(super) fn temperature_profile() -> bool {
        identity("hw.model") == "Mac17,8" && identity("kern.osversion") == "25G450"
    }

    #[derive(Default)]
    pub(super) enum TemperatureSession {
        #[default]
        Off,
        Unverified,
        Tested(Result<Smc, Missing>),
    }

    impl TemperatureSession {
        fn reader(&mut self, budget: &Budget<'_>) -> Result<&Smc, Missing> {
            if matches!(self, Self::Off) {
                *self = if budget.call(temperature_profile)? {
                    Self::Tested(budget.call(Smc::open)?)
                } else {
                    Self::Unverified
                };
            }
            match self {
                Self::Tested(reader) => reader.as_ref().map_err(|reason| *reason),
                Self::Unverified | Self::Off => Err(Missing::Unavailable),
            }
        }
    }

    fn hottest_temperature(
        keys: &[&[u8; 4]],
        mut read: impl FnMut(&[u8; 4]) -> Result<f64, Missing>,
    ) -> Result<f64, Missing> {
        let mut hottest: f64 = 0.0;
        for key in keys {
            let value = read(key)?;
            if !(value > 0.0 && value <= 150.0) {
                return Err(Missing::Unavailable);
            }
            hottest = hottest.max(value);
        }
        (hottest > 0.0)
            .then_some(hottest)
            .ok_or(Missing::Unsupported)
    }

    #[test]
    fn temperature_max_requires_every_mapped_zone_and_a_valid_celsius_reading() {
        let keys = &[b"Tp00", b"Tp04", b"Tp08"];
        let mut values = [Ok(59.0), Ok(63.5), Ok(61.0)].into_iter();
        assert_eq!(
            hottest_temperature(keys, |_| values.next().unwrap()),
            Ok(63.5)
        );
        for invalid in [0.0, f64::NAN, 151.0] {
            let mut values = [Ok(59.0), Ok(invalid), Ok(61.0)].into_iter();
            assert_eq!(
                hottest_temperature(keys, |_| values.next().unwrap()),
                Err(Missing::Unavailable)
            );
        }
        let mut values = [Ok(59.0), Err(Missing::PermissionDenied), Ok(61.0)].into_iter();
        assert_eq!(
            hottest_temperature(keys, |_| values.next().unwrap()),
            Err(Missing::PermissionDenied)
        );
    }

    fn temperature_sensor(
        stamp: Stamp,
        scope: SensorScope,
        source: &'static str,
        keys: &[&[u8; 4]],
        reader: Result<&Smc, Missing>,
        budget: &Budget<'_>,
        queries: &mut Vec<NativeQuery>,
    ) -> Result<RawSensor, Missing> {
        let start = Stamp {
            at: Instant::now(),
            ..stamp
        };
        let value = reader
            .and_then(|smc| hottest_temperature(keys, |key| budget.call(|| smc.float(key))?));
        let end = Stamp {
            at: Instant::now(),
            ..stamp
        };
        Ok(RawSensor {
            scope,
            kind: SensorKind::Temperature,
            unit: SensorUnit::Celsius,
            source,
            method: Method::Derived,
            window: Interval::between(start, end).map_or(Window::Point(end), Window::Interval),
            value: query(source, value, queries)?,
        })
    }

    struct GpuObservations {
        utilization: Vec<Reading<f64, GpuId>>,
        integrated: Option<GpuId>,
    }

    fn gpu(
        stamp: Stamp,
        enabled: bool,
        budget: &Budget<'_>,
        sensors: &mut Vec<RawSensor>,
    ) -> Result<GpuObservations, Missing> {
        let mut result = Vec::new();
        let mut integrated = Vec::new();
        each_service(c"IOAccelerator", budget, |entry| {
            budget.check()?;
            let Some(device_id) = id(entry) else {
                return Ok(());
            };
            let stats = budget.call(|| property(entry, c"PerformanceStatistics"))?;
            let value = stats
                .as_ref()
                .and_then(|p| number(get(p.0, c"Device Utilization %")));
            let window = Window::Point(Stamp {
                at: Instant::now(),
                ..stamp
            });
            result.push(Reading {
                source: "IORegistry:PerformanceStatistics:Device Utilization %".into(),
                method: Method::Observed,
                unit: Unit::Percent,
                scope: GpuId(device_id),
                window,
                value: value.filter(|v| (0.0..=100.0).contains(v)).map_or(
                    Observation::Missing(Missing::Unsupported),
                    Observation::Measured,
                ),
            });
            if enabled {
                // SAFETY: live registry entry and static terminated class name.
                if unsafe { IOObjectConformsTo(entry.0, c"AGXAcceleratorG17X".as_ptr()) } != 0 {
                    integrated.push(GpuId(device_id));
                }
                for (key, kind, unit) in [
                    (
                        c"Temperature(C)",
                        SensorKind::Temperature,
                        SensorUnit::Celsius,
                    ),
                    (
                        c"Core Clock(MHz)",
                        SensorKind::CurrentClock,
                        SensorUnit::Megahertz,
                    ),
                ] {
                    budget.check()?;
                    let value = stats.as_ref().and_then(|p| number(get(p.0, key)));
                    sensors.push(RawSensor {
                        scope: SensorScope::Gpu(GpuId(device_id)),
                        kind,
                        unit,
                        source: match kind {
                            SensorKind::Temperature => {
                                "IORegistry:PerformanceStatistics:Temperature(C)"
                            }
                            SensorKind::CurrentClock => {
                                "IORegistry:PerformanceStatistics:Core Clock(MHz)"
                            }
                            SensorKind::RatedClock => unreachable!(),
                        },
                        method: Method::Observed,
                        window,
                        value: value.map_or(
                            Observation::Missing(Missing::Unsupported),
                            Observation::Measured,
                        ),
                    });
                }
            }
            Ok(())
        })?;
        Ok(GpuObservations {
            utilization: result,
            integrated: match integrated.as_slice() {
                [gpu_id] => Some(*gpu_id),
                _ => None,
            },
        })
    }
    fn registry_cpu_clocks(
        stamp: Stamp,
        budget: &Budget<'_>,
        sensors: &mut Vec<RawSensor>,
        attempts: &mut Vec<String>,
    ) -> Result<(), Missing> {
        // Probe actual current-clock fields only. clock-frequency/hw.cpufrequency
        // are deliberately excluded: they describe rated/static frequencies.
        let mut cpu_channels = 0;
        each_service(c"AppleARMCPU", budget, |entry| {
            budget.check()?;
            let value = property(entry, c"current-clock-frequency").and_then(|v| integer(v.0));
            let core_id = budget.call(|| property(entry, c"cpu-id").and_then(|p| integer(p.0)))?;
            if let (Some(value), Some(core_id)) = (value, core_id)
                && let Ok(core_id) = u32::try_from(core_id)
            {
                cpu_channels += 1;
                sensors.push(RawSensor {
                    scope: SensorScope::Core(CoreId(core_id)),
                    kind: SensorKind::CurrentClock,
                    unit: SensorUnit::Hertz,
                    source: "IORegistry:AppleARMCPU:current-clock-frequency",
                    method: Method::Observed,
                    window: Window::Point(Stamp {
                        at: Instant::now(),
                        ..stamp
                    }),
                    value: Observation::Measured(value as f64),
                });
            }
            Ok(())
        })?;
        attempts.push(format!(
            "AppleARMCPU current-clock-frequency + cpu-id: {cpu_channels} verified core channels"
        ));
        Ok(())
    }
    pub(super) struct RawNative {
        pub system: RawSystemSnapshot,
        pub volumes: Vec<Volume>,
        pub network: NetworkSelection,
        pub transfers: Vec<RawTransfer>,
        pub sensor_attempts: Vec<String>,
        pub clock: Option<ClockSnapshot>,
        pub queries: Vec<NativeQuery>,
    }
    pub(super) fn identity(name: &str) -> String {
        let Ok(name) = std::ffi::CString::new(name) else {
            return "Unavailable".into();
        };
        let mut bytes = [0u8; 128];
        let mut length = bytes.len();
        // SAFETY: fixed writable byte buffer; known identity keys contain no serials.
        if unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut length,
                ptr::null_mut(),
                0,
            )
        } != 0
        {
            return "Unavailable".into();
        }
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        std::str::from_utf8(&bytes[..end])
            .unwrap_or("Unavailable")
            .to_owned()
    }
    pub(super) fn acquire(
        stamp: Stamp,
        collector: &mut SystemCollector,
        cancel: &Cancellation,
    ) -> Result<RawNative, Missing> {
        let enabled = collector.advanced_sensors;
        if !enabled {
            collector.native_temperature = TemperatureSession::Off;
        }
        let budget = Budget {
            cancel,
            start: Instant::now(),
        };
        let mut queries = Vec::new();
        let cpu = match query(
            "host_processor_info:PROCESSOR_CPU_LOAD_INFO",
            cpu(stamp, &budget, &mut collector.native_tiers),
            &mut queries,
        )? {
            Observation::Measured(value) => value,
            Observation::Missing(_) | Observation::Partial { .. } => RawCpuSnapshot {
                stamp,
                cores: Vec::new(),
            },
        };
        let memory = match query(
            "host_statistics64+sysctl:memory",
            memory(stamp, &budget),
            &mut queries,
        )? {
            Observation::Measured(value) => value,
            Observation::Missing(reason) | Observation::Partial { reason, .. } => RawMemory {
                stamp,
                physical: CounterField {
                    source: "sysctl:hw.memsize".into(),
                    value: Observation::Missing(reason),
                },
                used: CounterField {
                    source: "host_statistics64:used-pages".into(),
                    value: Observation::Missing(reason),
                },
                swap: CounterField {
                    source: "sysctl:vm.swapusage".into(),
                    value: Observation::Missing(reason),
                },
                pressure: Observation::Missing(reason),
            },
        };
        let volumes = match query(
            "getfsstat:MNT_NOWAIT+statfs:/System/Volumes/Data",
            volumes(&budget),
            &mut queries,
        )? {
            Observation::Measured(value) => value,
            Observation::Missing(_) | Observation::Partial { .. } => Vec::new(),
        };
        let mut transfers = match query(
            "IOBlockStorageDriver:physical:Statistics",
            disks(stamp, &budget),
            &mut queries,
        )? {
            Observation::Measured(value) => value,
            Observation::Missing(_) | Observation::Partial { .. } => Vec::new(),
        };
        let (network, network_transfers) = match query(
            "SCDynamicStore:PrimaryInterface+sysctl:NET_RT_IFLIST2",
            network(stamp, &budget),
            &mut queries,
        )? {
            Observation::Measured(value) => value,
            Observation::Missing(_) | Observation::Partial { .. } => {
                (select_network(&[]), Vec::new())
            }
        };
        transfers.extend(network_transfers);
        let mut sensors = Vec::new();
        let gpu = match query(
            "IORegistry:IOAccelerator:PerformanceStatistics",
            gpu(stamp, enabled, &budget, &mut sensors),
            &mut queries,
        )? {
            Observation::Measured(value) => value,
            Observation::Missing(reason) | Observation::Partial { reason, .. } => GpuObservations {
                utilization: vec![Reading {
                    source: "IORegistry:IOAccelerator:PerformanceStatistics".into(),
                    method: Method::Observed,
                    unit: Unit::Percent,
                    scope: GpuId(0),
                    window: Window::Point(stamp),
                    value: Observation::Missing(reason),
                }],
                integrated: None,
            },
        };
        let mut sensor_attempts = Vec::new();
        let mut clock = None;
        if enabled {
            let reader = collector.native_temperature.reader(&budget);
            sensors.push(temperature_sensor(
                stamp,
                SensorScope::Cpu,
                "AppleSMC:CPU thermal zones (max)",
                CPU_THERMAL_ZONES,
                reader,
                &budget,
                &mut queries,
            )?);
            if let Some(gpu_id) = gpu.integrated
                && let Some(temperature) = sensors.iter_mut().find(|sensor| {
                    sensor.scope == SensorScope::Gpu(gpu_id)
                        && sensor.kind == SensorKind::Temperature
                        && matches!(sensor.value, Observation::Missing(_))
                })
            {
                *temperature = temperature_sensor(
                    stamp,
                    SensorScope::Gpu(gpu_id),
                    "AppleSMC:GPU thermal zones (max)",
                    GPU_THERMAL_ZONES,
                    reader,
                    &budget,
                    &mut queries,
                )?;
            }
            let optional = query(
                "IORegistry:AppleARMCPU:optional clocks",
                registry_cpu_clocks(stamp, &budget, &mut sensors, &mut sensor_attempts),
                &mut queries,
            )?;
            if let Observation::Missing(reason) = optional {
                sensor_attempts.push(format!(
                    "optional source query ended: {reason:?}; baseline observations retained"
                ));
            }
            match processor_info(3, &budget) {
                Ok((buffer, processors)) if buffer.count == processors * 12 => {
                    let mut timebase = Timebase { numer: 0, denom: 0 };
                    // SAFETY: writable timebase structure supplied to the kernel.
                    if unsafe { mach_timebase_info(&mut timebase) } == 0 {
                        // SAFETY: count validated above, each counter record is six u64.
                        let words = unsafe {
                            std::slice::from_raw_parts(
                                buffer.data.cast::<u64>(),
                                processors as usize * 6,
                            )
                        };
                        let (records, _) = words.as_chunks::<6>();
                        let ticks = records
                            .iter()
                            .enumerate()
                            .filter_map(|(index, w)| {
                                Some(ClockTicks {
                                    id: CoreId(index as u32),
                                    active_mach: w[0].checked_add(w[1])?,
                                    cycles: w[3],
                                })
                            })
                            .collect();
                        clock = Some(ClockSnapshot {
                            stamp: Stamp {
                                at: Instant::now(),
                                ..stamp
                            },
                            ticks,
                            numer: timebase.numer,
                            denom: timebase.denom,
                        });
                        sensor_attempts.push("host_processor_info:PROCESSOR_CPU_COUNTERS_INFO attempted; active cycles/mach time retained per core; zero cycles means Unsupported".into());
                    }
                }
                Ok(_) => sensor_attempts.push(
                    "PROCESSOR_CPU_COUNTERS_INFO: Unavailable (layout/count mismatch)".into(),
                ),
                Err(reason) => {
                    sensors.push(RawSensor {
                        scope: SensorScope::Cpu,
                        kind: SensorKind::CurrentClock,
                        unit: SensorUnit::Hertz,
                        source: "host_processor_info:PROCESSOR_CPU_COUNTERS_INFO",
                        method: Method::Observed,
                        window: Window::Point(Stamp {
                            at: Instant::now(),
                            ..stamp
                        }),
                        value: Observation::Missing(reason),
                    });
                    sensor_attempts.push(format!(
                        "host_processor_info:PROCESSOR_CPU_COUNTERS_INFO: {reason:?}"
                    ));
                }
            }
        } else {
            sensor_attempts.push(
                "advanced CPU/GPU temperatures and clocks: Disabled; session option defaults off"
                    .into(),
            );
        }
        if cancel.cancelled() {
            return Err(Missing::Stale);
        }
        for query in &mut queries {
            match &mut query.window {
                Window::Point(s) => s.epoch = stamp.epoch,
                Window::Interval(_) => {}
            }
        }
        Ok(RawNative {
            system: RawSystemSnapshot {
                cpu,
                memory,
                gpu: gpu.utilization,
                sensors,
            },
            volumes,
            network,
            transfers,
            sensor_attempts,
            clock,
            queries,
        })
    }

    #[test]
    fn null_cf_result_is_absent_without_releasing_null() {
        assert!(Cf::owned(ptr::null()).is_none());
    }
}

#[cfg(test)]
mod additional_contracts {
    use super::{fixtures::*, *};
    use crate::sampling::{Activity, Worker};
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    #[test]
    fn collector_preserves_gpu_own_point_observation_time() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(Activity::Inactive, move |tick, cancel| {
            let mut raw = system(cpu(tick.stamp, &[(0, 1, 1)]));
            let gpu_window = Window::Point(stamp(tick.stamp.at, 1, 0));
            raw.gpu[0].window = gpu_window;
            tx.send(
                SystemCollector::default()
                    .observe(&raw, cancel)
                    .map(|s| (s.gpu.value, s.gpu.window, gpu_window)),
            )
            .unwrap();
        })
        .unwrap();
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.shutdown().unwrap();
        match result {
            Observation::Measured((value, window, expected)) => {
                close(value, 25.0);
                assert_eq!(window, expected);
            }
            other => panic!("expected GPU, got {other:?}"),
        }
    }

    #[test]
    fn changed_transfer_source_requires_a_new_baseline() {
        let t = Instant::now();
        let mut delta = TransferDelta::default();
        let mut raw = transfer(stamp(t, 0, 0), TransferScope::PhysicalDevice(8), 10, 20);
        delta.observe(&raw);
        raw.stamp = stamp(t, 1, 0);
        raw.incoming = field("different-native-counter", Observation::Measured(1000));
        assert_eq!(
            delta.observe(&raw).incoming.value,
            Observation::Missing(Missing::Pending)
        );
        raw.stamp = stamp(t, 2, 0);
        raw.incoming.value = Observation::Measured(1050);
        close(delta.observe(&raw).incoming.value, 50.0);
    }

    #[test]
    fn collector_keeps_independent_sensor_measurement_interval() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(Activity::Inactive, move |tick, cancel| {
            let mut raw = system(cpu(stamp(tick.stamp.at, 2, 0), &[(0, 1, 1)]));
            let window = Window::Interval(Interval::between(tick.stamp, raw.cpu.stamp).unwrap());
            raw.sensors.push(sensor(
                window,
                SensorScope::Group("performance".into()),
                SensorKind::CurrentClock,
                2400.0,
            ));
            let mut collector = SystemCollector {
                advanced_sensors: true,
                ..SystemCollector::default()
            };
            tx.send(collector.observe(&raw, cancel).map(|s| {
                let group = s
                    .sensors
                    .iter()
                    .find(|s| matches!(s.scope, SensorScope::Group(_)))
                    .unwrap();
                (group.value, group.window)
            }))
            .unwrap();
        })
        .unwrap();
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.shutdown().unwrap();
        match result {
            Observation::Measured((value, window)) => {
                close(value, 2_400_000_000.0);
                assert!(
                    matches!(window, Window::Interval(i) if i.elapsed() == Duration::from_secs(2))
                );
            }
            other => panic!("expected group sensor, got {other:?}"),
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "Opt-in physical Mac probe; reads native system state and optional sensors"]
fn live_probe() {
    use crate::sampling::{Activity, Worker};
    use std::{sync::mpsc, time::Duration};
    // This test is the only place that launches df. It inherits the exact
    // worktree and caller-provided test environment; production launches nothing.
    for name in ["hw.model", "kern.osproductversion", "kern.osversion"] {
        println!("identity {name}={}", native::identity(name));
    }
    let thermal_profile = native::temperature_profile();
    let (tx, rx) = mpsc::channel();
    let mut collector = SystemCollector::default();
    let mut sequence = 0;
    let worker = Worker::start(Activity::Foreground, move |tick, cancel| {
        collector.advanced_sensors = matches!(sequence, 2 | 3);
        let mode = collector.advanced_sensors;
        tx.send((sequence, mode, collector.collect_native(tick.stamp, cancel)))
            .unwrap();
        sequence += 1;
    })
    .unwrap();
    let mut results = Vec::new();
    for _ in 0..5 {
        results.push(rx.recv_timeout(Duration::from_secs(10)).unwrap());
    }
    worker.shutdown().unwrap();
    if thermal_profile {
        for (_, _, result) in results.iter().filter(|(_, enabled, _)| *enabled) {
            let Observation::Measured(native) = result else {
                panic!("native acquisition must run: {result:?}");
            };
            for scope in [SensorScope::Cpu, SensorScope::Gpu(native.system.gpu.scope)] {
                let reading = native
                    .system
                    .sensors
                    .iter()
                    .find(|s| s.unit == Unit::Celsius && s.scope == scope)
                    .expect("temperature channel for the matching scope");
                println!("thermal_probe={reading:?}");
                assert!(
                    matches!(reading.value, Observation::Measured(v) if v > 0.0),
                    "expected a measured temperature on the tested profile: {reading:?}"
                );
                assert!(reading.source.starts_with("AppleSMC:"));
                assert_eq!(reading.method, Method::Derived);
                assert!(matches!(reading.window, Window::Interval(_)));
            }
        }
    }
    for (sequence, enabled, result) in results {
        let native = match result {
            Observation::Measured(sample) => sample,
            other => panic!("native acquisition must run: {other:?}"),
        };
        println!(
            "sample={sequence} advanced_sensors={enabled} start={:?} finish={:?} work={:?}",
            native.started,
            native.finished,
            native.finished.at - native.started.at
        );
        println!("CPU aggregate={:?}", native.system.cpu.aggregate);
        for core in &native.system.cpu.cores {
            println!("CPU core={core:?}");
        }
        println!("memory={:?}", native.system.memory);
        println!("GPU={:?}", native.system.gpu);
        println!(
            "volume source=getfsstat:MNT_NOWAIT+statfs:/System/Volumes/Data selected={:?} mounted_detail_count={}",
            native.volumes.default,
            native.volumes.detail.len()
        );
        println!(
            "network source=SCDynamicStore:State:/Network/Global/IPv4,IPv6:PrimaryInterface default={:?} active_detail_count={}",
            native.network.default,
            native.network.detail.len()
        );
        let selected_network = match &native.network.default {
            Observation::Measured(name) => Some(name.as_str()),
            Observation::Missing(_) | Observation::Partial { .. } => None,
        };
        let mut physical_count = 0;
        for transfer in &native.transfers {
            match &transfer.incoming.scope {
                TransferScope::PhysicalDevice(_) => {
                    physical_count += 1;
                    println!("physical_transfer={transfer:?}");
                }
                TransferScope::Interface(name) if Some(name.as_str()) == selected_network => {
                    println!("default_network_transfer={transfer:?}")
                }
                TransferScope::Interface(_) => {}
            }
        }
        println!("physical_block_source_count={physical_count}");
        for sensor in &native.system.sensors {
            println!("sensor={sensor:?}");
        }
        for attempt in native.sensor_attempts {
            println!("sensor_probe={attempt}");
        }
        if !enabled {
            assert!(
                native
                    .queries
                    .iter()
                    .all(|q| !q.source.starts_with("AppleSMC:"))
            );
        }
        for query in native.queries {
            println!("native_query={query:?}");
        }
        assert!(!native.system.cpu.cores.is_empty());
        assert!(matches!(native.system.memory.physical.value, Observation::Measured(v) if v > 0));
        assert!(matches!(native.system.memory.used.value, Observation::Measured(v) if v > 0));
        if sequence > 0 {
            assert!(
                matches!(native.system.cpu.aggregate.value, Observation::Measured(v) if (0.0..=100.0).contains(&v))
            );
            assert!(
                matches!(native.system.cpu.aggregate.window, Window::Interval(i) if i.elapsed() >= Duration::from_millis(500))
            );
        }
        if !enabled {
            assert!(
                native
                    .system
                    .sensors
                    .iter()
                    .all(|s| s.value == Observation::Missing(Missing::Disabled))
            );
        }
        let selected = match native.volumes.default {
            Observation::Measured(volume) => volume,
            other => panic!("startup data volume unresolved: {other:?}"),
        };
        let df = std::process::Command::new("/bin/df")
            .args(["-k", "/System/Volumes/Data"])
            .output()
            .unwrap();
        assert!(df.status.success());
        let output = std::str::from_utf8(&df.stdout).unwrap();
        let columns: Vec<_> = output.lines().nth(1).unwrap().split_whitespace().collect();
        let capacity = columns[1].parse::<u64>().unwrap() * 1024;
        let available = columns[3].parse::<u64>().unwrap() * 1024;
        println!(
            "df comparison: capacity_bytes={capacity} available_bytes={available} statfs_capacity={} statfs_available={}",
            selected.capacity_bytes, selected.available_bytes
        );
        assert_eq!(selected.capacity_bytes, capacity);
        // Other processes may allocate between statfs and df; report the exact
        // difference and allow at most 256 MB of concurrent filesystem traffic.
        let difference = selected.available_bytes.abs_diff(available);
        println!("df available drift_bytes={difference}");
        assert!(difference <= 256_000_000);
    }
    println!(
        "smoke: five native ticks, advanced off/off/on/on/off; worker cancelled and joined; no publication remains; no child or helper process retained"
    );
}

#[cfg(test)]
mod fixtures {
    use super::*;
    use std::time::{Duration, Instant};

    pub fn stamp(base: Instant, seconds: u64, epoch: u64) -> Stamp {
        Stamp {
            at: base + Duration::from_secs(seconds),
            epoch,
        }
    }

    pub fn cpu(stamp: Stamp, counters: &[(u32, u64, u64)]) -> RawCpuSnapshot {
        RawCpuSnapshot {
            stamp,
            cores: counters
                .iter()
                .map(|&(id, busy, idle)| CoreTicks {
                    id: CoreId(id),
                    tier: None,
                    user: busy,
                    system: 0,
                    nice: 0,
                    idle,
                })
                .collect(),
        }
    }

    pub fn field(source: &'static str, value: Observation<u64>) -> CounterField {
        CounterField {
            source: source.into(),
            value,
        }
    }

    pub fn memory(stamp: Stamp) -> RawMemory {
        RawMemory {
            stamp,
            physical: field("sysctl:hw.memsize", Observation::Measured(16_000_000_000)),
            used: field(
                "host_statistics64:used-pages",
                Observation::Measured(8_000_000_000),
            ),
            swap: field("sysctl:vm.swapusage", Observation::Measured(250_000_000)),
            pressure: Observation::Measured(MemoryPressure::Warning),
        }
    }

    pub fn transfer(
        stamp: Stamp,
        scope: TransferScope,
        incoming: u64,
        outgoing: u64,
    ) -> RawTransfer {
        RawTransfer {
            scope,
            stamp,
            incoming: field("fixture:bytes-in", Observation::Measured(incoming)),
            outgoing: field("fixture:bytes-out", Observation::Measured(outgoing)),
        }
    }

    pub fn sensor(window: Window, scope: SensorScope, kind: SensorKind, value: f64) -> RawSensor {
        RawSensor {
            scope,
            kind,
            window,
            source: "fixture:scoped-channel",
            method: Method::Observed,
            unit: match kind {
                SensorKind::Temperature => SensorUnit::Celsius,
                SensorKind::CurrentClock | SensorKind::RatedClock => SensorUnit::Megahertz,
            },
            value: Observation::Measured(value),
        }
    }

    pub fn gpu(window: Window, id: GpuId, value: f64) -> Reading<f64, GpuId> {
        Reading {
            source: "IORegistry:PerformanceStatistics:Device Utilization %".into(),
            method: Method::Observed,
            unit: Unit::Percent,
            scope: id,
            window,
            value: Observation::Measured(value),
        }
    }

    pub fn system(raw: RawCpuSnapshot) -> RawSystemSnapshot {
        let window = Window::Point(raw.stamp);
        RawSystemSnapshot {
            memory: memory(raw.stamp),
            cpu: raw,
            gpu: vec![gpu(window, GpuId(1), 25.0)],
            sensors: Vec::new(),
        }
    }

    pub fn measured(value: Observation<f64>) -> f64 {
        assert!(
            matches!(value, Observation::Measured(_)),
            "expected measured value, got {value:?}"
        );
        match value {
            Observation::Measured(v) => v,
            Observation::Missing(_) | Observation::Partial { .. } => unreachable!(),
        }
    }

    pub fn close(value: Observation<f64>, expected: f64) {
        let actual = measured(value);
        assert!(
            (actual - expected).abs() < 0.000_001,
            "{actual} != {expected}"
        );
    }
}

#[cfg(test)]
mod per_core_contract {
    use super::{fixtures::*, *};
    use std::time::Instant;

    #[test]
    fn raw_ticks_produce_four_stable_ids_60_20_50_30_and_aggregate_40() {
        let t = Instant::now();
        let mut delta = CpuDelta::default();
        delta.observe(&cpu(
            stamp(t, 0, 0),
            &[(0, 100, 100), (1, 100, 100), (2, 100, 100), (3, 100, 100)],
        ));
        let result = delta.observe(&cpu(
            stamp(t, 1, 0),
            &[(0, 160, 140), (1, 120, 180), (2, 150, 150), (3, 130, 170)],
        ));
        assert_eq!(
            result
                .cores
                .iter()
                .map(|c| c.busy.scope)
                .collect::<Vec<_>>(),
            vec![CoreId(0), CoreId(1), CoreId(2), CoreId(3)]
        );
        for (core, expected) in result.cores.iter().zip([60.0, 20.0, 50.0, 30.0]) {
            close(core.busy.value, expected);
            assert_eq!(core.busy.unit, Unit::Percent);
            assert_eq!(core.busy.method, Method::Derived);
            assert_eq!(
                core.busy.source,
                "host_processor_info:PROCESSOR_CPU_LOAD_INFO"
            );
            assert_eq!(core.tier, None);
            assert_eq!(
                core.busy.window,
                Window::Interval(Interval::between(stamp(t, 0, 0), stamp(t, 1, 0)).unwrap())
            );
        }
        close(result.aggregate.value, 40.0);
    }

    #[test]
    fn aggregate_uses_tick_denominator_instead_of_mean_of_percentages() {
        let t = Instant::now();
        let mut delta = CpuDelta::default();
        delta.observe(&cpu(stamp(t, 0, 0), &[(0, 0, 0), (1, 0, 0)]));
        // 50/100 and 0/300 -> 50/400 = 12.5%, not 25%.
        let result = delta.observe(&cpu(stamp(t, 2, 0), &[(0, 50, 50), (1, 0, 300)]));
        close(result.aggregate.value, 12.5);
        assert_eq!(
            result.aggregate.window,
            Window::Interval(Interval::between(stamp(t, 0, 0), stamp(t, 2, 0)).unwrap())
        );
    }

    #[test]
    fn reordered_counters_pair_by_id_and_keep_id_order() {
        let t = Instant::now();
        let mut delta = CpuDelta::default();
        delta.observe(&cpu(stamp(t, 0, 0), &[(9, 500, 100), (2, 100, 200)]));
        let result = delta.observe(&cpu(stamp(t, 1, 0), &[(2, 120, 280), (9, 560, 140)]));
        assert_eq!(
            result
                .cores
                .iter()
                .map(|c| c.busy.scope)
                .collect::<Vec<_>>(),
            vec![CoreId(2), CoreId(9)]
        );
        close(result.cores[0].busy.value, 20.0);
        close(result.cores[1].busy.value, 60.0);
    }

    #[test]
    fn user_system_and_nice_are_all_busy_ticks() {
        let t = Instant::now();
        let mut delta = CpuDelta::default();
        delta.observe(&cpu(stamp(t, 0, 0), &[(7, 10, 10)]));
        let mut next = cpu(stamp(t, 1, 0), &[(7, 30, 50)]);
        next.cores[0].system = 30;
        next.cores[0].nice = 10;
        close(delta.observe(&next).aggregate.value, 60.0);
    }

    #[test]
    fn new_core_is_pending_while_existing_core_keeps_its_own_delta() {
        let t = Instant::now();
        let mut delta = CpuDelta::default();
        delta.observe(&cpu(stamp(t, 0, 0), &[(0, 100, 100)]));
        let result = delta.observe(&cpu(stamp(t, 1, 0), &[(0, 160, 140), (1, 900, 100)]));
        assert_eq!(result.cores.len(), 2);
        close(result.cores[0].busy.value, 60.0);
        assert_eq!(
            result.cores[1].busy.value,
            Observation::Missing(Missing::Pending)
        );
        assert!(
            matches!(result.aggregate.value, Observation::Partial { subtotal, reason: Missing::Pending } if (subtotal-60.0).abs()<0.000_001)
        );
    }

    #[test]
    fn rollback_wake_and_explicit_reset_require_then_recover_a_baseline() {
        let t = Instant::now();
        for reset_kind in 0..3 {
            let mut delta = CpuDelta::default();
            delta.observe(&cpu(stamp(t, 0, 0), &[(0, 100, 100)]));
            let epoch = u64::from(reset_kind == 1);
            if reset_kind == 2 {
                delta.reset();
            }
            let (busy, idle) = if reset_kind == 0 {
                (10, 10)
            } else {
                (160, 140)
            };
            let fresh = delta.observe(&cpu(stamp(t, 1, epoch), &[(0, busy, idle)]));
            assert_eq!(fresh.cores.len(), 1);
            assert_eq!(
                fresh.cores[0].busy.value,
                Observation::Missing(Missing::Pending)
            );
            let next = delta.observe(&cpu(stamp(t, 2, epoch), &[(0, busy + 20, idle + 80)]));
            close(next.cores[0].busy.value, 20.0);
        }
    }

    #[test]
    fn no_tick_progress_is_pending_and_missing_core_does_not_bridge_gap() {
        let t = Instant::now();
        let mut delta = CpuDelta::default();
        let initial = cpu(stamp(t, 0, 0), &[(0, 100, 100)]);
        delta.observe(&initial);
        let still = delta.observe(&cpu(stamp(t, 1, 0), &[(0, 100, 100)]));
        assert_eq!(still.cores.len(), 1);
        assert_eq!(
            still.cores[0].busy.value,
            Observation::Missing(Missing::Pending)
        );
        delta.observe(&cpu(stamp(t, 2, 0), &[]));
        let returned = delta.observe(&cpu(stamp(t, 3, 0), &[(0, 200, 200)]));
        assert_eq!(
            returned.cores[0].busy.value,
            Observation::Missing(Missing::Pending)
        );
        close(
            delta.observe(&cpu(stamp(t, 4, 0), &[(0, 220, 280)])).cores[0]
                .busy
                .value,
            20.0,
        );
    }
}

#[cfg(test)]
mod contracts {
    use super::{fixtures::*, *};
    use crate::sampling::{Activity, Worker};
    use Observation::{Measured, Missing as Gap};
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    #[test]
    fn ram_usage_is_used_over_physical_and_pressure_is_independent() {
        let result = memory_sample(&memory(stamp(Instant::now(), 0, 0)));
        close(result.used_percent.value, 50.0);
        assert_eq!(result.physical.value, Measured(16_000_000_000));
        assert_eq!(result.used.value, Measured(8_000_000_000));
        assert_eq!(result.physical.unit, Unit::Bytes);
    }

    #[test]
    fn native_memory_pressure_and_swap_keep_source_and_point_time() {
        let raw = memory(stamp(Instant::now(), 0, 0));
        let result = memory_sample(&raw);
        assert_eq!(result.pressure.value, Measured(MemoryPressure::Warning));
        assert_eq!(
            result.pressure.source,
            "sysctl:kern.memorystatus_vm_pressure_level"
        );
        assert_eq!(result.pressure.method, Method::Observed);
        assert_eq!(result.swap.value, Measured(250_000_000));
        assert_eq!(result.swap.source, "sysctl:vm.swapusage");
        assert_eq!(result.swap.window, Window::Point(raw.stamp));
    }

    #[test]
    fn swap_bytes_keep_their_native_source_without_becoming_used_ram() {
        let raw = memory(stamp(Instant::now(), 0, 0));
        let result = memory_sample(&raw);
        assert_eq!(result.swap.value, Measured(250_000_000));
        assert_eq!(result.swap.source, "sysctl:vm.swapusage");
        assert_eq!(result.swap.unit, Unit::Bytes);
        assert_eq!(result.swap.window, Window::Point(raw.stamp));
    }

    #[test]
    fn missing_ram_or_zero_physical_is_not_a_percentage() {
        let mut raw = memory(stamp(Instant::now(), 0, 0));
        raw.used.value = Gap(Missing::PermissionDenied);
        assert_eq!(
            memory_sample(&raw).used_percent.value,
            Gap(Missing::PermissionDenied)
        );
        raw.used.value = Measured(0);
        raw.physical.value = Measured(0);
        assert_eq!(
            memory_sample(&raw).used_percent.value,
            Gap(Missing::Unavailable)
        );
    }

    fn volumes() -> Vec<Volume> {
        vec![
            Volume {
                id: VolumeId(1),
                display_name: Some("Archive".into()),
                container: 10,
                mounted: true,
                startup_data: false,
                capacity_bytes: 500_000_000_000,
                available_bytes: 80_000_000_000,
            },
            Volume {
                id: VolumeId(2),
                display_name: None,
                container: 10,
                mounted: true,
                startup_data: true,
                capacity_bytes: 500_000_000_000,
                available_bytes: 70_000_000_000,
            },
            Volume {
                id: VolumeId(3),
                display_name: None,
                container: 30,
                mounted: true,
                startup_data: false,
                capacity_bytes: 900_000_000_000,
                available_bytes: 20_000_000_000,
            },
            Volume {
                id: VolumeId(4),
                display_name: None,
                container: 40,
                mounted: false,
                startup_data: false,
                capacity_bytes: 100_000_000_000,
                available_bytes: 90_000_000_000,
            },
        ]
    }

    #[test]
    fn startup_data_volume_is_selected_without_summing_apfs_container_peers() {
        let raw = volumes();
        assert_eq!(select_volumes(&raw).default, Measured(raw[1].clone()));
    }

    #[test]
    fn mounted_volume_details_remain_separate_and_unresolved_default_is_unknown() {
        let mut raw = volumes();
        raw[1].startup_data = false;
        let result = select_volumes(&raw);
        assert_eq!(
            result.detail.iter().map(|v| v.id).collect::<Vec<_>>(),
            vec![VolumeId(1), VolumeId(2), VolumeId(3)]
        );
        assert_eq!(result.default, Gap(Missing::Unavailable));
    }

    fn interfaces() -> Vec<Interface> {
        vec![
            Interface {
                id: "physical-a".into(),
                kind: InterfaceKind::Physical,
                active: true,
                default_route: false,
                underlying: None,
            },
            Interface {
                id: "vpn-a".into(),
                kind: InterfaceKind::Tunnel,
                active: true,
                default_route: true,
                underlying: Some("physical-a".into()),
            },
            Interface {
                id: "loop".into(),
                kind: InterfaceKind::Loopback,
                active: true,
                default_route: false,
                underlying: None,
            },
            Interface {
                id: "inactive".into(),
                kind: InterfaceKind::Physical,
                active: false,
                default_route: false,
                underlying: None,
            },
        ]
    }

    #[test]
    fn vpn_default_maps_to_one_physical_interface_without_double_counting() {
        let result = select_network(&interfaces());
        assert_eq!(result.default, Measured("physical-a".into()));
        assert_eq!(result.detail, vec!["physical-a", "vpn-a"]);
    }

    #[test]
    fn unresolved_vpn_route_does_not_guess_an_active_physical_interface() {
        let mut raw = interfaces();
        raw[1].underlying = None;
        assert_eq!(select_network(&raw).default, Gap(Missing::Unavailable));
    }

    #[test]
    fn direct_physical_default_excludes_inactive_and_loopback_routes() {
        let mut raw = interfaces();
        raw[0].default_route = true;
        raw[1].active = false;
        raw[2].default_route = true;
        raw[3].default_route = true;
        assert_eq!(select_network(&raw).default, Measured("physical-a".into()));
    }

    #[test]
    fn physical_device_selection_deduplicates_and_excludes_logical_children() {
        let raw = [
            BlockDevice {
                id: 8,
                physical: true,
                parent: None,
            },
            BlockDevice {
                id: 80,
                physical: false,
                parent: Some(8),
            },
            BlockDevice {
                id: 8,
                physical: true,
                parent: None,
            },
            BlockDevice {
                id: 9,
                physical: true,
                parent: None,
            },
        ];
        assert_eq!(physical_devices(&raw), vec![8, 9]);
    }

    #[test]
    fn disk_one_second_two_mb_read_one_mb_write_stay_distinct() {
        let t = Instant::now();
        let mut delta = TransferDelta::default();
        let scope = TransferScope::PhysicalDevice(8);
        delta.observe(&transfer(stamp(t, 0, 0), scope.clone(), 11, 29));
        let result = delta.observe(&transfer(
            stamp(t, 1, 0),
            scope.clone(),
            2_000_011,
            1_000_029,
        ));
        close(result.incoming.value, 2_000_000.0);
        close(result.outgoing.value, 1_000_000.0);
        assert_eq!(result.incoming.scope, scope);
        assert_eq!(result.incoming.unit, Unit::BytesPerSecond);
        assert_eq!(result.incoming.source, "fixture:bytes-in");
        assert_eq!(result.outgoing.source, "fixture:bytes-out");
        assert_eq!(
            result.incoming.window,
            Window::Interval(Interval::between(stamp(t, 0, 0), stamp(t, 1, 0)).unwrap())
        );
    }

    #[test]
    fn network_two_second_down_up_use_elapsed_and_keep_cumulative_bytes() {
        let t = Instant::now();
        let mut delta = TransferDelta::default();
        let scope = TransferScope::Interface("physical-a".into());
        delta.observe(&transfer(stamp(t, 0, 0), scope.clone(), 100, 200));
        let result = delta.observe(&transfer(stamp(t, 2, 0), scope, 4_000_100, 1_000_200));
        close(result.incoming.value, 2_000_000.0);
        close(result.outgoing.value, 500_000.0);
        assert_eq!(
            result.cumulative,
            [Measured(4_000_100), Measured(1_000_200)]
        );
    }

    #[test]
    fn decimal_mb_per_second_and_gb_do_not_use_binary_divisors() {
        close(decimal_megabytes_per_second(Measured(2_000_000.0)), 2.0);
        close(decimal_gigabytes(Measured(500_000_000_000)), 500.0);
        assert_eq!(
            decimal_gigabytes(Gap(Missing::Unavailable)),
            Gap(Missing::Unavailable)
        );
    }

    #[test]
    fn decimal_storage_capacity_has_its_own_named_calculation_failure() {
        close(decimal_gigabytes(Measured(1_500_000_000)), 1.5);
    }

    #[test]
    fn independent_directions_preserve_missing_reason_and_observed_zero() {
        let t = Instant::now();
        let scope = TransferScope::PhysicalDevice(8);
        let mut delta = TransferDelta::default();
        delta.observe(&transfer(stamp(t, 0, 0), scope.clone(), 100, 200));
        let mut raw = transfer(stamp(t, 1, 0), scope.clone(), 100, 200);
        raw.outgoing.value = Gap(Missing::PermissionDenied);
        let result = delta.observe(&raw);
        close(result.incoming.value, 0.0);
        assert_eq!(result.outgoing.value, Gap(Missing::PermissionDenied));
        let fresh = delta.observe(&transfer(stamp(t, 2, 0), scope.clone(), 120, 240));
        assert_eq!(fresh.outgoing.value, Gap(Missing::Pending));
        let recovered = delta.observe(&transfer(stamp(t, 3, 0), scope, 140, 260));
        close(recovered.outgoing.value, 20.0);
    }

    #[test]
    fn transfer_identity_epoch_rollback_and_reset_require_fresh_then_recover() {
        let t = Instant::now();
        for scenario in 0..4 {
            let mut delta = TransferDelta::default();
            let a = TransferScope::PhysicalDevice(8);
            delta.observe(&transfer(stamp(t, 0, 0), a.clone(), 100, 200));
            let b = if scenario == 0 {
                TransferScope::PhysicalDevice(9)
            } else {
                a
            };
            let epoch = u64::from(scenario == 1);
            if scenario == 3 {
                delta.reset();
            }
            let count = if scenario == 2 { 10 } else { 300 };
            assert_eq!(
                delta
                    .observe(&transfer(stamp(t, 1, epoch), b.clone(), count, count))
                    .incoming
                    .value,
                Gap(Missing::Pending)
            );
            close(
                delta
                    .observe(&transfer(stamp(t, 2, epoch), b, count + 50, count + 70))
                    .incoming
                    .value,
                50.0,
            );
        }
    }

    #[test]
    fn gpu_zero_is_measured_and_absence_is_not_zero() {
        let window = Window::Point(stamp(Instant::now(), 0, 0));
        let readings = [gpu(window, GpuId(1), 0.0)];
        close(gpu_sample(&readings, GpuId(1), window).value, 0.0);
        assert_eq!(
            gpu_sample(&readings, GpuId(2), window).value,
            Gap(Missing::Unsupported)
        );
    }

    #[test]
    fn unavailable_gpu_has_an_explicit_reason_and_stale_readings_stay_missing() {
        let t = Instant::now();
        let window = Window::Point(stamp(t, 1, 0));
        assert_eq!(
            gpu_sample(&[], GpuId(1), window).value,
            Gap(Missing::Unsupported)
        );
        assert_eq!(
            gpu_sample(
                &[gpu(Window::Point(stamp(t, 0, 0)), GpuId(1), 25.0)],
                GpuId(1),
                window
            )
            .value,
            Gap(Missing::Stale)
        );
    }

    #[test]
    fn group_2400_mhz_normalizes_to_hertz_with_exact_scope_source_and_interval() {
        let t = Instant::now();
        let window = Window::Interval(Interval::between(stamp(t, 0, 0), stamp(t, 2, 0)).unwrap());
        let scope = SensorScope::Group("performance".into());
        let raw = sensor(window, scope.clone(), SensorKind::CurrentClock, 2400.0);
        let result = sensor_sample(
            &[raw],
            SensorRequest {
                scope: scope.clone(),
                kind: SensorKind::CurrentClock,
                window,
            },
            true,
        );
        close(result.value, 2_400_000_000.0);
        assert_eq!(
            (result.unit, result.scope, result.window),
            (Unit::Hertz, scope, window)
        );
        assert_eq!(result.source, "fixture:scoped-channel");
        assert_eq!(result.method, Method::Observed);
    }

    #[test]
    fn group_clock_formats_as_group_2_point_4_ghz() {
        let window = Window::Point(stamp(Instant::now(), 0, 0));
        let reading = Reading {
            source: "fixture:group-clock".into(),
            method: Method::Observed,
            unit: Unit::Hertz,
            scope: SensorScope::Group("performance".into()),
            window,
            value: Measured(2_400_000_000.0),
        };
        assert_eq!(sensor_text(&reading), "그룹 2.4 GHz");
    }

    #[test]
    fn cpu_57_degrees_remains_cpu_temperature() {
        let window = Window::Point(stamp(Instant::now(), 0, 0));
        let raw = sensor(window, SensorScope::Cpu, SensorKind::Temperature, 57.0);
        let result = sensor_sample(
            &[raw],
            SensorRequest {
                scope: SensorScope::Cpu,
                kind: SensorKind::Temperature,
                window,
            },
            true,
        );
        close(result.value, 57.0);
        assert_eq!(result.scope, SensorScope::Cpu);
        assert_eq!(result.unit, Unit::Celsius);
        assert_eq!(sensor_text(&result), "57°C");
    }

    #[test]
    fn no_matching_gpu_temperature_does_not_reuse_cpu_57_or_another_gpu() {
        let window = Window::Point(stamp(Instant::now(), 0, 0));
        let raw = [
            sensor(window, SensorScope::Cpu, SensorKind::Temperature, 57.0),
            sensor(
                window,
                SensorScope::Gpu(GpuId(2)),
                SensorKind::Temperature,
                65.0,
            ),
        ];
        let result = sensor_sample(
            &raw,
            SensorRequest {
                scope: SensorScope::Gpu(GpuId(1)),
                kind: SensorKind::Temperature,
                window,
            },
            true,
        );
        assert_eq!(result.value, Gap(Missing::Unsupported));
        assert_eq!(sensor_text(&result), "—");
    }

    #[test]
    fn missing_sensor_formats_as_em_dash() {
        let reading = Reading {
            source: "fixture:absent-gpu".into(),
            method: Method::Observed,
            unit: Unit::Celsius,
            scope: SensorScope::Gpu(GpuId(1)),
            window: Window::Point(stamp(Instant::now(), 0, 0)),
            value: Gap(Missing::Unsupported),
        };
        assert_eq!(sensor_text(&reading), "—");
    }

    #[test]
    fn group_clock_is_not_replicated_per_core_and_rated_clock_is_not_current() {
        let window = Window::Point(stamp(Instant::now(), 0, 0));
        let raw = [
            sensor(
                window,
                SensorScope::Group("performance".into()),
                SensorKind::CurrentClock,
                2400.0,
            ),
            sensor(
                window,
                SensorScope::Core(CoreId(0)),
                SensorKind::RatedClock,
                4000.0,
            ),
        ];
        let result = sensor_sample(
            &raw,
            SensorRequest {
                scope: SensorScope::Core(CoreId(0)),
                kind: SensorKind::CurrentClock,
                window,
            },
            true,
        );
        assert_eq!(result.value, Gap(Missing::Unsupported));
    }

    #[test]
    fn sensor_disabled_denied_and_stale_remain_distinct_missing_values() {
        let t = Instant::now();
        let window = Window::Point(stamp(t, 1, 0));
        let mut raw = sensor(window, SensorScope::Cpu, SensorKind::Temperature, 57.0);
        let request = SensorRequest {
            scope: SensorScope::Cpu,
            kind: SensorKind::Temperature,
            window,
        };
        assert_eq!(
            sensor_sample(&[raw.clone()], request.clone(), false).value,
            Gap(Missing::Disabled)
        );
        raw.value = Gap(Missing::PermissionDenied);
        assert_eq!(
            sensor_sample(&[raw.clone()], request.clone(), true).value,
            Gap(Missing::PermissionDenied)
        );
        raw.window = Window::Point(stamp(t, 0, 0));
        assert_eq!(
            sensor_sample(&[raw], request, true).value,
            Gap(Missing::Stale)
        );
    }

    #[test]
    fn sensors_default_off_keeps_cpu_gpu_and_ram_observations_present() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(Activity::Inactive, move |tick, cancel| {
            let mut collector = SystemCollector::default();
            assert!(!collector.advanced_sensors);
            let raw = system(cpu(tick.stamp, &[(0, 100, 100)]));
            collector.observe(&raw, cancel);
            let mut next = raw.clone();
            next.cpu = cpu(stamp(tick.stamp.at, 5, tick.stamp.epoch), &[(0, 300, 400)]);
            next.memory.stamp = next.cpu.stamp;
            next.gpu[0].window = Window::Point(next.cpu.stamp);
            let result = collector.observe(&next, cancel);
            tx.send(result.map(|v| {
                (
                    v.cpu.aggregate.value,
                    v.gpu.value,
                    v.memory.used_percent.value,
                )
            }))
            .unwrap();
        })
        .unwrap();
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.shutdown().unwrap();
        assert_eq!(
            result,
            Measured((Measured(40.0), Measured(25.0), Measured(50.0)))
        );
    }

    #[test]
    fn inactive_five_second_tick_interval_is_used_by_adapter_without_one_second_assumption() {
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(Activity::Inactive, move |tick, cancel| {
            let mut collector = SystemCollector::default();
            collector.observe(&system(cpu(tick.stamp, &[(0, 100, 100)])), cancel);
            let next = cpu(stamp(tick.stamp.at, 5, tick.stamp.epoch), &[(0, 300, 400)]);
            tx.send(
                collector
                    .observe(&system(next), cancel)
                    .map(|v| v.cpu.aggregate.window),
            )
            .unwrap();
        })
        .unwrap();
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.shutdown().unwrap();
        let elapsed = result.map(|window| match window {
            Window::Point(_) => Duration::ZERO,
            Window::Interval(i) => i.elapsed(),
        });
        assert_eq!(elapsed, Measured(Duration::from_secs(5)));
    }

    #[test]
    fn cancelled_adapter_observation_is_stale_and_worker_joins_without_publication() {
        let (entered, ready) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(Activity::Inactive, move |tick, cancel| {
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(cancel.cancelled());
            tx.send(
                SystemCollector::default()
                    .observe(&system(cpu(tick.stamp, &[(0, 1, 1)])), cancel)
                    .map(|_| ()),
            )
            .unwrap();
        })
        .unwrap();
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.cancel();
        release.send(()).unwrap();
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(worker.latest().is_none());
        worker.shutdown().unwrap();
        assert_eq!(result, Gap(Missing::Stale));
    }
}
