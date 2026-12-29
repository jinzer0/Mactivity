//! Process activity, scoped to verified executable ownership on this Mac.
mod gpu;
mod network;

use crate::metrics::*;
use crate::sampling::Rate;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Owner {
    App(PathBuf),
    System,
    Unassigned,
}

// A bundle is a location, not a display name or a globally unique bundle identifier.
// Attribute only declared main executables (including a nested private helper app).
// XPC, extensions, plug-ins, login items and arbitrary bundled tools can serve
// other clients. No PPID or process-name lookup participates in this decision.
fn classify(path: &Path, mut executable: impl FnMut(&Path) -> Option<String>) -> Owner {
    if matches!(
        path.to_str(),
        Some("/sbin/launchd" | "/usr/libexec/logd" | "/usr/libexec/runningboardd")
    ) {
        return Owner::System;
    }
    let mut bundles = path
        .ancestors()
        .filter(|p| p.extension().is_some_and(|s| s == "app"));
    let Some(inner) = bundles.next() else {
        return Owner::Unassigned;
    };
    if !path.is_absolute()
        || inner.ancestors().any(|p| {
            matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("xpc" | "appex" | "plugin" | "bundle" | "service")
            )
        })
        || path
            .parent()
            .is_none_or(|p| p != inner.join("Contents/MacOS"))
        || executable(inner)
            .as_deref()
            .is_none_or(|exe| Some(exe) != path.file_name().and_then(|s| s.to_str()))
    {
        return Owner::Unassigned;
    }
    let Some(outer) = bundles.next() else {
        return Owner::App(inner.to_owned());
    };
    let Some(container) = inner.parent().and_then(|p| p.strip_prefix(outer).ok()) else {
        return Owner::Unassigned;
    };
    let framework_helpers = container
        .strip_prefix("Contents/Frameworks")
        .ok()
        .and_then(|relative| relative.iter().next().map(|name| (name, relative)))
        .is_some_and(|(name, relative)| {
            if Path::new(name).extension().is_none_or(|e| e != "framework") {
                return false;
            }
            let mut parts = relative.iter().skip(1);
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some(h), None, None, None) => h == "Helpers",
                (Some(v), Some(_), Some(h), None) => v == "Versions" && h == "Helpers",
                _ => false,
            }
        });
    let in_helpers = container == Path::new("Contents/Helpers")
        || container == Path::new("Contents/Frameworks")
        || framework_helpers;
    if bundles.next().is_none() && in_helpers && executable(outer).is_some() {
        Owner::App(outer.to_owned())
    } else {
        Owner::Unassigned
    }
}

fn bracket<T, N>(
    pid: i32,
    mut identity: impl FnMut() -> Result<(ProcessId, N), Missing>,
    read: impl FnOnce(ProcessId) -> T,
) -> Result<(T, N), Missing> {
    let (before, _) = identity()?;
    if before.pid != pid {
        return Err(Missing::Stale);
    }
    let payload = read(before);
    let (after, name) = identity()?;
    if after != before {
        return Err(Missing::Stale);
    }
    Ok((payload, name))
}

#[derive(Clone)]
struct Member {
    owner: Owner,
    image: PathBuf,
    path_error: Option<Missing>,
    counters: ProcessCounters,
}

mod native {
    use super::*;
    use std::{
        ffi::{CStr, OsStr, OsString, c_void},
        mem::{MaybeUninit, size_of},
        os::unix::ffi::{OsStrExt, OsStringExt},
        ptr,
    };

