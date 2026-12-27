use super::*;

mod reconsent;
mod unreadable;

const BASE: SystemTime = UNIX_EPOCH;

fn seed(directory: &Path, times: &[SystemTime]) {
    let now = Arc::new(Mutex::new(BASE));
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..Default::default()
        })
        .unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    for &at in times {
        *now.lock().unwrap() = at;
        assert!(store.append(&token, sample(at, 90.0)).unwrap());
    }
    store.shutdown().unwrap();
}

#[test]
fn replaced_directory_cannot_receive_old_history_after_opt_out() {
    let sandbox = Sandbox::new();
    let directory = sandbox.0.join("preferences");
    let moved = sandbox.0.join("moved");
    seed(&directory, &[BASE]);
    let old = DiagnosisStore::start(&directory, || BASE, || {}).unwrap();
    let token = snapshot(&old).recording.unwrap();
    fs::rename(&directory, &moved).unwrap();
    fs::create_dir(&directory).unwrap();
    for name in [SETTINGS, SPIKES] {
        fs::copy(moved.join(name), directory.join(name)).unwrap();
    }
    let (notify, changes) = listen();
    let owner = DiagnosisStore::start(&directory, || BASE, notify).unwrap();
    assert_eq!(snapshot(&owner).summaries, [sample(BASE, 90.0)]);
    owner
        .set_preferences(DiagnosisPreferences::default())
        .unwrap();
    assert!(matches!(
        settled(&owner, &changes).status,
        StoreStatus::Ready
    ));
    let spikes = directory.join(SPIKES);
    assert!(!spikes.try_exists().unwrap());
    let staging = directory.join(".spikes-v1.tmp");
    fs::write(&staging, b"owner").unwrap();

    assert!(old.append(&token, sample(BASE, 92.0)).unwrap());
    let result = old.shutdown();
    assert!(!spikes.try_exists().unwrap(), "opted-out history returned");
    assert_eq!(fs::read(staging).unwrap(), b"owner");
    assert_eq!(
        Disk::new(&moved).load_summaries(BASE).unwrap(),
        [sample(BASE, 90.0)]
    );
    assert!(result.is_err());
    owner.shutdown().unwrap();
}

#[test]
fn stale_clear_preserves_both_directories_and_new_owner_staging() {
    let sandbox = Sandbox::new();
    let directory = sandbox.0.join("preferences");
    let moved = sandbox.0.join("moved");
    seed(&directory, &[BASE]);
    let old = DiagnosisStore::start(&directory, || BASE, || {}).unwrap();
    fs::rename(&directory, &moved).unwrap();
    seed(&directory, &[BASE, BASE]);
    let owner = DiagnosisStore::start(&directory, || BASE, || {}).unwrap();
    let staging = directory.join(".diagnosis-v1.tmp");
    fs::write(&staging, b"owner").unwrap();
    let settings = fs::read(directory.join(SETTINGS)).unwrap();
    let spikes = fs::read(directory.join(SPIKES)).unwrap();
    let original = fs::read(moved.join(SPIKES)).unwrap();

    old.clear().unwrap();
    let result = old.shutdown();
    assert_eq!(fs::read(directory.join(SPIKES)).unwrap(), spikes);
    assert_eq!(fs::read(directory.join(SETTINGS)).unwrap(), settings);
    assert_eq!(fs::read(staging).unwrap(), b"owner");
    assert_eq!(fs::read(moved.join(SPIKES)).unwrap(), original);
    assert!(result.is_err());
    owner.shutdown().unwrap();
}

