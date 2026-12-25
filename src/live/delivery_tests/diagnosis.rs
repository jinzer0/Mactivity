use super::*;
use crate::{
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStep, FixtureStream},
    live::{
        LiveFeed, LiveSession,
        lifecycle_tests::receive,
        query::{HistoryQuery, Selection, Target},
    },
    preferences::diagnosis::{DiagnosisPreferences, DiagnosisStore, SpikeMeasurement, SpikeValue},
    tests::IntervalSandbox,
};
use mactivity::{apps::Owner, metrics::Interval, sampling::SampleInterval, system::MemoryPressure};
use std::{sync::mpsc, time::SystemTime};

#[path = "playback.rs"]
mod playback;
use playback::fixture_frame;

#[test]
fn diagnosis_retention_bound() {
    let (mut feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let mailbox = &session.0.mailbox;
    let base = Instant::now();
    let cadence = SampleInterval::from_millis(100).unwrap();
    let mut previous = std::sync::Weak::new();
    let mut expired = None;
    for tick in 0..=18_000 {
        let stamp = Stamp {
            at: base + Duration::from_millis(tick * 100),
            epoch: 0,
        };
        let frame = fixture_frame(stamp, cadence, tick % 2 == 0);
        let sample = Arc::new(mailbox.project(0, |stream| stream.present(frame)));
        let current = sample.as_ref().as_ref().unwrap();
        assert!(!current.apps()[0].processes().is_empty());
        assert!(current.visible_frame_count() <= 601);
        let key = current.key();
        let weak = Arc::downgrade(&sample);
        publish(stamp, sample);
        assert!(previous.upgrade().is_none(), "pinned projection at {tick}");
        previous = weak;
        if tick == 0 {
            let old = mailbox.lock().stream.history(stamp).get(key).unwrap();
            expired = Some(Arc::downgrade(&old));
        }
        if tick >= 9_000 {
            if tick == 9_001 {
                assert!(expired.as_ref().unwrap().upgrade().is_none());
            }
            let mut state = mailbox.lock();
            let view = state.history.view(stamp);
            assert_eq!(view.len(), 9_001, "15-minute index at tick {tick}");
            if tick == 18_000 {
                assert!(Arc::ptr_eq(
                    &view.get(key).unwrap(),
                    &state.stream.history(stamp).get(key).unwrap()
                ));
            }
        }
    }
    let latest = receive(&mut feed).unwrap().into_sample().unwrap();
    assert_eq!(latest.as_ref().as_ref().unwrap().visible_frame_count(), 601);
    assert!(Arc::ptr_eq(&feed.session().0, &session.0));
    drop(latest);
    session.shutdown().unwrap();
    assert!(previous.upgrade().is_none());
}

#[test]
fn diagnosis_coalesced_events() {
    let (mut feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let mut stream = DashboardStream::default();
    let base = Instant::now() - Duration::from_secs(32);
    let utc = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let sandbox = IntervalSandbox::new();
    let path = sandbox.path();
    let dir = path.parent().unwrap();
    let (send, changes) = mpsc::channel();
    let store = DiagnosisStore::start(dir, move || utc, move || send.send(()).unwrap()).unwrap();
    session.attach_store(store).unwrap();
    let settings = DiagnosisPreferences {
        notify: true,
        ..Default::default()
    };
    session.set_diagnosis_preferences(settings).unwrap();
    changes.recv_timeout(Duration::from_secs(3)).unwrap();
    session.set_alert_permission(true);
    for second in 0..=32 {
        let stamp = Stamp {
            at: base + Duration::from_secs(second),
            epoch: 0,
        };
        let frame = fixture_frame(stamp, SampleInterval::default(), (1..=31).contains(&second))
            .with_wall_time(utc - Duration::from_secs(32 - second));
        let sample = Arc::new(stream.present(frame));
        publish(stamp, Arc::clone(&sample));
        if second == 31 {
            publish(stamp, sample);
        }
    }
    let latest = receive(&mut feed).unwrap().into_sample().unwrap();
    let recovered = latest.as_ref().as_ref().unwrap();
    assert_eq!(
        recovered.ring(Resource::Cpu).value(),
        Observation::Measured(40.0)
    );
    assert!(
        recovered
            .app(&Owner::App("/Fixture/Editor.app".into()))
            .is_none()
    );
    let alerts = session.take_alerts(recovered.stamp().at);
    assert_eq!(alerts.len(), 1, "lost sustained event before UI refresh");
    assert!(session.accepts_alert(&alerts[0], recovered.stamp().at));
    let event = &alerts[0].event;
    assert_eq!(event.duration, Duration::from_secs(30));
    assert_eq!(event.sample.cpu_percent(), Observation::Measured(90.0));
    let editor = &event.sample.cpu_ranking().leaders[0];
    assert_eq!(editor.app.name, "Editor");
    assert_eq!(editor.value, 32.0);
    let stamp = event.sample.stamp();
    let q = HistoryQuery {
        resource: Resource::Cpu,
        end: recovered.stamp(),
        span: HISTORY_SPAN,
        pixels: 1,
        target: Target::Cursor(stamp),
    };
    check_queries(&session, q, event);
    assert!(!dir.join("spikes-v1").exists());
    session.set_alert_permission(false);
    session.set_alert_permission(true);
    assert!(!session.accepts_alert(&alerts[0], q.end.at));
    let pending = session.begin_query(q);
    let late = pending.project(q.end.at).unwrap();
    session.sleep();
    session.wake();
    publish(q.end, latest);
    assert!(pending.accept(late, q.end.at).is_none());
    assert!(receive(&mut feed).unwrap().sample().is_none());
    let now = Stamp { epoch: 1, ..q.end };
    assert!(session.0.mailbox.lock().history.view(now).is_empty());
    let current = session.begin_query(HistoryQuery { end: now, ..q });
    let late = current.project(now.at).unwrap();
    session.shutdown().unwrap();
    assert!(current.accept(late, now.at).is_none());
    assert!(!session.accepts_alert(&alerts[0], now.at));
    session.finish_store().unwrap();
    check_recording(utc);
}

fn check_queries(
    session: &LiveSession,
    q: HistoryQuery,
    event: &crate::dashboard_model::history::LoadEvent,
) {
    let a = session.begin_query(HistoryQuery {
        target: Target::First,
        ..q
    });
    let early = a.project(q.end.at).unwrap();
    let b = session.begin_query(q);
    let reply = b.accept(b.project(q.end.at).unwrap(), q.end.at).unwrap();
    assert!(a.accept(early, q.end.at).is_none(), "A arrived after B");
    let Selection::Found { sample, at, x } = reply.selection else {
        panic!("cursor missed the qualifying event");
    };
    assert!(Arc::ptr_eq(&sample, &event.sample));
    assert_eq!(at, event.sample.stamp());
    assert!(x < 1.0);
    assert_eq!(reply.keys.len(), 33);
    assert_eq!(reply.keys[31], sample.key());
    assert_eq!(reply.points.len(), 3);
    assert_eq!(reply.points[0].key, reply.keys[0]);
    assert_eq!(reply.points[1].value, Observation::Measured(90.0));
    assert!(reply.points[1].connects);
    assert_eq!(reply.points[2].x, 1.0);
    let keyed = session.begin_query(HistoryQuery {
        target: Target::Sample(reply.keys[30]),
        ..q
    });
    let previous = keyed.project(q.end.at).unwrap();
    assert!(matches!(
        &previous.selection,
        Selection::Found { sample, .. } if sample.key() == reply.keys[30]
    ));
    let expired = keyed.accept(previous, q.end.at + HISTORY_SPAN).unwrap();
    assert!(matches!(expired.selection, Selection::Expired));
    session.cancel_history();
    assert!(keyed.project(q.end.at).is_none());
}

#[path = "recording.rs"]
mod recording;
use recording::check_recording;
