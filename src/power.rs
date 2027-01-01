//! Independent power observations shared by Dashboard and Battery.
use crate::metrics::{
    Interval, Method, Missing, Observation, PowerPoint, PowerReading, Stamp, Unit, Window,
};
use Observation::{Measured, Missing as Gap};
pub(crate) use native::Smc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supply {
    Adapter,
    Battery,
    Ups,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Charging,
    Full,
    NotCharging,
    Discharging,
}

/// Published IOPS state, not an electrical measurement.
#[derive(Clone, Debug)]
pub struct SupplyStatus {
    pub window: Window,
    pub supply: Observation<Supply>,
    pub present: Observation<bool>,
    pub charge: Observation<Charge>,
    pub percent: Observation<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Unknown,
    BatteryToMac,
    AdapterToMac,
    AdapterToMacAndBattery,
    AdapterAndBatteryToMac,
    UpsToMac,
}

#[derive(Clone, Debug)]
pub struct PowerSnapshot {
    pub sensors: SensorAccess,
    pub status: SupplyStatus,
    pub battery: PowerReading,
    pub input: PowerReading,
    pub consumption: PowerReading,
    pub rating: PowerReading,
}

/// Unverified means this model/build has not been qualified, not that its hardware lacks a sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorAccess {
    Off,
    UnverifiedProfile,
    Connected,
    OpenFailed(Missing),
}

impl PowerSnapshot {
    /// Paths describe direction, never an allocation of watts. See each reading's own window.
    pub fn flow(&self) -> Flow {
        match self.status.supply {
            Measured(Supply::Adapter) => match self.battery.value {
                Measured(w) if w > 0.0 => Flow::AdapterToMacAndBattery,
                Measured(w) if w < 0.0 => Flow::AdapterAndBatteryToMac,
                _ => Flow::AdapterToMac,
            },
            Measured(Supply::Battery) => Flow::BatteryToMac,
            Measured(Supply::Ups) => Flow::UpsToMac,
            _ => Flow::Unknown,
        }
    }

    pub fn reading(&self, point: PowerPoint) -> &PowerReading {
        match point {
            PowerPoint::BatteryFlow => &self.battery,
            PowerPoint::MacInputDc => &self.input,
            PowerPoint::WholeMacConsumption => &self.consumption,
            PowerPoint::AdapterRating => &self.rating,
        }
    }

    /// Use this projection for simultaneous branch amounts. Individual gauges in
    /// the original remain inspectable at their own times. Rating is metadata.
    #[must_use]
    pub fn aligned_to(&self, window: Window) -> Self {
        let mut aligned = self.clone();
        for p in [
            &mut aligned.battery,
            &mut aligned.input,
            &mut aligned.consumption,
        ] {
            if p.window != window && !matches!(p.value, Gap(_)) {
                p.value = Gap(Missing::Stale);
            }
        }
        aligned
    }
}

#[derive(Default)]
pub struct PowerAdapter {
    smc: SensorSession,
    last: Option<(Stamp, Observation<Supply>, Observation<bool>)>,
}

#[derive(Default)]
enum SensorSession {
    #[default]
    Off,
    Unverified,
    Tested(Result<native::Smc, Missing>),
}

impl SensorSession {
    fn access(&self) -> (SensorAccess, Result<&native::Smc, Missing>) {
        match self {
            Self::Off => (SensorAccess::Off, Err(Missing::Disabled)),
            Self::Unverified => (SensorAccess::UnverifiedProfile, Err(Missing::Unavailable)),
            Self::Tested(Ok(s)) => (SensorAccess::Connected, Ok(s)),
            Self::Tested(Err(e)) => (SensorAccess::OpenFailed(*e), Err(*e)),
        }
    }
}

impl PowerAdapter {
    /// Session-only. Dropping the adapter or switching off closes the optional connection.
    pub fn set_advanced(&mut self, enabled: bool) {
        if !enabled {
            self.smc = SensorSession::Off;
        } else if matches!(self.smc, SensorSession::Off) {
            self.smc = if native::tested_profile() {
                SensorSession::Tested(native::Smc::open())
            } else {
                SensorSession::Unverified
            };
        }
    }

