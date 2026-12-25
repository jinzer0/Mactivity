use super::super::tests::{open, publish};
use crate::{
    dashboard_model::DashboardStream,
    fixtures::{DiagnosisFixture, FixtureStep},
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
fn diagnosis_leader_navigation(cx: &mut TestAppContext) {
    let (window, view, mut fixture, at) = open(cx);
    publish(cx, &view, &mut fixture, at);
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|cx| Theme::change(mode, None, cx));
        for (width, height) in [(1100., 720.), (720., 600.)] {
            cx.simulate_window_resize(window, size(px(width), px(height)));
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                for (id, label) in [
                    (CPU_BROWSER, "CPU 1위 · Browser · 24% · 앱 상세 열기"),
                    (RAM_EDITOR, "RAM 1위 · Editor · 2000 MB · 앱 상세 열기"),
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
            Some("RAM 1위 · Browser · 3000 MB · 앱 상세 열기")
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
        window.click("leader-disclosure", cx);
        let partial = window.find("leader-partial-CPU:/Fixture/Browser.app");
        assert!(partial.visible() && partial.label().unwrap().contains("20%"));
        assert!(window.find("leader-unassigned-CPU").visible());
        window.click("leader-disclosure", cx);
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
        let start = Stamp {
            at: end.at - Duration::from_secs(1),
            ..end
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (
                    Interval::between(start, end).unwrap(),
                    Observation::Measured(40.),
                ),
                used_bytes: Observation::Measured(4_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app,
            },
        );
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
