use super::DashboardView;
use crate::{
    dashboard_model::{ClockError, DashboardSample, DashboardStream, ProducerFrame},
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, ScrollDelta, TestAppContext, Window,
    WindowBounds, WindowOptions, WindowVisibility, point, px, size, test::TestWindowExt,
};
use mactivity::{apps::AppSnapshot, metrics::Stamp};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const BROWSER: &str = "app-row:/Fixture/Browser.app";
const PROCESS: &str = "process-102-1";
const APP_CUE: &str = "detail-app-header-cue";
const IDENTITY_CUE: &str = "detail-process-identity-cue";
const APP_MISSING_CUE: &str = "detail-app-missing-cue";
const PROCESS_STATUS_CUE: &str = "detail-process-status-cue";

#[gpui_kit::test]
fn narrow_inspector_navigation_reveals_the_focused_region(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    let stamp = inspector.stamp();
    let mut apps = super::super::tests::mixed_gpu_apps(stamp);
    for number in 1..=14 {
        let mut group = super::super::tests::mixed_gpu_apps(stamp).groups.remove(1);
        let owner = mactivity::apps::Owner::App(format!("/Fixture/Extra{number}.app").into());
        group.owner = owner;
        group.members[0].id.pid += number;
        apps.groups.push(group);
    }
    inspector.publish(
        cx,
        DashboardStream::default().present(ProducerFrame::new(stamp).with_apps(Ok(apps))),
    );
    cx.simulate_window_resize(inspector.window, size(px(720.), px(600.)));
    let paint_reveal = |window: &mut Window, cx: &mut App| {
        // The test platform delivers deferred layout and scroll frames explicitly.
        for _ in 0..2 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
    };
    inspector.draw(cx, |window, cx| {
        window.press("cmd-2", cx);
        assert!(window.find(BROWSER).visible());
        window.click(BROWSER, cx);
    });
    inspector.draw(cx, |window, cx| {
        paint_reveal(window, cx);
        assert_eq!(window.find("process-inspector").focused(), Some(true));
        assert!(window.find("app-total-cpu").visible());
        window.press("escape", cx);
    });
    inspector.draw(cx, |window, cx| {
        paint_reveal(window, cx);
        assert_eq!(window.find(BROWSER).focused(), Some(true));
        assert!(window.find(BROWSER).visible());
        window.press("enter", cx);
    });
    inspector.draw(cx, |window, cx| {
        paint_reveal(window, cx);
        assert!(window.find("app-total-cpu").visible());
        window.press("cmd-f", cx);
    });
    inspector.draw(cx, |window, cx| {
        paint_reveal(window, cx);
        let search = window.find("app-search");
        assert_eq!(search.focused(), Some(true));
        assert!(search.visible());
    });
    cx.simulate_window_resize(inspector.window, size(px(720.), px(1400.)));
    inspector.draw(cx, |window, cx| {
        window.press("cmd-1", cx);
        window.press("cmd-2", cx);
        let before = window.find("cpu-device-usage").bounds();
        window.click(BROWSER, cx);
        paint_reveal(window, cx);
        assert_eq!(window.find("cpu-device-usage").bounds(), before);
        assert!(window.find("app-total-cpu").visible());
    });
}

