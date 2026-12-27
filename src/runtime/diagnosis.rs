//! Open alongside interval preferences off the UI thread. Writer completions
//! invalidate the view; the reader obtains a fresh, expiry-filtered snapshot.
use super::MonitorSession;
use crate::{live::LiveSession, preferences::diagnosis::DiagnosisStore};
use gpui_kit::{App, Task};
use std::{
    future::poll_fn,
    io,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    task::{Poll, Waker},
    time::SystemTime,
};

#[derive(Default)]
struct Changes {
    dirty: bool,
    waiter: Option<Waker>,
}

pub(crate) struct Prepared {
    store: Option<DiagnosisStore>,
    changes: Arc<Mutex<Changes>>,
    #[cfg(debug_assertions)]
    pub(super) fixture: Option<FixtureDirectory>,
}

impl Prepared {
    /// The live interval writer drains after diagnosis shutdown and can outlive
    /// its quit timeout. Only a real launch keeps the lock until process exit.
    pub(crate) fn retain_for_process(&self) -> io::Result<()> {
        static OWNER: std::sync::OnceLock<Arc<std::fs::File>> = std::sync::OnceLock::new();
        OWNER
            .set(self.directory_guard()?)
            .map_err(|_| io::ErrorKind::WouldBlock.into())
    }

    /// Share the acquired lock without reopening the directory path.
    pub(crate) fn directory_guard(&self) -> io::Result<Arc<std::fs::File>> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| io::Error::other("diagnosis writer already bound"))?;
        Ok(store.directory_guard())
    }

    pub(crate) fn open(directory: &Path) -> io::Result<Self> {
        Self::open_with(directory, SystemTime::now, || {})
    }

    pub(super) fn open_with(
        directory: &Path,
        clock: impl Fn() -> SystemTime + Send + Sync + 'static,
        notify: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let changes = Arc::new(Mutex::new(Changes::default()));
        let writer = Arc::clone(&changes);
        let store = DiagnosisStore::start(directory, clock, move || {
            let waiter = {
                let mut changes = writer.lock().unwrap_or_else(PoisonError::into_inner);
                changes.dirty = true;
                changes.waiter.take()
            };
            if let Some(waiter) = waiter {
                waiter.wake();
            }
            notify();
        })?;
        Ok(Self {
            store: Some(store),
            changes,
            #[cfg(debug_assertions)]
            fixture: None,
        })
    }

    pub(super) fn bind(mut self, session: &LiveSession, cx: &mut App) -> io::Result<Task<()>> {
        let store = self
            .store
            .take()
            .ok_or_else(|| io::Error::other("diagnosis writer already bound"))?;
        session.attach_store(store)?;
        Ok(cx.spawn(async move |cx| {
            loop {
                poll_fn(|cx| {
                    let mut changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
                    if std::mem::take(&mut changes.dirty) {
                        Poll::Ready(())
                    } else {
                        changes.waiter = Some(cx.waker().clone());
                        Poll::Pending
                    }
                })
                .await;
                cx.update(|cx| {
                    MonitorSession::report_consent(cx);
                    let monitor = cx.global::<MonitorSession>();
                    if !monitor.closing
                        && let Some(view) = monitor.view()
                    {
                        view.update(cx, |_, cx| cx.notify());
                    }
                });
            }
        }))
    }
}

/// Debug data exists only for one app run and never shares the real preferences directory.
#[cfg(debug_assertions)]
pub(crate) struct FixtureDirectory(std::path::PathBuf);

#[cfg(debug_assertions)]
impl FixtureDirectory {
    pub(crate) fn create() -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = std::env::temp_dir().join(format!("mactivity-cpu40-{stamp}"));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }

    pub(crate) fn prepare(self) -> io::Result<Prepared> {
        let mut prepared = Prepared::open(&self.0)?;
        prepared.fixture = Some(self);
        Ok(prepared)
    }
}

#[cfg(debug_assertions)]
impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!("Mactivity QA 임시 기록을 정리할 수 없습니다: {error}");
        }
    }
}

