use super::super::tests::{open, publish};
use crate::{
    dashboard_model::DashboardStream,
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStep, FixtureStream},
    live::LiveFeed,
    runtime::MonitorSession,
};
use gpui_kit::{
    AppContext, InputEvent, MouseButton, MouseUpEvent, TestAppContext,
    component::{Theme, ThemeMode},
    px, size,
    test::{TestEventExt, TestWindowExt},
};
use mactivity::{
    apps::Owner,
    metrics::{Interval, Observation, Stamp},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{sync::Arc, time::Duration};

const CPU_BROWSER: &str = "leader-CPU:/Fixture/Browser.app";
const CPU_EDITOR: &str = "leader-CPU:/Fixture/Editor.app";
const RAM_BROWSER: &str = "leader-RAM:/Fixture/Browser.app";
const RAM_EDITOR: &str = "leader-RAM:/Fixture/Editor.app";

#[gpui_kit::test]
fn denied_helper_keeps_measured_apps_selectable_without_rank(cx: &mut TestAppContext) {
    check_partial_leaders(cx, None);
}

#[gpui_kit::test]
fn skipped_process_alone_prevents_definitive_rank(cx: &mut TestAppContext) {
    // Remove the partial group but retain the skipped identity from DeniedHelper.
    check_partial_leaders(cx, Some(Owner::App("/Fixture/Browser.app".into())));
}

fn diagnosis_input(stamp: Stamp, end: Stamp, absent_app: Option<Owner>) -> DiagnosisFixture {
    let start = Stamp {
        at: end.at - Duration::from_secs(1),
        ..end
    };
    DiagnosisFixture {
        cadence: SampleInterval::default(),
        cpu: (
            Interval::between(start, end).unwrap(),
            Observation::Measured(40.),
        ),
        used_bytes: Observation::Measured(4_000_000_000),
        pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
        absent_app,
    }
}

fn check_partial_leaders(cx: &mut TestAppContext, absent_app: Option<Owner>) {
    let (feed, send) = LiveFeed::manual();
    let (dashboard, mini) = cx.update(|cx| {
        crate::initialize(cx);
        assert!(crate::start_monitor(cx, None, |_| Ok(feed)));
        let dashboard = cx.windows()[0];
        MonitorSession::toggle_mini(cx);
        let mini = cx.windows().into_iter().find(|h| *h != dashboard).unwrap();
        (dashboard, mini)
    });
    let stamp = Stamp {
        at: cx.executor().now(),
        epoch: 0,
    };
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    fixture.set_next(FixtureStep::DeniedHelper);
    let frame = fixture.diagnosis_frame(stamp, diagnosis_input(stamp, stamp, absent_app));
    send(stamp, Arc::new(DashboardStream::default().present(frame)));
    cx.run_until_parked();
    let mut labels = Vec::new();
    for (handle, id, resource) in [
        (dashboard, CPU_EDITOR, "CPU"),
        (mini, "mini-ram-leader:/Fixture/Editor.app", "RAM"),
        (mini, "mini-cpu-leader:/Fixture/Editor.app", "CPU"),
    ] {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            labels.push(window.find(id).label().unwrap().to_owned());
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(dashboard, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("view-title").label(), Some(resource));
            assert_eq!(window.find("process-inspector").label(), Some("Editor"));
        })
        .unwrap();
    }
    for label in &labels {
        assert!(
            label.contains("일부 측정") && !label.contains("1위"),
            "{labels:?}"
        );
    }
}

