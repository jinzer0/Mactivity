use super::*;
use mactivity::apps::{AppGroup, AppSnapshot, Usage};
use mactivity::metrics::Observation::Measured;

#[gpui_kit::test]
fn partial_cpu_ratio_stays_scoped_and_out_of_the_device_peak(cx: &mut TestAppContext) {
    let partial = Observation::Partial {
        subtotal: 90.,
        reason: mactivity::metrics::Missing::Pending,
    };
    let readings = [Measured(60.), partial].map(|cpu| (cpu, MemoryPressure::Normal));
    let window = diagnosis_window(cx, &readings);
    let current = cx
        .update_window(window, |_, win, cx| {
            win.press("cmd-2", cx);
            let current = win.find("cpu-device-usage");
            win.click("history-inspect", cx);
            current
        })
        .unwrap();
    cx.run_until_parked();
    let selected = cx
        .update_window(window, |_, win, cx| {
            win.render_frame(cx);
            let selected = win.find("history-total");
            win.click("history-peak", cx);
            selected
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        let peak = win.find("history-total");
        assert_eq!(peak.value(), Some("60%"));
        for reading in [current, selected] {
            assert_eq!(reading.value().unwrap().split(" · ").next(), Some("90%"));
            assert_ne!(reading.label(), peak.label());
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn diagnosis_tiny_cpu_is_not_zero_in_current_or_history(cx: &mut TestAppContext) {
    let window = diagnosis_window(cx, &[(Measured(0.04), MemoryPressure::Normal)]);
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-2", cx);
        win.click("history-inspect", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(win.find("history-total").value(), Some("<0.1%"));
        win.click("history-live", cx);
        assert_eq!(win.find("cpu-device-usage").value(), Some("<0.1%"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn diagnosis_history_preserves_pressure_at_the_selected_time(cx: &mut TestAppContext) {
    let window = diagnosis_window(
        cx,
        &[
            (Measured(40.), MemoryPressure::Critical),
            (Measured(40.), MemoryPressure::Normal),
        ],
    );
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-4", cx);
        assert_eq!(win.find("memory-pressure").value(), Some("낮음"));
        win.click("history-inspect", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| win.press("home", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(win.find("history-memory-pressure").value(), Some("높음"));
        assert_eq!(win.find("history-total").value(), Some("40%"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn diagnosis_peak_action_selects_the_highest_sample_in_range(cx: &mut TestAppContext) {
    let mut readings = [(Measured(40.), MemoryPressure::Normal); 63];
    readings[0].0 = Measured(96.3); // Outside the live minute, inside the 15-minute chart.
    readings[61].0 = Measured(92.4);
    readings[62].0 = Measured(43.);
    let window = diagnosis_window(cx, &readings);
    for (mode, width, height) in [
        (ThemeMode::Light, 1100., 720.),
        (ThemeMode::Dark, 720., 600.),
    ] {
        cx.update(|cx| Theme::change(mode, None, cx));
        cx.simulate_window_resize(window, size(px(width), px(height)));
        cx.update_window(window, |_, win, cx| {
            win.press("cmd-2", cx);
            assert!(
                win.try_find("history-peak")
                    .is_some_and(|button| button.visible()),
                "the plotted peak must be reachable without guessing its graph position"
            );
            focus(win, "history-peak", cx);
            win.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert_eq!(win.find("history-total").value(), Some("92.4%"));
            assert!(win.find("history-leader:/Fixture/Browser.app").visible());
            win.press("escape", cx);
            assert_eq!(win.find("history-peak").focused(), Some(true));
            win.click("history-900", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert_eq!(win.find("history-total").value(), Some("43%"));
            win.click("history-peak", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            assert_eq!(win.find("history-total").value(), Some("96.3%"));
            win.press("escape", cx);
            assert_eq!(win.find("history-900").focused(), Some(true));
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn diagnosis_tiny_app_values_survive_leader_navigation(cx: &mut TestAppContext) {
    let (feed, publish) = LiveFeed::manual();
    let window = cx.update(|cx| {
        crate::initialize(cx);
        assert!(start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    let stamp = Stamp {
        at: Instant::now() - Duration::from_secs(4),
        epoch: 0,
    };
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let previous = Stamp {
        at: stamp.at - Duration::from_secs(1),
        ..stamp
    };
    let interval = Interval::between(previous, stamp).unwrap();
    let system_sample = fixture.sample(stamp).unwrap();
    let app = &system_sample.apps()[0];
    let source = app.activity().usage();
    let group = AppGroup {
        owner: app.owner().clone(),
        members: Vec::new(),
        usage: Usage {
            cpu: mactivity::metrics::Reading {
                value: Observation::Measured(0.04),
                window: mactivity::metrics::Window::Interval(interval),
                ..source.cpu.clone()
            },
            footprint: mactivity::metrics::Reading {
                value: Observation::Measured(80_000),
                ..source.footprint.clone()
            },
            gpu: source.gpu.clone(),
            read: source.read.clone(),
            written: source.written.clone(),
            received: source.received.clone(),
            sent: source.sent.clone(),
        },
    };
    let frame = fixture
        .diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (interval, Observation::Measured(40.)),
                used_bytes: Observation::Measured(6_400_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: None,
            },
        )
        .with_apps(Ok(AppSnapshot {
            stamp,
            logical_cpus: Ok(4),
            groups: vec![group],
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            unreadable_pids: Vec::new(),
        }));
    publish(stamp, Arc::new(DashboardStream::default().present(frame)));
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        win.click("leader-CPU:/Fixture/Browser.app", cx);
        assert_eq!(win.find("app-total-cpu").value(), Some("<0.1%"));
        assert_eq!(win.find("app-total-memory").value(), Some("0.1 MB"));
        win.click("history-inspect", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        assert_eq!(
            win.find("history-leader:/Fixture/Browser.app").value(),
            Some("<0.1%")
        );
    })
    .unwrap();
}

fn diagnosis_window(
    cx: &mut TestAppContext,
    readings: &[(Observation<f64>, MemoryPressure)],
) -> gpui_kit::AnyWindowHandle {
    let (feed, publish) = LiveFeed::manual();
    let window = cx.update(|cx| {
        crate::initialize(cx);
        assert!(start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    let end = Instant::now() - Duration::from_secs(4);
    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    for (index, &(cpu, pressure)) in readings.iter().enumerate() {
        let stamp = Stamp {
            at: end - Duration::from_secs((readings.len() - 1 - index) as u64),
            epoch: 0,
        };
        let previous = Stamp {
            at: stamp.at - Duration::from_secs(1),
            ..stamp
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (Interval::between(previous, stamp).unwrap(), cpu),
                used_bytes: Observation::Measured(6_400_000_000),
                pressure: (stamp, Observation::Measured(pressure)),
                absent_app: None,
            },
        );
        publish(stamp, Arc::new(stream.present(frame)));
    }
    cx.run_until_parked();
    window
}
