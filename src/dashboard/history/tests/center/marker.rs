use super::{CONNECTED_STEPS, ENDPOINTS, PLOT_WIDTH, RamChart, connected_segment, plot_position};
use crate::live::query::Target;
use gpui_kit::{
    AppContext, MouseButton, TestAppContext, point, px,
    test::{TestEventExt, TestWindowExt},
};
use std::time::Duration;

#[gpui_kit::test]
fn recovery18_selected_marker(cx: &mut TestAppContext) {
    for offset in [0., -0.5, 0.5] {
        check_marker_click(cx, MarkerTiming::Selected, offset);
    }
}

#[gpui_kit::test]
fn recovery19_pending_marker(cx: &mut TestAppContext) {
    for offset in [0., -0.5, 0.5] {
        check_marker_click(cx, MarkerTiming::Pending, offset);
    }
}

enum MarkerTiming {
    Selected,
    Pending,
}

fn check_marker_click(cx: &mut TestAppContext, timing: MarkerTiming, offset: f32) {
    let chart = RamChart::open(cx, CONNECTED_STEPS);
    let [_, b, gap] = chart.keys;
    let expected = (Some(b), Some("80%".to_owned()), false);
    let actual = ENDPOINTS.map(|(range, seconds, _)| {
        cx.update_window(chart.window, |_, win, cx| win.click(range, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(chart.window, |_, win, cx| {
            win.render_frame(cx);
            assert!(win.find("history-missing").visible(), "{range}");
            assert_eq!(chart.view.read(cx).selected_history_key(), Some(gap));
            win.press("left", cx);
        })
        .unwrap();
        if let MarkerTiming::Selected = timing {
            cx.run_until_parked();
            assert_eq!(chart.selection(cx), expected, "{range}: left must select B");
        }

        let off_marker = cx
            .update_window(chart.window, |_, win, cx| {
                win.render_frame(cx);
                let dashboard = chart.view.read(cx);
                let inspection = dashboard.history.inspection.as_ref().unwrap();
                assert_eq!(inspection.query.span, Duration::from_secs(seconds));
                let bounds = dashboard.history.bounds.get();
                assert_eq!(bounds.size.width, PLOT_WIDTH, "{range}: canvas width");
                let [_, b_x] = connected_segment(&inspection.chart.points, chart.keys);
                // Intersect the marker with the top grid line, not the 80% endpoint.
                let marker = plot_position(bounds, b_x, 100.);
                if let MarkerTiming::Pending = timing {
                    assert!(win.find("history-loading").visible(), "{range}");
                    assert_eq!(dashboard.selected_history_key(), None, "{range}");
                    assert!(inspection.selection.is_none(), "{range}");
                    assert!(
                        matches!(inspection.query.target, Target::Sample(key) if key == b),
                        "{range}: left must request B"
                    );
                    assert_eq!(
                        inspection
                            .cursor_x()
                            .map(|x| plot_position(bounds, f64::from(x), 100.)),
                        Some(marker),
                        "{range}: the pending frame must draw the B marker"
                    );
                }
                let off_marker = marker + point(px(2.), px(0.));
                // Keep the original center hit and exercise both sides of the painted stroke.
                let marker = if offset == 0. {
                    marker
                } else {
                    plot_position(bounds, b_x, 95.) + point(px(offset), px(0.))
                };
                let plot = win.find("history-chart");
                assert!(plot.visible() && plot.bounds().contains(&marker));
                assert!(plot.bounds().contains(&off_marker));
                let plot_focus = dashboard.history.chart.clone();
                let toggle_focus = dashboard.history.toggle.clone();

                win.pointer_move(marker, None, cx);
                win.pointer_down(marker, MouseButton::Left, cx);
                // Mouse-down already focuses the plot. Only the click handler
                // should restore that focus after this transfer.
                toggle_focus.focus(win, cx);
                assert!(!plot_focus.is_focused(win), "{range}: focus moved");
                win.pointer_up(marker, MouseButton::Left, cx);
                assert!(
                    plot_focus.is_focused(win),
                    "{range}: marker click delivered"
                );
                off_marker
            })
            .unwrap();
        cx.run_until_parked();
        let after_marker = chart.selection(cx);

        // Just right of B is an unconnected interval before the final gap.
        cx.update_window(chart.window, |_, win, cx| {
            win.render_frame(cx);
            let origin = win.find("history-chart").bounds().origin;
            win.click_at("history-chart", off_marker - origin, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            chart.selection(cx),
            (None, None, true),
            "{range}: off-marker time click must show a gap"
        );
        (range, after_marker)
    });
    let failure = match timing {
        MarkerTiming::Selected => "clicking the selected marker must keep B",
        MarkerTiming::Pending => "clicking the pending marker must keep B",
    };
    assert_eq!(
        actual,
        ENDPOINTS.map(|(range, _, _)| (range, expected.clone())),
        "{failure} (offset {offset}px)"
    );
}