    /// Call once per worker tick, never once per tab. Only the epoch is inherited:
    /// cached IOPS state and separate SMC queries are not measurements over the CPU tick.
    pub fn sample(&mut self, tick: Stamp) -> PowerSnapshot {
        let now = || Stamp {
            at: Instant::now(),
            epoch: tick.epoch,
        };
        let start = now();
        let before = native::status(start.epoch);
        let rating_value = if before.supply == Measured(Supply::Adapter) {
            native::rating()
        } else {
            Gap(Missing::Unavailable)
        };
        let rating = watts(
            PowerPoint::AdapterRating,
            "IOPSCopyExternalPowerAdapterDetails.Watts",
            Window::Point(now()),
            rating_value,
        );
        let (sensors, reader) = self.smc.access();
        let from = now();
        let battery = match (before.present, reader) {
            (Measured(false), _) => Gap(Missing::Unsupported),
            (Measured(true), Ok(smc)) => match smc.battery_pair() {
                Ok((mv, ma)) => battery_watts(mv, ma),
                Err(e) => Gap(e),
            },
            (_, Err(e)) => Gap(e),
            _ => Gap(Missing::Unavailable),
        };
        let until = now();
        let mut battery = watts(
            PowerPoint::BatteryFlow,
            "AppleSMC.B0AV × B0AC",
            Interval::between(from, until).map_or(Window::Point(until), Window::Interval),
            battery,
        );
        battery.method = Method::Derived;
        let input = reader.and_then(|s| s.float(b"PDTR")).and_then(|v| {
            if v >= 0.0 {
                Ok(v)
            } else {
                Err(Missing::Unavailable)
            }
        });
        let input = watts(
            PowerPoint::MacInputDc,
            "AppleSMC.PDTR",
            Window::Point(now()),
            input.map_or_else(Gap, Measured),
        );
        // PSTR is a total rail, without proof that it excludes charging on this profile.
        let consumption = watts(
            PowerPoint::WholeMacConsumption,
            "No validated charge-exclusive whole-Mac meter",
            Window::Point(now()),
            Gap(match sensors {
                SensorAccess::Off => Missing::Disabled,
                SensorAccess::UnverifiedProfile => Missing::Unavailable,
                SensorAccess::OpenFailed(_) | SensorAccess::Connected => Missing::Unsupported,
            }),
        );
        let status = native::status(start.epoch);
        self.finish(
            start,
            &before,
            PowerSnapshot {
                sensors,
                status,
                rating,
                input,
                battery,
                consumption,
            },
        )
    }

    fn finish(
        &mut self,
        start: Stamp,
        before: &SupplyStatus,
        mut snapshot: PowerSnapshot,
    ) -> PowerSnapshot {
        let status = &snapshot.status;
        let end = match status.window {
            Window::Point(s) => s,
            Window::Interval(i) => i.end(),
        };
        let identity = (status.supply, status.present);
        let reversed = self
            .last
            .is_some_and(|(s, _, _)| s.epoch == start.epoch && s.at >= start.at);
        let changed = self.last.is_some_and(|(s, supply, present)| {
            s.epoch != start.epoch || (supply, present) != identity
        }) || (before.supply, before.present) != identity
            || before.charge != status.charge;
        if !reversed {
            self.last = Some((start, status.supply, status.present));
        }
        for r in [
            &mut snapshot.battery,
            &mut snapshot.input,
            &mut snapshot.consumption,
            &mut snapshot.rating,
        ] {
            let (a, b) = match r.window {
                Window::Point(s) => (s, s),
                Window::Interval(i) => (i.start(), i.end()),
            };
            // A stale numeric observation loses its value, not its original timestamp.
            if !matches!(r.value, Gap(_))
                && (changed
                    || reversed
                    || a.epoch != start.epoch
                    || b.epoch != end.epoch
                    || a.at < start.at
                    || b.at > end.at
                    || end.at.saturating_duration_since(start.at)
                        > std::time::Duration::from_secs(1))
            {
                r.value = Gap(Missing::Stale);
            }
        }
        if status.present == Measured(false) {
            snapshot.battery.value = Gap(Missing::Unsupported);
        } else if let Measured(w) = snapshot.battery.value {
            let cannot_charge = status.supply == Measured(Supply::Battery)
                || matches!(status.charge, Measured(Charge::NotCharging | Charge::Full));
            if (w > 0.0 && cannot_charge)
                || (w < 0.0 && status.charge == Measured(Charge::Charging))
            {
                snapshot.battery.value = Gap(Missing::Stale);
            }
        }
        if status.supply == Measured(Supply::Battery)
            && matches!(snapshot.input.value,Measured(w) if w>0.)
        {
            snapshot.input.value = Gap(Missing::Stale);
        }
        snapshot
    }
}