#[gpui_kit::test]
fn diagnosis_leader_navigation(cx: &mut TestAppContext) {
    let (window, view, mut fixture, at) = open(cx);
    publish(cx, &view, &mut fixture, at);
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|cx| Theme::change(mode, None, cx));
        for (width, height) in [(1100., 720.), (720., 600.)] {
            cx.simulate_window_resize(window, size(px(width), px(height)));
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let heading = window.find("overview-app-usage");
                assert_eq!(heading.label(), Some("상위 앱"));
                assert_eq!(window.find("leader-scope-CPU").label(), Some("CPU 사용량"));
                assert_eq!(
                    window.find("leader-scope-RAM").label(),
                    Some("메모리 사용량")
                );
                for (id, label) in [
                    (CPU_BROWSER, "CPU 1위 · Browser · 24% · 앱 상세 열기"),
                    (RAM_EDITOR, "RAM 1위 · Editor · 1.9 GB · 앱 상세 열기"),
                ] {
                    let leader = window.try_find(id);
                    assert_eq!(
                        leader.as_ref().and_then(|button| button.label()),
                        Some(label),
                        "{id} must announce the measured first-place app"
                    );
                    let leader = leader.unwrap();
                    assert!(leader.visible() && leader.bounds().bottom() <= px(height));
                }
                for id in ["overview-CPU", "overview-GPU", "overview-RAM"] {
                    let card = window.find(id);
                    assert!(card.bounds().top() > heading.bounds().bottom());
                    assert!(
                        card.visible() && card.bounds().bottom() <= px(height),
                        "{id}"
                    );
                }
            })
            .unwrap();
        }
    }
    cx.update_window(window, |_, window, cx| {
        for (shortcut, query) in [("cmd-2", "Editor"), ("cmd-4", "Editor")] {
            window.press(shortcut, cx);
            window.press("cmd-f", cx);
            window.input(query, cx);
            assert!(window.try_find("app-row:/Fixture/Browser.app").is_none());
        }
        window.press("cmd-1", cx);
    })
    .unwrap();
    fixture.set_next(FixtureStep::RankCrossover);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find(CPU_EDITOR).label(),
            Some("CPU 1위 · Editor · 32% · 앱 상세 열기")
        );
        assert_eq!(
            window.find(RAM_BROWSER).label(),
            Some("RAM 1위 · Browser · 2.8 GB · 앱 상세 열기")
        );
        for _ in 0..20 {
            if window.find(RAM_BROWSER).focused() == Some(true) {
                break;
            }
            window.press("tab", cx);
        }
        assert_eq!(window.find(RAM_BROWSER).focused(), Some(true));
        window.press("enter", cx);
        assert_eq!(window.find("view-title").label(), Some("RAM"));
        assert!(window.find("app-row:/Fixture/Browser.app").visible());
        assert_eq!(window.find("process-inspector").label(), Some("Browser"));
        assert_eq!(window.find("process-inspector").focused(), Some(true));
        window.press("escape", cx);
        assert_eq!(
            window.find("app-row:/Fixture/Browser.app").focused(),
            Some(true)
        );
        window.press("cmd-2", cx);
        assert!(window.try_find("app-row:/Fixture/Browser.app").is_none());
        window.press("cmd-1", cx);
    })
    .unwrap();

    fixture.set_next(FixtureStep::DeniedHelper);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(2));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(CPU_BROWSER).is_none());
        assert!(window.try_find(RAM_BROWSER).is_none());
        assert!(window.find(CPU_EDITOR).visible());
        assert_eq!(window.find("leader-status-CPU").label(), Some("일부 측정"));
        assert_eq!(window.find("leader-disclosure").expanded(), Some(false));
        window.click("leader-disclosure", cx);
        assert_eq!(window.find("leader-disclosure").expanded(), Some(true));
        assert!(
            window
                .find("leader-skipped-processes")
                .label()
                .unwrap()
                .starts_with("측정에서 빠진 프로세스 ")
        );
        assert!(!window.find(RAM_EDITOR).label().unwrap().contains("1위"));
        let partial = window.find("leader-partial-CPU:/Fixture/Browser.app");
        assert!(partial.visible());
        assert_eq!(
            partial.label(),
            Some("Browser · 20% 이상 · 일부 측정: 권한 없음")
        );
        let unassigned = window.find("leader-unassigned-CPU");
        assert!(unassigned.visible());
        assert_eq!(unassigned.label(), Some("기타 · 5%"));
        assert!(window.try_find("leader-system-CPU").is_none());
        window.click("leader-disclosure", cx);
        assert_eq!(window.find("leader-disclosure").expanded(), Some(false));
        assert!(window.try_find("leader-skipped-processes").is_none());
    })
    .unwrap();

    fixture.set_next(FixtureStep::Gap);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(3));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        for id in [CPU_BROWSER, CPU_EDITOR, RAM_BROWSER, RAM_EDITOR] {
            assert!(window.try_find(id).is_none(), "stale action: {id}");
        }
    })
    .unwrap();

    fixture.set_next(FixtureStep::RankCrossover);
    let mut stream = DashboardStream::default();
    let mut tick = |second, absent_app, cpu_stale| {
        let stamp = Stamp {
            at: at + Duration::from_secs(second),
            epoch: 1,
        };
        let end = if cpu_stale {
            Stamp {
                at: stamp.at - Duration::from_secs(6),
                ..stamp
            }
        } else {
            stamp
        };
        let frame = fixture.diagnosis_frame(stamp, diagnosis_input(stamp, end, absent_app));
        Arc::new(stream.present(frame))
    };
    let ram_only = tick(10, None, true);
    let removed = tick(11, Some(Owner::App("/Fixture/Browser.app".into())), false);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.update_snapshot(ram_only, cx));
        window.render_frame(cx);
        assert!(window.try_find(CPU_EDITOR).is_none());
        let leader = window.find(RAM_BROWSER);
        assert!(leader.visible());
        let position = leader.bounds().center();
        window.pointer_down(position, MouseButton::Left, cx);
        view.update(cx, |view, cx| view.update_snapshot(removed, cx));
        // Deliver the release against the last painted frame, before the new
        // ranking has replaced its hit targets.
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: window.modifiers(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(window.find("view-title").label(), Some("RAM"));
        assert_eq!(window.find("process-inspector").focused(), Some(true));
        assert!(window.try_find("selected-app-missing").is_some());
        assert_ne!(window.find("process-inspector").label(), Some("Editor"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn overview_meter_retargets_without_moving_the_latest_reading(cx: &mut TestAppContext) {
    let (window, view, mut fixture, at) = open(cx);
    let read_meter = |cx: &mut TestAppContext, label| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("cpu-ring").label(), Some(label));
            let track = window.find("CPU-meter-track").bounds();
            window.try_find("CPU-meter-fill").map(|fill| {
                let fill = fill.bounds();
                assert_eq!(fill.left(), track.left());
                assert!(fill.right() <= track.right());
                fill.size.width / track.size.width
            })
        })
        .unwrap()
    };
    fixture.set_next(FixtureStep::Rings(Some(60)));
    publish(cx, &view, &mut fixture, at);
    let initial = read_meter(cx, "CPU 60% · 주의").unwrap();
    assert!((initial - 0.6).abs() < 0.01);

    fixture.set_next(FixtureStep::Rings(Some(20)));
    publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
    assert_eq!(read_meter(cx, "CPU 20% · 정상"), Some(initial));
    cx.executor().advance_clock(Duration::from_millis(70));
    let easing = read_meter(cx, "CPU 20% · 정상").unwrap();
    assert!((0.2..initial).contains(&easing));

    cx.update(|cx| cx.set_reduce_motion(true));
    fixture.set_next(FixtureStep::Rings(Some(85)));
    publish(cx, &view, &mut fixture, at + Duration::from_secs(2));
    assert!((read_meter(cx, "CPU 85% · 높음").unwrap() - 0.85).abs() < 0.01);

    fixture.set_next(FixtureStep::Rings(None));
    publish(cx, &view, &mut fixture, at + Duration::from_secs(3));
    assert_eq!(read_meter(cx, "CPU — · 측정값 없음"), None);
}
