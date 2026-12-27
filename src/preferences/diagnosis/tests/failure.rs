use super::*;

mod opt_in;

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

#[test]
fn diagnosis_menu_save_after_expiry_failure_preserves_consent_and_retained_row_on_restart() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let base = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let later = base + Duration::from_secs(3600);
    let now = Arc::new(Mutex::new(base));
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..Default::default()
        })
        .unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    for (at, value) in [(base, 90.0), (later, 91.0)] {
        *now.lock().unwrap() = at;
        assert!(store.append(&token, sample(at, value)).unwrap());
        settled(&store, &changes);
    }

    let spikes = directory.join(SPIKES);
    let before_expiry = fs::read(&spikes).unwrap();
    let fault = directory.join(".spikes-v1.tmp");
    fs::create_dir(&fault).unwrap();
    *now.lock().unwrap() = base + DAY;
    store.refresh().unwrap();
    assert_error(settled(&store, &changes), None);
    assert_eq!(fs::read(&spikes).unwrap(), before_expiry);

    fs::remove_dir(fault).unwrap();
    store.refresh().unwrap();
    let retried = settled(&store, &changes);
    let retained = [sample(later, 91.0)];
    assert_eq!(retried.summaries, retained);
    assert!(retried.recording.is_none());
    assert!(retried.preferences.record_spikes);

    store
        .set_preferences(DiagnosisPreferences {
            show_menu: true,
            menu_metric: MenuMetric::Memory,
            ..retried.preferences
        })
        .unwrap();
    settled(&store, &changes);
    // Reading at the earlier time cannot prune the expired fixture row.
    assert_eq!(
        Disk::new(directory).load_summaries(later).unwrap(),
        retained
    );
    assert!(
        store.shutdown().is_err(),
        "expiry failure is still reported"
    );

    let reopened = DiagnosisStore::start(directory, clock(&now), || {}).unwrap();
    let state = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert_eq!(
        (state.preferences.show_menu, state.preferences.menu_metric),
        (true, MenuMetric::Memory),
        "both menu changes must have reached disk"
    );
    assert_eq!(
        (state.preferences.record_spikes, state.summaries.as_slice()),
        (true, retained.as_slice()),
        "saving menu settings must not revoke consent or erase the unexpired row on restart"
    );
}

#[test]
fn recovery14_settled_menu_failure() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let base = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let now = Arc::new(Mutex::new(base));
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    let prefs = DiagnosisPreferences {
        notify: true,
        record_spikes: true,
        ..Default::default()
    };
    store.set_preferences(prefs).unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    let disk = Disk::new(directory);
    assert_eq!(disk.load_settings().unwrap(), prefs);
    let first = sample(base, 90.0);
    assert!(store.append(&token, first.clone()).unwrap());
    settled(&store, &changes);
    assert_eq!(
        disk.load_summaries(base).unwrap().as_slice(),
        std::slice::from_ref(&first)
    );

    let fault = directory.join(".diagnosis-v1.tmp");
    fs::create_dir(&fault).unwrap();
    let show_menu = DiagnosisPreferences {
        show_menu: true,
        ..prefs
    };
    store.set_preferences(show_menu).unwrap();
    let failed = settled(&store, &changes);
    assert!(failed.menu_save_failed);
    assert!(!failed.notify_save_failed);
    assert_eq!(disk.load_settings().unwrap(), prefs);
    assert!(
        failed.recording.is_some(),
        "settled menu failure must not stop recording"
    );

    fs::remove_dir(fault).unwrap();
    let memory_menu = DiagnosisPreferences {
        menu_metric: MenuMetric::Memory,
        ..show_menu
    };
    store.set_preferences(memory_menu).unwrap();
    let retried = settled(&store, &changes);
    assert_eq!(disk.load_settings().unwrap(), memory_menu);
    assert!(!retried.menu_save_failed);
    assert!(matches!(retried.status, StoreStatus::Ready));

    let later = base + Duration::from_secs(1);
    *now.lock().unwrap() = later;
    let second = sample(later, 91.0);
    assert!(store.append(&token, second.clone()).unwrap());
    settled(&store, &changes);
    assert_eq!(disk.load_summaries(later).unwrap(), [second, first]);
    store.shutdown().unwrap();
}