    fn error() -> Missing {
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EPERM | libc::EACCES) => Missing::PermissionDenied,
            Some(libc::ESRCH | libc::ENOENT) => Missing::Stale,
            _ => Missing::Unavailable,
        }
    }

    pub(super) fn pids() -> Result<Vec<i32>, Missing> {
        // SAFETY: NULL/0 is the size query; proc_listallpids returns a PID count, not bytes.
        let estimate = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
        if estimate <= 0 {
            return Err(error());
        }
        let mut capacity = estimate as usize + 64;
        for _ in 0..4 {
            let bytes =
                i32::try_from(capacity * size_of::<i32>()).map_err(|_| Missing::Unavailable)?;
            let mut pids = vec![0i32; capacity];
            // SAFETY: writable aligned array covers exactly `bytes`.
            let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
            if n <= 0 {
                return Err(error());
            }
            if (n as usize) < capacity {
                pids.truncate(n as usize);
                pids.sort_unstable();
                pids.dedup();
                return Ok(pids);
            }
            capacity *= 2;
        }
        Err(Missing::Unavailable) // churn; never call a truncated list complete
    }

    fn identity(pid: i32) -> Result<(ProcessId, impl FnOnce() -> PathBuf), Missing> {
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let bytes = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: flavor matches the writable output type and byte count.
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                bytes,
            )
        };
        if n != bytes {
            return Err(if n <= 0 {
                error()
            } else {
                Missing::Unavailable
            });
        }
        // SAFETY: the full integer/byte-only struct was returned.
        let info = unsafe { info.assume_init() };
        let start = info
            .pbi_start_tvsec
            .checked_mul(1_000_000)
            .and_then(|s| s.checked_add(info.pbi_start_tvusec))
            .filter(|s| *s > 0 && info.pbi_start_tvusec < 1_000_000)
            .ok_or(Missing::Unavailable)?;
        Ok((
            ProcessId {
                pid: info.pbi_pid as i32,
                start_unix_micros: start,
            },
            // Only the closing identity can supply a label for an inaccessible path.
            move || fallback_name(&info.pbi_name, &info.pbi_comm),
        ))
    }

    fn fallback_name(name: &[i8], comm: &[i8]) -> PathBuf {
        let field = if name.first() == Some(&0) { comm } else { name };
        let bytes = field.split(|b| *b == 0).next().unwrap_or_default();
        PathBuf::from(OsString::from_vec(
            bytes.iter().map(|b| b.cast_unsigned()).collect(),
        ))
    }

    #[test]
    fn fallback_preserves_raw_name_or_full_unterminated_command() {
        let comm = [65; libc::MAXCOMLEN];
        assert_eq!(
            fallback_name(&[66, -1, 0, 67], &comm)
                .as_os_str()
                .as_bytes(),
            b"B\xff"
        );
        assert_eq!(
            fallback_name(&[0, 67], &comm).as_os_str().as_bytes(),
            &[b'A'; libc::MAXCOMLEN]
        );
    }

    const PATH_BYTES: usize = libc::PROC_PIDPATHINFO_MAXSIZE as usize;

    fn path(pid: i32, out: &mut [u8; PATH_BYTES]) -> Result<&Path, Missing> {
        // SAFETY: fixed writable path buffer, sized as required by libproc.
        let n = unsafe { libc::proc_pidpath(pid, out.as_mut_ptr().cast(), out.len() as u32) };
        if n <= 0 {
            return Err(error());
        }
        let name = CStr::from_bytes_until_nul(out).map_err(|_| Missing::Unavailable)?;
        Ok(Path::new(OsStr::from_bytes(name.to_bytes())))
    }

    pub(super) fn cores() -> Result<u32, Missing> {
        let mut count = 0u32;
        let mut len = size_of::<u32>();
        // SAFETY: read-only named integer sysctl with a correctly sized destination.
        let rc = unsafe {
            libc::sysctlbyname(
                c"hw.logicalcpu".as_ptr(),
                (&raw mut count).cast(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            Err(error())
        } else if len != size_of::<u32>() || count == 0 {
            Err(Missing::Unavailable)
        } else {
            Ok(count)
        }
    }
    pub(super) fn timebase() -> Option<(u32, u32)> {
        // mach/mach_time.h; no additional crate is needed for this one call.
        #[repr(C)]
        struct Timebase {
            numer: u32,
            denom: u32,
        }
        unsafe extern "C" {
            fn mach_timebase_info(out: *mut Timebase) -> i32;
        }
        let mut tb = Timebase { numer: 0, denom: 0 };
        // SAFETY: the kernel writes two u32s into this struct.
        let rc = unsafe { mach_timebase_info(&mut tb) };
        (rc == 0 && tb.numer > 0 && tb.denom > 0).then_some((tb.numer, tb.denom))
    }
    fn usage(pid: i32) -> Result<libc::rusage_info_v2, Missing> {
        let mut out = MaybeUninit::<libc::rusage_info_v2>::uninit();
        // SAFETY: this historical pointer-to-handle signature expects a pointer
        // to the actual versioned output buffer, NOT a pointer to a pointer.
        if unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, out.as_mut_ptr().cast()) } != 0
        {
            return Err(error());
        }
        // SAFETY: successful V2 read fills the V2 C struct (integers/bytes only).
        Ok(unsafe { out.assume_init() })
    }
    pub(super) fn counters(
        id: ProcessId,
        stamp: Stamp,
        u: Result<libc::rusage_info_v2, Missing>,
        tb: Option<(u32, u32)>,
    ) -> ProcessCounters {
        let field = |source: &'static str, value: Result<u64, Missing>| CounterField {
            source: source.into(),
            value: match value {
                Ok(v) => Observation::Measured(v),
                Err(reason) => Observation::Missing(reason),
            },
        };
        let u = u.as_ref().map_err(|e| *e);
        let ns = u.and_then(|u| {
            let (numer, denom) = tb.ok_or(Missing::Unavailable)?;
            u64::try_from(
                (u.ri_user_time as u128 + u.ri_system_time as u128) * u128::from(numer)
                    / u128::from(denom),
            )
            .map_err(|_| Missing::Unavailable)
        });
        let network::Counters {
            received_bytes,
            sent_bytes,
        } = network::counters(id, stamp);
        ProcessCounters {
            id,
            stamp,
            cpu_ns: field(CPU, ns),
            footprint_bytes: field(FOOT, u.map(|u| u.ri_phys_footprint)),
            read_bytes: field(READ, u.map(|u| u.ri_diskio_bytesread)),
            written_bytes: field(WRITE, u.map(|u| u.ri_diskio_byteswritten)),
            gpu_ns: gpu::counter(id, stamp),
            received_bytes,
            sent_bytes,
        }
    }

    pub(super) fn member(
        pid: i32,
        stamp: Stamp,
        tb: Option<(u32, u32)>,
        metadata: &mut HashMap<PathBuf, Option<String>>,
    ) -> Result<Member, Missing> {
        let ((image, counters), fallback) = bracket(
            pid,
            || identity(pid),
            |id| {
                let mut out = [0; PATH_BYTES];
                let first = path(pid, &mut out).map(Path::to_owned);
                let counts = counters(id, stamp, usage(pid), tb);
                out.fill(0);
                let second = path(pid, &mut out);
                (
                    if first.as_deref() == second.as_deref() {
                        Ok(first)
                    } else {
                        Err(Missing::Stale)
                    },
                    counts,
                )
            },
        )?;
        let (image, path_error) = match image? {
            Ok(path) => (path, None),
            Err(reason) => (fallback(), Some(reason)),
        };
        let owner = if counters.id.pid == 0 {
            Owner::System // reserved kernel process, only after verifying its instance
        } else if path_error.is_none() {
            classify(&image, |bundle| {
                metadata
                    .entry(bundle.to_owned())
                    .or_insert_with(|| bundle_executable(bundle))
                    .clone()
            })
        } else {
            Owner::Unassigned
        };
        Ok(Member {
            image,
            owner,
            path_error,
            counters,
        })
    }

    type CF = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: CF,
            bytes: *const u8,
            len: isize,
            directory: u8,
        ) -> CF;
        fn CFBundleCopyInfoDictionaryForURL(url: CF) -> CF;
        fn CFDictionaryGetValue(dict: CF, key: CF) -> CF;
        fn CFGetTypeID(value: CF) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFStringGetCString(value: CF, out: *mut i8, len: isize, encoding: u32) -> u8;
        fn CFStringGetLength(value: CF) -> isize;
        fn CFRelease(value: CF);
        static kCFBundleExecutableKey: CF;
        static kCFBundleIdentifierKey: CF;
        fn CFStringCreateWithCString(allocator: CF, chars: *const i8, encoding: u32) -> CF;
    }
    struct OwnedCF(std::ptr::NonNull<c_void>);
    impl Drop for OwnedCF {
        fn drop(&mut self) {
            // SAFETY: each instance adopts exactly one Create/Copy reference.
            unsafe { CFRelease(self.0.as_ptr()) }
        }
    }
    fn bundle_executable(bundle: &Path) -> Option<String> {
        let bytes = bundle.as_os_str().as_bytes();
        // SAFETY: bytes live through Create, no nul terminator required. Both
        // adopted objects outlive their uses. Dictionary values are borrowed;
        // check CF type before string access. No bundle executable is loaded.
        unsafe {
            let url = OwnedCF(ptr::NonNull::new(
                CFURLCreateFromFileSystemRepresentation(
                    ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as isize,
                    1,
                )
                .cast_mut(),
            )?);
            let dict = OwnedCF(ptr::NonNull::new(
                CFBundleCopyInfoDictionaryForURL(url.0.as_ptr()).cast_mut(),
            )?);
            let string = |key| {
                let v = CFDictionaryGetValue(dict.0.as_ptr(), key);
                if v.is_null() || CFGetTypeID(v) != CFStringGetTypeID() {
                    return None;
                }
                let mut out = [0i8; 1024];
                if CFStringGetCString(v, out.as_mut_ptr(), out.len() as isize, 0x08000100) == 0 {
                    return None;
                }
                let text = CStr::from_ptr(out.as_ptr()).to_str().ok()?;
                // Reject embedded NUL or empty metadata, not a matching prefix.
                (text.encode_utf16().count() as isize == CFStringGetLength(v) && !text.is_empty())
                    .then(|| text.to_owned())
            };
            string(kCFBundleIdentifierKey)?;
            let package = OwnedCF(ptr::NonNull::new(
                CFStringCreateWithCString(ptr::null(), c"CFBundlePackageType".as_ptr(), 0x08000100)
                    .cast_mut(),
            )?);
            if string(package.0.as_ptr())? != "APPL" {
                return None;
            }
            string(kCFBundleExecutableKey)
        }
    }
}

const CPU: &str = "proc_pid_rusage(V2): ri_user_time + ri_system_time; mach_timebase_info";
const FOOT: &str = "proc_pid_rusage(V2): ri_phys_footprint";
const READ: &str = "proc_pid_rusage(V2): ri_diskio_bytesread";
const WRITE: &str = "proc_pid_rusage(V2): ri_diskio_byteswritten";
const GPU_NS: &str = "process:gpu_time_ns";
const NET_RX: &str = "process:bytes_in";
const NET_TX: &str = "process:bytes_out";

pub struct Usage<S> {
    pub cpu: Reading<f64, S>,
    pub gpu: Reading<f64, S>,
    pub received: Reading<f64, S>,
    pub sent: Reading<f64, S>,
    pub footprint: Reading<u64, S>,
    pub read: Reading<f64, S>,
    pub written: Reading<f64, S>,
}

/// Independent logical read/write denominators for the visible owners in one
/// observation window. Physical device rates have a different scope.
pub struct LogicalIoScale {
    window: Window,
    maxima: [Option<f64>; 2],
}

