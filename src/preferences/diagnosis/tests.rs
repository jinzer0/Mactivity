mod edge;
mod failure;
mod instance;
mod recovery;

use super::*;
use std::{
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const WAIT: Duration = Duration::from_secs(3);
const NAME: &str = "편집기\n둘";
const SETTINGS: &str = "diagnosis-v1";
const SPIKES: &str = "spikes-v1";

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("mactivity-diagnosis-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create isolated diagnosis directory: {error}"),
            }
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("remove isolated diagnosis directory: {error}");
        }
    }
}

fn clock(at: &Arc<Mutex<SystemTime>>) -> impl Fn() -> SystemTime + Send + Sync + 'static {
    let at = Arc::clone(at);
    move || *at.lock().unwrap()
}

fn listen() -> (impl Fn() + Send + 'static, mpsc::Receiver<()>) {
    let (send, receive) = mpsc::channel();
    (
        move || {
            if send.send(()).is_err() { /* observer closed */ }
        },
        receive,
    )
}

fn snapshot(store: &DiagnosisStore) -> DiagnosisSnapshot {
    store.snapshot().unwrap()
}

fn settled(store: &DiagnosisStore, changes: &mpsc::Receiver<()>) -> DiagnosisSnapshot {
    changes
        .recv_timeout(WAIT)
        .expect("writer did not publish its result");
    snapshot(store)
}

fn sample(at: SystemTime, value: f64) -> SpikeSummary {
    SpikeSummary::new(
        SpikeReading {
            first_at: at,
            measurement: SpikeMeasurement::Measured(SpikeValue::CpuPercent(value)),
            sustained_seconds: 30,
        },
        &[
            (
                Path::new("/private-parent/편집기\n둘.app"),
                SpikeValue::CpuPercent(32.25),
            ),
            (
                Path::new(OsStr::from_bytes(b"/conversion-failure-parent/\xff.app")),
                SpikeValue::CpuPercent(7.0),
            ),
            (
                Path::new("/private-parent/Browser.app"),
                SpikeValue::CpuPercent(5.0),
            ),
            (
                Path::new("/private-parent/NotTopThree.app"),
                SpikeValue::CpuPercent(1.0),
            ),
        ],
    )
    .unwrap()
}

fn assert_error(state: DiagnosisSnapshot, kind: Option<io::ErrorKind>) {
    assert!(
        state.recording.is_none(),
        "failed writes must stop recording"
    );
    let StoreStatus::Failed(error) = state.status else {
        panic!(
            "failed disk operation must not report completion: {:?}",
            state.status
        );
    };
    if let Some(kind) = kind {
        assert_eq!(error.kind(), kind);
    }
}

#[test]
fn diagnosis_private_store() {
    let sandbox = Sandbox::new();
    let base = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let now = Arc::new(Mutex::new(base));
    let directory = &sandbox.0;
    let spikes = directory.join(SPIKES);
    let settings = directory.join(SETTINGS);
    let interval = directory.join("interval-ms");
    fs::write(&interval, b"300\n").unwrap();
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    let initial = snapshot(&store);
    assert_eq!(initial.preferences, DiagnosisPreferences::default());
    assert!(initial.recording.is_none());
    assert!(
        !settings.exists() && !spikes.exists(),
        "default launch only reads"
    );

    let prefs = DiagnosisPreferences {
        show_menu: true,
        menu_metric: MenuMetric::Memory,
        notify: false,
        record_spikes: true,
    };
    store.set_preferences(prefs).unwrap();
    let enabled = settled(&store, &changes);
    assert_eq!(
        enabled.preferences, prefs,
        "explicit opt-in and menu preference must be applied"
    );
    assert!(!spikes.exists(), "consent alone is not a spike");
    let token = enabled.recording.expect("enabled recording consent");
    assert!(
        !store
            .append(&token, sample(base - Duration::from_secs(1), 91.0))
            .unwrap()
    );
    assert!(
        !store
            .append(&token, sample(base + Duration::from_secs(1), 91.0))
            .unwrap()
    );
    assert!(store.append(&token, sample(base, 90.125)).unwrap());
    let written = settled(&store, &changes);
    assert!(matches!(written.status, StoreStatus::Ready));
    let original_bytes = fs::read(&spikes).unwrap();
    for file in [&settings, &spikes] {
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    for forbidden in ["private-parent", "conversion-failure-parent", "NotTopThree"] {
        assert!(
            !original_bytes
                .windows(forbidden.len())
                .any(|chunk| chunk == forbidden.as_bytes())
        );
    }
    assert!(
        !fs::read(&settings)
            .unwrap()
            .windows(NAME.len())
            .any(|chunk| chunk == NAME.as_bytes())
    );
    store.shutdown().unwrap();

    *now.lock().unwrap() = base + DAY - Duration::from_secs(1);
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    let loaded = snapshot(&store);
    assert_eq!(loaded.preferences, prefs);
    assert_eq!(loaded.summaries.len(), 1, "expires at 24h, not earlier");
    assert_eq!(
        loaded.summaries[0].reading(),
        &SpikeReading {
            first_at: base,
            measurement: SpikeMeasurement::Measured(SpikeValue::CpuPercent(90.125)),
            sustained_seconds: 30,
        }
    );
    assert_eq!(
        loaded.summaries[0].leaders(),
        [
            SpikeLeader {
                name: NAME.to_owned(),
                value: SpikeValue::CpuPercent(32.25),
            },
            SpikeLeader {
                name: "Browser".to_owned(),
                value: SpikeValue::CpuPercent(5.0),
            },
        ]
    );
    *now.lock().unwrap() = base + DAY;
    assert!(
        snapshot(&store).summaries.is_empty(),
        "do not show expired summaries before cleanup"
    );
    store.refresh().unwrap();
    assert!(settled(&store, &changes).summaries.is_empty());
    assert!(!spikes.exists(), "wake cleans up at the exact expiry");
    store.shutdown().unwrap();

    automatic_expiry(directory, &original_bytes, base);
    edge::invalid_files(directory, &now, &original_bytes, base);
    edge::delete_and_fail(directory, &now, (&original_bytes, prefs, base));
    assert_eq!(fs::read(&interval).unwrap(), b"300\n");
    edge::memory_values(base);
}

fn automatic_expiry(directory: &Path, bytes: &[u8], base: SystemTime) {
    let spikes = directory.join(SPIKES);
    let (notify, changes) = listen();
    fs::write(&spikes, bytes).unwrap();
    let start = Mutex::new(None::<Instant>);
    let clock = move || {
        let mut start = start.lock().unwrap();
        let elapsed = match *start {
            Some(time) => time.elapsed(),
            None => {
                *start = Some(Instant::now());
                Duration::ZERO
            }
        };
        base + DAY - Duration::from_millis(250) + elapsed
    };
    let store = DiagnosisStore::start(directory, clock, notify).unwrap();
    assert!(settled(&store, &changes).summaries.is_empty());
    assert!(
        !spikes.exists(),
        "writer expires without a read, write or wake request"
    );
    store.shutdown().unwrap();
}
