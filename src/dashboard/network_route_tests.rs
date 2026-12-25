use super::RouteFeedback;
use crate::{
    dashboard_model::{DashboardSample, DashboardStream, ProducerFrame},
    fixtures::{FixtureKind, FixtureStream},
};
use mactivity::{
    metrics::{Missing, Observation, Stamp},
    system::{NativeSample, NetworkSelection, select_volumes},
};
use std::time::{Duration, Instant};

fn snapshot(stamp: Stamp, route: Observation<String>) -> DashboardSample {
    let sample = FixtureStream::new(FixtureKind::Cpu40)
        .sample(stamp)
        .unwrap();
    let Observation::Measured(base) = sample.system() else {
        panic!("CPU fixture must include a native sample");
    };
    let native = NativeSample {
        system: base.system.clone(),
        volumes: select_volumes(&base.volumes.detail),
        network: NetworkSelection {
            default: route,
            detail: Vec::new(),
        },
        transfers: Vec::new(),
        started: stamp,
        finished: stamp,
        sensor_attempts: Vec::new(),
        queries: Vec::new(),
    };
    DashboardStream::default()
        .present(ProducerFrame::new(stamp).with_system(Observation::Measured(native)))
        .unwrap()
}

#[test]
fn only_a_different_measured_route_starts_one_bounded_highlight() {
    use Observation::{Measured, Partial};
    let start = Instant::now();
    let time = |ms| start + Duration::from_millis(ms);
    let mut feedback = RouteFeedback::default();
    for (ms, route) in [
        (0, Observation::Missing(Missing::Pending)),
        (10, Measured("en0".into())),
        (20, Measured("en0".into())),
        (
            30,
            Partial {
                subtotal: "en5".into(),
                reason: Missing::Unavailable,
            },
        ),
        (40, Measured("en0".into())),
        (50, Observation::Missing(Missing::Pending)),
    ] {
        let at = time(ms);
        let sample = snapshot(Stamp { at, epoch: 1 }, route);
        feedback.update(Some(&sample), at, true);
        assert!(feedback.at(at).is_none(), "unexpected feedback at {ms} ms");
    }

    let wired = |ms| {
        snapshot(
            Stamp {
                at: time(ms),
                epoch: 1,
            },
            Measured("en5".into()),
        )
    };
    feedback.update(Some(&wired(60)), time(60), true);
    assert!(feedback.at(time(60)).is_some(), "measured en0 → en5");
    for ms in [160, 800] {
        let before = feedback.at(time(ms));
        feedback.update(Some(&wired(ms)), time(ms), true);
        assert_eq!(feedback.at(time(ms)), before, "en5 must not restart");
    }
    assert!(feedback.at(time(800)).is_none(), "feedback must expire");
}

#[test]
fn eligibility_and_discontinuities_do_not_replay_route_feedback() {
    let start = Instant::now();
    let time = |ms| start + Duration::from_millis(ms);
    let measured = |ms, epoch, name: &str| {
        snapshot(
            Stamp {
                at: time(ms),
                epoch,
            },
            Observation::Measured(name.into()),
        )
    };
    let mut feedback = RouteFeedback::default();
    for (ms, epoch, name, eligible) in [
        (0, 1, "en0", true),
        (10, 1, "en5", false),
        (20, 1, "en5", true),
        (30, 2, "en0", true),
    ] {
        feedback.update(Some(&measured(ms, epoch, name)), time(ms), eligible);
        assert!(
            feedback.at(time(ms)).is_none(),
            "unexpected replay at {ms} ms"
        );
    }

    feedback.update(Some(&measured(40, 2, "en5")), time(40), true);
    assert!(feedback.at(time(40)).is_some(), "a new eligible handoff");
    feedback.cancel();
    feedback.update(Some(&measured(50, 2, "en5")), time(50), true);
    assert!(
        feedback.at(time(50)).is_none(),
        "cancelled feedback replayed"
    );

    feedback.clear();
    feedback.update(Some(&measured(60, 2, "en0")), time(60), true);
    assert!(
        feedback.at(time(60)).is_none(),
        "clear must reset the baseline"
    );
}