impl LogicalIoScale {
    /// Include verified partial subtotals, but never impute a missing value.
    pub fn new<'a>(window: Window, visible: impl IntoIterator<Item = &'a Usage<Owner>>) -> Self {
        let mut maxima = [None; 2];
        for usage in visible {
            for (max, value) in maxima.iter_mut().zip(Self::rates(window, usage)) {
                if let Observation::Measured(n) | Observation::Partial { subtotal: n, .. } = value {
                    *max = Some(max.map_or(n, |old| f64::max(old, n)));
                }
            }
        }
        Self { window, maxima }
    }

    /// Maximum [read, write] in bytes/s. `Some(0)` means observed idle.
    pub const fn maxima(&self) -> [Option<f64>; 2] {
        self.maxima
    }

    /// Relative [read, write] widths; an idle direction has an empty bar.
    pub fn fractions(&self, usage: &Usage<Owner>) -> [Observation<f64>; 2] {
        let rates = Self::rates(self.window, usage);
        std::array::from_fn(|i| match (rates[i], self.maxima[i]) {
            (Observation::Missing(reason), _) => Observation::Missing(reason),
            (_, None) => Observation::Missing(Missing::Unavailable),
            (rate, Some(max)) => rate.map(|n| if max > 0.0 { n / max } else { 0.0 }),
        })
    }

    fn rates(window: Window, usage: &Usage<Owner>) -> [Observation<f64>; 2] {
        [&usage.read, &usage.written].map(|r| {
            if r.window != window {
                return Observation::Missing(Missing::Stale);
            }
            if r.unit != Unit::BytesPerSecond {
                return Observation::Missing(Missing::Unavailable);
            }
            match r.value {
                Observation::Measured(n) | Observation::Partial { subtotal: n, .. }
                    if !n.is_finite() || n < 0.0 =>
                {
                    Observation::Missing(Missing::Unavailable)
                }
                value => value,
            }
        })
    }
}

pub struct ProcessRow {
    pub id: ProcessId,
    pub basename: String,
    /// If the path was inaccessible the label is BSD process-name metadata,
    /// not an executable path and never evidence of ownership.
    pub path_error: Option<Missing>,
    pub usage: Usage<ProcessId>,
}

pub struct AppGroup {
    pub owner: Owner,
    pub members: Vec<ProcessRow>,
    pub usage: Usage<Owner>,
}

impl AppGroup {
    /// Comparator for initial CPU presentation; do not reorder existing UI
    /// rows on subsequent samples. Selection is keyed by owner / ProcessId.
    pub fn initial_cpu_order(&self, other: &Self) -> std::cmp::Ordering {
        let observed = |g: &Self| match g.usage.cpu.value {
            Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => Some(n),
            Observation::Missing(_) => None,
        };
        let left = observed(self);
        let right = observed(other);
        match (left, right) {
            (Some(a), Some(b)) => b.total_cmp(&a),
            _ => right.is_some().cmp(&left.is_some()),
        }
        .then_with(|| self.owner.cmp(&other.owner))
    }
}

/// Use the device/interface view instead. This adapter has no compatible
/// per-instance GPU or network counter; neither channel is a numeric zero.
pub const APP_GPU: Missing = Missing::Unsupported;
pub const APP_NETWORK: Missing = Missing::Unsupported;

pub struct AppSnapshot {
    pub stamp: Stamp,
    pub logical_cpus: Result<u32, Missing>,
    pub groups: Vec<AppGroup>,
    /// Enumerated PIDs without a verified instance. Not invented members of
    /// a previous owner. Reconcile these counts separately from group subtotals.
    pub skipped_denied: usize,
    pub skipped_stale: usize,
    pub skipped_unavailable: usize,
    /// One entry for each failed identity read in a complete PID enumeration.
    /// Count-only inputs cannot establish absence for an unobserved process.
    pub unreadable_pids: Vec<(i32, Missing)>,
}

impl AppSnapshot {
    pub fn record_skip(&mut self, pid: i32, reason: Missing) {
        self.unreadable_pids.push((pid, reason));
        match reason {
            Missing::PermissionDenied => self.skipped_denied += 1,
            Missing::Stale => self.skipped_stale += 1,
            Missing::Unavailable | Missing::Pending | Missing::Disabled | Missing::Unsupported => {
                self.skipped_unavailable += 1
            }
        }
    }
}

#[derive(Default)]
struct Series {
    // The enclosing map verifies instance, owner and executable. Each field
    // additionally needs an unchanged counter source across both sweeps.
    cpu: Rate<Cow<'static, str>>,
    read: Rate<Cow<'static, str>>,
    written: Rate<Cow<'static, str>>,
    gpu: PointRate,
    received: PointRate,
    sent: PointRate,
}

enum Channel {
    Gpu,
    Receive,
    Send,
}

// These counters have their own acquisition clocks. A sweep timestamp
// establishes membership, not the interval over which a counter advanced.
#[derive(Default)]
struct PointRate {
    rate: Rate<ProcessId>,
    previous: Option<Stamp>,
}

impl PointRate {
    fn observe(
        &mut self,
        counters: &ProcessCounters,
        channel: Channel,
        gap: Option<Missing>,
    ) -> TimedRate {
        let (input, source, unit) = match channel {
            Channel::Gpu => (&counters.gpu_ns, GPU_NS, Unit::Nanoseconds),
            Channel::Receive => (&counters.received_bytes, NET_RX, Unit::Bytes),
            Channel::Send => (&counters.sent_bytes, NET_TX, Unit::Bytes),
        };
        let point = match input.window {
            Window::Point(at) if at.epoch == counters.stamp.epoch && input.scope == counters.id => {
                at
            }
            Window::Point(_) | Window::Interval(_) => {
                *self = Self::default();
                return TimedRate::missing(counters.stamp, Missing::Stale);
            }
        };
        if input.source != source || input.method != Method::Observed || input.unit != unit {
            *self = Self::default();
            return TimedRate::missing(point, Missing::Unsupported);
        }
        let reason = match input.value {
            Observation::Measured(_) => gap,
            Observation::Partial { reason, .. } | Observation::Missing(reason) => Some(reason),
        };
        if let Some(reason) = reason {
            *self = Self::default();
            return TimedRate::missing(point, reason);
        }
        // A slower source can present the same point on multiple ticks.
        // Do not publish it twice or replace the last genuine baseline.
        if self.previous.is_some_and(|old| point.at <= old.at) {
            return TimedRate::missing(point, Missing::Stale);
        }
        let window = self
            .previous
            .replace(point)
            .and_then(|old| Interval::between(old, point))
            .map_or(Window::Point(point), Window::Interval);
        let rate = self.rate.observe(input.scope, point, input.value);
        TimedRate {
            window,
            value: match channel {
                Channel::Gpu => rate.map(|ns| ns / 1_000_000.0),
                Channel::Receive | Channel::Send => rate,
            },
        }
    }
}

struct TimedRate {
    window: Window,
    value: Observation<f64>,
}

impl TimedRate {
    fn missing(at: Stamp, reason: Missing) -> Self {
        Self {
            window: Window::Point(at),
            value: Observation::Missing(reason),
        }
    }

    fn aggregate(
        members: &[ProcessRow],
        select: impl Fn(&Usage<ProcessId>) -> &Reading<f64, ProcessId>,
        stamp: Stamp,
    ) -> Self {
        let readings = || members.iter().map(|member| select(&member.usage));
        // Prefer the most recent complete interval, independent of PID order.
        // A different start is a different rate, even if the end matches.
        let window = readings()
            .filter_map(|r| match (r.window, r.value) {
                (Window::Interval(i), Observation::Measured(_)) => Some(i),
                _ => None,
            })
            .max_by_key(|i| (i.end().at, i.start().at))
            .map(Window::Interval)
            .or_else(|| readings().next().map(|r| r.window))
            .unwrap_or(Window::Point(stamp));
        let values = readings().map(|r| match r.value {
            Observation::Missing(reason) => Observation::Missing(reason),
            _ if r.window != window => Observation::Missing(Missing::Stale),
            value => value,
        });
        Self {
            window,
            value: subtotal(values, |a, b| Some(a + b)),
        }
    }
}

#[derive(Default)]
pub struct AppSampler {
    previous: Option<Stamp>,
    cores: Option<u32>,
    members: HashMap<ProcessId, (Owner, PathBuf, Series)>,
}

