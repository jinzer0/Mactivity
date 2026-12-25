use super::*;

#[test]
fn diagnosis_preference_failure_expiry() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let base = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let now = Arc::new(Mutex::new(base));
    let (notify, changes) = listen();
    let prefs = DiagnosisPreferences {
        notify: true,
        record_spikes: true,
        ..Default::default()
    };
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    store.set_preferences(prefs).unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    assert!(store.append(&token, sample(base, 90.0)).unwrap());
    assert_eq!(settled(&store, &changes).summaries.len(), 1);
    store.shutdown().unwrap();

    let (notify, changes) = listen();
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut disk = Disk::new(directory);
    disk.probe = Some(WriteProbe {
        entered,
        release: resume,
    });
    let store = DiagnosisStore::start_inner(disk, clock(&now), notify).unwrap();
    let token = snapshot(&store).recording.unwrap();
    let later = base + Duration::from_secs(1);
    *now.lock().unwrap() = later;
    assert!(store.append(&token, sample(later, 91.0)).unwrap());
    started
        .recv_timeout(WAIT)
        .expect("first write reached disk");
    assert!(store.append(&token, sample(later, 92.0)).unwrap());
    let fault = directory.join(".diagnosis-v1.tmp");
    fs::create_dir(&fault).unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            notify: false,
            ..prefs
        })
        .unwrap();
    release.send(()).unwrap();
    settled(&store, &changes);
    let failed = settled(&store, &changes);
    assert!(failed.recording.is_none(), "old recording must be disarmed");
    assert!(!store.append(&token, sample(later, 93.0)).unwrap());
    let disk = Disk::new(directory);
    let spikes = directory.join(SPIKES);
    assert_eq!(
        disk.load_summaries(later).unwrap(),
        [sample(later, 91.0), sample(base, 90.0)],
        "the queued write must not reach disk after the failed preference write"
    );

    fs::remove_dir(fault).unwrap();
    *now.lock().unwrap() = later + DAY;
    assert!(
        store.shutdown().is_err(),
        "expiry must not clear a save failure"
    );
    assert!(
        !spikes.exists(),
        "the writer must physically expire committed summaries despite the settings failure"
    );
    assert!(
        disk.load_settings().unwrap().notify,
        "the off write was not retried"
    );

    expiry_retry(directory, &now, base);
}

fn expiry_retry(directory: &Path, now: &Arc<Mutex<SystemTime>>, base: SystemTime) {
    *now.lock().unwrap() = base;
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(now), notify).unwrap();
    let token = snapshot(&store).recording.unwrap();
    let later = base + Duration::from_secs(1);
    for at in [base, later] {
        *now.lock().unwrap() = at;
        assert!(store.append(&token, sample(at, 91.0)).unwrap());
        settled(&store, &changes);
    }
    let spikes = directory.join(SPIKES);
    let expiry_fault = directory.join(".spikes-v1.tmp");
    let stored = fs::read(&spikes).unwrap();
    fs::create_dir(&expiry_fault).unwrap();
    *now.lock().unwrap() = base + DAY;
    store.refresh().unwrap();
    let failed_expiry = settled(&store, &changes);
    assert_eq!(failed_expiry.summaries, [sample(later, 91.0)]);
    assert_error(failed_expiry, None);
    assert_eq!(fs::read(&spikes).unwrap(), stored);
    assert_eq!(
        changes.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout),
        "an overdue disk expiry must not retry in a tight loop"
    );
    fs::remove_dir(expiry_fault).unwrap();
    store.refresh().unwrap();
    assert_eq!(settled(&store, &changes).summaries, [sample(later, 91.0)]);
    assert_eq!(
        Disk::new(directory).load_summaries(later).unwrap(),
        [sample(later, 91.0)],
        "retry must physically remove only the expired record"
    );
    assert!(
        store.shutdown().is_err(),
        "expiry recovery does not rearm recording"
    );

    // A settings error can survive a successful physical erase. The expiry
    // worker must not replace that file with any still-young rows it tracked.
    *now.lock().unwrap() = later;
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(now), notify).unwrap();
    let token = snapshot(&store).recording.unwrap();
    let newest = later + Duration::from_secs(1);
    *now.lock().unwrap() = newest;
    assert!(store.append(&token, sample(newest, 92.0)).unwrap());
    assert_eq!(settled(&store, &changes).summaries.len(), 2);
    let settings_fault = directory.join(".diagnosis-v1.tmp");
    fs::create_dir(&settings_fault).unwrap();
    store.clear().unwrap();
    assert_error(settled(&store, &changes), None);
    assert!(!spikes.exists(), "the erase itself reached disk");
    fs::remove_dir(settings_fault).unwrap();
    *now.lock().unwrap() = later + DAY;
    assert!(store.shutdown().is_err());
    assert!(!spikes.exists(), "expiry must not recreate deleted records");
}