#[gpui_kit::test]
fn app_browser_explains_waiting_and_empty_search_without_losing_selection(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-2", cx);
        assert_eq!(
            window.find("app-browser-status").label(),
            Some("첫 앱별 CPU 측정을 기다리는 중")
        );
        assert!(window.try_find("app-search").is_none());
    });
    inspector.step(cx, FixtureStep::Steady);
    cx.simulate_window_resize(inspector.window, size(px(720.), px(600.)));
    inspector.draw(cx, |window, _| {
        let browser = window.find(BROWSER);
        assert!(browser.visible());
        assert!(browser.bounds().bottom() <= window.find("core-meter-0").bounds().top());
    });
    for width in [1200., 720.] {
        cx.simulate_window_resize(inspector.window, size(px(width), px(1200.)));
        inspector.draw(cx, |window, cx| {
            window.click(BROWSER, cx);
            assert_eq!(window.find(BROWSER).selected(), Some(true));
            window.click(PROCESS, cx);
            assert!(window.within(PROCESS).find("process-row-pid").visible());
            window.press("cmd-f", cx);
            window.input("nothing matches", cx);
            assert_eq!(
                window.find("app-browser-status").label(),
                Some("검색 결과 없음 · 검색어를 변경하거나 지우세요")
            );
            assert!(window.try_find(BROWSER).is_none());
            assert_eq!(window.find("process-inspector").label(), Some("Browser"));
            assert!(window.find("app-selection-filtered").visible());
            assert!(
                window
                    .find("selected-process")
                    .label()
                    .unwrap()
                    .contains("PID 102")
            );
            window.press("cmd-a", cx);
            window.press("backspace", cx);
            assert_eq!(window.find(BROWSER).selected(), Some(true));
            assert!(window.try_find("app-selection-filtered").is_none());
        });
    }
}

#[gpui_kit::test]
fn gpu_inspector_leads_with_execution_time_and_explains_unsupported_scope(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    inspector.mixed_gpu(cx);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-3", cx);
        for (app, value) in [
            (BROWSER, "12 ms/s"),
            ("app-row:/Fixture/기타.app", "0 ms/s"),
            ("app-row:/Fixture/Editor.app", "— · 미지원"),
        ] {
            window.click(app, cx);
            let gpu = window.find("app-total-gpu");
            assert_eq!(gpu.label(), Some("GPU 실행 시간"));
            assert_eq!(gpu.value(), Some(value));
            assert!(gpu.bounds().left() < window.find("app-total-cpu").bounds().left());
        }
        window.click(BROWSER, cx);
        window.click(PROCESS, cx);
        assert_eq!(window.find(PROCESS).selected(), Some(true));
    });
    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, _| {
        assert!(window.find("gpu-device-usage").visible());
        assert_eq!(
            window.find("app-browser-status").label(),
            Some("앱·프로세스별 GPU 실행 시간 측정 미지원")
        );
        assert!(window.try_find("app-search").is_none());
    });
}

struct Inspector {
    window: AnyWindowHandle,
    view: Entity<DashboardView>,
    stream: FixtureStream,
    at: Instant,
}

impl Inspector {
    fn open(cx: &mut TestAppContext) -> Self {
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            DashboardView::bind_keys(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1200.), px(1200.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| DashboardView::new(window, cx)),
            )
            .unwrap()
        });
        Self {
            window,
            view,
            stream: FixtureStream::new(FixtureKind::parse("cpu40").unwrap()),
            at: cx.executor().now(),
        }
    }

    fn stamp(&mut self) -> Stamp {
        self.at += Duration::from_secs(1);
        Stamp {
            at: self.at,
            epoch: 1,
        }
    }

    fn publish(&self, cx: &mut TestAppContext, sample: Result<DashboardSample, ClockError>) {
        cx.update(|cx| {
            self.view
                .update(cx, |view, cx| view.update_snapshot(Arc::new(sample), cx))
        });
    }

    fn step(&mut self, cx: &mut TestAppContext, step: FixtureStep) {
        let stamp = self.stamp();
        self.stream.set_next(step);
        let sample = self.stream.sample(stamp);
        self.publish(cx, sample);
    }

    fn mixed_gpu(&mut self, cx: &mut TestAppContext) {
        let stamp = self.stamp();
        self.publish(
            cx,
            DashboardStream::default().present(
                ProducerFrame::new(stamp).with_apps(Ok(super::super::tests::mixed_gpu_apps(stamp))),
            ),
        );
    }

    fn empty_sweep(&mut self, cx: &mut TestAppContext, denied_pid: Option<i32>) {
        let stamp = self.stamp();
        let mut apps = AppSnapshot {
            stamp,
            logical_cpus: Ok(8),
            groups: Vec::new(),
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            unreadable_pids: Vec::new(),
        };
        if let Some(pid) = denied_pid {
            apps.record_skip(pid, mactivity::metrics::Missing::PermissionDenied);
        }
        self.publish(
            cx,
            DashboardStream::default().present(ProducerFrame::new(stamp).with_apps(Ok(apps))),
        );
    }

    fn draw<T>(
        &self,
        cx: &mut TestAppContext,
        inspect: impl FnOnce(&mut Window, &mut App) -> T,
    ) -> T {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            inspect(window, cx)
        })
        .unwrap()
    }
}

