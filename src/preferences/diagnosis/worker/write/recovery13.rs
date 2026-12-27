use super::{
    Action, AlertOptOut, Change, Close, DiagnosisPreferences, Disk, Mailbox, Settings,
    SettingsError, SpikeSummary, State, StoreStatus, Work, run,
};
use crate::{
    preferences::diagnosis::{MenuMetric, SpikeMeasurement, SpikeReading, SpikeValue},
    tests::IntervalSandbox,
};
use std::{
    fs,
    sync::Arc,
    time::{Duration, SystemTime},
};

fn next_settings(state: &mut State, now: SystemTime) -> (Arc<()>, Settings) {
    let Work {
        generation,
        action: Action::Settings(settings),
    } = state.next_work(now).expect("queued settings work")
    else {
        panic!("expected settings work");
    };
    (generation, settings)
}

#[test]
fn recovery13_superseded_menu_failure() {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let directory = path.parent().unwrap();
    let disk = Disk::new(directory);
    let now = SystemTime::UNIX_EPOCH;
    let mut state = State::load(&disk, now);
    let initial = DiagnosisPreferences {
        notify: true,
        record_spikes: true,
        ..DiagnosisPreferences::default()
    };
    state.set_preferences(initial, disk.directory()).unwrap();
    let (generation, settings) = next_settings(&mut state, now);
    let result = disk.apply_settings(settings.preferences, settings.erase);
    assert!(result.is_ok(), "initial opt-in must save");
    state.finish(
        &generation,
        Change::Settings(settings, result),
        (now, disk.directory()),
    );
    assert_eq!(disk.load_settings().unwrap(), initial);
    let token = state
        .snapshot(now)
        .recording
        .expect("recording was enabled");

    let menu = DiagnosisPreferences {
        show_menu: true,
        menu_metric: MenuMetric::Memory,
        ..initial
    };
    state.set_preferences(menu, disk.directory()).unwrap();
    let (generation, settings) = next_settings(&mut state, now);
    let desired = DiagnosisPreferences {
        notify: false,
        ..menu
    };
    state.set_preferences(desired, disk.directory()).unwrap();

    let fault = directory.join(".diagnosis-v1.tmp");
    fs::create_dir(&fault).unwrap();
    let result = disk.apply_settings(settings.preferences, settings.erase);
    assert!(matches!(&result, Err(SettingsError::Save(_))));
    state.finish(
        &generation,
        Change::Settings(settings, result),
        (now, disk.directory()),
    );
    assert_eq!(disk.load_settings().unwrap(), initial);
    fs::remove_dir(fault).unwrap();

    let (generation, settings) = next_settings(&mut state, now);
    let result = disk.apply_settings(settings.preferences, settings.erase);
    assert!(result.is_ok(), "alert opt-out must save");
    state.finish(
        &generation,
        Change::Settings(settings, result),
        (now, disk.directory()),
    );

    assert_eq!(disk.load_settings().unwrap(), desired);
    let final_state = state.snapshot(now);
    assert_eq!(final_state.preferences, desired);
    assert!(matches!(final_state.alert_opt_out, AlertOptOut::Ready));
    assert!(
        final_state.recording.is_some(),
        "superseded menu failure must not stop recording"
    );
    assert!(matches!(final_state.status, StoreStatus::Ready));
    assert!(!final_state.menu_save_failed && !final_state.notify_save_failed);

    let later = now + Duration::from_secs(30);
    let summary = SpikeSummary::new(
        SpikeReading {
            first_at: later,
            measurement: SpikeMeasurement::Measured(SpikeValue::CpuPercent(93.0)),
            sustained_seconds: 30,
        },
        &[],
    )
    .unwrap();
    assert!(state.enqueue(&token, summary.clone()).unwrap());
    let mailbox = Mailbox::new(state);
    mailbox.close(Close::Drain);
    run(disk, &mailbox, (&|| later, || {})).unwrap();
    assert_eq!(
        Disk::new(directory).load_summaries(later).unwrap(),
        [summary]
    );
}

