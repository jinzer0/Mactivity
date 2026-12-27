mod pending_off_restart;

use super::*;
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
};

const PEER_DIRECTORY: &str = "MACTIVITY_TEST_DIAGNOSIS_PEER_DIRECTORY";

#[test]
fn joined_writer_releases_lock_even_with_a_duplicated_descriptor() {
    let sandbox = Sandbox::new();
    let open = || DiagnosisStore::start(&sandbox.0, SystemTime::now, || {});
    let store = open().unwrap();
    // Model the descriptor another process can inherit between fork and exec.
    let inherited = store.directory.try_clone().unwrap();
    store.shutdown().unwrap();
    let restarted = open().unwrap();
    drop(inherited);
    restarted.shutdown().unwrap();
}

#[test]
fn duplicate_launch_cannot_restore_interval_or_remove_staging() {
    let sandbox = Sandbox::new();
    let path = sandbox.0.join("interval-ms");
    fs::write(&path, b"300").unwrap();
    let owner = crate::IntervalConfig::load(Ok(path.clone()));
    assert_eq!(owner.interval.as_millis(), 300);
    let staging = sandbox.0.join(".spikes-v1.tmp");
    fs::write(&staging, b"in flight").unwrap();

    let duplicate = crate::IntervalConfig::load(Ok(path.clone()));
    assert_eq!(
        duplicate.interval,
        mactivity::sampling::SampleInterval::default()
    );
    assert_eq!(
        duplicate.path.unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read(&staging).unwrap(), b"in flight");
    drop(owner);
    let restart = crate::IntervalConfig::load(Ok(path));
    assert_eq!(restart.interval.as_millis(), 300);
    assert!(!staging.try_exists().unwrap());
}

#[test]
fn unavailable_directory_disables_both_writers() {
    let sandbox = Sandbox::new();
    let file = sandbox.0.join("not-a-folder");
    fs::write(&file, b"keep").unwrap();
    let config = crate::IntervalConfig::load_live(Ok(file.join("interval-ms"))).unwrap();
    assert!(config.path.is_err());
    assert!(!matches!(config.diagnosis, Some(Ok(_))));
    assert_eq!(fs::read(&file).unwrap(), b"keep");
}

#[test]
fn simultaneous_launch_recovers_after_owner_exits_without_unwinding() {
    if let Some(directory) = env::var_os(PEER_DIRECTORY) {
        let directory = PathBuf::from(directory);
        assert_eq!(directory.parent(), Some(env::temp_dir().as_path()));
        assert_eq!(
            directory.canonicalize().unwrap(),
            env::current_dir().unwrap()
        );
        let mut input = io::stdin().lock();
        eprintln!("ready");
        input.read_exact(&mut [0]).unwrap();
        let path = directory.join("preferences/interval-ms");
        match crate::IntervalConfig::load_live(Ok(path)) {
            Ok(config) => {
                assert!(config.path.is_ok());
                // Even after diagnosis joins, an interval save could still be draining.
                drop(config);
                eprintln!("owner");
                input.read_exact(&mut [0]).unwrap();
                std::process::exit(23);
            }
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                eprintln!("busy");
            }
        }
        return;
    }

    let sandbox = Sandbox::new();
    let (send, receive) = mpsc::channel();
    let mut peers = [(); 2].map(|()| {
        let mut peer = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .current_dir(&sandbox.0)
            .env(PEER_DIRECTORY, &sandbox.0)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(peer.stderr.take().unwrap());
        let pid = peer.id();
        let send = send.clone();
        let reader = thread::spawn(move || {
            for line in output.lines() {
                send.send((pid, line.unwrap())).unwrap();
            }
        });
        (peer, reader)
    });
    drop(send);
    let next = || receive.recv_timeout(WAIT).unwrap();
    for _ in 0..2 {
        assert_eq!(next().1, "ready");
    }
    for (peer, _) in &mut peers {
        peer.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    }
    let mut results = [next(), next()];
    results.sort_by(|a, b| a.1.cmp(&b.1));
    let [(busy, rejected), (owner, acquired)] = results;
    assert_eq!(rejected, "busy");
    assert_eq!(acquired, "owner");
    assert_ne!(busy, owner);
    let path = sandbox.0.join("preferences/interval-ms");
    assert!(matches!(
        crate::IntervalConfig::load(Ok(path.clone())).path,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock
    ));
    for (mut peer, reader) in peers {
        let expected = if peer.id() == owner {
            peer.stdin.take().unwrap().write_all(&[2]).unwrap();
            23
        } else {
            0
        };
        assert_eq!(peer.wait().unwrap().code(), Some(expected));
        reader.join().unwrap();
    }
    let restarted = crate::IntervalConfig::load(Ok(path));
    assert!(restarted.path.is_ok());
    eprintln!(
        "owner={owner} busy={busy} exit=23 restart={} ok",
        std::process::id()
    );
}

