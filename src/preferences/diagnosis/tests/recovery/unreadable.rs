use super::*;

#[test]
fn recovery3_unreadable_preferences_are_not_overwritten_by_menu() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let committed = DiagnosisPreferences {
        menu_metric: MenuMetric::Memory,
        notify: true,
        record_spikes: true,
        ..Default::default()
    };
    let row = sample(now, 90.0);
    let (notify, changes) = listen();
    let owner = DiagnosisStore::start(directory, move || now, notify).unwrap();
    owner.set_preferences(committed).unwrap();
    let token = settled(&owner, &changes).recording.unwrap();
    assert!(owner.append(&token, row.clone()).unwrap());
    owner.shutdown().unwrap();

    let settings = directory.join(SETTINGS);
    let permissions = fs::metadata(&settings).unwrap().permissions();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o200)).unwrap();
    let (notify, changes) = listen();
    let started = DiagnosisStore::start(directory, move || now, notify);
    fs::set_permissions(&settings, permissions).unwrap();
    let store = started.unwrap();
    let failed = snapshot(&store);
    assert!(
        !failed.preferences.notify,
        "failed startup must not enable alerts"
    );
    let requested = DiagnosisPreferences {
        show_menu: !failed.preferences.show_menu,
        ..failed.preferences
    };
    assert_error(failed, Some(io::ErrorKind::PermissionDenied));

    let submitted = store.set_preferences(requested);
    let after_edit = match &submitted {
        Ok(()) => settled(&store, &changes),
        Err(_) => snapshot(&store),
    };
    let shutdown = store.shutdown();
    assert!(
        after_edit.recording.is_none() && !after_edit.preferences.notify,
        "menu edit must not reactivate recording or notifications in the failed session"
    );

    let reopened = DiagnosisStore::start(directory, move || now, || {}).unwrap();
    let restored = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert_eq!(
        (
            restored.preferences.record_spikes,
            restored.preferences.notify,
            restored.summaries.as_slice()
        ),
        (true, true, std::slice::from_ref(&row)),
        "menu edit must preserve committed recording, notifications, and history after reopen \
         (submit: {submitted:?}, shutdown: {shutdown:?})"
    );
    let expected_menu = if submitted.is_err() || after_edit.menu_save_failed {
        committed.show_menu
    } else {
        requested.show_menu
    };
    assert_eq!(
        (
            restored.preferences.show_menu,
            restored.preferences.menu_metric
        ),
        (expected_menu, committed.menu_metric),
        "reject the menu edit explicitly or persist only the requested visibility change"
    );
}

#[test]
fn recovery6_expiry_without_consent_read() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let later = BASE + Duration::from_secs(3600);
    let expiry = BASE + DAY;
    seed(directory, &[BASE, later]);
    let settings = directory.join(SETTINGS);
    let committed = fs::read(&settings).unwrap();
    let permissions = fs::metadata(&settings).unwrap().permissions();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o200)).unwrap();
    let now = Arc::new(Mutex::new(expiry - Duration::from_secs(1)));
    let started = DiagnosisStore::start(directory, clock(&now), || {});
    fs::set_permissions(&settings, permissions).unwrap();
    let store = started.unwrap();

    let assert_blocked = |state: DiagnosisSnapshot| {
        assert!(!state.settings_loaded);
        assert!(
            state.summaries.is_empty(),
            "retention must not expose summaries without readable consent at startup"
        );
        assert_error(state, Some(io::ErrorKind::PermissionDenied));
    };
    assert_blocked(snapshot(&store));
    let disk = Disk::new(directory);
    assert_eq!(
        disk.load_summaries(later).unwrap(),
        [sample(later, 90.0), sample(BASE, 90.0)],
        "both summaries must still be on disk before expiry"
    );

    *now.lock().unwrap() = expiry;
    store.refresh().unwrap();
    // Observe the same snapshot projection after the worker drains, even if
    // the bug prevents an expiry notification.
    let mailbox = Arc::clone(&store.mailbox);
    assert_eq!(
        store.shutdown().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_blocked(mailbox.lock().unwrap().snapshot(expiry));
    assert_eq!(fs::read(&settings).unwrap(), committed, "consent changed");
    // Both rows were valid at `later`, so the reader cannot prune the expired one.
    assert_eq!(
        disk.load_summaries(later).unwrap(),
        [sample(later, 90.0)],
        "refresh must remove only the summary that reached 24 hours"
    );
}

