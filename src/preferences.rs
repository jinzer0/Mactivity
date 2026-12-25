//! Local persistence for the sample interval and optional diagnosis history.
pub(crate) mod diagnosis;

use mactivity::sampling::SampleInterval;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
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

/// Read before starting the sampler, off the UI executor. Missing, unreadable,
/// malformed and unsupported values all use the policy owner's default.
pub(crate) fn load(path: &Path) -> SampleInterval {
    match fs::read_to_string(path) {
        Ok(text) => text
            .trim()
            .parse::<u64>()
            .ok()
            .and_then(SampleInterval::from_millis)
            .unwrap_or_default(),
        Err(_) => SampleInterval::default(),
    }
}

/// The frozen main.rs probe is forwarded here without interpreting its ledger.
#[cfg(all(test, debug_assertions))]
pub(crate) struct WriteProbe {
    pub writer_gate: Receiver<()>,
    pub write_attempts: Sender<u64>,
}

/// One owner serializes all writes. Callbacks run on its background thread;
/// forward them to the UI executor, retaining the accompanying choice so an
/// obsolete failure cannot overwrite the status of a newer selection.
pub(crate) struct IntervalPreferences {
    requests: Option<Sender<SampleInterval>>,
    completed: Receiver<io::Result<()>>,
    worker: Option<JoinHandle<()>>,
    selected: Option<SampleInterval>,
}

impl IntervalPreferences {
    pub(crate) fn start(
        path: &Path,
        notify: impl Fn(SampleInterval, io::Result<()>) + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_inner(
            path,
            notify,
            #[cfg(all(test, debug_assertions))]
            None,
        )
    }

    #[cfg(all(test, debug_assertions))]
    pub(crate) fn start_with_probe(
        path: &Path,
        notify: impl Fn(SampleInterval, io::Result<()>) + Send + 'static,
        probe: WriteProbe,
    ) -> io::Result<Self> {
        Self::start_inner(path, notify, Some(probe))
    }

    fn start_inner(
        path: &Path,
        notify: impl Fn(SampleInterval, io::Result<()>) + Send + 'static,
        #[cfg(all(test, debug_assertions))] probe: Option<WriteProbe>,
    ) -> io::Result<Self> {
        let path = path.to_path_buf();
        let (requests, pending) = mpsc::channel::<SampleInterval>();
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
                    while let Ok(mut interval) = pending.recv() {
                        // A burst gets 25ms of quiet before saving, capped at
                        // 100ms so continuous input cannot defer persistence.
                        // Disconnect wakes recv_timeout immediately and drains
                        // the last selection without adding a shutdown delay.
                        let deadline = Instant::now() + Duration::from_millis(100);
                        loop {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                interval = pending.try_iter().last().unwrap_or(interval);
                                break;
                            }
                            match pending.recv_timeout(remaining.min(Duration::from_millis(25))) {
                                Ok(next) => interval = next,
                                Err(mpsc::RecvTimeoutError::Timeout)
                                | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        #[cfg(all(test, debug_assertions))]
                        if let Some(probe) = &probe
                            && let Err(error) = probe.write_attempts.send(interval.as_millis())
                        {
                            break 'write Err(io::Error::other(error));
                        }
                        let result = replace(&path, interval);
                        latest_result = match &result {
                            Ok(()) => Ok(()),
                            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
                        };
                        notify(interval, result);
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
    pub(crate) fn set_interval(&mut self, interval: SampleInterval) -> io::Result<()> {
        if self.selected == Some(interval) {
            return Ok(());
        }
        let requests = self
            .requests
            .as_ref()
            .ok_or_else(|| io::Error::other("preference writer is closed"))?;
        requests.send(interval).map_err(io::Error::other)?;
        self.selected = Some(interval);
        Ok(())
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

fn replace(path: &Path, interval: SampleInterval) -> io::Result<()> {
    static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let staging = format!(".interval-ms-{}-{sequence}.tmp", std::process::id());
    replace_contents(
        path,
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
