use super::*;

#[test]
fn recovery17_preserve_saved_off() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, || UNIX_EPOCH, notify).unwrap();
    let saved_off = DiagnosisPreferences {
        show_menu: true,
        menu_metric: MenuMetric::Memory,
        notify: true,
        record_spikes: false,
    };
    store.set_preferences(saved_off).unwrap();
    let committed = settled(&store, &changes);
    assert_eq!(committed.preferences, saved_off);
    assert!(committed.recording.is_none());
    assert_eq!(Disk::new(directory).load_settings().unwrap(), saved_off);

    let fault = directory.join(".diagnosis-v1.tmp");
    fs::create_dir(&fault).unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..saved_off
        })
        .unwrap();
    assert_error(settled(&store, &changes), None);
    fs::remove_dir(fault).unwrap();
    assert!(
        store.shutdown().is_err(),
        "shutdown must report the failed opt-in write"
    );

    let reopened = DiagnosisStore::start(directory, || UNIX_EPOCH, || {}).unwrap();
    let restarted = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert_eq!(
        restarted.preferences, saved_off,
        "failed opt-in must preserve existing settings"
    );
    assert!(restarted.recording.is_none());
}