fn watts(
    scope: PowerPoint,
    source: &'static str,
    window: Window,
    value: Observation<f64>,
) -> PowerReading {
    PowerReading {
        scope,
        source: source.into(),
        method: Method::Observed,
        window,
        value,
        unit: Unit::Watts,
    }
}

fn battery_watts(mv: u16, ma: i16) -> Observation<f64> {
    if mv == 0 {
        Gap(Missing::Unavailable)
    } else {
        Measured(f64::from(mv) * f64::from(ma) / 1_000_000.0)
    }
}

fn percent(current: Option<i32>, max: Option<i32>) -> Observation<f64> {
    match (current, max) {
        (Some(v), Some(m)) if m > 0 && (0..=m).contains(&v) => {
            Measured(100. * f64::from(v) / f64::from(m))
        }
        _ => Gap(Missing::Unavailable),
    }
}
fn charge_state(
    s: Observation<Supply>,
    charging: Option<bool>,
    full: Option<bool>,
) -> Observation<Charge> {
    match (s, charging, full) {
        (Measured(Supply::Battery), Some(false), _) => Measured(Charge::Discharging),
        (Measured(Supply::Battery), Some(true), _) => Gap(Missing::Stale),
        (_, Some(true), _) => Measured(Charge::Charging),
        (_, Some(false), Some(true)) => Measured(Charge::Full),
        (_, Some(false), _) => Measured(Charge::NotCharging),
        _ => Gap(Missing::Unavailable),
    }
}
fn smc_error(kr: i32, result: u8) -> Result<(), Missing> {
    match (kr as u32, result) {
        (0, 0) => Ok(()),
        (0xe00002e2 | 0xe00002c1, _) => Err(Missing::PermissionDenied),
        (0, 0x84) | (0xe00002f0, _) => Err(Missing::Unsupported),
        _ => Err(Missing::Unavailable),
    }
}

mod native {
    use super::*;
    use std::{
        ffi::{CStr, c_char, c_void},
        ptr::{self, NonNull},
    };

