use super::*;

pub(super) fn invalid_files(
    directory: &Path,
    now: &Arc<Mutex<SystemTime>>,
    good: &[u8],
    base: SystemTime,
) {
    let spikes = directory.join(SPIKES);
    let staging = directory.join(".spikes-v1.tmp");
    *now.lock().unwrap() = base - Duration::from_secs(1);
    fs::write(&spikes, good).unwrap();
    fs::write(&staging, good).unwrap();
    let store = DiagnosisStore::start(directory, clock(now), || {}).unwrap();
    assert!(
        snapshot(&store).summaries.is_empty(),
        "restart prunes future UTC records"
    );
    assert!(!spikes.exists() && !staging.exists());
    store.shutdown().unwrap();
    *now.lock().unwrap() = base;
    let mut bad_length = good.to_vec();
    bad_length[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut bad_version = good.to_vec();
    bad_version[3] = u8::MAX;
    let mut bad_record = good.to_vec();
    bad_record[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
    let mut bad_name = good.to_vec();
    bad_name[40] = u8::MAX; // Header, record length, then 30 fixed record bytes.
    for bytes in [
        &bad_length,
        &bad_version,
        &bad_record,
        &bad_name,
        &good[..good.len() - 1],
    ] {
        fs::write(&spikes, bytes).unwrap();
        let store = DiagnosisStore::start(directory, clock(now), || {}).unwrap();
        let state = snapshot(&store);
        assert!(state.summaries.is_empty());
        assert_error(state, Some(io::ErrorKind::InvalidData));
        assert!(store.shutdown().is_err());
    }
}

pub(super) fn delete_and_fail(
    directory: &Path,
    now: &Arc<Mutex<SystemTime>>,
    (good, prefs, base): (&[u8], DiagnosisPreferences, SystemTime),
) {
    let spikes = directory.join(SPIKES);
    fs::write(&spikes, good).unwrap();
    let (notify, changes) = listen();
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut disk = Disk::new(directory);
    disk.probe = Some(WriteProbe {
        entered,
        release: resume,
    });
    let store = DiagnosisStore::start_inner(disk, clock(now), notify).unwrap();
    let token = snapshot(&store)
        .recording
        .expect("restored recording consent");
    assert!(store.append(&token, sample(base, 91.0)).unwrap());
    started.recv_timeout(WAIT).expect("real write not reached");
    assert!(store.append(&token, sample(base, 92.0)).unwrap());
    store.clear().unwrap();
    let waiting = snapshot(&store);
    assert!(waiting.summaries.is_empty() && waiting.recording.is_none());
    assert!(matches!(waiting.status, StoreStatus::Saving));
    assert!(!store.append(&token, sample(base, 93.0)).unwrap());
    release.send(()).unwrap();
    let cleared = settled(&store, &changes);
    assert!(matches!(cleared.status, StoreStatus::Ready));
    assert!(cleared.preferences.record_spikes && cleared.summaries.is_empty());
    assert!(!spikes.exists(), "ack follows actual erase");
    store.shutdown().unwrap();

    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(now), notify).unwrap();
    assert!(
        snapshot(&store).summaries.is_empty(),
        "late records must not reappear after restart"
    );
    assert!(!store.append(&token, sample(base, 94.0)).unwrap());
    fs::create_dir(&spikes).unwrap();
    let disabled = DiagnosisPreferences {
        record_spikes: false,
        ..prefs
    };
    store.set_preferences(disabled).unwrap();
    assert_error(settled(&store, &changes), None);
    assert!(store.shutdown().is_err());
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, clock(now), notify).unwrap();
    assert_eq!(
        snapshot(&store).preferences,
        disabled,
        "failed erase must not re-enable on restart"
    );
    fs::remove_dir(&spikes).unwrap();
    store.clear().unwrap();
    assert!(matches!(
        settled(&store, &changes).status,
        StoreStatus::Ready
    ));
    store.set_preferences(prefs).unwrap();
    let token = settled(&store, &changes)
        .recording
        .expect("explicitly enabled again");
    fs::create_dir(&spikes).unwrap();
    assert!(store.append(&token, sample(base, 95.0)).unwrap());
    let failed = settled(&store, &changes);
    assert!(
        failed.summaries.is_empty(),
        "do not publish an unsaved entry"
    );
    assert_error(failed, None);
    assert!(store.shutdown().is_err());
    fs::remove_dir(&spikes).unwrap();
    fs::write(directory.join(SETTINGS), b"malformed config").unwrap();
    let store = DiagnosisStore::start(directory, clock(now), || {}).unwrap();
    assert_eq!(
        snapshot(&store).preferences,
        DiagnosisPreferences::default()
    );
    assert_error(snapshot(&store), Some(io::ErrorKind::InvalidData));
    assert!(store.shutdown().is_err());
}

pub(super) fn memory_values(base: SystemTime) {
    let sandbox = Sandbox::new();
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(&sandbox.0, move || base, notify).unwrap();
    let notification_only = DiagnosisPreferences {
        notify: true,
        menu_metric: MenuMetric::Power,
        ..DiagnosisPreferences::default()
    };
    store.set_preferences(notification_only).unwrap();
    assert!(settled(&store, &changes).recording.is_none());
    assert!(!sandbox.0.join(SPIKES).exists());
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..notification_only
        })
        .unwrap();
    let token = settled(&store, &changes).recording.unwrap();
    const EXACT_BYTES: u64 = (1 << 53) + 1;
    let leaders = [(
        Path::new("/Applications/Editor.app"),
        SpikeValue::RamBytes(EXACT_BYTES),
    )];
    let measurements = [
        SpikeMeasurement::RamPressureOnly,
        SpikeMeasurement::Measured(SpikeValue::RamBytes(0)),
    ];
    for measurement in measurements {
        let reading = SpikeReading {
            first_at: base,
            measurement,
            sustained_seconds: 30,
        };
        let summary = SpikeSummary::new(reading, &leaders).unwrap();
        assert!(store.append(&token, summary).unwrap());
    }
    store.shutdown().unwrap();
    let store = DiagnosisStore::start(&sandbox.0, move || base, || {}).unwrap();
    let loaded = snapshot(&store);
    assert!(loaded.preferences.notify && !loaded.preferences.show_menu);
    assert_eq!(
        loaded
            .summaries
            .iter()
            .map(|sample| sample.reading().measurement)
            .collect::<Vec<_>>(),
        measurements
    );
    for sample in loaded.summaries {
        assert_eq!(sample.leaders()[0].value, SpikeValue::RamBytes(EXACT_BYTES));
    }
    store.shutdown().unwrap();
}