#[gpui_kit::test]
fn only_the_fresh_process_identity_flashes_on_each_resource(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    for tab in ["cmd-2", "cmd-3", "cmd-4"] {
        let publish = |inspector: &mut Inspector, cx: &mut TestAppContext| {
            if tab == "cmd-3" {
                inspector.mixed_gpu(cx);
            } else {
                inspector.step(cx, FixtureStep::Steady);
            }
        };
        publish(&mut inspector, cx);
        inspector.draw(cx, |window, cx| window.press(tab, cx));
        // Settle the page entrance before checking the process cue's layout.
        cx.executor().advance_clock(Duration::from_millis(200));
        let row_bounds = inspector.draw(cx, |window, cx| {
            window.click(BROWSER, cx);
            assert!(window.find(APP_CUE).visible());
            window.click(PROCESS, cx);
            assert!(window.try_find(APP_CUE).is_none());
            let identity = window.find(IDENTITY_CUE);
            assert!(identity.visible());
            assert!(
                identity.bounds().size.width < window.find("selected-process").bounds().size.width
            );
            window.find(PROCESS).bounds()
        });
        cx.executor().advance_clock(Duration::from_millis(100));
        publish(&mut inspector, cx);
        inspector.draw(cx, |window, cx| window.click(PROCESS, cx));

        cx.executor().advance_clock(Duration::from_millis(100));
        inspector.draw(cx, |window, _| {
            assert!(window.try_find(APP_CUE).is_none());
            assert!(window.try_find(IDENTITY_CUE).is_none());
            assert_eq!(window.find(PROCESS).bounds(), row_bounds);
        });
    }
}

#[gpui_kit::test]
fn unreadable_selected_process_recovers_and_unrelated_skips_do_not_mask_exit(
    cx: &mut TestAppContext,
) {
    let mut inspector = Inspector::open(cx);
    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-2", cx);
        window.click(BROWSER, cx);
        window.click(PROCESS, cx);
        let selected = window.find("selected-process");
        assert!(selected.label().unwrap().contains("4%"));
    });

    inspector.empty_sweep(cx, Some(102));
    inspector.draw(cx, |window, _| {
        let status = window.find("selected-process");
        assert!(status.visible());
        assert_eq!(status.label(), Some("PID 102 · — · 권한 없음"));
        assert!(window.try_find(PROCESS).is_none());
        assert_eq!(
            window.find("app-processes-unreadable").label(),
            Some("일부 프로세스를 읽지 못했습니다")
        );
    });

    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, _| {
        assert_eq!(window.find(PROCESS).selected(), Some(true));
        assert_eq!(window.find("process-101-1").selected(), Some(false));
        assert!(window.try_find("app-processes-unreadable").is_none());
        let selected = window.find("selected-process");
        assert!(selected.label().unwrap().contains("4%"));
    });

    inspector.empty_sweep(cx, Some(999));
    inspector.draw(cx, |window, _| {
        assert_eq!(
            window.find("selected-process").label(),
            Some("PID 102 · 종료됨")
        );
    });
}

