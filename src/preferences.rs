//! Local persistence for the sample interval and optional diagnosis history.
pub(crate) mod diagnosis;

use mactivity::sampling::SampleInterval;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Resolve only for ordinary launch; fixtures must supply an isolated path.
pub(crate) fn default_path() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is unavailable"))?;
    Ok(PathBuf::from(home).join("Library/Application Support/Mactivity/interval-ms"))
}

/// Keep the diagnosis directory locked until the interval writer has drained.
#[derive(Debug)]
pub(crate) struct LockedIntervalPath {
    path: PathBuf,
    directory: Arc<fs::File>,
}

impl LockedIntervalPath {
    pub(crate) const fn new(path: PathBuf, directory: Arc<fs::File>) -> Self {
        Self { path, directory }
    }

    /// Read before starting the sampler, off the UI executor. Missing, unreadable,
    /// malformed and unsupported values all use the policy owner's default.
    pub(crate) fn load(&self) -> SampleInterval {
        match self.resolve().and_then(fs::read_to_string) {
            Ok(text) => text
                .trim()
                .parse::<u64>()
                .ok()
                .and_then(SampleInterval::from_millis)
                .unwrap_or_default(),
            Err(_) => SampleInterval::default(),
        }
    }

    fn resolve(&self) -> io::Result<PathBuf> {
        let locked = self.directory.metadata()?;
        let parent = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let current = fs::metadata(parent)?;
        if (current.dev(), current.ino()) != (locked.dev(), locked.ino()) {
            return Err(io::Error::other("interval directory replaced"));
        }
        // Anchor I/O to the same macOS directory as diagnosis so a rename
        // after the identity check still cannot redirect it to the new owner.
        let root = PathBuf::from(format!("/.vol/{}/{}", locked.dev(), locked.ino()));
        let name = self.path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(root.join(name))
    }
}

/// The frozen main.rs probe is forwarded here without interpreting its ledger.
#[cfg(all(test, debug_assertions))]
pub(crate) struct WriteProbe {
    pub writer_gate: Receiver<()>,
    pub write_attempts: Sender<u64>,
}

struct SaveRequest {
    interval: SampleInterval,
    failed: Sender<bool>,
}

/// One owner serializes writes. Coalescing replaces the reply channel along
/// with the choice, even if the same interval is selected again later.
pub(crate) struct IntervalPreferences {
    requests: Option<Sender<SaveRequest>>,
    completed: Receiver<io::Result<()>>,
    worker: Option<JoinHandle<()>>,
    selected: Option<SampleInterval>,
}

impl IntervalPreferences {
    pub(crate) fn start(
        path: LockedIntervalPath,
        #[cfg(all(test, debug_assertions))] probe: Option<WriteProbe>,
    ) -> io::Result<Self> {
        let (requests, pending) = mpsc::channel::<SaveRequest>();
        let (finished, completed) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("mactivity-preferences".into())
            .spawn(move || {
                let result = 'write: {
                    #[cfg(all(test, debug_assertions))]
                    // Gate before draining; releasing it must expose only
                    // the final pending choice to the real write boundary.
                    if let Some(probe) = &probe
                        && let Err(error) = probe.writer_gate.recv()
                    {
                        break 'write Err(io::Error::other(error));
                    }
                    let mut latest_result = Ok(());
                    while let Ok(mut request) = pending.recv() {
                        // A burst gets 25ms of quiet before saving, capped at
                        // 100ms so continuous input cannot defer persistence.
                        // Disconnect wakes recv_timeout immediately and drains
                        // the last selection without adding a shutdown delay.
                        let deadline = Instant::now() + Duration::from_millis(100);
                        loop {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                request = pending.try_iter().last().unwrap_or(request);
                                break;
                            }
                            match pending.recv_timeout(remaining.min(Duration::from_millis(25))) {
                                Ok(next) => request = next,
                                Err(mpsc::RecvTimeoutError::Timeout)
                                | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        let SaveRequest { interval, failed } = request;
                        #[cfg(all(test, debug_assertions))]
                        if let Some(probe) = &probe
                            && let Err(error) = probe.write_attempts.send(interval.as_millis())
                        {
                            break 'write Err(io::Error::other(error));
                        }
                        latest_result = replace(&path, interval);
                        if failed.send(latest_result.is_err()).is_err() {
                            // The listener was superseded. Shutdown still gets the result.
                        }
                    }
                    break 'write latest_result;
                };
                // A timed-out shutdown may already have dropped its receiver.
                drop(finished.send(result));
            })?;
        Ok(Self {
            requests: Some(requests),
            completed,
            worker: Some(worker),
            selected: None,
        })
    }

    /// Enqueue without disk I/O or waiting for a write; identical choices are
    /// no-ops. The caller applies the live interval independently of save errors.
    pub(crate) fn set_interval(
        &mut self,
        interval: SampleInterval,
    ) -> io::Result<Option<Receiver<bool>>> {
        if self.selected == Some(interval) {
            return Ok(None);
        }
        let requests = self
            .requests
            .as_ref()
            .ok_or_else(|| io::Error::other("preference writer is closed"))?;
        let (failed, result) = mpsc::channel();
        requests
            .send(SaveRequest { interval, failed })
            .map_err(io::Error::other)?;
        self.selected = Some(interval);
        Ok(Some(result))
    }

    /// Close submissions, drain the latest choice and wait at most `timeout`.
    /// Run on a background executor and await it from the application's quit
    /// hook. A timeout is an explicit failure, never a claim that data was saved;
    /// an OS write already in flight cannot safely be cancelled.
    pub(crate) fn shutdown(mut self, timeout: Duration) -> io::Result<()> {
        drop(self.requests.take());
        let result = self.completed.recv_timeout(timeout).map_err(|error| {
            let kind = match error {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::BrokenPipe,
            };
            io::Error::new(kind, error)
        })?;
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("preference writer panicked"))?;
        }
        result
    }
}

impl Drop for IntervalPreferences {
    fn drop(&mut self) {
        // Disconnecting still drains pending selections, but only explicit
        // shutdown provides a bounded completion acknowledgement.
        drop(self.requests.take());
    }
}

fn replace(path: &LockedIntervalPath, interval: SampleInterval) -> io::Result<()> {
    let path = path.resolve()?;
    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let staging = format!(".interval-ms-{}-{sequence}.tmp", std::process::id());
    replace_contents(
        &path,
        interval.as_millis().to_string().as_bytes(),
        (&staging, 0o666),
    )
}

fn replace_contents(path: &Path, contents: &[u8], (staging, mode): (&str, u32)) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "missing preference directory")
        })?;
    fs::create_dir_all(directory)?;
    let temporary = directory.join(staging);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    let result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    match result {
        Ok(()) => Ok(()),
        Err(error) => match fs::remove_file(&temporary) {
            Ok(()) => Err(error),
            Err(cleanup) => Err(io::Error::new(
                error.kind(),
                format!("{error}; temporary preference cleanup failed: {cleanup}"),
            )),
        },
    }
}