#[test]
fn wake_after_read_permission_recovery_expires_only_due_rows() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let later = BASE + Duration::from_secs(3600);
    seed(directory, &[BASE, later]);
    let spikes = directory.join(SPIKES);
    let saved = fs::metadata(&spikes).unwrap().permissions();
    fs::set_permissions(&spikes, fs::Permissions::from_mode(0o200)).unwrap();
    let now = Arc::new(Mutex::new(later));
    let store = DiagnosisStore::start(directory, clock(&now), || {}).unwrap();
    assert_error(snapshot(&store), Some(io::ErrorKind::PermissionDenied));

    fs::set_permissions(&spikes, saved).unwrap();
    *now.lock().unwrap() = BASE + DAY;
    store.refresh().unwrap();
    assert!(store.shutdown().is_err(), "cleanup must not rearm consent");
    // Inspect at the earlier time so this read cannot prune either row.
    let retained = Disk::new(directory).load_summaries(later).unwrap();
    assert_eq!(retained.len(), 1, "expired history survived wake");
    assert_eq!(retained, [sample(later, 90.0)]);
}

#[test]
fn recovery9_expiry_write_after_read() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let young = BASE + Duration::from_secs(1);
    seed(directory, &[BASE]);
    let spikes = directory.join(SPIKES);
    let saved = fs::metadata(&spikes).unwrap().permissions();
    fs::set_permissions(&spikes, fs::Permissions::from_mode(0o200)).unwrap();
    let now = Arc::new(Mutex::new(young));
    let (notify, changes) = listen();
    let started = DiagnosisStore::start(directory, clock(&now), notify);
    fs::set_permissions(&spikes, saved).unwrap();
    let store = started.unwrap();
    let initial = snapshot(&store);
    assert!(initial.settings_loaded && initial.preferences.record_spikes);
    assert!(matches!(
        initial.status,
        StoreStatus::Failed(StoreFailure::Access(error))
            if error.kind() == io::ErrorKind::PermissionDenied
    ));

    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o500)).unwrap();
    *now.lock().unwrap() = BASE + DAY;
    let submitted = store.refresh();
    let completion = changes.recv_timeout(WAIT);
    let failed = store.snapshot();
    // Read at the earlier time to verify the denied deletion without pruning.
    let retained = Disk::new(directory).load_summaries(young);
    fs::set_permissions(directory, permissions).unwrap();
    let _shutdown_result = store.shutdown();

    submitted.unwrap();
    completion.expect("writer did not report the denied expiry cleanup");
    assert_eq!(retained.unwrap(), [sample(BASE, 90.0)]);
    let failed = failed.unwrap();
    assert!(failed.summaries.is_empty());
    let status = failed.status.clone();
    assert_error(failed, Some(io::ErrorKind::PermissionDenied));
    assert!(
        matches!(status, StoreStatus::Failed(StoreFailure::Write(_))),
        "cleanup must not be reported as read failure"
    );
}

#[test]
fn recovery3_restart_during_expiry_preserves_committed_consent() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let later = BASE + Duration::from_secs(3600);
    seed(directory, &[BASE, later]);

    let now = Arc::new(Mutex::new(later));
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    assert_eq!(
        snapshot(&store).summaries,
        [sample(later, 90.0), sample(BASE, 90.0)]
    );
    let fault = directory.join(".spikes-v1.tmp");
    fs::create_dir(&fault).unwrap();
    *now.lock().unwrap() = BASE + DAY;
    store.refresh().unwrap();
    let expired = settled(&store, &changes);
    let retained = [sample(later, 90.0)];
    assert_eq!(expired.summaries, retained);
    assert_error(expired, None);
    assert!(store.shutdown().is_err());

    let (notify, changes) = listen();
    let restarted = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    let blocked = snapshot(&restarted);
    let preferences = blocked.preferences;
    assert_error(blocked, None);
    fs::remove_dir(fault).unwrap();
    restarted
        .set_preferences(DiagnosisPreferences {
            show_menu: true,
            menu_metric: MenuMetric::Memory,
            ..preferences
        })
        .unwrap();
    let saved = settled(&restarted, &changes);
    assert!(
        saved.recording.is_none(),
        "saving the menu must not rearm recording in the failed session"
    );
    assert!(restarted.shutdown().is_err());

    let reopened = DiagnosisStore::start(directory, clock(&now), || {}).unwrap();
    let state = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert_eq!(
        (state.preferences.show_menu, state.preferences.menu_metric),
        (true, MenuMetric::Memory)
    );
    assert_eq!(
        (state.preferences.record_spikes, state.summaries.as_slice()),
        (true, retained.as_slice()),
        "saving the menu after a blocked restart must preserve committed consent and the unexpired row"
    );
}