#[gpui_kit::test]
fn unavailable_and_pid_reuse_show_immediately_but_only_flash_on_entry(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-2", cx);
        window.click(BROWSER, cx);
        window.click(PROCESS, cx);
        assert!(window.find(IDENTITY_CUE).visible());
    });

    inspector.step(cx, FixtureStep::Gap);
    inspector.draw(cx, |window, _| {
        assert!(window.find(PROCESS_STATUS_CUE).visible());
        assert!(window.try_find(IDENTITY_CUE).is_none());
        let selected = window.find("selected-process");
        assert!(selected.label().unwrap().contains("측정 불가"));
        assert!(!selected.label().unwrap().contains("종료됨"));
        assert!(window.try_find(APP_MISSING_CUE).is_none());
    });
    cx.executor().advance_clock(Duration::from_millis(100));
    inspector.step(cx, FixtureStep::Gap);
    cx.executor().advance_clock(Duration::from_millis(100));
    inspector.draw(cx, |window, _| {
        assert!(window.try_find(PROCESS_STATUS_CUE).is_none());
    });

    inspector.step(cx, FixtureStep::ExitAndReuse);
    inspector.draw(cx, |window, _| {
        assert!(window.find(PROCESS_STATUS_CUE).visible());
        assert_eq!(
            window.find("selected-process").label(),
            Some("PID 102 · 종료됨")
        );
        assert!(window.try_find(PROCESS).is_none());
    });

    cx.executor().advance_clock(Duration::from_millis(100));
    inspector.step(cx, FixtureStep::ExitAndReuse);
    cx.executor().advance_clock(Duration::from_millis(100));
    inspector.draw(cx, |window, cx| {
        assert!(window.try_find(PROCESS_STATUS_CUE).is_none());
        assert_eq!(
            window.find("selected-process").label(),
            Some("PID 102 · 종료됨")
        );
        // A replacement identity appends after the existing stable process rows.
        window.scroll(
            "process-101-1",
            ScrollDelta::Pixels(point(px(0.), px(-1000.))),
            cx,
        );
        assert_eq!(window.find("process-102-2").selected(), Some(false));
        window.click("process-102-2", cx);
        assert!(window.find(IDENTITY_CUE).visible());
        assert!(
            !window
                .find("selected-process")
                .label()
                .unwrap()
                .contains("종료됨")
        );
    });

    cx.update(|cx| inspector.view.update(cx, DashboardView::clear_snapshot));
    inspector.draw(cx, |window, _| {
        assert!(window.try_find("selected-process").is_none());
        assert!(window.try_find(PROCESS_STATUS_CUE).is_none());
    });
}

#[gpui_kit::test]
fn hidden_and_reduced_motion_updates_do_not_replay_detail_cues(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-2", cx);
        window.click(BROWSER, cx);
        assert!(window.find(APP_CUE).visible());
    });
    cx.simulate_window_visibility_change(inspector.window, WindowVisibility::Hidden);
    inspector.empty_sweep(cx, None);
    cx.simulate_window_visibility_change(inspector.window, WindowVisibility::Visible);
    inspector.draw(cx, |window, _| {
        assert!(window.find("selected-app-missing").visible());
        assert!(window.try_find(APP_MISSING_CUE).is_none());
    });

    cx.update(|cx| cx.set_reduce_motion(true));
    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, cx| {
        window.click(PROCESS, cx);
        assert!(window.find("selected-process").visible());
        assert!(window.try_find(IDENTITY_CUE).is_none());
    });
}

#[gpui_kit::test]
fn missing_app_message_does_not_replay_when_a_tab_is_reopened(cx: &mut TestAppContext) {
    let mut inspector = Inspector::open(cx);
    inspector.step(cx, FixtureStep::Steady);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-4", cx);
        window.click(BROWSER, cx);
        window.press("cmd-1", cx);
    });

    inspector.empty_sweep(cx, None);
    inspector.draw(cx, |window, cx| {
        window.press("cmd-4", cx);
        assert!(window.find("selected-app-missing").visible());
        assert!(window.try_find(APP_MISSING_CUE).is_none());
    });

    inspector.step(cx, FixtureStep::Steady);
    inspector.empty_sweep(cx, None);
    inspector.draw(cx, |window, _| {
        assert!(window.find("selected-app-missing").visible());
        assert!(window.find(APP_MISSING_CUE).visible());
    });
    cx.executor().advance_clock(Duration::from_millis(100));
    inspector.empty_sweep(cx, None);
    cx.executor().advance_clock(Duration::from_millis(100));
    inspector.draw(cx, |window, _| {
        assert!(window.find("selected-app-missing").visible());
        assert!(window.try_find(APP_MISSING_CUE).is_none());
    });
}
