mod measurements;

use super::super::tests::{open, publish};
use crate::fixtures::FixtureStep;
use gpui_kit::{AppContext, Focusable, TestAppContext, px, size, test::TestWindowExt};
use std::time::Duration;

const BROWSER: &str = "app-row:/Fixture/Browser.app";
const EDITOR: &str = "app-row:/Fixture/Editor.app";
const HELPER: &str = "process-102-1";

#[gpui_kit::test]
fn unsupported_gpu_keeps_system_usage_and_does_not_capture_app_search(cx: &mut TestAppContext) {
    let (handle, view, mut fixture, at) = open(cx);
    publish(cx, &view, &mut fixture, at);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-3", cx);
        assert_eq!(window.find("gpu-device-usage").value(), Some("25%"));
        assert_eq!(
            window.find("gpu-device-usage").label(),
            Some("Mac 전체 GPU 사용률")
        );
        assert!(window.try_find("app-search").is_none());
        assert!(window.try_find(BROWSER).is_none());
        assert!(window.try_find("process-inspector").is_none());
        window.press("cmd-f", cx);
        assert!(view.read(cx).focus.is_focused(window));
        for tab in ["cmd-2", "cmd-4"] {
            window.press(tab, cx);
            assert!(window.find("app-search").visible());
            window.press("cmd-f", cx);
            assert!(
                view.read(cx)
                    .search_for(view.read(cx).resource().unwrap())
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
            assert!(window.find(BROWSER).visible());
            assert!(window.find("process-inspector").visible());
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn diagnosis_inspector_modes(cx: &mut TestAppContext) {
    let (handle, view, mut fixture, at) = open(cx);
    cx.simulate_window_resize(handle, size(px(1100.), px(1100.)));
    publish(cx, &view, &mut fixture, at);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-2", cx);
        window.click(BROWSER, cx);
        assert_eq!(window.find("process-inspector").label(), Some("Browser"));
        assert!(
            window.try_find("app-sort-fixed").is_some(),
            "CPU inspector must expose its default fixed-order control"
        );
        assert_eq!(window.find("app-sort-fixed").selected(), Some(true));
        window.click(HELPER, cx);
        assert!(
            window
                .find("selected-process")
                .label()
                .unwrap()
                .contains("4%")
        );
    })
    .unwrap();

    fixture.set_next(FixtureStep::RankCrossover);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(BROWSER).bounds().top() < window.find(EDITOR).bounds().top());
        window.click("app-sort-usage", cx);
        assert_eq!(window.find("app-sort-usage").selected(), Some(true));
        assert!(window.find(EDITOR).bounds().top() < window.find(BROWSER).bounds().top());
        assert_eq!(window.find("process-inspector").label(), Some("Browser"));
        assert!(
            window
                .find("selected-process")
                .label()
                .unwrap()
                .contains("PID 102")
        );
        window.click("app-pin", cx);
        assert_eq!(window.find("app-pin").selected(), Some(true));
        assert!(window.find(BROWSER).bounds().top() < window.find(EDITOR).bounds().top());
        window.press("cmd-4", cx);
        assert_eq!(window.find("app-sort-fixed").selected(), Some(true));
        assert!(
            window
                .find(BROWSER)
                .label()
                .unwrap()
                .contains("맨 위에 고정됨")
        );
        window.click("app-sort-name", cx);
        window.press("cmd-2", cx);
        assert_eq!(window.find("app-sort-usage").selected(), Some(true));
        window.click("app-pin", cx);
        assert!(window.find(EDITOR).bounds().top() < window.find(BROWSER).bounds().top());
        window.click("app-sort-name", cx);
        assert_eq!(window.find("app-sort-name").selected(), Some(true));
        assert!(window.find(BROWSER).bounds().top() < window.find(EDITOR).bounds().top());
        window.click("app-sort-fixed", cx);
        assert!(window.find(BROWSER).bounds().top() < window.find(EDITOR).bounds().top());

        window.press("cmd-f", cx);
        window.input("Renderer Helper", cx);
        assert!(window.try_find(EDITOR).is_none());
        assert!(window.try_find("process-101-1").is_none());
        assert!(window.find(HELPER).visible());
        assert_eq!(window.find("app-total-cpu").value(), Some("6%"));
        assert_eq!(window.find("app-total-memory").value(), Some("2.8 GB"));
        assert_eq!(window.find("app-total-read").value(), Some("0.20 MB/s"));
        assert_eq!(window.find("app-total-write").value(), Some("0.10 MB/s"));
        assert!(
            window
                .find("selected-process")
                .label()
                .unwrap()
                .contains("4%")
        );
        window.press("enter", cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(BROWSER).focused(), Some(true));
        window.press("enter", cx);
        assert_eq!(window.find("process-inspector").focused(), Some(true));
        window.press("escape", cx);
        assert_eq!(window.find(BROWSER).focused(), Some(true));

        window.press("cmd-f", cx);
        window.press("cmd-a", cx);
        window.press("backspace", cx);
        window.click("app-sort-usage", cx);
        window.click(BROWSER, cx);
        window.press("escape", cx);
    })
    .unwrap();

    fixture.set_next(FixtureStep::Steady);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(2));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(BROWSER).bounds().top() < window.find(EDITOR).bounds().top());
        assert_eq!(window.find(BROWSER).focused(), Some(true));
        assert_eq!(window.find("process-inspector").label(), Some("Browser"));
        assert!(
            window
                .find("selected-process")
                .label()
                .unwrap()
                .contains("PID 102")
        );
        window.press("down", cx);
        assert_eq!(window.find("process-inspector").label(), Some("Editor"));
        assert!(
            window.find(EDITOR).bounds().top() < window.find("background-app-group").bounds().top()
        );
        window.press("down", cx);
        assert_eq!(
            window.find("process-inspector").label(),
            Some("기타 프로세스")
        );
        window.press("up", cx);
        window.press("up", cx);
        assert_eq!(window.find(BROWSER).focused(), Some(true));
        window.click(HELPER, cx);
    })
    .unwrap();

    for (second, step) in [
        (3, FixtureStep::DeniedHelper),
        (4, FixtureStep::Gap),
        (5, FixtureStep::ExitAndReuse),
    ] {
        fixture.set_next(step);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(second));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let process = window.find("selected-process");
            let label = process.label().unwrap();
            match step {
                FixtureStep::DeniedHelper => {
                    let total = window.find("app-total-cpu");
                    assert_eq!(total.value(), Some("20% · 일부 측정: 권한 없음"));
                    let status = window.find("app-total-status");
                    assert!(status.visible());
                    assert_eq!(status.label(), Some("일부 측정 · 권한 없음"));
                    assert_eq!(label, "Renderer Helper · PID 102 · — · 권한 없음");
                }
                FixtureStep::Gap => {
                    assert!(label.contains("측정 불가"));
                    assert!(window.try_find("app-total-cpu").is_none());
                }
                FixtureStep::ExitAndReuse => {
                    assert_eq!(label, "PID 102 · 종료됨");
                    assert!(window.try_find(HELPER).is_none());
                    window.press("cmd-f", cx);
                    window.input("Renderer Helper", cx);
                    window.click("process-102-2", cx);
                    assert!(
                        window
                            .find("selected-process")
                            .label()
                            .unwrap()
                            .contains("4%")
                    );
                }
                _ => unreachable!(),
            }
        })
        .unwrap();
    }

    measurements::check(cx, (handle, view), at);
}
