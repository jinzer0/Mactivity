use super::*;
use std::{sync::atomic::AtomicU64, thread};

const WAIT: Duration = Duration::from_secs(3);

pub(super) fn check_recording(utc: SystemTime) {
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session();
    let publisher = Publisher(Arc::clone(&session.0.mailbox));
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let (send, changes) = mpsc::channel();
    let (arrive, waiting) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let collector = thread::current().id();
    let seconds = Arc::new(AtomicU64::new(0));
    let clock = Arc::clone(&seconds);
    // Park only the writer on its next UTC check. The collector and preference
    // owner must still be able to invalidate the pending write immediately.
    let now = move || {
        let second = clock.load(Ordering::SeqCst);
        if second == 114 && thread::current().id() != collector {
            arrive.send(()).unwrap();
            gate.lock().unwrap().recv_timeout(WAIT).unwrap();
        }
        utc + Duration::from_secs(second)
    };
    let store = DiagnosisStore::start(dir, now, move || send.send(()).unwrap()).unwrap();
    session.attach_store(store).unwrap();
    let enabled = DiagnosisPreferences {
        record_spikes: true,
        ..Default::default()
    };
    let wait = || changes.recv_timeout(WAIT).unwrap();
    let mut stream = DashboardStream::default();
    let base = Instant::now();
    for second in 0..=114 {
        let stamp = Stamp {
            at: base + Duration::from_secs(second),
            epoch: 0,
        };
        seconds.store(second, Ordering::SeqCst);
        let frame = fixture_frame(stamp, SampleInterval::default(), second % 42 <= 30)
            .with_wall_time(utc + Duration::from_secs(second));
        let sample = Arc::new(stream.present(frame));
        if second == 30 {
            let consent = publisher.options(0).unwrap().consent;
            session.set_diagnosis_preferences(enabled).unwrap();
            wait();
            session.0.mailbox.deliver(stamp, sample, Some(consent));
            continue;
        }
        publish(stamp, sample);
        if second == 72 {
            wait();
            let snapshot = session.diagnosis().unwrap();
            assert_eq!(snapshot.summaries.len(), 1);
            let spike = &snapshot.summaries[0];
            assert_eq!(spike.reading().first_at, utc + Duration::from_secs(72));
            assert_eq!(
                spike.reading().measurement,
                SpikeMeasurement::Measured(SpikeValue::CpuPercent(90.0))
            );
            assert_eq!(spike.leaders()[0].name, "Editor");
            assert_eq!(spike.leaders()[0].value, SpikeValue::CpuPercent(32.0));
            assert!(session.take_alerts(stamp.at).is_empty());
            session.clear_summaries().unwrap();
            wait();
            assert!(session.diagnosis().unwrap().summaries.is_empty());
        }
    }
    waiting.recv_timeout(WAIT).unwrap();
    session
        .set_diagnosis_preferences(DiagnosisPreferences::default())
        .unwrap();
    assert!(session.diagnosis().unwrap().recording.is_none());
    seconds.store(115, Ordering::SeqCst);
    resume.send(()).unwrap();
    wait();
    assert!(session.diagnosis().unwrap().summaries.is_empty());
    session.shutdown().unwrap();
    session.finish_store().unwrap();
    assert!(!dir.join("spikes-v1").exists());
}
