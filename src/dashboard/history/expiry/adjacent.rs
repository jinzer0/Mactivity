use super::{DashboardView, SampleKey, Selection, Target};
use crate::{
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
    live::LiveFeed,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, TestAppContext, Window, test::TestWindowExt,
};
use mactivity::metrics::Stamp;
use std::{sync::Arc, time::Duration};

const FIRST_AGE: Duration = Duration::from_secs(4);
const PEAK_STEPS: [FixtureStep; 4] = [
    FixtureStep::Rings(Some(90)),
    FixtureStep::Rings(Some(80)),
    FixtureStep::Rings(Some(50)),
    FixtureStep::Gap,
];

fn open_ram_history(
    cx: &mut TestAppContext,
    steps: [FixtureStep; 4],
) -> (AnyWindowHandle, Entity<DashboardView>, [SampleKey; 4]) {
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
    let start = cx.executor().now() - FIRST_AGE;
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let [first, second, third, last] = steps;
    let keys = [(0, first), (100, second), (200, third), (300, last)].map(|(offset_ms, step)| {
        let stamp = Stamp {
            at: start + Duration::from_millis(offset_ms),
            epoch: 0,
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
    (window, view, keys)
}

#[gpui_kit::test]
fn recovery6_adjacent_sample_survives_first_expiry(cx: &mut TestAppContext) {
    let flat = FixtureStep::Rings(Some(50));
    let (window, view, [a, b, c, gap]) = open_ram_history(cx, [flat, flat, flat, FixtureStep::Gap]);
    cx.update_window(window, |_, win, cx| {
        assert_eq!(view.read(cx).selected_history_key(), Some(gap));
        win.press("left", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let view = view.read(cx);
        assert_eq!(view.selected_history_key(), Some(c));
        let chart = &view.history.inspection.as_ref().unwrap().chart;
        let plotted: Vec<_> = chart.points.iter().map(|point| point.key).collect();
        assert_eq!(plotted, [a, c, gap], "B must be compacted out of the plot");
    });

    // A is 900.050s old, while B is still retained at 899.950s.
    cx.executor()
        .advance_clock(Duration::from_millis(900_050) - FIRST_AGE);
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        let dashboard = view.read(cx);
        assert_eq!(dashboard.selected_history_key(), Some(c));
        let chart = &dashboard.history.inspection.as_ref().unwrap().chart;
        assert!(
            chart.points.iter().all(|point| point.key != a),
            "A must expire before stepping left from C"
        );
        win.press("left", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            view.read(cx).selected_history_key(),
            Some(b),
            "Left from C must select the still-retained B after A expires"
        );
        assert_eq!(win.find("history-total").value(), Some("50%"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn recovery7_retained_peak_after_first_expiry(cx: &mut TestAppContext) {
    let (window, view, [_, b, _, _]) = open_ram_history(cx, PEAK_STEPS);
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        let dashboard = view.read(cx);
        let chart = &dashboard.history.inspection.as_ref().unwrap().chart;
        assert!(chart.keys.contains(&b));
        assert!(
            chart.points.iter().all(|point| point.key != b),
            "B must be compacted out of the plot"
        );
        assert_eq!(win.find("history-peak").label(), Some("최고점 90%"));
    })
    .unwrap();

    cx.executor()
        .advance_clock(Duration::from_millis(900_050) - FIRST_AGE);
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            win.find("history-peak").label(),
            Some("최고점 80%"),
            "retained peak must be 80%"
        );
        win.click("history-peak", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(view.read(cx).selected_history_key(), Some(b));
        assert_eq!(win.find("history-total").value(), Some("80%"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn recovery9_right_after_expired_peak(cx: &mut TestAppContext) {
    assert_right_after_first_expiry(
        cx,
        |win, cx| win.click("history-peak", cx),
        "right must select remaining sample",
    );
}

#[gpui_kit::test]
fn recovery10_right_after_home(cx: &mut TestAppContext) {
    assert_right_after_first_expiry(
        cx,
        |win, cx| win.press("home", cx),
        "expired Home must advance to B",
    );
}

#[gpui_kit::test]
fn recovery14_home_expired_on_accept(cx: &mut TestAppContext) {
    let (window, view, [a, b, c, gap]) = open_ram_history(cx, PEAK_STEPS);
    let first_at = cx.executor().now() - FIRST_AGE;
    let projected_at = first_at + Duration::from_millis(899_990);
    let accepted_at = first_at + Duration::from_millis(900_050);

    // Drive Home's query synchronously so the clock crosses expiry between
    // projection and acceptance, not after the view has displayed A.
    let (reply, accept) = cx.update(|cx| {
        view.update(cx, |dashboard, _| {
            let inspection = dashboard.history.inspection.as_mut().unwrap();
            inspection.query.target = Target::First;
            dashboard
                .history
                .session
                .as_ref()
                .unwrap()
                .project_history_for_test(inspection.query, projected_at)
                .unwrap()
        })
    });
    assert!(matches!(
        &reply.selection,
        Selection::Found { sample, .. } if sample.key() == a
    ));

    cx.executor()
        .advance_clock(accepted_at.duration_since(cx.executor().now()));
    let reply = accept(reply, accepted_at).expect("the Home request is still current");
    assert!(
        !matches!(&reply.selection, Selection::Found { sample, .. } if sample.key() == a),
        "acceptance must not deliver expired A as a found sample"
    );
    cx.update(|cx| view.update(cx, |view, cx| view.apply_history(reply, cx)));

    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-expired").visible());
        assert!(win.try_find("history-total").is_none());
        let inspection = view.read(cx).history.inspection.as_ref().unwrap();
        assert_eq!(inspection.chart.keys, [b, c, gap]);
        win.press("right", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            view.read(cx).selected_history_key(),
            Some(b),
            "late Home reply must navigate to B"
        );
        assert_eq!(win.find("history-total").value(), Some("80%"));
    })
    .unwrap();
}

fn assert_right_after_first_expiry(
    cx: &mut TestAppContext,
    select_first: impl FnOnce(&mut Window, &mut App),
    right_failure: &str,
) {
    let (window, view, [a, b, c, gap]) = open_ram_history(cx, PEAK_STEPS);
    cx.update_window(window, |_, win, cx| select_first(win, cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(view.read(cx).selected_history_key(), Some(a));
        assert_eq!(win.find("history-total").value(), Some("90%"));
    })
    .unwrap();

    // A is 900.050s old, while B is still retained at 899.950s.
    cx.executor()
        .advance_clock(Duration::from_millis(900_050) - FIRST_AGE);
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-expired").visible());
        let inspection = view.read(cx).history.inspection.as_ref().unwrap();
        assert_eq!(inspection.chart.keys, [b, c, gap]);
        win.press("right", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            view.read(cx).selected_history_key(),
            Some(b),
            "{right_failure}"
        );
        assert_eq!(win.find("history-total").value(), Some("80%"));
    })
    .unwrap();
}
