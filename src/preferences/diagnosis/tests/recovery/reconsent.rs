use super::*;

#[test]
fn recovery19_reconsent() {
    let sandbox = Sandbox::new();
    let directory = sandbox.0.join("preferences");
    let moved = sandbox.0.join("moved");
    seed(&directory, &[BASE]);
    let now = Arc::new(Mutex::new(BASE));
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(&directory, clock(&now), notify).unwrap();
    let initial = snapshot(&store);
    let enabled = initial.preferences;
    assert!(enabled.record_spikes && initial.recording.is_some());
    assert_eq!(initial.summaries, [sample(BASE, 90.0)]);
    let disabled = DiagnosisPreferences {
        record_spikes: false,
        ..enabled
    };

    let fault = directory.join(".spikes-v1.tmp");
    fs::create_dir(&fault).unwrap();
    store.set_preferences(disabled).unwrap();
    assert_error(settled(&store, &changes), None);
    assert!(
        Disk::new(&directory)
            .directory()
            .record_opt_out_pending()
            .unwrap(),
        "failed OFF cleanup must leave the restart marker"
    );

    fs::rename(&directory, &moved).unwrap();
    store.set_preferences(enabled).unwrap();
    assert_error(settled(&store, &changes), Some(io::ErrorKind::NotFound));
    store.set_preferences(disabled).unwrap();
    assert_error(settled(&store, &changes), Some(io::ErrorKind::NotFound));
    fs::rename(&moved, &directory).unwrap();
    fs::remove_dir(fault).unwrap();

    let later = BASE + Duration::from_secs(1);
    *now.lock().unwrap() = later;
    store.set_preferences(enabled).unwrap();
    let reenabled = settled(&store, &changes);
    assert!(matches!(reenabled.status, StoreStatus::Ready));
    let token = reenabled.recording.expect("successful reconsent token");
    let row = sample(later, 91.0);
    assert!(store.append(&token, row.clone()).unwrap());
    let written = settled(&store, &changes);
    assert_eq!(written.summaries.as_slice(), std::slice::from_ref(&row));
    store.shutdown().unwrap();

    let reopened = DiagnosisStore::start(&directory, clock(&now), || {}).unwrap();
    let restarted = snapshot(&reopened);
    let shutdown = reopened.shutdown();
    assert_eq!(
        (
            restarted.preferences.record_spikes,
            restarted.recording.is_some(),
            restarted.summaries.as_slice(),
        ),
        (true, true, std::slice::from_ref(&row)),
        "reconsent must survive restart with exactly the new summary"
    );
    shutdown.unwrap();
}
