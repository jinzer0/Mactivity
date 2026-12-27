use super::Chart;
use crate::fixtures::FixtureStep;
use gpui_kit::{AppContext, TestAppContext, point, px, test::TestWindowExt};
use std::time::Duration;

#[gpui_kit::test]
fn recovery12_expired_gap_right(cx: &mut TestAppContext) {
    let chart = Chart::open(cx, "cmd-2", FixtureStep::Gap);
    cx.update_window(chart.window, |_, win, cx| {
        win.render_frame(cx);
        let height = win.find("history-chart").bounds().size.height;
        win.click_at("history-chart", point(px(20.), height / 2.), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(chart.window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-gap").visible());
    })
    .unwrap();

    cx.executor().advance_clock(Duration::from_secs(277));
    chart.check(cx, &[chart.first, chart.last]);
    cx.update_window(chart.window, |_, win, cx| {
        assert!(win.find("history-expired").visible());
        win.press("left", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(chart.window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-expired").visible());
        assert_eq!(chart.view.read(cx).selected_history_key(), None);
        win.press("right", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(chart.window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            chart.view.read(cx).selected_history_key(),
            Some(chart.first),
            "expired gap must advance to first retained sample"
        );
        let reading = win.find("history-total");
        assert!(reading.visible());
        assert_eq!(reading.value(), Some("42%"));
    })
    .unwrap();
}