impl AppSampler {
    /// Call once per worker tick, passing `|| cancel.cancelled()`. A stamp
    /// marks the start of a serial enumeration sweep, not an atomic host read.
    /// No private sensors, persistent inventories, subprocesses or GUI calls.
    pub fn sample(
        &mut self,
        stamp: Stamp,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<AppSnapshot, Missing> {
        let pids = native::pids().inspect_err(|_| *self = Self::default())?;
        let cores = native::cores();
        let tb = native::timebase();
        let mut rows = Vec::with_capacity(pids.len());
        let mut metadata = HashMap::new();
        let mut snapshot = AppSnapshot {
            stamp,
            logical_cpus: cores,
            groups: Vec::new(),
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            unreadable_pids: Vec::new(),
        };
        for pid in pids {
            if cancelled() {
                *self = Self::default();
                return Err(Missing::Stale);
            }
            match native::member(pid, stamp, tb, &mut metadata) {
                Ok(row) => rows.push(row),
                Err(reason) => snapshot.record_skip(pid, reason),
            }
        }
        snapshot.groups = self.groups(stamp, cores, rows);
        Ok(snapshot)
    }
    fn groups(
        &mut self,
        stamp: Stamp,
        cores: Result<u32, Missing>,
        rows: Vec<Member>,
    ) -> Vec<AppGroup> {
        let previous = self.previous.replace(stamp);
        let interval = previous.and_then(|p| Interval::between(p, stamp));
        let stale_sweep = previous.is_some_and(|p| p.epoch > stamp.epoch || p.at >= stamp.at);
        let window = interval.map_or(Window::Point(stamp), Window::Interval);
        let old_cores = std::mem::replace(&mut self.cores, cores.ok());
        let mut old = std::mem::take(&mut self.members);
        if interval.is_none() {
            old.clear();
        }
        let mut groups = BTreeMap::<Owner, Vec<ProcessRow>>::new();
        for Member {
            owner,
            image,
            path_error,
            counters,
        } in rows
        {
            let id = counters.id;
            if self.members.contains_key(&id) {
                continue;
            }
            // A fallback BSD name can label an unassigned row, but it cannot
            // establish executable continuity. PID 0 is the reserved kernel.
            let path_gap = path_error.filter(|_| id.pid != 0);
            let mut series = old
                .remove(&id)
                .filter(|(o, p, _)| path_gap.is_none() && *o == owner && *p == image)
                .map(|(_, _, series)| series)
                .unwrap_or_default();
            if self.cores != old_cores {
                series.cpu.reset()
            }
            let stale = stale_sweep || counters.stamp != stamp;
            let gap = if stale {
                Some(Missing::Stale)
            } else {
                path_gap
            };
            let gpu = series.gpu.observe(&counters, Channel::Gpu, gap);
            let received = series.received.observe(&counters, Channel::Receive, gap);
            let sent = series.sent.observe(&counters, Channel::Send, gap);
            let observe = |rate: &mut Rate<_>, field: CounterField| {
                rate.observe(
                    field.source,
                    stamp,
                    gap.map_or(field.value, Observation::Missing),
                )
            };
            let ns = observe(&mut series.cpu, counters.cpu_ns);
            let cpu = match cores {
                Ok(n) if n > 0 => ns.map(|ns| ns / (10_000_000.0 * f64::from(n))),
                Ok(_) => Observation::Missing(Missing::Unavailable),
                Err(reason) => Observation::Missing(reason),
            };
            let usage = Usage::new(
                id,
                window,
                Method::Observed,
                Values {
                    cpu,
                    gpu,
                    received,
                    sent,
                    foot: if stale {
                        Observation::Missing(Missing::Stale)
                    } else {
                        counters.footprint_bytes.value
                    },
                    read: observe(&mut series.read, counters.read_bytes),
                    written: observe(&mut series.written, counters.written_bytes),
                },
            );
            let basename = image
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.members.insert(id, (owner.clone(), image, series));
            groups.entry(owner).or_default().push(ProcessRow {
                id,
                basename,
                path_error,
                usage,
            });
        }
        groups
            .into_iter()
            .map(|(owner, mut members)| {
                members.sort_unstable_by_key(|m| m.id);
                let add = |a: f64, b: f64| Some(a + b);
                let usage = Usage::new(
                    owner.clone(),
                    window,
                    Method::Derived,
                    Values {
                        cpu: subtotal(members.iter().map(|m| m.usage.cpu.value), add),
                        gpu: TimedRate::aggregate(&members, |u| &u.gpu, stamp),
                        received: TimedRate::aggregate(&members, |u| &u.received, stamp),
                        sent: TimedRate::aggregate(&members, |u| &u.sent, stamp),
                        foot: subtotal(
                            members.iter().map(|m| m.usage.footprint.value),
                            u64::checked_add,
                        ),
                        read: subtotal(members.iter().map(|m| m.usage.read.value), add),
                        written: subtotal(members.iter().map(|m| m.usage.written.value), add),
                    },
                );
                AppGroup {
                    owner,
                    members,
                    usage,
                }
            })
            .collect()
    }
}

struct Values {
    cpu: Observation<f64>,
    gpu: TimedRate,
    received: TimedRate,
    sent: TimedRate,
    foot: Observation<u64>,
    read: Observation<f64>,
    written: Observation<f64>,
}

impl<S: Clone> Usage<S> {
    fn new(scope: S, window: Window, foot_method: Method, values: Values) -> Self {
        let rate = |source: &'static str, unit, window, value| Reading {
            source: source.into(),
            method: Method::Derived,
            scope: scope.clone(),
            unit,
            window,
            value,
        };
        let stamp = match window {
            Window::Point(s) => s,
            Window::Interval(i) => i.end(),
        };
        Self {
            cpu: rate(
                "proc_pid_rusage(V2): delta(ri_user_time + ri_system_time) × Mach timebase / elapsed / hw.logicalcpu",
                Unit::Percent,
                window,
                values.cpu,
            ),
            gpu: rate(
                GPU_NS,
                Unit::MillisecondsPerSecond,
                values.gpu.window,
                values.gpu.value,
            ),
            received: rate(
                NET_RX,
                Unit::BytesPerSecond,
                values.received.window,
                values.received.value,
            ),
            sent: rate(
                NET_TX,
                Unit::BytesPerSecond,
                values.sent.window,
                values.sent.value,
            ),
            read: rate(READ, Unit::BytesPerSecond, window, values.read),
            written: rate(WRITE, Unit::BytesPerSecond, window, values.written),
            footprint: Reading {
                source: FOOT.into(),
                method: foot_method,
                scope,
                unit: Unit::Bytes,
                window: Window::Point(stamp),
                value: values.foot,
            },
        }
    }
}

fn subtotal<T>(
    values: impl Iterator<Item = Observation<T>>,
    add: impl Fn(T, T) -> Option<T>,
) -> Observation<T> {
    let mut sum = None;
    let mut gap = None;
    for v in values {
        let value = match v {
            Observation::Measured(v) => v,
            Observation::Partial { subtotal, reason } => {
                gap.get_or_insert(reason);
                subtotal
            }
            Observation::Missing(reason) => {
                gap.get_or_insert(reason);
                continue;
            }
        };
        sum = match sum {
            None => Some(value),
            Some(prev) => match add(prev, value) {
                Some(n) => Some(n),
                None => return Observation::Missing(Missing::Unavailable),
            },
        };
    }
    match (sum, gap) {
        (Some(subtotal), Some(reason)) => Observation::Partial { subtotal, reason },
        (Some(n), None) => Observation::Measured(n),
        (None, reason) => Observation::Missing(reason.unwrap_or(Missing::Unavailable)),
    }
}