#[test]
fn recovery3_clear_after_failed_read_never_resets_consent() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    seed(directory, &[BASE]);
    let settings = directory.join(SETTINGS);
    let original = fs::read(&settings).unwrap();
    let permissions = fs::metadata(&settings).unwrap().permissions();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o200)).unwrap();
    let (notify, changes) = listen();
    let opened = DiagnosisStore::start(directory, || BASE, notify);
    fs::set_permissions(&settings, permissions).unwrap();
    let store = opened.unwrap();
    assert_error(snapshot(&store), Some(io::ErrorKind::PermissionDenied));

    let cleared = match store.clear() {
        Ok(()) => {
            let result = settled(&store, &changes);
            assert!(result.recording.is_none());
            matches!(result.status, StoreStatus::Ready)
        }
        Err(_) => false,
    };
    let shutdown = store.shutdown();
    assert_eq!(
        fs::read(&settings).unwrap(),
        original,
        "clearing summaries after a failed read must not overwrite recording consent"
    );
    if !cleared {
        assert!(shutdown.is_err());
    }
    let reopened = DiagnosisStore::start(directory, || BASE, || {}).unwrap();
    let state = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert!(state.preferences.record_spikes);
    if cleared {
        assert!(state.summaries.is_empty());
    } else {
        assert_eq!(state.summaries, [sample(BASE, 90.0)]);
    }
}

#[test]
fn recovery8_off_after_permission_recovery() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let now = BASE + Duration::from_secs(1);
    let retained = [sample(BASE, 90.0)];
    seed(directory, &[BASE]);
    let disk = Disk::new(directory);
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, move || now, notify).unwrap();
    let initial = snapshot(&store);
    assert!(initial.preferences.record_spikes);
    assert!(initial.recording.is_some());
    assert_eq!(initial.summaries, retained);

    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o500)).unwrap();
    let submitted = store.set_preferences(DiagnosisPreferences {
        record_spikes: false,
        ..initial.preferences
    });
    let immediate = store.snapshot();
    let completion = changes.recv_timeout(WAIT);
    let denied = store.snapshot();
    let denied_settings = disk.load_settings();
    let denied_rows = disk.load_summaries(now);
    fs::set_permissions(directory, permissions).unwrap();

    submitted.unwrap();
    let immediate = immediate.unwrap();
    assert!(!immediate.preferences.record_spikes);
    assert!(immediate.recording.is_none());
    assert!(immediate.summaries.is_empty());
    completion.expect("writer did not report the denied opt-out");
    assert_error(denied.unwrap(), Some(io::ErrorKind::PermissionDenied));
    assert_eq!(denied_settings.unwrap(), initial.preferences);
    assert_eq!(denied_rows.unwrap(), retained);

    // Shutdown may report the original denial; the disk outcome is what matters.
    let _shutdown_result = store.shutdown();
    let saved = disk.load_settings().unwrap();
    let spikes = directory.join(SPIKES);
    let summaries_survived_shutdown = spikes.try_exists().unwrap();
    let reopened = DiagnosisStore::start(directory, move || now, || {}).unwrap();
    let restarted = snapshot(&reopened);
    reopened.shutdown().unwrap();

    assert!(!saved.record_spikes, "recovered shutdown must persist off");
    assert!(!restarted.preferences.record_spikes);
    assert!(restarted.recording.is_none());
    assert!(restarted.summaries.is_empty());
    assert!(!summaries_survived_shutdown);
    assert!(!spikes.try_exists().unwrap());
}