// A failed collector start never transfers ownership to MonitorSession.
impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(store) = self.store.take()
            && let Err(error) = store.shutdown()
        {
            eprintln!("Mactivity 진단 기록을 닫을 수 없습니다: {error}");
        }
    }
}

#[cfg(all(test, debug_assertions))]
#[gpui_kit::test]
fn competing_launch_stops_before_monitor_and_writers(cx: &mut gpui_kit::TestAppContext) {
    use crate::{Launch, launch_with_interval_path, live::LiveFeed, tests::IntervalSandbox};

    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let owner = DiagnosisStore::start(path.parent().unwrap(), SystemTime::now, || {}).unwrap();
    let mut started = false;
    cx.update(|cx| {
        let opened = launch_with_interval_path(
            cx,
            Launch::Live,
            |_| {
                started = true;
                Ok(LiveFeed::manual().0)
            },
            &path,
        );
        assert!(!started, "a competing launch started the collector");
        assert!(!opened && !cx.has_global::<MonitorSession>() && cx.windows().is_empty());
    });
    owner.shutdown().unwrap();
}

#[cfg(all(test, debug_assertions))]
#[gpui_kit::test]
fn diagnosis_fixture_cleanup(cx: &mut gpui_kit::TestAppContext) {
    use super::ConsentBootstrap;
    use crate::{
        initialize,
        live::LiveFeed,
        preferences::diagnosis::{
            DiagnosisPreferences, SpikeMeasurement, SpikeReading, SpikeSummary,
        },
        start_monitor,
    };
    use std::{fs, sync::mpsc, time::Duration};

    cx.executor().allow_parking();
    let sibling = FixtureDirectory::create().unwrap();
    let keep = sibling.0.join("interval-ms");
    fs::write(&keep, b"300\n").unwrap();
    let fixture = FixtureDirectory::create().unwrap();
    let path = fixture.0.clone();
    let prefs = DiagnosisPreferences {
        record_spikes: true,
        ..Default::default()
    };
    let now = SystemTime::now();
    let (done, receipts) = mpsc::channel();
    let writer = DiagnosisStore::start(&path, move || now, move || done.send(()).unwrap()).unwrap();
    writer.set_preferences(prefs).unwrap();
    receipts.recv_timeout(Duration::from_secs(3)).unwrap();
    let token = writer.snapshot().unwrap().recording.unwrap();
    let spike = SpikeSummary::new(
        SpikeReading {
            first_at: now,
            measurement: SpikeMeasurement::RamPressureOnly,
            sustained_seconds: 30,
        },
        &[],
    )
    .unwrap();
    assert!(writer.append(&token, spike).unwrap());
    writer.shutdown().unwrap();

    let (feed, _) = LiveFeed::manual();
    let session = feed.session().clone();
    let prepared = fixture.prepare().unwrap();
    cx.update(|cx| {
        initialize(cx);
        cx.set_global(ConsentBootstrap::fixture(Ok(prepared)));
        assert!(start_monitor(cx, None, |_| Ok(feed)));
    });
    assert_eq!(session.diagnosis().unwrap().summaries.len(), 1);
    assert!(path.join("diagnosis-v1").is_file() && path.join("spikes-v1").is_file());
    session.set_diagnosis_preferences(prefs).unwrap();
    cx.update(MonitorSession::request_quit);
    assert!(
        !path.try_exists().unwrap(),
        "fixture survived explicit quit"
    );
    assert!(session.set_diagnosis_preferences(prefs).is_err());
    cx.update(|cx| cx.shutdown());
    assert!(!path.try_exists().unwrap());
    assert_eq!(fs::read(&keep).unwrap(), b"300\n");

    let failed = FixtureDirectory::create().unwrap();
    let path = failed.0.clone();
    let prepared = failed.prepare().unwrap();
    cx.new_app().update(|cx| {
        cx.set_global(ConsentBootstrap::fixture(Ok(prepared)));
        assert!(!start_monitor(cx, None, |_| Err(io::Error::other("feed"))));
        assert!(
            !path.try_exists().unwrap(),
            "fixture survived failed startup"
        );
    });
}