#[cfg(test)]
#[test]
#[ignore = "opt-in local libproc enumeration; log counts only"]
fn live_probe() {
    use std::{
        collections::HashSet,
        time::{Duration, Instant},
    };
    let mut sampler = AppSampler::default();
    let start = Instant::now();
    for sweep in 0..2 {
        if sweep != 0 {
            std::thread::sleep(Duration::from_secs(1))
        }
        let stamp = Stamp {
            at: Instant::now(),
            epoch: 0,
        };
        let s = sampler.sample(stamp, || false).unwrap();
        let mut ids = HashSet::new();
        let mut rates = 0;
        for g in &s.groups {
            for m in &g.members {
                assert!(ids.insert(m.id));
                rates += usize::from(matches!(m.usage.cpu.value, Observation::Measured(_)));
            }
        }
        assert!(ids.iter().any(|id| id.pid as u32 == std::process::id()));
        if sweep != 0 {
            assert!(rates > 0)
        }
        let known = s
            .groups
            .iter()
            .filter(|g| matches!(g.owner, Owner::App(_)))
            .count();
        let system = s.groups.iter().filter(|g| g.owner == Owner::System).count();
        let unknown = s
            .groups
            .iter()
            .filter(|g| g.owner == Owner::Unassigned)
            .count();
        let partial = s
            .groups
            .iter()
            .filter(|g| {
                matches!(g.usage.cpu.value, Observation::Partial { .. })
                    || matches!(g.usage.footprint.value, Observation::Partial { .. })
                    || matches!(g.usage.read.value, Observation::Partial { .. })
                    || matches!(g.usage.written.value, Observation::Partial { .. })
            })
            .count();
        println!(
            "probe sweep={sweep} start_offset_ms={:.3} unique={} known_groups={known} system_groups={system} unassigned_groups={unknown} partial_groups={partial} measured_cpu_instances={rates} skipped_denied={} skipped_stale={} skipped_unavailable={}",
            (stamp.at - start).as_secs_f64() * 1000.0,
            ids.len(),
            s.skipped_denied,
            s.skipped_stale,
            s.skipped_unavailable
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Observation::{Measured, Missing as Gap, Partial};
    use std::time::{Duration, Instant};

    fn id(pid: i32, start_unix_micros: u64) -> ProcessId {
        ProcessId {
            pid,
            start_unix_micros,
        }
    }
    fn stamps() -> (Stamp, Stamp) {
        let a = Stamp {
            at: Instant::now(),
            epoch: 0,
        };
        (
            a,
            Stamp {
                at: a.at + Duration::from_secs(1),
                ..a
            },
        )
    }
    fn app() -> Owner {
        Owner::App("/Apps/A.app".into())
    }
    fn member(id: ProcessId, stamp: Stamp, owner: Owner, cpu: Observation<u64>) -> Member {
        let field = |value| CounterField {
            source: "test".into(),
            value,
        };
        let absent = |source: &'static str, unit| Reading {
            source: source.into(),
            method: Method::Observed,
            unit,
            scope: id,
            window: Window::Point(stamp),
            value: Gap(Missing::Unsupported),
        };
        Member {
            image: "/fake/program".into(),
            path_error: None,
            owner,
            counters: ProcessCounters {
                id,
                stamp,
                cpu_ns: field(cpu),
                footprint_bytes: field(Measured(42)),
                read_bytes: field(Measured(0)),
                written_bytes: field(Measured(23)),
                gpu_ns: absent(GPU_NS, Unit::Nanoseconds),
                received_bytes: absent(NET_RX, Unit::Bytes),
                sent_bytes: absent(NET_TX, Unit::Bytes),
            },
        }
    }

    fn classified(pid: i32, stamp: Stamp, path: &str) -> Member {
        let image = PathBuf::from(path);
        let owner = classify(&image, |bundle| match bundle.file_stem()?.to_str()? {
            "A" => Some("A".into()),
            "B" => Some("B".into()),
            "Helper" => Some("helper".into()),
            _ => None,
        });
        let mut row = member(id(pid, 1), stamp, owner, Measured(0));
        row.image = image;
        row
    }

    // Sweep starts are 3 s apart. The GPU and network observations span 1 and 2 s.
    fn activity_pair() -> ([Member; 2], [Member; 2]) {
        let (start, net) = stamps();
        let gpu = Stamp {
            at: start.at + Duration::from_secs(2),
            ..start
        };
        let end = Stamp {
            at: start.at + Duration::from_secs(3),
            ..start
        };
        let rows = |stamp| {
            [
                classified(11, stamp, "/Apps/A.app/Contents/MacOS/A"),
                classified(
                    12,
                    stamp,
                    "/Apps/A.app/Contents/Helpers/Helper.app/Contents/MacOS/helper",
                ),
            ]
        };
        let mut before = rows(start);
        for row in &mut before {
            let c = &mut row.counters;
            c.gpu_ns.window = Window::Point(gpu);
            c.gpu_ns.value = Measured(5_000_000);
            c.received_bytes.window = Window::Point(net);
            c.received_bytes.value = Measured(100);
            c.sent_bytes.window = Window::Point(net);
            c.sent_bytes.value = Measured(200);
        }
        let mut after = rows(end);
        let main = &mut after[0].counters;
        main.cpu_ns.value = Measured(2_400_000_000);
        main.gpu_ns.value = Measured(35_000_000);
        main.received_bytes.value = Measured(2_000_100);
        main.sent_bytes.value = Measured(1_000_200);
        let child = &mut after[1].counters;
        child.cpu_ns.value = Measured(480_000_000);
        child.gpu_ns.value = Measured(25_000_000);
        child.received_bytes.value = Measured(4_000_100);
        child.sent_bytes.value = Measured(3_000_200);
        (before, after)
    }

    fn aggregate<const N: usize>(before: [Member; N], after: [Member; N]) -> AppGroup {
        let mut sampler = AppSampler::default();
        sampler.groups(before[0].counters.stamp, Ok(4), before.into());
        let mut groups = sampler.groups(after[0].counters.stamp, Ok(4), after.into());
        assert_eq!(groups.len(), 1);
        groups.pop().unwrap()
    }

    fn measured(value: Observation<f64>, expected: f64) {
        assert!(
            matches!(value, Measured(v) if (v - expected).abs() < 1e-6),
            "expected {expected}, got {value:?}"
        );
    }

    #[test]
    fn app_gpu_and_app_net_first_totals_are_not_rates() {
        let (before, _) = activity_pair();
        let groups = AppSampler::default().groups(before[0].counters.stamp, Ok(4), before.into());
        let usage = &groups[0].usage;
        for rate in [&usage.gpu, &usage.received, &usage.sent] {
            assert_eq!(rate.value, Gap(Missing::Pending), "{rate:?}");
        }
    }

    #[test]
    fn app_gpu_uses_process_ns_and_its_own_interval() {
        let (before, after) = activity_pair();
        let start = before[0].counters.stamp;
        let gpu = Stamp {
            at: start.at + Duration::from_secs(2),
            ..start
        };
        let interval = Interval::between(gpu, after[0].counters.stamp).unwrap();
        let group = aggregate(before, after);
        let rate = &group.usage.gpu;
        measured(rate.value, 50.0);
        assert_eq!(rate.scope, app());
        assert_eq!(rate.unit, Unit::MillisecondsPerSecond);
        assert_eq!(rate.method, Method::Derived);
        assert_eq!(rate.source, GPU_NS);
        assert_eq!(rate.window, Window::Interval(interval));
        for (pid, expected) in [(11, 30.0), (12, 20.0)] {
            let row = group.members.iter().find(|m| m.id == id(pid, 1)).unwrap();
            measured(row.usage.gpu.value, expected);
            assert_eq!(row.usage.gpu.scope, row.id);
            assert_eq!(row.usage.gpu.window, rate.window);
            assert_eq!(row.usage.gpu.unit, rate.unit);
            assert_eq!(row.usage.gpu.source, GPU_NS);
        }
    }

    #[test]
    fn app_gpu_missing_helper_preserves_only_measured_activity() {
        let (before, mut after) = activity_pair();
        after[1].counters.gpu_ns.value = Gap(Missing::Unavailable);
        let group = aggregate(before, after);
        assert!(matches!(
            group.usage.gpu.value,
            Partial { subtotal, reason: Missing::Unavailable } if (subtotal - 30.0).abs() < 1e-6
        ));
        measured(group.usage.cpu.value, 24.0);
    }

    #[test]
    fn app_gpu_idle_is_measured_zero() {
        let ([first, _], [mut last, _]) = activity_pair();
        last.counters.gpu_ns.value = Measured(5_000_000);
        measured(aggregate([first], [last]).usage.gpu.value, 0.0);
    }

    #[test]
    fn app_gpu_denial_or_no_process_source_never_uses_cpu() {
        for reason in [Missing::PermissionDenied, Missing::Unsupported] {
            let ([first, _], [mut last, _]) = activity_pair();
            last.counters.gpu_ns.value = Gap(reason);
            let group = aggregate([first], [last]);
            assert_eq!(group.usage.gpu.value, Gap(reason));
            measured(group.usage.cpu.value, 20.0);
        }
    }

    #[test]
    fn app_net_process_totals_use_two_seconds_and_count_each_instance_once() {
        let ([a, b], [main, child]) = activity_pair();
        let start = Stamp {
            at: a.counters.stamp.at + Duration::from_secs(1),
            ..a.counters.stamp
        };
        let window = Window::Interval(Interval::between(start, main.counters.stamp).unwrap());
        let group = aggregate([a.clone(), b, a], [main.clone(), child, main]);
        assert_eq!(group.members.len(), 2);
        for (rate, source, expected) in [
            (&group.usage.received, NET_RX, 3_000_000.0),
            (&group.usage.sent, NET_TX, 2_000_000.0),
        ] {
            measured(rate.value, expected);
            assert_eq!(rate.source, source);
            assert_eq!(rate.unit, Unit::BytesPerSecond);
            assert_eq!(rate.window, window);
            assert_eq!(rate.scope, app());
            assert_eq!(rate.method, Method::Derived);
        }
        for (pid, rx, tx) in [(11, 1_000_000.0, 500_000.0), (12, 2_000_000.0, 1_500_000.0)] {
            let row = group.members.iter().find(|m| m.id == id(pid, 1)).unwrap();
            measured(row.usage.received.value, rx);
            measured(row.usage.sent.value, tx);
            assert_eq!(row.usage.received.scope, row.id);
            assert_eq!(row.usage.sent.scope, row.id);
            assert_eq!(row.usage.received.window, window);
            assert_eq!(row.usage.sent.window, window);
        }
    }

    #[test]
    fn app_net_one_denied_direction_keeps_peer_and_other_direction() {
        let (before, mut after) = activity_pair();
        after[1].counters.sent_bytes.value = Gap(Missing::PermissionDenied);
        let group = aggregate(before, after);
        assert!(matches!(
            group.usage.sent.value,
            Partial { subtotal, reason: Missing::PermissionDenied } if (subtotal - 500_000.0).abs() < 1e-6
        ));
        measured(group.usage.received.value, 3_000_000.0);
    }

    #[test]
    fn app_net_zero_receive_is_distinct_from_absent_send() {
        for reason in [
            Missing::Unavailable,
            Missing::Unsupported,
            Missing::PermissionDenied,
        ] {
            let ([first, _], [mut last, _]) = activity_pair();
            last.counters.received_bytes.value = Measured(100);
            last.counters.sent_bytes.value = Gap(reason);
            let group = aggregate([first], [last]);
            measured(group.usage.received.value, 0.0);
            assert_eq!(group.usage.sent.value, Gap(reason));
        }
    }

    #[test]
    fn app_net_counter_decrease_rebases_only_receive() {
        let ([first, _], [mut last, _]) = activity_pair();
        last.counters.received_bytes.value = Measured(40);
        let mut sampler = AppSampler::default();
        sampler.groups(first.counters.stamp, Ok(4), vec![first]);
        let at = last.counters.stamp;
        let reset = sampler.groups(at, Ok(4), vec![last.clone()]);
        assert_eq!(reset[0].usage.received.value, Gap(Missing::Pending));
        measured(reset[0].usage.sent.value, 500_000.0);
        let next = Stamp {
            at: at.at + Duration::from_secs(1),
            ..at
        };
        last.counters.stamp = next;
        last.counters.received_bytes.window = Window::Point(next);
        last.counters.received_bytes.value = Measured(1_040);
        let recovered = sampler.groups(next, Ok(4), vec![last]);
        measured(recovered[0].usage.received.value, 1_000.0);
        assert!(matches!(recovered[0].usage.sent.value, Gap(_)));
    }

    #[test]
    fn app_gpu_rejects_unknown_source_cpu_proxy_and_wrong_unit() {
        for (source, unit) in [
            ("unknown", Unit::Nanoseconds),
            (CPU, Unit::Nanoseconds),
            (GPU_NS, Unit::Percent),
        ] {
            let ([mut first, _], [mut last, _]) = activity_pair();
            for row in [&mut first, &mut last] {
                row.counters.gpu_ns.source = source.into();
                row.counters.gpu_ns.unit = unit;
            }
            let group = aggregate([first], [last]);
            assert!(matches!(group.usage.gpu.value, Gap(_)), "{source} {unit:?}");
            measured(group.usage.received.value, 1_000_000.0);
        }
    }

    #[test]
    fn app_net_rejects_socket_vpn_interface_and_wrong_channel_or_unit() {
        for (source, unit) in [
            ("unknown", Unit::Bytes),
            ("socket:bytes_in", Unit::Bytes),
            ("interface:fixture-utun", Unit::Bytes),
            ("interface:fixture-en0", Unit::Bytes),
            (NET_TX, Unit::Bytes),
            (NET_RX, Unit::BytesPerSecond),
        ] {
            let ([mut first, _], [mut last, _]) = activity_pair();
            for row in [&mut first, &mut last] {
                row.counters.received_bytes.source = source.into();
                row.counters.received_bytes.unit = unit;
            }
            let group = aggregate([first], [last]);
            assert!(
                matches!(group.usage.received.value, Gap(_)),
                "{source} {unit:?}"
            );
            measured(group.usage.sent.value, 500_000.0);
        }
    }

    #[test]
    fn app_net_and_app_gpu_require_matching_instance_at_both_endpoints() {
        for foreign in [id(11, 2), id(12, 1)] {
            for initial in [true, false] {
                let ([mut first, _], [mut last, _]) = activity_pair();
                let wrong = if initial { &mut first } else { &mut last };
                wrong.counters.gpu_ns.scope = foreign;
                wrong.counters.sent_bytes.scope = foreign;
                let group = aggregate([first], [last]);
                assert!(matches!(group.usage.gpu.value, Gap(_)));
                assert!(matches!(group.usage.sent.value, Gap(_)));
                measured(group.usage.received.value, 1_000_000.0);
            }
        }
    }

    #[test]
    fn app_gpu_and_app_net_reject_derived_counters_even_with_matching_units() {
        let ([mut first, _], [mut last, _]) = activity_pair();
        for row in [&mut first, &mut last] {
            row.counters.gpu_ns.method = Method::Derived;
            row.counters.sent_bytes.method = Method::Derived;
        }
        let group = aggregate([first], [last]);
        assert!(matches!(group.usage.gpu.value, Gap(_)));
        assert!(matches!(group.usage.sent.value, Gap(_)));
        measured(group.usage.received.value, 1_000_000.0);
    }

    #[test]
    fn app_gpu_and_app_net_reject_reversed_repeated_or_cross_epoch_observations() {
        let ([first, _], [last, _]) = activity_pair();
        let end = last.counters.stamp;
        for bad in [
            Window::Point(first.counters.stamp),
            Window::Point(end),
            Window::Point(Stamp { epoch: 1, ..end }),
            Window::Interval(Interval::between(first.counters.stamp, end).unwrap()),
        ] {
            let mut old = first.clone();
            let mut new = last.clone();
            if bad == Window::Point(end) {
                old.counters.gpu_ns.window = bad;
                old.counters.received_bytes.window = bad;
            } else {
                new.counters.gpu_ns.window = bad;
                new.counters.received_bytes.window = bad;
            }
            let group = aggregate([old], [new]);
            assert!(matches!(group.usage.gpu.value, Gap(_)), "{bad:?}");
            assert!(matches!(group.usage.received.value, Gap(_)), "{bad:?}");
            measured(group.usage.sent.value, 500_000.0);
        }
    }

    #[test]
    fn app_gpu_and_app_net_do_not_combine_different_process_windows() {
        let (mut before, after) = activity_pair();
        let early = Window::Point(before[1].counters.stamp);
        before[1].counters.gpu_ns.window = early;
        before[1].counters.sent_bytes.window = early;
        let group = aggregate(before, after);
        for (rate, verified) in [(&group.usage.gpu, 30.), (&group.usage.sent, 500_000.)] {
            match rate.value {
                Gap(_) => {}
                Partial { subtotal, .. } => assert!((subtotal - verified).abs() < 1e-6),
                Measured(_) => panic!("mixed windows reported as complete: {rate:?}"),
            }
        }
        measured(group.usage.received.value, 3_000_000.0);
    }

    #[test]
    fn app_gpu_reset_and_app_net_gap_require_new_baselines() {
        let ([first, _], [mut last, _]) = activity_pair();
        let mut sampler = AppSampler::default();
        sampler.groups(first.counters.stamp, Ok(4), vec![first]);
        let at = last.counters.stamp;
        last.counters.gpu_ns.value = Measured(100);
        last.counters.sent_bytes.value = Gap(Missing::Unavailable);
        let gap = sampler.groups(at, Ok(4), vec![last.clone()]);
        assert_eq!(gap[0].usage.gpu.value, Gap(Missing::Pending));
        assert_eq!(gap[0].usage.sent.value, Gap(Missing::Unavailable));
        let next = Stamp {
            at: at.at + Duration::from_secs(1),
            ..at
        };
        last.counters.stamp = next;
        last.counters.gpu_ns.window = Window::Point(next);
        last.counters.gpu_ns.value = Measured(7_000_100);
        last.counters.sent_bytes.window = Window::Point(next);
        last.counters.sent_bytes.value = Measured(3_000_000);
        let resumed = sampler.groups(next, Ok(4), vec![last]);
        measured(resumed[0].usage.gpu.value, 7.0);
        assert_eq!(resumed[0].usage.sent.value, Gap(Missing::Pending));
    }

    #[test]
    fn ownership_separates_identical_helper_names_system_and_external_cli() {
        let (start, end) = stamps();
        let rows = |at, counts: [Observation<u64>; 5]| {
            let mut members: Vec<_> = [
                (11, "/Apps/A.app/Contents/MacOS/A"),
                (
                    12,
                    "/Apps/A.app/Contents/Helpers/Helper.app/Contents/MacOS/helper",
                ),
                (
                    13,
                    "/Apps/B.app/Contents/Helpers/Helper.app/Contents/MacOS/helper",
                ),
                (14, "/usr/local/bin/helper"),
                (15, "/sbin/launchd"),
            ]
            .into_iter()
            .zip(counts)
            .map(|((pid, path), cpu)| {
                let mut row = classified(pid, at, path);
                row.counters.cpu_ns.value = cpu;
                row
            })
            .collect();
            members.push(members[1].clone());
            members
        };
        let mut sampler = AppSampler::default();
        sampler.groups(start, Ok(4), rows(start, [Measured(0); 5]));
        let full = sampler.groups(
            end,
            Ok(4),
            rows(
                end,
                [800, 160, 320, 400, 80].map(|n| Measured(n * 1_000_000)),
            ),
        );
        assert_eq!(full.len(), 4);
        for (owner, pids, cpu) in [
            (app(), vec![11, 12], 24.0),
            (Owner::App("/Apps/B.app".into()), vec![13], 8.0),
            (Owner::Unassigned, vec![14], 10.0),
            (Owner::System, vec![15], 2.0),
        ] {
            let group = full.iter().find(|g| g.owner == owner).unwrap();
            let mut ids: Vec<_> = group.members.iter().map(|m| m.id).collect();
            ids.sort_unstable();
            assert_eq!(ids, pids.into_iter().map(|p| id(p, 1)).collect::<Vec<_>>());
            measured(group.usage.cpu.value, cpu);
        }
        let next = Stamp {
            at: end.at + Duration::from_secs(1),
            ..end
        };
        let denied = sampler.groups(
            next,
            Ok(4),
            rows(
                next,
                [
                    Measured(1_600_000_000),
                    Gap(Missing::PermissionDenied),
                    Measured(320_000_000),
                    Measured(400_000_000),
                    Measured(80_000_000),
                ],
            ),
        );
        let a = denied.iter().find(|g| g.owner == app()).unwrap();
        assert!(matches!(
            a.usage.cpu.value,
            Partial { subtotal, reason: Missing::PermissionDenied } if (subtotal - 20.0).abs() < 1e-6
        ));
    }

    #[test]
    fn ownership_replacement_resets_app_gpu_app_net_and_disk_together() {
        for (instance, owner, image) in [
            (id(11, 2), app(), "/Apps/A.app/Contents/MacOS/A"),
            (
                id(11, 1),
                app(),
                "/Apps/A.app/Contents/Helpers/Helper.app/Contents/MacOS/helper",
            ),
            (id(11, 1), Owner::Unassigned, "/Apps/A.app/Contents/MacOS/A"),
        ] {
            let ([first, _], [mut last, _]) = activity_pair();
            last.owner = owner.clone();
            last.image = image.into();
            let c = &mut last.counters;
            c.id = instance;
            c.gpu_ns.scope = instance;
            c.received_bytes.scope = instance;
            c.sent_bytes.scope = instance;
            c.read_bytes.value = Measured(12_000_000);
            c.written_bytes.value = Measured(3_000_023);
            let group = aggregate([first], [last]);
            assert_eq!(group.owner, owner);
            assert_eq!(group.members.len(), 1);
            assert_eq!(group.members[0].id, instance);
            let u = &group.usage;
            for rate in [&u.cpu, &u.gpu, &u.received, &u.sent, &u.read, &u.written] {
                assert_eq!(rate.value, Gap(Missing::Pending), "{rate:?}");
            }
            assert_eq!(u.footprint.value, Measured(42));
        }
    }

    #[test]
    fn disk_independent_logical_rates_reverse_rank_without_changing_owner() {
        let (start, end) = stamps();
        let next = Stamp {
            at: end.at + Duration::from_secs(1),
            ..end
        };
        let rows = |at, counts: [(u64, u64); 2]| {
            [
                (11, "/Apps/A.app/Contents/MacOS/A"),
                (21, "/Apps/B.app/Contents/MacOS/B"),
            ]
            .into_iter()
            .zip(counts)
            .map(|((pid, path), (read, written))| {
                let mut row = classified(pid, at, path);
                row.counters.read_bytes.value = Measured(read);
                row.counters.written_bytes.value = Measured(written);
                row
            })
            .collect()
        };
        let mut sampler = AppSampler::default();
        sampler.groups(start, Ok(4), rows(start, [(100, 200), (300, 400)]));
        let b = Owner::App("/Apps/B.app".into());
        for (from, to, counts, expected) in [
            (
                start,
                end,
                [(4_000_100, 1_000_200), (2_000_300, 3_000_400)],
                [(4_000_000., 1_000_000.), (2_000_000., 3_000_000.)],
            ),
            (
                end,
                next,
                [(6_000_100, 4_000_200), (6_000_300, 4_000_400)],
                [(2_000_000., 3_000_000.), (4_000_000., 1_000_000.)],
            ),
        ] {
            let groups = sampler.groups(to, Ok(4), rows(to, counts));
            assert_eq!(groups.len(), 2);
            let interval = Window::Interval(Interval::between(from, to).unwrap());
            for (owner, (read, written)) in [app(), b.clone()].into_iter().zip(expected) {
                let usage = &groups.iter().find(|g| g.owner == owner).unwrap().usage;
                for (rate, value) in [(&usage.read, read), (&usage.written, written)] {
                    measured(rate.value, value);
                    assert_eq!(rate.unit, Unit::BytesPerSecond);
                    assert_eq!(rate.scope, owner);
                    assert_eq!(rate.window, interval);
                }
            }
        }
    }

    #[test]
    fn disk_denied_helper_preserves_partial_read_but_all_missing_write_is_a_gap() {
        let (before, mut after) = activity_pair();
        after[0].counters.read_bytes.value = Measured(12_000_000);
        after[0].counters.written_bytes.value = Gap(Missing::PermissionDenied);
        after[1].counters.read_bytes.value = Gap(Missing::PermissionDenied);
        after[1].counters.written_bytes.value = Gap(Missing::PermissionDenied);
        let group = aggregate(before, after);
        assert!(matches!(
            group.usage.read.value,
            Partial { subtotal, reason: Missing::PermissionDenied } if (subtotal - 4_000_000.).abs() < 1e-6
        ));
        assert_eq!(group.usage.written.value, Gap(Missing::PermissionDenied));
        measured(group.usage.cpu.value, 24.0);
    }

    #[test]
    fn disk_unchanged_counters_are_measured_zero_in_both_directions() {
        let (before, after) = activity_pair();
        let group = aggregate(before, after);
        measured(group.usage.read.value, 0.);
        measured(group.usage.written.value, 0.);
    }

    #[test]
    fn disk_does_not_sum_helper_from_another_sweep() {
        let (before, mut after) = activity_pair();
        after[0].counters.read_bytes.value = Measured(12_000_000);
        after[1].counters.stamp = before[1].counters.stamp;
        after[1].counters.read_bytes.value = Measured(6_000_000);
        let group = aggregate(before, after);
        assert!(matches!(
            group.usage.read.value,
            Partial { subtotal, .. } if (subtotal - 4_000_000.).abs() < 1e-6
        ));
    }
    #[test]
    fn colliding_helpers_need_declared_executable_and_outer_bundle() {
        for name in ["A", "B"] {
            let outer = PathBuf::from(format!("/Apps/{name}.app"));
            let helper = outer.join("Contents/Frameworks/Helper.app/Contents/MacOS/helper");
            let metadata = |bundle: &Path| match bundle.file_stem()?.to_str()? {
                "Helper" => Some("helper".into()),
                "A" | "B" => Some(name.into()),
                _ => None,
            };
            assert_eq!(classify(&helper, metadata), Owner::App(outer.clone()));
            assert_eq!(
                classify(&outer.join(format!("Contents/MacOS/{name}")), metadata),
                Owner::App(outer.clone())
            );
            for path in [
                outer.join("Contents/MacOS/other"),
                outer.join("Contents/Resources/helper"),
                outer.join("Contents/XPCServices/Shared.xpc/Contents/MacOS/helper"),
                outer.join("Contents/Resources/Other.app/Contents/MacOS/helper"),
                PathBuf::from("/usr/local/bin/helper"),
            ] {
                assert_eq!(classify(&path, metadata), Owner::Unassigned);
            }
            assert_eq!(classify(&helper, |_| None), Owner::Unassigned);
        }
        assert_eq!(
            classify(Path::new("/sbin/launchd"), |_| None),
            Owner::System
        );
    }
    #[test]
    fn shared_container_and_external_command_are_not_system_or_app_evidence() {
        for path in [
            "/Tools/Shared.xpc/Contents/Helper.app/Contents/MacOS/helper",
            "/A.app/Contents/Frameworks/PublicServices/Helpers/Helper.app/Contents/MacOS/helper",
            "/usr/libexec/java_home",
        ] {
            assert_eq!(
                classify(Path::new(path), |_| Some("helper".into())),
                Owner::Unassigned
            );
        }
    }
    #[test]
    fn self_fields_exclude_children_rss_and_unrelated_io() {
        // SAFETY: this C record contains only integer fields and byte arrays.
        let mut raw: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        raw.ri_user_time = 12;
        raw.ri_system_time = 6;
        raw.ri_child_user_time = 9_000;
        raw.ri_child_system_time = 8_000;
        raw.ri_phys_footprint = 41;
        raw.ri_resident_size = 99;
        raw.ri_diskio_bytesread = 70;
        raw.ri_diskio_byteswritten = 21;
        let counts = native::counters(id(4, 5), stamps().0, Ok(raw), Some((125, 3)));
        assert_eq!(counts.cpu_ns.value, Measured(750));
        assert_eq!(counts.footprint_bytes.value, Measured(41));
        assert_eq!(counts.read_bytes.value, Measured(70));
        assert_eq!(counts.written_bytes.value, Measured(21));
    }
    #[test]
    fn identity_brackets_payload_and_rejects_races() {
        use std::cell::Cell;
        for (end, expected) in [
            (Ok((id(7, 1), "after")), Ok((23, "after"))),
            (Ok((id(7, 2), "after")), Err(Missing::Stale)),
            (
                Err(Missing::PermissionDenied),
                Err(Missing::PermissionDenied),
            ),
        ] {
            let step = Cell::new(0);
            let result = bracket(
                7,
                || match step.replace(step.get() + 1) {
                    0 => Ok((id(7, 1), "before")),
                    2 => end,
                    _ => panic!("read outside identity bracket"),
                },
                |_| {
                    assert_eq!(step.replace(2), 1);
                    23
                },
            );
            assert_eq!(result, expected);
            assert_eq!(step.get(), 3);
        }
    }
    #[test]
    fn device_cpu_unique_instances_and_independent_io() {
        let (a, b) = stamps();
        let mut sampler = AppSampler::default();
        sampler.groups(a, Ok(4), vec![member(id(1, 1), a, app(), Measured(100))]);
        let mut now = member(id(1, 1), b, app(), Measured(2_000_000_100));
        now.counters.read_bytes.value = Measured(200);
        let groups = sampler.groups(b, Ok(4), vec![now.clone(), now]);
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.members.len(), 1);
        assert_eq!(group.usage.cpu.value, Measured(50.0));
        assert_eq!(
            group.usage.cpu.window,
            Window::Interval(Interval::between(a, b).unwrap())
        );
        assert_eq!(group.usage.read.value, Measured(200.0));
        assert_eq!(group.usage.written.value, Measured(0.0));
        assert_eq!(group.usage.footprint.value, Measured(42));
        assert_eq!(group.usage.footprint.window, Window::Point(b));
    }
    #[test]
    fn reused_pid_and_changed_owner_start_new_series() {
        let (a, b) = stamps();
        for (new_id, new_owner) in [(id(1, 2), app()), (id(1, 1), Owner::Unassigned)] {
            let mut sampler = AppSampler::default();
            sampler.groups(a, Ok(4), vec![member(id(1, 1), a, app(), Measured(100))]);
            let groups =
                sampler.groups(b, Ok(4), vec![member(new_id, b, new_owner, Measured(500))]);
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].usage.cpu.value, Gap(Missing::Pending));
            assert_eq!(groups[0].members[0].id, new_id);
        }
    }
    #[test]
    fn inaccessible_helper_preserves_subtotal_and_unknown_can_outrank_app() {
        let (a, b) = stamps();
        let mut sampler = AppSampler::default();
        let rows = |s, counts| {
            [app(), app(), Owner::Unassigned]
                .into_iter()
                .zip(counts)
                .enumerate()
                .map(|(i, (owner, cpu))| member(id(i as i32 + 1, 1), s, owner, cpu))
                .collect()
        };
        sampler.groups(a, Ok(4), rows(a, [Measured(0); 3]));
        let groups = sampler.groups(
            b,
            Ok(4),
            rows(
                b,
                [
                    Measured(800_000_000),
                    Gap(Missing::PermissionDenied),
                    Measured(1_600_000_000),
                ],
            ),
        );
        assert_eq!(groups.len(), 2);
        let app = groups.iter().find(|g| g.owner == app()).unwrap();
        assert_eq!(app.members.len(), 2);
        assert_eq!(
            app.usage.cpu.value,
            Partial {
                subtotal: 20.0,
                reason: Missing::PermissionDenied
            }
        );
        assert_eq!(
            app.members[1].usage.cpu.value,
            Gap(Missing::PermissionDenied)
        );
        assert_eq!(app.usage.footprint.value, Measured(84));
        let unknown = groups
            .iter()
            .find(|g| g.owner == Owner::Unassigned)
            .unwrap();
        assert_eq!(unknown.usage.cpu.value, Measured(40.0));
        assert_eq!(unknown.members[0].basename, "program");
        let mut ranked: Vec<_> = groups.iter().collect();
        ranked.sort_by(|a, b| a.initial_cpu_order(b));
        assert_eq!(ranked[0].owner, Owner::Unassigned);
    }
}