#[test]
fn recovery15_superseded_alert_off() {
    let summary = |first_at, percent| {
        SpikeSummary::new(
            SpikeReading {
                first_at,
                measurement: SpikeMeasurement::Measured(SpikeValue::CpuPercent(percent)),
                sustained_seconds: 30,
            },
            &[],
        )
        .unwrap()
    };
    for reenable_saves in [true, false] {
        let sandbox = IntervalSandbox::new();
        let path = sandbox.path();
        let directory = path.parent().unwrap();
        let disk = Disk::new(directory);
        let initial = DiagnosisPreferences {
            notify: true,
            record_spikes: true,
            ..DiagnosisPreferences::default()
        };
        assert!(disk.apply_settings(initial, false).is_ok());
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(30);
        let mut state = State::load(&disk, now);
        let token = state
            .snapshot(now)
            .recording
            .expect("recording was enabled");

        let alert_off = DiagnosisPreferences {
            notify: false,
            ..initial
        };
        state.set_preferences(alert_off, disk.directory()).unwrap();
        let (generation, settings) = next_settings(&mut state, now);
        state.set_preferences(initial, disk.directory()).unwrap();
        let pending = summary(now, 91.0);
        assert!(state.enqueue(&token, pending.clone()).unwrap());

        let fault = directory.join(".diagnosis-v1.tmp");
        fs::create_dir(&fault).unwrap();
        let result = disk.apply_settings(settings.preferences, settings.erase);
        assert!(matches!(&result, Err(SettingsError::Save(_))));
        state.finish(
            &generation,
            Change::Settings(settings, result),
            (now, disk.directory()),
        );

        if reenable_saves {
            fs::remove_dir(&fault).unwrap();
        }
        let (generation, settings) = next_settings(&mut state, now);
        let result = disk.apply_settings(settings.preferences, settings.erase);
        assert!(matches!(
            (reenable_saves, &result),
            (true, Ok(())) | (false, Err(SettingsError::Save(_)))
        ));
        state.finish(
            &generation,
            Change::Settings(settings, result),
            (now, disk.directory()),
        );

        let final_state = state.snapshot(now);
        assert_eq!(final_state.preferences, initial);
        assert!(matches!(final_state.alert_opt_out, AlertOptOut::Ready));
        assert!(matches!(final_state.status, StoreStatus::Ready));
        assert_eq!(disk.load_settings().unwrap(), initial);
        assert!(
            final_state
                .recording
                .is_some_and(|active| Arc::ptr_eq(&active.generation, &token.generation)),
            "superseded alert off must preserve recording (re-enable saved: {reenable_saves})"
        );

        let later = now + Duration::from_secs(30);
        let subsequent = summary(later, 93.0);
        assert!(state.enqueue(&token, subsequent.clone()).unwrap());
        let mailbox = Mailbox::new(state);
        mailbox.close(Close::Drain);
        let drained = run(disk, &mailbox, (&|| later, || {}));
        assert_eq!(
            Disk::new(directory).load_summaries(later).unwrap(),
            [subsequent, pending],
            "the queued and subsequent summaries must both reach disk"
        );
        assert_eq!(drained.is_ok(), reenable_saves);
    }
}

#[test]
fn recovery21_alert_retry_before_menu_failure() {
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let directory = path.parent().unwrap();
    let disk = Disk::new(directory);
    let initial = DiagnosisPreferences {
        notify: true,
        record_spikes: true,
        ..DiagnosisPreferences::default()
    };
    assert!(disk.apply_settings(initial, false).is_ok());
    let now = SystemTime::UNIX_EPOCH;
    let mut state = State::load(&disk, now);
    let old = state.snapshot(now).recording.unwrap();
    let off = DiagnosisPreferences {
        notify: false,
        ..initial
    };
    let fault = directory.join(".diagnosis-v1.tmp");
    let finish = |state: &mut State, (generation, settings): (Arc<()>, Settings), fail| {
        if fail {
            fs::create_dir(&fault).unwrap();
        }
        let result = disk.apply_settings(settings.preferences, settings.erase);
        if fail {
            assert!(matches!(&result, Err(SettingsError::Save(_))));
            fs::remove_dir(&fault).unwrap();
        } else {
            assert!(result.is_ok());
        }
        state.finish(
            &generation,
            Change::Settings(settings, result),
            (now, disk.directory()),
        );
    };
    state.set_preferences(off, disk.directory()).unwrap();
    let first = next_settings(&mut state, now);
    finish(&mut state, first, true);
    assert!(state.snapshot(now).recording_stopped);
    state.retry_alert_opt_out();
    let retry = next_settings(&mut state, now);
    let menu = DiagnosisPreferences {
        show_menu: !off.show_menu,
        ..off
    };
    state.set_preferences(menu, disk.directory()).unwrap();
    finish(&mut state, retry, false);
    let pending = next_settings(&mut state, now);
    finish(&mut state, pending, true);

    assert_eq!(disk.load_settings().unwrap(), off);
    let snapshot = state.snapshot(now);
    assert!(snapshot.menu_save_failed && !snapshot.notify_save_failed);
    assert!(matches!(snapshot.alert_opt_out, AlertOptOut::Ready));
    let token = snapshot
        .recording
        .expect("successful alert retry must resume recording despite a later menu failure");
    let later = now + Duration::from_secs(30);
    let summary = SpikeSummary::new(
        SpikeReading {
            first_at: later,
            measurement: SpikeMeasurement::Measured(SpikeValue::CpuPercent(93.0)),
            sustained_seconds: 30,
        },
        &[],
    )
    .unwrap();
    assert!(!state.enqueue(&old, summary.clone()).unwrap());
    assert!(state.enqueue(&token, summary.clone()).unwrap());
    let mailbox = Mailbox::new(state);
    mailbox.close(Close::Drain);
    assert!(run(disk, &mailbox, (&|| later, || {})).is_err());
    assert_eq!(
        Disk::new(directory).load_summaries(later).unwrap(),
        [summary]
    );
}
