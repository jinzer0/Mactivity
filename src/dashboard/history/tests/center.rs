use super::super::{ChartPoint, DashboardView, Resource, SampleKey};
use crate::{
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    live::LiveFeed,
};
use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, Entity, MouseButton, Pixels, Point, TestAppContext, point,
    px,
    test::{TestEventExt, TestWindowExt},
};
use mactivity::metrics::{Observation, Stamp};
use std::{sync::Arc, time::Duration};

mod first_alert;
mod marker;

const PLOT_WIDTH: Pixels = px(768.);
const ENDPOINTS: [(&str, u64, f32); 2] = [("history-60", 60, 639.), ("history-900", 900, 758.)];
const LEFT_AGE_AT_END: Duration = Duration::from_secs(11);
const CONNECTED_STEPS: [(u64, FixtureStep); 3] = [
    (LEFT_AGE_AT_END.as_secs(), FixtureStep::Rings(Some(50))),
    (10, FixtureStep::Rings(Some(80))),
    (0, FixtureStep::Gap),
];

struct RamChart<const N: usize> {
    window: AnyWindowHandle,
    view: Entity<DashboardView>,
    end: Stamp,
    keys: [SampleKey; N],
}

impl<const N: usize> RamChart<N> {
    fn open(cx: &mut TestAppContext, steps: [(u64, FixtureStep); N]) -> Self {
        let (feed, publish) = LiveFeed::manual();
        let session = feed.session().clone();
        let (window, view) = cx.update(|cx| {
            crate::initialize(cx);
            cx.set_reduce_motion(true);
            gpui_kit::open_window(crate::window_options(false, cx), cx, |window, cx| {
                cx.new(|cx| DashboardView::new(window, cx).with_history(Some(session)))
            })
            .unwrap()
        });
        let end = Stamp {
            at: cx.executor().now() - Duration::from_secs(4),
            epoch: 0,
        };
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let keys = steps.map(|(age, step)| {
            let stamp = Stamp {
                at: end.at - Duration::from_secs(age),
                ..end
            };
            fixture.set_next(step);
            let sample = fixture.sample(stamp).unwrap();
            let key = sample.key();
            let update = Arc::new(Ok(sample));
            publish(stamp, Arc::clone(&update));
            cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(update, cx)));
            key
        });
        cx.update_window(window, |_, win, cx| {
            win.press("cmd-4", cx);
            win.click("history-900", cx);
        })
        .unwrap();
        cx.run_until_parked();

        // Set the canvas width, not the surrounding window or chart border width.
        let viewport = cx
            .update_window(window, |_, win, cx| {
                win.render_frame(cx);
                let mut viewport = win.viewport_size();
                viewport.width += PLOT_WIDTH - view.read(cx).history.bounds.get().size.width;
                viewport
            })
            .unwrap();
        cx.simulate_window_resize(window, viewport);
        Self {
            window,
            view,
            end,
            keys,
        }
    }

    fn click_in_range(
        &self,
        cx: &mut TestAppContext,
        (range, seconds, expected_x): (&'static str, u64, f32),
        position: impl FnOnce(Bounds<Pixels>, &[ChartPoint]) -> Point<Pixels>,
    ) {
        let window = self.window;
        self.select_final_record_in_range(cx, range);
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert!(win.find("history-missing").visible());
            let dashboard = self.view.read(cx);
            assert_eq!(dashboard.selected_history_key(), self.keys.last().copied());
            let inspection = dashboard.history.inspection.as_ref().unwrap();
            assert_eq!(inspection.query.resource, Resource::Ram);
            assert_eq!(inspection.query.end, self.end);
            assert_eq!(inspection.query.span, Duration::from_secs(seconds));
            let chart = win.find("history-chart");
            assert!(chart.visible());
            let bounds = dashboard.history.bounds.get();
            assert_eq!(bounds.size.width, PLOT_WIDTH, "{range}: canvas width");
            let at = position(bounds, &inspection.chart.points);
            assert_eq!(at.x - bounds.origin.x, px(expected_x), "{range}");
            assert!(chart.bounds().contains(&at));
            win.pointer_move(at, None, cx);
            win.pointer_down(at, MouseButton::Left, cx);
            win.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn select_final_record_in_range(&self, cx: &mut TestAppContext, range: &'static str) {
        cx.update_window(self.window, |_, win, cx| {
            win.click(range, cx);
            win.press("end", cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn selection(&self, cx: &mut TestAppContext) -> (Option<SampleKey>, Option<String>, bool) {
        cx.update_window(self.window, |_, win, cx| {
            win.render_frame(cx);
            let reading = win
                .try_find("history-total")
                .filter(|total| total.visible())
                .and_then(|total| total.value().map(str::to_owned));
            let shows_gap = win.try_find("history-gap").is_some();
            (
                self.view.read(cx).selected_history_key(),
                reading,
                shows_gap,
            )
        })
        .unwrap()
    }
}

fn plot_position(bounds: Bounds<Pixels>, x: f64, percent: f64) -> Point<Pixels> {
    // The 3px painted square leaves a 1.5px inset on each axis.
    let diameter = px(3.);
    let inset = diameter / 2.;
    bounds.origin
        + point(
            inset + (bounds.size.width - diameter) * f32::from(Pixels::from(x)),
            inset
                + (bounds.size.height - diameter) * (1. - f32::from(Pixels::from(percent / 100.))),
        )
}

#[gpui_kit::test]
fn recovery9_isolated_point_center(cx: &mut TestAppContext) {
    let chart = RamChart::open(
        cx,
        [(10, FixtureStep::Rings(Some(50))), (0, FixtureStep::Gap)],
    );
    let [sample, gap] = chart.keys;
    let actual = ENDPOINTS.map(|case @ (range, _, _)| {
        chart.click_in_range(cx, case, |bounds, points| {
            let [dot, last] = points else {
                panic!("{range}: expected only the isolated dot and the final gap");
            };
            assert_eq!([dot.key, last.key], [sample, gap]);
            assert!(!dot.connects && !last.connects);
            assert!(matches!(last.value, Observation::Missing(_)));
            let Observation::Measured(percent) = dot.value else {
                panic!("{range}: isolated dot must be measured");
            };
            let center = plot_position(bounds, dot.x, percent);
            assert_eq!(center.y, bounds.center().y, "{range}: 50% axis midpoint");
            center
        });
        (range, chart.selection(cx))
    });
    assert_eq!(
        actual,
        ENDPOINTS.map(|(range, _, _)| (range, (Some(sample), Some("50%".to_owned()), false))),
        "center click must select isolated sample"
    );
}

fn connected_segment(points: &[ChartPoint], keys: [SampleKey; 3]) -> [f64; 2] {
    let [a, b, gap] = points else {
        panic!("expected A, connected B, and the final gap");
    };
    assert_eq!([a.key, b.key, gap.key], keys);
    assert!(!a.connects && b.connects && !gap.connects);
    assert_eq!(a.value, Observation::Measured(50.));
    assert_eq!(b.value, Observation::Measured(80.));
    assert!(matches!(gap.value, Observation::Missing(_)));
    [a.x, b.x]
}

#[gpui_kit::test]
fn recovery10_segment_endpoint(cx: &mut TestAppContext) {
    let chart = RamChart::open(cx, CONNECTED_STEPS);
    let [_, b, _] = chart.keys;
    let actual = ENDPOINTS.map(|case @ (range, _, _)| {
        chart.click_in_range(cx, case, |bounds, points| {
            let [_, b_x] = connected_segment(points, chart.keys);
            plot_position(bounds, b_x, 80.)
        });
        (range, chart.selection(cx))
    });
    assert_eq!(
        actual,
        ENDPOINTS.map(|(range, _, _)| (range, (Some(b), Some("80%".to_owned()), false))),
        "connected endpoint must select B"
    );
}

#[gpui_kit::test]
fn recovery10_right_after_cursor(cx: &mut TestAppContext) {
    let chart = RamChart::open(cx, CONNECTED_STEPS);
    let [a, b, gap] = chart.keys;
    chart.click_in_range(cx, ("history-60", 60, 632.625), |bounds, points| {
        let [a_x, b_x] = connected_segment(points, chart.keys);
        let start = plot_position(bounds, a_x, 50.);
        let end = plot_position(bounds, b_x, 80.);
        point((start.x + end.x) / 2., (start.y + end.y) / 2.)
    });
    assert_eq!(
        chart.selection(cx),
        (Some(a), Some("50%".to_owned()), false),
        "segment midpoint must select A"
    );

    // A is 900.050s old, while B remains in range at 899.050s.
    let a_at = chart.end.at - LEFT_AGE_AT_END;
    let executor = cx.executor();
    executor.advance_clock(a_at + Duration::from_millis(900_050) - executor.now());
    cx.run_until_parked();
    cx.update_window(chart.window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-expired").visible());
        assert!(win.try_find("history-total").is_none());
        let dashboard = chart.view.read(cx);
        assert_eq!(dashboard.selected_history_key(), None);
        let inspection = dashboard.history.inspection.as_ref().unwrap();
        assert_eq!(inspection.chart.keys, [b, gap]);
        win.press("right", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        chart.selection(cx),
        (Some(b), Some("80%".to_owned()), false),
        "expired cursor must advance to B"
    );
}
