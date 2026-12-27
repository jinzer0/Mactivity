use super::RouteFeedback;
use crate::{
    dashboard::tests::{open, publish},
    dashboard_model::{DashboardSample, DashboardStream, ProducerFrame},
    fixtures::{FixtureKind, FixtureStream},
};
use gpui_kit::{AppContext, Role, TestAppContext, test::TestWindowExt};
use mactivity::{
    apps::{AppGroup, AppSnapshot, Usage},
    metrics::{Missing, Observation, Stamp},
    system::{NativeSample, NetworkSelection, select_volumes},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[gpui_kit::test]
fn app_network_shows_one_state_when_all_rates_are_unsupported(cx: &mut TestAppContext) {
    let (handle, view, mut fixture, at) = open(cx);
    publish(cx, &view, &mut fixture, at);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-6", cx);
        assert_eq!(
            window.find_all("app-network-rate").len(),
            0,
            "unsupported app rates must not repeat per app"
        );
        let state = window.find("app-network-status");
        assert!(state.visible());
        assert_eq!(state.role(), Some(Role::Status));
        assert_eq!(
            window.find("network-default-interface").value(),
            Some("fixture-en0")
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn app_network_keeps_rates_and_charts_when_support_is_mixed(cx: &mut TestAppContext) {
    use Observation::{Measured, Missing as Gap, Partial};
    let (handle, view, mut fixture, at) = open(cx);
    let stamp = Stamp { at, epoch: 1 };
    let initial = fixture.sample(stamp).unwrap();
    let groups = initial
        .apps()
        .iter()
        .filter_map(|app| {
            let (received, sent) = match app.name() {
                "Browser" => (Measured(0.), Gap(Missing::PermissionDenied)),
                "Editor" => (
                    Gap(Missing::Unsupported),
                    Partial {
                        subtotal: 2_500_000.,
                        reason: Missing::PermissionDenied,
                    },
                ),
                _ => return None,
            };
            let usage = app.activity().usage();
            let mut received_reading = usage.received.clone();
            received_reading.value = received;
            let mut sent_reading = usage.sent.clone();
            sent_reading.value = sent;
            Some(AppGroup {
                owner: app.owner().clone(),
                members: Vec::new(),
                usage: Usage {
                    cpu: usage.cpu.clone(),
                    gpu: usage.gpu.clone(),
                    footprint: usage.footprint.clone(),
                    received: received_reading,
                    sent: sent_reading,
                    read: usage.read.clone(),
                    written: usage.written.clone(),
                },
            })
        })
        .collect();
    let apps = AppSnapshot {
        stamp,
        logical_cpus: Ok(4),
        groups,
        skipped_denied: 0,
        skipped_stale: 0,
        skipped_unavailable: 0,
    };
    let result =
        Arc::new(DashboardStream::default().present(ProducerFrame::new(stamp).with_apps(Ok(apps))));
    cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-6", cx);
        assert!(window.try_find("app-network-status").is_none());
        assert_eq!(window.find_all("app-network-rate").len(), 4);
        for (app, direction, label, expected) in [
            ("Browser", "receive", "수신", "0.00 MB/s"),
            ("Browser", "send", "송신", "— · 권한 없음"),
            ("Editor", "receive", "수신", "— · 미지원"),
            ("Editor", "send", "송신", "2.50 MB/s · 일부 측정: 권한 없음"),
        ] {
            let mut scope = window.within(format!("network-app:/Fixture/{app}.app"));
            let rate = scope.within(direction).find("app-network-rate");
            assert_eq!(rate.label(), Some(label));
            assert_eq!(rate.value(), Some(expected));
        }
        for app in ["Browser", "Editor"] {
            let scope = window.within(format!("network-app:/Fixture/{app}.app"));
            assert_eq!(scope.find_all("trace").len(), 1);
        }
    })
    .unwrap();
}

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