#[test]
fn startup_prunes_expired_rows_and_opt_out_rejects_previous_owner() {
    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let base = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let later = base + Duration::from_secs(1);
    let now = Arc::new(Mutex::new(base));
    let (notify, changes) = listen();
    let owner = DiagnosisStore::start(directory, clock(&now), notify).unwrap();
    let enabled = DiagnosisPreferences {
        record_spikes: true,
        ..Default::default()
    };
    owner.set_preferences(enabled).unwrap();
    let stale = settled(&owner, &changes).recording.unwrap();
    assert!(owner.append(&stale, sample(base, 90.0)).unwrap());
    *now.lock().unwrap() = later;
    let young = sample(later, 91.0);
    assert!(owner.append(&stale, young.clone()).unwrap());
    owner.shutdown().unwrap();
    let disk = Disk::new(directory);
    assert_eq!(disk.load_summaries(later).unwrap().len(), 2);

    let restart = base + DAY;
    let (notify, changes) = listen();
    let store = DiagnosisStore::start(directory, move || restart, notify).unwrap();
    // Read against the earlier clock so this check cannot itself expire a row.
    assert_eq!(disk.load_summaries(later).unwrap(), [young]);
    let current = snapshot(&store).recording.unwrap();
    store
        .set_preferences(DiagnosisPreferences::default())
        .unwrap();
    assert!(settled(&store, &changes).recording.is_none());
    let spikes = directory.join(SPIKES);
    assert!(!spikes.try_exists().unwrap());
    store.set_preferences(enabled).unwrap();
    assert!(settled(&store, &changes).recording.is_some());
    for token in [stale, current] {
        assert!(!store.append(&token, sample(restart, 92.0)).unwrap());
    }
    store.shutdown().unwrap();
    assert!(!spikes.try_exists().unwrap());
}

fn attempt_opt_out(directory: PathBuf, now: SystemTime) {
    assert_eq!(directory.parent(), Some(env::temp_dir().as_path()));
    assert_eq!(
        directory.canonicalize().unwrap(),
        env::current_dir().unwrap()
    );

    // A blocking lock would deadlock against the owner waiting for this process.
    let (send, opened) = mpsc::sync_channel(1);
    let opener = thread::spawn(move || {
        let result = DiagnosisStore::start(&directory, move || now, || {});
        send.send(result).unwrap();
    });
    let result = opened.recv_timeout(WAIT).expect("peer open blocked");
    opener.join().unwrap();
    match result {
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock),
        Ok(peer) => {
            assert!(snapshot(&peer).recording.is_some());
            peer.set_preferences(DiagnosisPreferences::default())
                .unwrap();
            peer.shutdown().unwrap();
            assert!(!Path::new(SPIKES).try_exists().unwrap());
        }
    }
}

#[test]
fn second_process_cannot_erase_summaries_until_owner_shutdown() {
    let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    if let Some(directory) = env::var_os(PEER_DIRECTORY) {
        return attempt_opt_out(directory.into(), now);
    }

    let sandbox = Sandbox::new();
    let directory = &sandbox.0;
    let (notify, changes) = listen();
    let owner = DiagnosisStore::start(directory, move || now, notify).unwrap();
    let enabled = DiagnosisPreferences {
        record_spikes: true,
        ..Default::default()
    };
    owner.set_preferences(enabled).unwrap();
    let consent = settled(&owner, &changes).recording.unwrap();
    let first = sample(now, 91.0);
    assert!(owner.append(&consent, first.clone()).unwrap());
    assert_eq!(
        settled(&owner, &changes).summaries.as_slice(),
        std::slice::from_ref(&first)
    );

    // Re-enter only this libtest case, never the desktop entry point.
    let run_peer = || {
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .current_dir(directory)
            .env(PEER_DIRECTORY, directory)
            .status()
            .unwrap();
        assert!(status.success(), "peer failed: {status}");
    };
    run_peer();
    let erased = !directory.join(SPIKES).try_exists().unwrap();
    let next = sample(now, 92.0);
    assert!(owner.append(&consent, next.clone()).unwrap());
    owner.shutdown().unwrap();

    // Reopening with recording disabled would erase the evidence of a stale write.
    let disk = Disk::new(directory);
    let stored = disk.load_summaries(now).unwrap();
    let recording = disk.load_settings().unwrap().record_spikes;
    assert_eq!(
        (erased, recording, stored.len()),
        (false, true, 2),
        "exclusive diagnosis owner: (peer erased history, recording enabled, rows after owner drain)"
    );
    assert_eq!(stored, [first, next]);

    // The identical peer must really be able to opt out once the owner releases.
    run_peer();
    assert!(!directory.join(SPIKES).try_exists().unwrap());
    let reopened = DiagnosisStore::start(directory, move || now, || {}).unwrap();
    let state = snapshot(&reopened);
    reopened.shutdown().unwrap();
    assert_eq!(state.preferences, DiagnosisPreferences::default());
    assert!(state.recording.is_none() && state.summaries.is_empty());
}
