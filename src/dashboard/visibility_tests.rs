use super::tests::{open, publish};
use crate::fixtures::FixtureStep;
use gpui_kit::{AppContext, TestAppContext, WindowVisibility, test::TestWindowExt};
use std::{cell::Cell, rc::Rc, time::Duration};

#[gpui_kit::test]
fn hidden_samples_stop_dashboard_notifications_until_visible(cx: &mut TestAppContext) {
    let (handle, view, mut fixture, at) = open(cx);
    let notifications = Rc::new(Cell::new(0));
    let count = Rc::clone(&notifications);
    let _observer = cx.update(|cx| cx.observe(&view, move |_, _| count.set(count.get() + 1)));
    publish(cx, &view, &mut fixture, at);
    assert_eq!(notifications.replace(0), 1, "initial sample");

    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    for second in 1..=3 {
        publish(cx, &view, &mut fixture, at + Duration::from_secs(second));
    }
    assert_eq!(notifications.get(), 0, "three hidden samples");

    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    notifications.set(0);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(4));
    assert_eq!(notifications.get(), 1, "next visible sample");
}

#[gpui_kit::test]
fn restored_dashboard_shows_latest_selected_fill_without_replaying_hidden_motion(
    cx: &mut TestAppContext,
) {
    const BROWSER: &str = "app-row:/Fixture/Browser.app";
    let (handle, view, mut fixture, at) = open(cx);
    publish(cx, &view, &mut fixture, at);
    cx.update_window(handle, |_, window, cx| {
        window.press("cmd-2", cx);
        window.click(BROWSER, cx);
        assert_eq!(
            window.within(BROWSER).find("app-metric").label(),
            Some("24%")
        );
    })
    .unwrap();

    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    fixture.set_next(FixtureStep::RankCrossover);
    publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);

    // Inspect the restore frame itself: render_frame would force a refresh.
    cx.update_window(handle, |_, window, _| {
        let inspector = window.find("process-inspector");
        assert_eq!(inspector.label(), Some("Browser"));
        assert_eq!(inspector.focused(), Some(true));
        let browser = window.within(BROWSER);
        assert_eq!(browser.find("app-metric").label(), Some("6%"));
        let fill = browser.find("selected-app-fill").bounds().size.width
            / browser.find("selected-app-bar").bounds().size.width;
        assert!((fill - 0.06).abs() < 0.01, "restored fill: {fill}");
    })
    .unwrap();
}
