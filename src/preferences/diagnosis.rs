//! Opt-in, local spike summaries. Nothing in this module changes OS consent.
mod disk;
mod worker;

use disk::{Directory, Disk};
use std::{
    io,
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};
use worker::{Close, Mailbox, State};

const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_LEADERS: usize = 3;
const MAX_NAME: usize = 255;
// Each of the two resources needs 30 seconds even after an epoch reset.
const MAX_SUMMARIES: usize = 6000;

#[cfg(test)]
mod tests;
#[cfg(test)]
use std::sync::mpsc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MenuMetric {
    #[default]
    Cpu,
    Memory,
    Power,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiagnosisPreferences {
    pub show_menu: bool,
    pub menu_metric: MenuMetric,
    pub notify: bool,
    pub record_spikes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SpikeValue {
    CpuPercent(f64),
    RamBytes(u64),
}

impl SpikeValue {
    fn valid(self) -> bool {
        match self {
            Self::CpuPercent(value) => (0.0..=100.0).contains(&value),
            Self::RamBytes(_) => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SpikeMeasurement {
    Measured(SpikeValue),
    /// Critical pressure was measured, but RAM usage bytes were unavailable.
    RamPressureOnly,
}

impl SpikeMeasurement {
    fn accepts(self, leader: SpikeValue) -> bool {
        match self {
            Self::Measured(SpikeValue::CpuPercent(_)) => {
                matches!(leader, SpikeValue::CpuPercent(_))
            }
            Self::Measured(SpikeValue::RamBytes(_)) | Self::RamPressureOnly => {
                matches!(leader, SpikeValue::RamBytes(_))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpikeReading {
    pub first_at: SystemTime,
    pub measurement: SpikeMeasurement,
    pub sustained_seconds: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpikeLeader {
    pub name: String,
    pub value: SpikeValue,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpikeSummary {
    reading: SpikeReading,
    leaders: Vec<SpikeLeader>,
}

impl SpikeSummary {
    /// Take measured leaders in rank order as app bundle paths, never as
    /// presentation strings. An unsafe name within the top three is omitted.
    pub(crate) fn new(reading: SpikeReading, leaders: &[(&Path, SpikeValue)]) -> io::Result<Self> {
        let leaders = leaders
            .iter()
            .take(MAX_LEADERS)
            .filter_map(|(path, value)| {
                if path.extension()? != "app" {
                    return None;
                }
                let name = path.file_stem()?.to_str()?;
                safe_name(name).then(|| SpikeLeader {
                    name: name.to_owned(),
                    value: *value,
                })
            })
            .collect();
        Self::validated(reading, leaders)
    }

    fn validated(reading: SpikeReading, leaders: Vec<SpikeLeader>) -> io::Result<Self> {
        if reading.first_at < SystemTime::UNIX_EPOCH
            || matches!(reading.measurement, SpikeMeasurement::Measured(value) if !value.valid())
            || reading.sustained_seconds == 0
            || leaders
                .iter()
                .any(|leader| !leader.value.valid() || !reading.measurement.accepts(leader.value))
        {
            return Err(invalid("invalid spike measurement"));
        }
        Ok(Self { reading, leaders })
    }

    pub(crate) const fn reading(&self) -> &SpikeReading {
        &self.reading
    }

    pub(crate) fn leaders(&self) -> &[SpikeLeader] {
        &self.leaders
    }

    fn retained_at(&self, now: SystemTime) -> bool {
        now.duration_since(self.reading.first_at)
            .is_ok_and(|age| age < RETENTION)
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', '\0'])
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// `Ready` acknowledges summary settings and erasure. A new summary appears
/// in the snapshot only after its write succeeds.
#[derive(Clone, Debug)]
pub(crate) enum StoreStatus {
    Ready,
    Saving,
    Failed(StoreFailure),
}

#[derive(Clone, Debug)]
pub(crate) enum StoreFailure {
    Access(Arc<io::Error>),
    Write(Arc<io::Error>),
}

impl StoreFailure {
    pub(crate) fn kind(&self) -> io::ErrorKind {
        self.error().kind()
    }

    const fn error(&self) -> &Arc<io::Error> {
        match self {
            Self::Access(error) | Self::Write(error) => error,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) enum AlertOptOut {
    #[default]
    Ready,
    Saving(Arc<()>),
    Failed {
        error: Arc<io::Error>,
        restart_risk: bool,
    },
}

/// Capture at event production. Never substitute the current token for a
/// token from an older event or an earlier session.
#[derive(Clone, Debug)]
pub(crate) struct Recording {
    generation: Arc<()>,
    since: SystemTime,
}

#[derive(Clone, Debug)]
pub(crate) struct DiagnosisSnapshot {
    pub preferences: DiagnosisPreferences,
    pub settings_loaded: bool,
    pub menu_save_failed: bool,
    pub notify_save_failed: bool,
    pub status: StoreStatus,
    /// Summary access or retention cleanup recovered; recording remains stopped.
    pub summaries_restored: bool,
    pub alert_opt_out: AlertOptOut,
    pub recording_restart_risk: bool,
    /// Recording is requested and saved but has no active token outside an erase.
    pub recording_stopped: bool,
    pub recording: Option<Recording>,
    pub summaries: Vec<SpikeSummary>,
}

#[cfg(test)]
struct WriteProbe {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

pub(crate) struct DiagnosisStore {
    directory: Arc<std::fs::File>,
    storage: Directory,
    mailbox: Arc<Mailbox>,
    clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl DiagnosisStore {
    /// Open once per session, off the UI executor. Pass the directory that
    /// contains `interval-ms` (or an isolated directory for fixtures).
    /// `notify` runs on the writer thread; dispatch a fresh snapshot to the UI,
    /// not a cached result. Files cannot be cleaned while the app is not running.
    pub(crate) fn start(
        directory: &Path,
        clock: impl Fn() -> SystemTime + Send + Sync + 'static,
        notify: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_inner(Disk::new(directory), clock, notify)
    }

    fn start_inner(
        mut disk: Disk,
        clock: impl Fn() -> SystemTime + Send + Sync + 'static,
        notify: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        // Loading also removes crash remnants and expires records.
        let directory = Arc::new(disk.claim()?);
        let storage = disk.directory().clone();
        let writer_directory = Arc::clone(&directory);
        let mailbox = Arc::new(Mailbox::new(State::load(&disk, clock())));
        let clock: Arc<dyn Fn() -> SystemTime + Send + Sync> = Arc::new(clock);
        let writer_inbox = Arc::clone(&mailbox);
        let writer_clock = Arc::clone(&clock);
        let worker = thread::Builder::new()
            .name("mactivity-diagnosis".into())
            .spawn(move || {
                // Implicit drop closes submissions without joining this writer.
                let _owner = writer_directory;
                worker::run(disk, &writer_inbox, (&*writer_clock, notify))
            })?;
        Ok(Self {
            directory,
            storage,
            mailbox,
            clock,
            worker: Some(worker),
        })
    }

    pub(crate) fn directory_guard(&self) -> Arc<std::fs::File> {
        Arc::clone(&self.directory)
    }

    /// Newest first, filtered against UTC again even if the writer is busy.
    pub(crate) fn snapshot(&self) -> io::Result<DiagnosisSnapshot> {
        let now = (self.clock)();
        Ok(self.mailbox.lock()?.snapshot(now))
    }

    /// Submit asynchronously; the snapshot reports pending, success or error.
    /// Disabling recording empties the view and drops queued writes immediately;
    /// only its crash marker is created before returning to the caller.
    pub(crate) fn set_preferences(&self, preferences: DiagnosisPreferences) -> io::Result<()> {
        self.mailbox
            .lock()?
            .set_preferences(preferences, &self.storage)?;
        self.mailbox.wake();
        Ok(())
    }

    /// Retry a failed opt-out without changing summary or menu preferences.
    pub(crate) fn retry_alert_opt_out(&self) -> io::Result<()> {
        self.mailbox.lock()?.retry_alert_opt_out();
        self.mailbox.wake();
        Ok(())
    }

    /// Returns `false` for old consent, pre-consent, expired or future events.
    /// Only the writer's successful completion publishes a new summary.
    pub(crate) fn append(&self, consent: &Recording, summary: SpikeSummary) -> io::Result<bool> {
        let now = (self.clock)();
        if summary.reading.first_at < consent.since || !summary.retained_at(now) {
            return Ok(false);
        }
        let accepted = self.mailbox.lock()?.enqueue(consent, summary)?;
        self.mailbox.wake();
        Ok(accepted)
    }

    /// Erase without changing the user's preference. Failure closes recording
    /// until the caller retries an erase or explicitly changes consent.
    pub(crate) fn clear(&self) -> io::Result<()> {
        self.mailbox.lock()?.clear()?;
        self.mailbox.wake();
        Ok(())
    }

    /// Wake the UTC deadline check immediately after system sleep or a clock change.
    pub(crate) fn refresh(&self) -> io::Result<()> {
        self.mailbox.lock()?.refresh();
        self.mailbox.wake();
        Ok(())
    }

    /// Drain and join on a background executor. Do not open a replacement
    /// writer for the same directory until the previous one has joined.
    pub(crate) fn shutdown(mut self) -> io::Result<()> {
        self.mailbox.close(Close::Shutdown);
        let result = match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| io::Error::other("diagnosis writer panicked"))?,
            None => Ok(()),
        };
        // A concurrent spawn can retain a duplicate descriptor until exec.
        // Unlock after join unless the live app still owns the interval writer.
        if let Some(directory) = Arc::get_mut(&mut self.directory) {
            directory.unlock()?;
        }
        result
    }
}

impl Drop for DiagnosisStore {
    fn drop(&mut self) {
        self.mailbox.close(Close::Drain);
    }
}
