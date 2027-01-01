use crate::{
    dashboard_model::DashboardStream,
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStep, FixtureStream},
    live::LiveFeed,
    start_monitor,
};
use gpui_kit::{
    AppContext, TestAppContext,
    component::{Theme, ThemeMode},
    point, px, size,
    test::TestWindowExt,
};
use mactivity::{
    apps::Owner,
    metrics::{Interval, Observation, Stamp},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

mod center;
mod diagnosis;

#[gpui_kit::test]
fn leader_selection_survives_history_and_live_rank_change(cx: &mut TestAppContext) {
    let (feed, publish) = LiveFeed::manual();
    let window = cx.update(|cx| {
        crate::initialize(cx);
        assert!(start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut tick = Stamp {
        at: Instant::now() - Duration::from_secs(4),
        epoch: 0,
    };
    let mut show = |cx: &mut TestAppContext, step| {
        fixture.set_next(step);
        publish(tick, Arc::new(fixture.sample(tick)));
        tick.at += Duration::from_secs(1);
        cx.run_until_parked();
    };

    for (width, height) in [(1100., 720.), (720., 600.)] {
        cx.simulate_window_resize(window, size(px(width), px(height)));
        show(cx, FixtureStep::Steady);
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            win.click("leader-CPU:/Fixture/Browser.app", cx);
            assert_eq!(win.find("process-inspector").label(), Some("Browser"));
            assert_eq!(win.find("app-total-cpu").value(), Some("24%"));
            win.click("history-inspect", cx);
        })
        .unwrap();
        cx.run_until_parked();
        show(cx, FixtureStep::RankCrossover);
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert_eq!(
                win.find("history-leader:/Fixture/Browser.app").value(),
                Some("24%")
            );
            win.click("history-live", cx);
            assert!(win.try_find("history-time").is_none());
            assert_eq!(win.find("process-inspector").label(), Some("Browser"));
            assert_eq!(win.find("app-total-cpu").value(), Some("6%"));
            win.press("cmd-1", cx);
            let leader = win.find("leader-CPU:/Fixture/Editor.app");
            assert!(leader.visible());
            assert!(leader.label().unwrap().contains("32%"));
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn diagnosis_time_cursor(cx: &mut TestAppContext) {
    let (feed, publish) = LiveFeed::manual();
    let window = cx.update(|cx| {
        crate::initialize(cx);
        assert!(start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    let end = Stamp {
        at: Instant::now() - Duration::from_secs(4),
        epoch: 0,
    };
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let [expected_clock, short_start, long_start] = [0, 60, 900].map(|age| {
        let local = std::process::Command::new("/bin/date")
            .args(["-r", &(1_800_000_000 - age).to_string(), "+%H:%M:%S"])
            .output()
            .unwrap();
        assert!(local.status.success());
        String::from_utf8(local.stdout).unwrap().trim().to_owned()
    });
    for remaining in (0..=32).rev() {
        let stamp = Stamp {
            at: end.at - Duration::from_secs(remaining),
            ..end
        };
        let previous = Stamp {
            at: stamp.at - Duration::from_secs(1),
            ..stamp
        };
        let peak = (1..=31).contains(&remaining);
        fixture.set_next(if peak {
            FixtureStep::RankCrossover
        } else {
            FixtureStep::Steady
        });
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (
                    Interval::between(previous, stamp).unwrap(),
                    Observation::Measured(if peak { 90. } else { 40. }),
                ),
                used_bytes: Observation::Measured(8_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: (remaining == 0).then(|| Owner::App("/Fixture/Editor.app".into())),
            },
        );
        publish(
            stamp,
            Arc::new(stream.present(frame.with_wall_time(wall - Duration::from_secs(remaining)))),
        );
    }
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-2", cx);
        assert!(
            win.try_find("history-inspect").is_some(),
            "CPU detail must expose a keyboard-accessible history entry"
        );
        assert_eq!(win.find("history-900").label(), Some("15분 기록 보기"));
        assert!(win.try_find("history-60").is_none());
        win.click("history-900", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            win.find("history-time").value(),
            Some(expected_clock.as_str())
        );
        assert_eq!(
            win.find("history-end").value(),
            Some(expected_clock.as_str())
        );
        assert_eq!(win.find("history-start").value(), Some(long_start.as_str()));
        assert_eq!(
            win.find("history-live").label(),
            Some("실시간으로 돌아가기")
        );
        assert_eq!(win.find("history-next").disabled(), Some(true));
        win.click("history-previous", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let previous_clock = cx
        .update_window(window, |_, win, cx| {
            win.render_frame(cx);
            let clock = win.find("history-time").value().unwrap().to_owned();
            assert_ne!(clock, expected_clock);
            assert_eq!(win.find("history-total").value(), Some("90%"));
            win.click("history-60", cx);
            clock
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            win.find("history-start").value(),
            Some(short_start.as_str())
        );
        assert_eq!(
            win.find("history-end").value(),
            Some(expected_clock.as_str())
        );
        assert_eq!(
            win.find("history-time").value(),
            Some(previous_clock.as_str())
        );
        assert_eq!(win.find("history-total").value(), Some("90%"));
        win.click("history-open:/Fixture/Browser.app", cx);
        let inspector = win.find("process-inspector");
        assert_eq!(inspector.label(), Some("Browser"));
        assert_eq!(inspector.focused(), Some(true));
        win.click("history-900", cx);
    })
    .unwrap();
    cx.run_until_parked();
    for (mode, width, height) in [
        (ThemeMode::Light, 1100., 720.),
        (ThemeMode::Dark, 720., 600.),
    ] {
        cx.update(|cx| Theme::change(mode, None, cx));
        cx.simulate_window_resize(window, size(px(width), px(height)));
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            let chart = win.find("history-chart");
            assert!(chart.visible());
            for id in ["history-start", "history-end", "history-gap-legend"] {
                let metadata = win.find(id);
                assert!(metadata.visible(), "{id} at {width}px");
                assert!(metadata.bounds().left() >= chart.bounds().left());
                assert!(metadata.bounds().right() <= chart.bounds().right());
            }
            let width = f32::from(chart.bounds().size.width);
            // Click 10.5 seconds before the fixed endpoint, inside the plateau.
            let x = 1.5 + (width - 3.) * (1. - 10.5 / 900.);
            win.click_at(
                "history-chart",
                point(px(x), chart.bounds().size.height / 2.),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert_eq!(win.find("history-total").value(), Some("90%"));
            let leader = win.find("history-leader:/Fixture/Editor.app");
            assert_eq!(leader.value(), Some("32%"));
            assert!(win.try_find("history-open:/Fixture/Editor.app").is_none());
            assert!(win.try_find("process-inspector").is_none());
        })
        .unwrap();
    }
    let gap = Stamp {
        at: end.at + Duration::from_secs(1),
        ..end
    };
    fixture.set_next(FixtureStep::Gap);
    publish(gap, Arc::new(fixture.sample_in(&mut stream, gap)));
    cx.run_until_parked();
    let before = cx
        .update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert_eq!(win.find("history-total").value(), Some("90%"));
            assert_eq!(
                win.find("history-end").value(),
                Some(expected_clock.as_str()),
                "new live data must not move the frozen clock"
            );
            let before = win.find("history-time").value().unwrap().to_owned();
            win.press("right", cx);
            before
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(win.find("history-total").value(), Some("90%"));
        assert_ne!(win.find("history-time").value(), Some(before.as_str()));
        win.press("escape", cx);
        assert_eq!(win.find("history-900").focused(), Some(true));
        assert!(win.try_find("history-total").is_none());
        assert!(win.try_find("app-row:/Fixture/Editor.app").is_none());
        assert!(win.try_find("history-60").is_none());
        focus(win, "history-inspect", cx);
        win.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.try_find("history-missing").is_some());
        assert!(win.try_find("history-total").is_none());
        let chart = win.find("history-chart");
        win.click_at(
            "history-chart",
            point(px(4.), chart.bounds().size.height / 2.),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-gap").visible());
        assert!(win.find("history-gap-time").visible());
        assert_ne!(win.find("history-gap-time").value(), Some("—"));
        assert!(win.find("history-gap-legend").visible());
        assert!(win.try_find("history-total").is_none());
        win.press("end", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-missing").visible());
        win.press("home", cx);
        win.press("cmd-4", cx);
        assert!(win.try_find("history-time").is_none());
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.try_find("history-time").is_none());
        focus(win, "history-900", cx);
        win.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| win.press("home", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| win.press("right", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(win.find("history-total").value(), Some("50%"));
        assert_eq!(
            win.find("history-leader:/Fixture/Browser.app").value(),
            Some("2.8 GB")
        );
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(900));
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert!(win.find("history-expired").visible());
        assert!(win.try_find("history-total").is_none());
        win.click("history-live", cx);
        assert_eq!(win.find("history-900").focused(), Some(true));
    })
    .unwrap();
}

fn focus(win: &mut gpui_kit::Window, id: &'static str, cx: &mut gpui_kit::App) {
    for _ in 0..24 {
        if win.find(id).focused() == Some(true) {
            return;
        }
        win.press("tab", cx);
    }
    panic!("could not reach {id} by keyboard");
}