#[test]
fn recovery11_off_erase_after_wake() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    seed(directory, &[BASE]);
    let disk = Disk::new(directory);
    let committed = DiagnosisPreferences {
        show_menu: true,
        menu_metric: MenuMetric::Memory,
        notify: true,
        record_spikes: false,
    };
    // Simulate interruption after saving OFF but before deleting the summary.
    assert!(disk.apply_settings(committed, false).is_ok());
    assert_eq!(disk.load_summaries(BASE).unwrap(), [sample(BASE, 90.0)]);
    let spikes = directory.join(SPIKES);

    let now = Arc::new(Mutex::new(BASE + Duration::from_secs(1)));
    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o500)).unwrap();
    let started = DiagnosisStore::start(directory, clock(&now), || {})
        .and_then(|store| Ok((store.snapshot()?, store)));
    fs::set_permissions(directory, permissions).unwrap();
    let (initial, store) = started.unwrap();
    assert!(initial.settings_loaded);
    assert_eq!(initial.preferences, committed);
    assert!(initial.summaries.is_empty());
    assert_error(initial, Some(io::ErrorKind::PermissionDenied));

    *now.lock().unwrap() = BASE + DAY + Duration::from_secs(1);
    store.refresh().unwrap();
    if let Err(error) = store.shutdown() {
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    // Reopening can itself erase the file, so inspect it before starting again.
    assert!(
        !spikes.try_exists().unwrap(),
        "committed off must retry erasure after wake"
    );
    assert_eq!(disk.load_settings().unwrap(), committed);

    let reopened = DiagnosisStore::start(directory, clock(&now), || {}).unwrap();
    let restored = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert_eq!(restored.preferences, committed);
    assert!(restored.recording.is_none());
    assert!(restored.summaries.is_empty());
}

#[test]
fn recovery16_committed_off_shutdown() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    seed(directory, &[BASE]);
    let disk = Disk::new(directory);
    let committed = DiagnosisPreferences {
        show_menu: true,
        menu_metric: MenuMetric::Memory,
        notify: true,
        record_spikes: false,
    };
    assert!(disk.apply_settings(committed, false).is_ok());
    assert!(!disk.directory().record_opt_out_pending().unwrap());
    assert_eq!(disk.load_summaries(BASE).unwrap(), [sample(BASE, 90.0)]);
    let spikes = directory.join(SPIKES);

    let now = Arc::new(Mutex::new(BASE + Duration::from_secs(1)));
    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o500)).unwrap();
    let started = DiagnosisStore::start(directory, clock(&now), || {})
        .and_then(|store| Ok((store.snapshot()?, store)));
    fs::set_permissions(directory, permissions).unwrap();
    let (initial, store) = started.unwrap();
    assert!(initial.settings_loaded);
    assert_eq!(initial.preferences, committed);
    assert!(initial.summaries.is_empty());
    assert_error(initial, Some(io::ErrorKind::PermissionDenied));
    assert!(spikes.try_exists().unwrap(), "file missing before shutdown");

    assert_eq!(
        store.shutdown().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(
        !spikes.try_exists().unwrap(),
        "shutdown must erase summaries for committed OFF"
    );
    assert_eq!(disk.load_settings().unwrap(), committed);
}

#[test]
fn recovery12_live_off_after_wake() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let now = BASE + Duration::from_secs(1);
    let enabled = DiagnosisPreferences {
        show_menu: true,
        menu_metric: MenuMetric::Memory,
        notify: true,
        record_spikes: true,
    };
    let disabled = DiagnosisPreferences {
        record_spikes: false,
        ..enabled
    };
    let row = sample(now, 90.0);
    let disk = Disk::new(directory);
    let (notify, changes) = listen();
    let mut store = DiagnosisStore::start(directory, move || now, notify).unwrap();
    store.set_preferences(enabled).unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    assert!(store.append(&token, row.clone()).unwrap());
    assert_eq!(
        settled(&store, &changes).summaries.as_slice(),
        std::slice::from_ref(&row)
    );

    let permissions = fs::metadata(directory).unwrap().permissions();
    fs::set_permissions(directory, fs::Permissions::from_mode(0o500)).unwrap();
    let submitted = store.set_preferences(disabled);
    let completion = changes.recv_timeout(WAIT);
    let denied = store.snapshot();
    let denied_settings = disk.load_settings();
    let denied_rows = disk.load_summaries(now);
    fs::set_permissions(directory, permissions).unwrap();

    submitted.unwrap();
    completion.expect("writer did not publish the denied opt-out");
    let denied = denied.unwrap();
    assert_eq!(denied.preferences, disabled);
    assert!(denied.summaries.is_empty());
    assert!(denied.recording_restart_risk);
    assert_error(denied, Some(io::ErrorKind::PermissionDenied));
    assert!(!store.append(&token, sample(now, 91.0)).unwrap());
    assert_eq!(denied_settings.unwrap(), enabled);
    assert_eq!(denied_rows.unwrap(), [row]);

    store.refresh().unwrap();
    // Drain the wake work without the ordinary shutdown opt-out retry.
    store.mailbox.close(Close::Drain);
    let drained = store.worker.take().unwrap().join().unwrap();
    drop(store);

    assert_eq!(
        disk.load_settings().unwrap(),
        disabled,
        "wake must persist the denied opt-out (worker result: {drained:?})"
    );
    assert!(!directory.join(SPIKES).try_exists().unwrap());

    let reopened = DiagnosisStore::start(directory, move || now, || {}).unwrap();
    let restarted = snapshot(&reopened);
    assert_eq!(restarted.preferences, disabled);
    assert!(restarted.recording.is_none());
    assert!(restarted.summaries.is_empty());
    reopened.shutdown().unwrap();
}
