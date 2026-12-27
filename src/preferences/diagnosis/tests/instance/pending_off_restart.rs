use super::*;

const PENDING_OFF_PEER: &str = "MACTIVITY_TEST_PENDING_OFF_PEER_DIRECTORY";
const EXIT_AFTER_OPT_OUT: i32 = 37;
const ENABLED: DiagnosisPreferences = DiagnosisPreferences {
    show_menu: true,
    menu_metric: MenuMetric::Memory,
    notify: true,
    record_spikes: true,
};
const DISABLED: DiagnosisPreferences = DiagnosisPreferences {
    record_spikes: false,
    ..ENABLED
};

#[test]
fn recovery11_pending_off_restart() {
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    if let Some(directory) = env::var_os(PENDING_OFF_PEER) {
        exit_with_pending_opt_out(&PathBuf::from(directory), now);
    }

    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, move || now, notify).unwrap();
    store.set_preferences(ENABLED).unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    assert!(store.append(&token, sample(now, 90.0)).unwrap());
    settled(&store, &changes);
    store.shutdown().unwrap();

    // Re-enter only this libtest case, never the desktop entry point.
    let mut peer = Command::new(env::current_exe().unwrap())
        .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
        .current_dir(directory)
        .env(PENDING_OFF_PEER, directory)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + WAIT * 2;
    let status = loop {
        match peer.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                thread::park_timeout(Duration::from_millis(10))
            }
            outcome => {
                let cleanup = peer.kill().and_then(|()| peer.wait());
                panic!("peer exit wait failed: {outcome:?}; cleanup: {cleanup:?}");
            }
        }
    };
    assert_eq!(
        status.code(),
        Some(EXIT_AFTER_OPT_OUT),
        "peer must exit after accepting OFF with a write still blocked"
    );

    let reopened = DiagnosisStore::start(directory, move || now, || {}).unwrap();
    let state = snapshot(&reopened);
    assert_eq!(
        (state.preferences.record_spikes, state.recording.is_some()),
        (false, false),
        "pending opt-out must survive abrupt exit"
    );
    assert!(state.summaries.is_empty(), "do not expose stale summaries");
    assert_eq!(
        state.preferences, DISABLED,
        "preserve the saved menu and notification settings"
    );
    reopened.shutdown().unwrap();
}

fn exit_with_pending_opt_out(directory: &Path, now: SystemTime) -> ! {
    assert_eq!(directory.parent(), Some(env::temp_dir().as_path()));
    assert_eq!(
        directory.canonicalize().unwrap(),
        env::current_dir().unwrap()
    );

    let (entered, started) = mpsc::channel();
    let (_hold, release) = mpsc::channel();
    let mut disk = Disk::new(directory);
    disk.probe = Some(WriteProbe { entered, release });
    let store = DiagnosisStore::start_inner(disk, move || now, || {}).unwrap();
    let initial = snapshot(&store);
    assert_eq!(initial.preferences, ENABLED);
    assert_eq!(initial.summaries, [sample(now, 90.0)]);
    let token = initial.recording.unwrap();
    assert!(store.append(&token, sample(now, 91.0)).unwrap());
    started
        .recv_timeout(WAIT)
        .expect("summary append did not reach the disk write probe");

    store.set_preferences(DISABLED).unwrap();
    let pending = snapshot(&store);
    assert!(!pending.preferences.record_spikes);
    assert!(pending.recording.is_none(), "OFF must disarm recording");
    assert!(
        pending.summaries.is_empty(),
        "OFF must hide saved summaries"
    );

    // Keep the append blocked and skip Drop, which would drain the queued OFF.
    std::process::exit(EXIT_AFTER_OPT_OUT);
}