    type P = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(p: P);
        fn CFGetTypeID(p: P) -> usize;
        fn CFEqual(a: P, b: P) -> u8;
        fn CFStringCreateWithCString(alloc: P, s: *const c_char, encoding: u32) -> P;
        fn CFDictionaryGetValue(d: P, key: P) -> P;
        fn CFArrayGetCount(a: P) -> isize;
        fn CFArrayGetValueAtIndex(a: P, i: isize) -> P;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(p: P) -> u8;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberIsFloatType(p: P) -> u8;
        fn CFNumberGetValue(p: P, ty: isize, value: *mut c_void) -> u8;
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> P;
        fn IOPSCopyPowerSourcesList(info: P) -> P;
        fn IOPSGetProvidingPowerSourceType(info: P) -> P;
        fn IOPSGetPowerSourceDescription(info: P, item: P) -> P;
        fn IOPSCopyExternalPowerAdapterDetails() -> P;
        fn IOServiceMatching(class: *const c_char) -> P;
        fn IOServiceGetMatchingService(port: u32, matching: P) -> u32;
        fn IOObjectRelease(object: u32) -> i32;
        fn IOServiceOpen(service: u32, task: u32, ty: u32, connection: *mut u32) -> i32;
        fn IOServiceClose(connection: u32) -> i32;
        fn IOConnectCallStructMethod(
            connection: u32,
            selector: u32,
            input: P,
            input_size: usize,
            output: *mut c_void,
            output_size: *mut usize,
        ) -> i32;
        static mach_task_self_: u32;
    }

    // Only constructed for Create/Copy results; Get results remain borrowed.
    struct Owned(NonNull<c_void>);
    impl Owned {
        fn copy(p: P) -> Option<Self> {
            NonNull::new(p.cast_mut()).map(Self)
        }
        fn ptr(&self) -> P {
            self.0.as_ptr()
        }
        fn string(s: &CStr) -> Option<Self> {
            // SAFETY: valid NUL-terminated ASCII key, default allocator, UTF-8 encoding.
            Self::copy(unsafe { CFStringCreateWithCString(ptr::null(), s.as_ptr(), 0x08000100) })
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: this non-cloneable owner holds exactly one Create/Copy reference.
            unsafe { CFRelease(self.ptr()) };
        }
    }
    fn equals(p: P, s: &CStr) -> bool {
        !p.is_null()
            && Owned::string(s).is_some_and(|key|
            // SAFETY: both CF objects remain live for the comparison.
            unsafe{CFEqual(p,key.ptr())!=0})
    }
    // All dictionary callers hold the snapshot or adapter-details owner through extraction.
    fn field(d: P, s: &CStr) -> P {
        Owned::string(s).map_or(ptr::null(), |key|
            // SAFETY: d comes from an IOPS dictionary API, key is owned; d retains the result.
            unsafe{CFDictionaryGetValue(d,key.ptr())})
    }
    fn number(d: P, key: &CStr) -> Option<i32> {
        let p = field(d, key);
        let mut out = 0i32;
        // SAFETY: live CF value; require a non-floating CFNumber and exact SInt32 conversion.
        unsafe {
            (!p.is_null()
                && CFGetTypeID(p) == CFNumberGetTypeID()
                && CFNumberIsFloatType(p) == 0
                && CFNumberGetValue(p, 3, ptr::from_mut(&mut out).cast()) != 0)
                .then_some(out)
        }
    }
    fn flag(d: P, key: &CStr) -> Option<bool> {
        let p = field(d, key);
        // SAFETY: CFBooleanGetValue is called only for a live CFBoolean.
        unsafe {
            (!p.is_null() && CFGetTypeID(p) == CFBooleanGetTypeID())
                .then(|| CFBooleanGetValue(p) != 0)
        }
    }
    pub(super) fn rating() -> Observation<f64> {
        // SAFETY: no arguments; optional Create Rule dictionary.
        Owned::copy(unsafe { IOPSCopyExternalPowerAdapterDetails() })
            .and_then(|d| number(d.ptr(), c"Watts"))
            .filter(|v| *v > 0)
            .map_or(Gap(Missing::Unavailable), |v| Measured(f64::from(v)))
    }
    pub(super) fn status(epoch: u64) -> SupplyStatus {
        // SAFETY: no arguments; optional Create Rule snapshot.
        let info = Owned::copy(unsafe { IOPSCopyPowerSourcesInfo() });
        let mut status = SupplyStatus {
            window: Window::Point(Stamp {
                epoch,
                at: Instant::now(),
            }),
            supply: Gap(Missing::Unavailable),
            present: Gap(Missing::Unavailable),
            charge: Gap(Missing::Unavailable),
            percent: Gap(Missing::Unavailable),
        };
        let Some(info) = info else { return status };
        // SAFETY: all Get references are kept alive by info and list and never escape this function.
        let provider = unsafe { IOPSGetProvidingPowerSourceType(info.ptr()) };
        status.supply = if equals(provider, c"AC Power") {
            Measured(Supply::Adapter)
        } else if equals(provider, c"Battery Power") {
            Measured(Supply::Battery)
        } else if equals(provider, c"UPS Power") {
            Measured(Supply::Ups)
        } else {
            Gap(Missing::Unavailable)
        };
        // SAFETY: info is a live IOPS snapshot. The array is returned retained.
        let Some(list) = Owned::copy(unsafe { IOPSCopyPowerSourcesList(info.ptr()) }) else {
            return status;
        };
        let mut internal = None;
        // SAFETY: list is an IOPS CFArray, and i is bounded by its immutable count.
        for i in 0..unsafe { CFArrayGetCount(list.ptr()) } {
            let item = unsafe { CFArrayGetValueAtIndex(list.ptr(), i) };
            // SAFETY: item belongs to the same snapshot.
            let d = unsafe { IOPSGetPowerSourceDescription(info.ptr(), item) };
            if d.is_null() {
                return status;
            }
            let ty = field(d, c"Type");
            if ty.is_null() {
                return status;
            }
            if equals(ty, c"InternalBattery") && internal.replace(d).is_some() {
                return status;
            }
        }
        let Some(d) = internal else {
            status.present = Measured(false);
            status.percent = Gap(Missing::Unsupported);
            status.charge = Gap(Missing::Unsupported);
            return status;
        };
        status.present = flag(d, c"Is Present").map_or(Gap(Missing::Unavailable), Measured);
        if status.present == Measured(true) {
            status.percent = percent(number(d, c"Current Capacity"), number(d, c"Max Capacity"));
            status.charge = charge_state(
                status.supply,
                flag(d, c"Is Charging"),
                flag(d, c"Is Charged"),
            );
        } else if status.present == Measured(false) {
            status.percent = Gap(Missing::Unsupported);
            status.charge = Gap(Missing::Unsupported);
        }
        status
    }

    pub(super) fn sys_string(key: &CStr) -> Option<String> {
        let mut bytes = [0u8; 96];
        let mut len = bytes.len();
        // SAFETY: writable len-byte buffer; no new value supplied to sysctl.
        let rc = unsafe {
            libc::sysctlbyname(
                key.as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        CStr::from_bytes_until_nul(bytes.get(..len)?)
            .ok()?
            .to_str()
            .ok()
            .map(str::to_owned)
    }
    pub(super) fn tested_profile() -> bool {
        sys_string(c"hw.model").as_deref() == Some("Mac17,8")
            && sys_string(c"kern.osversion").as_deref() == Some("25G241")
    }

    pub(crate) struct Smc(u32);
    impl Drop for Smc {
        fn drop(&mut self) {
            // SAFETY: unique owning connection returned by a successful IOServiceOpen.
            unsafe { IOServiceClose(self.0) };
        }
    }
    impl Smc {
        pub(crate) fn open() -> Result<Self, Missing> {
            // SAFETY: C string is static. The matching call consumes the created dictionary.
            let matching = unsafe { IOServiceMatching(c"AppleSMC".as_ptr()) };
            if matching.is_null() {
                return Err(Missing::Unavailable);
            }
            let s = unsafe { IOServiceGetMatchingService(0, matching) };
            if s == 0 {
                return Err(Missing::Unsupported);
            }
            let mut conn = 0;
            // SAFETY: valid service and task port, initialized out parameter. Release even on failure.
            let kr = unsafe { IOServiceOpen(s, mach_task_self_, 0, &mut conn) };
            unsafe { IOObjectRelease(s) };
            smc_error(kr, 0)?;
            Ok(Self(conn))
        }
        // The 80-byte AppleSMC user client record on tested arm64 profiles. Send only
        // READ_KEYINFO (9) or READ_BYTES (5), never write, enumerate or alter a key.
        fn read<const N: usize>(&self, key: &[u8; 4], kind: &[u8; 4]) -> Result<[u8; N], Missing> {
            let mut req = [0u8; 80];
            let mut out = [0u8; 80];
            req[0..4].copy_from_slice(&u32::from_be_bytes(*key).to_ne_bytes());
            for op in [9, 5] {
                req[42] = op;
                let mut len = out.len();
                // SAFETY: separate initialized byte arrays, exact byte counts, live connection.
                let kr = unsafe {
                    IOConnectCallStructMethod(
                        self.0,
                        2,
                        req.as_ptr().cast(),
                        req.len(),
                        out.as_mut_ptr().cast(),
                        &mut len,
                    )
                };
                smc_error(kr, out[40])?;
                if len != out.len() || out[41] != 0 {
                    return Err(Missing::Unavailable);
                }
                if op == 9 {
                    if out[28..32] != (N as u32).to_ne_bytes()
                        || out[32..36] != u32::from_be_bytes(*kind).to_ne_bytes()
                    {
                        return Err(Missing::Unsupported);
                    }
                    req[28..32].copy_from_slice(&out[28..32]);
                }
            }
            out.get(48..48 + N)
                .and_then(|b| b.try_into().ok())
                .ok_or(Missing::Unavailable)
        }
        pub(crate) fn float(&self, key: &[u8; 4]) -> Result<f64, Missing> {
            let v = f32::from_le_bytes(self.read(key, b"flt ")?);
            v.is_finite()
                .then(|| f64::from(v))
                .ok_or(Missing::Unavailable)
        }
        pub(super) fn battery_pair(&self) -> Result<(u16, i16), Missing> {
            Ok((
                u16::from_le_bytes(self.read(b"B0AV", b"ui16")?),
                i16::from_le_bytes(self.read(b"B0AC", b"si16")?),
            ))
        }
    }
}

#[cfg(test)]
mod decoding {
    use super::*;
    #[test]
    fn capacity_is_a_ratio_not_a_default_percent() {
        assert_eq!(percent(Some(25), Some(50)), Measured(50.));
        assert_eq!(percent(Some(0), Some(50)), Measured(0.));
        for pair in [
            (None, Some(100)),
            (Some(1), Some(0)),
            (Some(101), Some(100)),
            (Some(-1), Some(100)),
        ] {
            assert_eq!(percent(pair.0, pair.1), Gap(Missing::Unavailable));
        }
    }
    #[test]
    fn iops_charge_flags_do_not_assert_watts_or_a_reason_for_holding() {
        for (s, c, f, out) in [
            (Supply::Adapter, true, false, Charge::Charging),
            (Supply::Adapter, false, true, Charge::Full),
            (Supply::Adapter, false, false, Charge::NotCharging),
            (Supply::Battery, false, false, Charge::Discharging),
        ] {
            assert_eq!(charge_state(Measured(s), Some(c), Some(f)), Measured(out));
        }
        assert_eq!(
            charge_state(Measured(Supply::Adapter), None, Some(false)),
            Gap(Missing::Unavailable)
        );
    }
    #[test]
    fn failed_transport_or_missing_key_is_not_successful_zero() {
        assert_eq!(
            smc_error(0xe00002e2u32 as i32, 0),
            Err(Missing::PermissionDenied)
        );
        assert_eq!(smc_error(0, 0x84), Err(Missing::Unsupported));
        assert_eq!(smc_error(0, 1), Err(Missing::Unavailable));
        assert_eq!(smc_error(0, 0), Ok(()));
    }
}

/// Physical telemetry is never invoked by the default test suite.
#[cfg(test)]
#[test]
#[ignore = "explicit physical Mac and session sensor opt-in"]
fn live_probe() {
    let start = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    println!(
        "probe model={:?} macOS={:?} build={:?}",
        native::sys_string(c"hw.model"),
        native::sys_string(c"kern.osproductversion"),
        native::sys_string(c"kern.osversion")
    );
    let mut a = PowerAdapter::default();
    for enabled in [false, true, false] {
        a.set_advanced(enabled);
        let p = a.sample(start);
        let micros = |s: Stamp| s.at.duration_since(start.at).as_micros();
        let bounds = |w| match w {
            Window::Point(s) => (micros(s), micros(s)),
            Window::Interval(i) => (micros(i.start()), micros(i.end())),
        };
        println!(
            "probe advanced={enabled} IOPS t_us={:?} epoch=0 provider={:?} internal={:?} percent={:?} charge={:?} direction={:?}",
            bounds(p.status.window),
            p.status.supply,
            p.status.present,
            p.status.percent,
            p.status.charge,
            p.flow()
        );
        for r in [&p.battery, &p.input, &p.consumption, &p.rating] {
            println!(
                "probe {:?}: {:?} {:?}, {:?}, source={}, read_us={:?}",
                r.scope,
                r.value,
                r.unit,
                r.method,
                r.source,
                bounds(r.window)
            );
        }
        if !enabled {
            assert_eq!(p.sensors, SensorAccess::Off);
            assert_eq!(p.input.value, Gap(Missing::Disabled));
        }
        if let SensorSession::Tested(Ok(smc)) = &a.smc {
            println!("probe independent diagnostic reads (not a single electrical sample):");
            let (before, result) = (Instant::now(), smc.battery_pair());
            println!(
                "probe B0AV(ui16 mV),B0AC(si16 mA)={result:?}, read_us={}..{}",
                before.duration_since(start.at).as_micros(),
                start.at.elapsed().as_micros()
            );
            for k in [b"VD0R", b"ID0R", b"PDTR", b"PSTR", b"PPBR"] {
                let before = Instant::now();
                let v = smc.float(k);
                println!(
                    "probe {}(flt )={v:?}, read_us={}..{}",
                    String::from_utf8_lossy(k),
                    before.duration_since(start.at).as_micros(),
                    start.at.elapsed().as_micros()
                );
            }
        }
    }
}

#[cfg(test)]
mod supply_flow {
    use super::*;
    use PowerPoint::*;
    use std::time::Duration;

    fn stamp() -> Stamp {
        Stamp {
            at: Instant::now(),
            epoch: 1,
        }
    }
    fn later(s: Stamp, ms: u64) -> Stamp {
        Stamp {
            at: s.at + Duration::from_millis(ms),
            ..s
        }
    }
    fn sample(s: Stamp, supply: Supply, charge: Charge) -> PowerSnapshot {
        let window = Window::Point(later(s, 2));
        PowerSnapshot {
            sensors: SensorAccess::Connected,
            status: SupplyStatus {
                window,
                supply: Measured(supply),
                charge: Measured(charge),
                present: Measured(true),
                percent: Measured(85.0),
            },
            input: watts(MacInputDc, "input meter", window, Measured(60.0)),
            battery: watts(BatteryFlow, "terminal", window, Measured(18.0)),
            consumption: watts(WholeMacConsumption, "load meter", window, Measured(39.0)),
            rating: watts(AdapterRating, "nameplate", window, Measured(100.0)),
        }
    }
    fn finish(a: &mut PowerAdapter, s: Stamp, p: PowerSnapshot) -> PowerSnapshot {
        a.finish(s, &p.status.clone(), p)
    }
    #[test]
    fn joining_different_live_windows_drops_only_unaligned_amounts_and_branch() {
        let s = stamp();
        let mut p = sample(s, Supply::Adapter, Charge::Charging);
        p.battery.window = Window::Point(later(s, 1));
        let p = finish(&mut PowerAdapter::default(), s, p);
        let at_mac = p.aligned_to(p.consumption.window);
        assert_eq!(at_mac.battery.value, Gap(Missing::Stale));
        assert_eq!(at_mac.flow(), Flow::AdapterToMac);
        assert_eq!(
            (
                at_mac.input.value,
                at_mac.consumption.value,
                at_mac.rating.value
            ),
            (Measured(60.), Measured(39.), Measured(100.))
        );
        assert_eq!(p.battery.value, Measured(18.));
    }
    #[test]
    fn charging_has_two_sinks_but_no_residual() {
        let s = stamp();
        let mut a = PowerAdapter::default();
        let mut p = finish(&mut a, s, sample(s, Supply::Adapter, Charge::Charging));
        assert_eq!(p.flow(), Flow::AdapterToMacAndBattery);
        assert_eq!(
            (p.input.value, p.battery.value, p.consumption.value),
            (Measured(60.), Measured(18.), Measured(39.))
        );
        p.consumption.value = Gap(Missing::Unsupported);
        let t = later(s, 1000);
        let mut q = sample(t, Supply::Adapter, Charge::Charging);
        q.consumption.value = p.consumption.value;
        assert_eq!(
            finish(&mut a, t, q).consumption.value,
            Gap(Missing::Unsupported)
        );
    }
    #[test]
    fn held_preserves_rating_denial_and_observed_zero() {
        for battery in [
            Measured(0.0),
            Gap(Missing::PermissionDenied),
            Gap(Missing::Disabled),
        ] {
            let s = stamp();
            let mut p = sample(s, Supply::Adapter, Charge::NotCharging);
            p.battery.value = battery;
            p.input.value = Gap(Missing::Unavailable);
            let p = finish(&mut PowerAdapter::default(), s, p);
            assert_eq!(p.flow(), Flow::AdapterToMac);
            assert_eq!(
                (p.battery.value, p.input.value, p.rating.value),
                (battery, Gap(Missing::Unavailable), Measured(100.0))
            );
        }
    }
    #[test]
    fn negative_battery_current_routes_both_supply_cases() {
        for (supply, charge, flow) in [
            (
                Supply::Adapter,
                Charge::NotCharging,
                Flow::AdapterAndBatteryToMac,
            ),
            (Supply::Battery, Charge::Discharging, Flow::BatteryToMac),
        ] {
            let s = stamp();
            let mut p = sample(s, supply, charge);
            p.battery.value = battery_watts(12000, -1000);
            let p = finish(&mut PowerAdapter::default(), s, p);
            assert_eq!(p.battery.value, Measured(-12.0));
            assert_eq!(p.flow(), flow);
        }
        assert_eq!(battery_watts(12000, 1500), Measured(18.0));
        assert_eq!(battery_watts(12000, 0), Measured(0.0));
        assert_eq!(battery_watts(0, 0), Gap(Missing::Unavailable));
    }
    #[test]
    fn desktop_retains_both_independent_meters_not_battery() {
        let s = stamp();
        let mut p = sample(s, Supply::Adapter, Charge::NotCharging);
        p.status.present = Measured(false);
        let p = finish(&mut PowerAdapter::default(), s, p);
        assert_eq!(p.battery.value, Gap(Missing::Unsupported));
        assert_eq!(
            (p.input.value, p.consumption.value),
            (Measured(60.), Measured(39.))
        );
        assert_eq!(p.flow(), Flow::AdapterToMac);
    }
    #[test]
    fn stale_or_cross_epoch_channels_do_not_route_flow() {
        let s = stamp();
        for window in [
            Window::Point(Stamp { epoch: 0, ..s }),
            Window::Interval(Interval::between(s, later(s, 4)).unwrap()),
        ] {
            let mut p = sample(s, Supply::Adapter, Charge::Charging);
            p.battery.window = window;
            let p = finish(&mut PowerAdapter::default(), s, p);
            assert_eq!(p.battery.value, Gap(Missing::Stale));
            assert_eq!(p.battery.window, window);
            assert_eq!(p.flow(), Flow::AdapterToMac);
            assert_eq!(p.consumption.value, Measured(39.));
        }
    }
    #[test]
    fn transition_or_reset_drops_one_frame_then_accepts_fresh_gauges() {
        let s = stamp();
        let mut a = PowerAdapter::default();
        finish(&mut a, s, sample(s, Supply::Adapter, Charge::Charging));
        let t = later(s, 1000);
        let mut p = sample(t, Supply::Battery, Charge::Discharging);
        p.battery.value = Measured(-12.);
        let p = finish(&mut a, t, p);
        assert_eq!(
            (p.battery.value, p.input.value, p.consumption.value),
            (
                Gap(Missing::Stale),
                Gap(Missing::Stale),
                Gap(Missing::Stale)
            )
        );
        assert_eq!(p.flow(), Flow::BatteryToMac);
        let u = later(t, 1000);
        let mut p = sample(u, Supply::Battery, Charge::Discharging);
        p.battery.value = Measured(-12.);
        assert_eq!(finish(&mut a, u, p).battery.value, Measured(-12.0));
        let v = Stamp {
            epoch: 2,
            ..later(u, 1000)
        };
        assert_eq!(
            finish(&mut a, v, sample(v, Supply::Battery, Charge::Discharging))
                .consumption
                .value,
            Gap(Missing::Stale)
        );
    }
}
