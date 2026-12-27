use super::{DashboardView, Resource, plot_position};
use crate::{
    dashboard_model::DashboardStream,
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStream},
    live::LiveFeed,
};
use gpui_kit::{AppContext, TestAppContext, px, test::TestWindowExt};
use mactivity::{
    metrics::{Interval, Observation, Stamp},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

#[gpui_kit::test]
fn recovery13_first_alert_plot(cx: &mut TestAppContext) {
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
    let start = cx.executor().now() - Duration::from_secs(64);
    let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    let mut alert_key = None;
    for elapsed in 0..=60 {
        let offset = Duration::from_secs(elapsed);
        let stamp = Stamp {
            at: start + offset,
            epoch: 0,
        };
        let previous = Stamp {
            at: stamp.at - Duration::from_secs(1),
            ..stamp
        };
        let percent = match elapsed {
            10..=19 => 70.,
            30..=60 => 90.,
            _ => 40.,
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (
                    Interval::between(previous, stamp).unwrap(),
                    Observation::Measured(percent),
                ),
                used_bytes: Observation::Measured(8_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: None,
            },
        );
        let sample = stream.present(frame.with_wall_time(wall + offset)).unwrap();
        if let Some(event) = sample.events().iter().find(|e| e.resource == Resource::Cpu) {
            alert_key = Some(event.sample.key());
        }
        let update = Arc::new(Ok(sample));
        publish(stamp, Arc::clone(&update));
        if elapsed == 60 {
            cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(update, cx)));
        }
    }
    let alert_key = alert_key.expect("continuous high CPU must produce an alert key");
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(win.find("view-title").label(), Some("대시보드"));
        assert!(win.try_find("history-chart").is_none());
        assert_eq!(view.read(cx).history.bounds.get().size.width, px(0.));
        view.update(cx, |view, cx| {
            view.open_alert_history(Resource::Cpu, Some(alert_key), win, cx);
        });
        win.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        let dashboard = view.read(cx);
        assert_eq!(dashboard.selected_history_key(), Some(alert_key));
        let reading = win.find("history-total");
        assert!(reading.visible());
        assert_eq!(reading.value(), Some("90%"));
        let inspection = dashboard.history.inspection.as_ref().unwrap();
        let span = Duration::from_secs(15 * 60);
        assert_eq!(inspection.query.span, span);
        assert_eq!(inspection.query.resource, Resource::Cpu);
        let chart = win.find("history-chart");
        let bounds = dashboard.history.bounds.get();
        assert!(chart.visible() && bounds.size.width > px(0.));

        // Observe the connected line passed to paint, not the full-resolution
        // cursor data. Probe the middle of each plateau to allow decimation.
        let [rise, dip] = [45.5, 35.5].map(|age| 1. - age / span.as_secs_f64());
        let [rise_at, dip_at] = [(rise, 70.), (dip, 40.)].map(|(x, y)| plot_position(bounds, x, y));
        assert!(chart.bounds().contains(&rise_at) && chart.bounds().contains(&dip_at));
        assert!(dip_at.x - rise_at.x >= px(2.), "plateaus must be resolvable");
        for (x, expected) in [(rise, 70.), (dip, 40.)] {
            let plotted = inspection.chart.points.windows(2).find_map(|pair| {
                let [left, right] = pair else {
                    return None;
                };
                let (Observation::Measured(from), Observation::Measured(to)) =
                    (left.value, right.value)
                else {
                    return None;
                };
                (right.connects && (left.x..right.x).contains(&x))
                    .then(|| from + (to - from) * ((x - left.x) / (right.x - left.x)))
            });
            assert!(
                plotted.is_some_and(|actual| (actual - expected).abs() < 0.5),
                "first alert plot must preserve visible changes: expected {expected}% at x={x}, got {plotted:?}"
            );
        }
    })
    .unwrap();
}
