use super::{DashboardView, SampleKey};
use crate::{
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    live::LiveFeed,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, TestAppContext, WindowVisibility, point, px,
    test::TestWindowExt,
};
use mactivity::metrics::Stamp;
use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

mod gap_right;

struct Chart {
    window: AnyWindowHandle,
    view: Entity<DashboardView>,
    feed: LiveFeed,
    end: Stamp,
    oldest: SampleKey,
    first: SampleKey,
    last: SampleKey,
}

impl Chart {
    fn open(cx: &mut TestAppContext, tab: &'static str, last: FixtureStep) -> Self {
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
        cx.update_window(window, |_, win, cx| {
            win.press(tab, cx);
            win.click("history-900", cx);
            assert!(win.find("history-empty").visible());
            assert!(win.try_find("history-time").is_none());
            win.press("escape", cx);
        })
        .unwrap();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let samples = [
            (620, FixtureStep::Steady),
            (600, FixtureStep::Steady),
            (0, last),
        ];
        let [oldest, first, last] = samples.map(|(age, step)| {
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
        cx.update_window(window, |_, win, cx| win.click("history-900", cx))
            .unwrap();
        cx.run_until_parked();
        Self {
            window,
            view,
            feed,
            end,
            oldest,
            first,
            last,
        }
    }

    fn check(&self, cx: &mut TestAppContext, expected: &[SampleKey]) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, win, cx| {
            win.render_frame(cx);
            assert!(win.find("history-chart").visible());
            self.check_plot(cx, expected);
        })
        .unwrap();
    }

    fn check_plot(&self, cx: &App, expected: &[SampleKey]) {
        let inspection = self.view.read(cx).history.inspection.as_ref().unwrap();
        assert_eq!(inspection.query.end, self.end);
        let plot = &inspection.chart;
        let plotted: Vec<_> = plot.points.iter().map(|point| point.key).collect();
        assert_eq!(plotted, expected, "frozen chart");
        assert_eq!(plot.keys, expected, "keyboard navigation");
    }
}

#[gpui_kit::test]
fn diagnosis_gap_expiry(cx: &mut TestAppContext) {
    let chart = Chart::open(cx, "cmd-2", FixtureStep::Gap);
    cx.update_window(chart.window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-missing").visible());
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
        win.click("history-chart", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(19));
    chart.check(cx, &[chart.first, chart.last]);
    cx.update_window(chart.window, |_, win, _| {
        assert!(win.find("history-gap").visible());
        assert!(win.try_find("history-total").is_none());
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_millis(1));
    chart.check(cx, &[chart.last]);

    // The worker still sees the old publications on its own clock. Neither a
    // late Found nor a subsequent query may restore the expired observation.
    cx.update_window(chart.window, |_, win, cx| win.press("home", cx))
        .unwrap();
    chart.check(cx, &[chart.last]);
    cx.update_window(chart.window, |_, win, cx| {
        assert!(win.find("history-expired").visible());
        assert!(win.try_find("history-time").is_none());
        assert!(
            win.try_find("history-leader:/Fixture/Browser.app")
                .is_none()
        );
        win.press("end", cx);
    })
    .unwrap();
    chart.check(cx, &[chart.last]);
    cx.executor().advance_clock(Duration::from_millis(599_999));
    chart.check(cx, &[chart.last]);
    cx.update_window(chart.window, |_, win, _| {
        assert!(win.find("history-missing").visible());
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_millis(1));
    chart.check(cx, &[]);
    cx.update_window(chart.window, |_, win, _| {
        assert!(win.find("history-expired").visible());
        assert!(win.try_find("history-missing").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn diagnosis_loading_chart_expiry(cx: &mut TestAppContext) {
    let chart = Chart::open(cx, "cmd-4", FixtureStep::Rings(Some(73)));
    cx.executor().advance_clock(Duration::from_millis(276_001));
    chart.check(cx, &[chart.first, chart.last]);
    cx.update_window(chart.window, |_, win, cx| {
        assert_eq!(win.find("history-total").value(), Some("73%"));
        win.press("home", cx);
        // Withhold the reply, leaving the view waiting across the deadline.
        chart.feed.session().cancel_history();
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(20));
    chart.check(cx, &[chart.last]);
    cx.update_window(chart.window, |_, win, cx| {
        assert!(win.find("history-loading").visible());
        assert!(win.try_find("history-time").is_none());
        win.press("home", cx);
        win.press("end", cx);
    })
    .unwrap();
    chart.check(cx, &[chart.last]);
    cx.update_window(chart.window, |_, win, _| {
        assert_eq!(win.find("history-total").value(), Some("73%"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn recovery9_hidden_chart_expiry(cx: &mut TestAppContext) {
    let chart = Chart::open(cx, "cmd-4", FixtureStep::Rings(Some(73)));
    chart.check(cx, &[chart.oldest, chart.first, chart.last]);
    cx.update(|cx| {
        assert_eq!(chart.view.read(cx).selected_history_key(), Some(chart.last));
    });
    let notifications = Rc::new(Cell::new(0));
    let count = Rc::clone(&notifications);
    let _observer = cx.update(|cx| cx.observe(&chart.view, move |_, _| count.set(count.get() + 1)));

    cx.simulate_window_visibility_change(chart.window, WindowVisibility::Hidden);
    // Drain transition effects before the first expiry at 276s + 1ns.
    cx.executor().advance_clock(Duration::from_secs(275));
    cx.run_until_parked();
    notifications.set(0);

    // No new publications or input: cross the 276s and 296s deadlines separately.
    let hidden_notifications = [2, 20].map(|seconds| {
        cx.executor().advance_clock(Duration::from_secs(seconds));
        cx.run_until_parked();
        notifications.replace(0)
    });

    cx.simulate_window_visibility_change(chart.window, WindowVisibility::Visible);
    cx.run_until_parked();
    cx.update_window(chart.window, |_, win, cx| {
        // Inspect the restore frame without forcing a refresh.
        assert!(win.find("history-chart").visible());
        chart.check_plot(cx, &[chart.last]);
        assert_eq!(chart.view.read(cx).selected_history_key(), Some(chart.last));
        assert_eq!(win.find("history-total").value(), Some("73%"));
    })
    .unwrap();
    assert_eq!(
        hidden_notifications,
        [0, 0],
        "hidden chart must not refresh"
    );
}
