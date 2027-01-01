use super::{DashboardView, SpikeMeasurement, SpikeSummary, clock_text};
mod states;

use crate::{
    dashboard_model::{DashboardStream, history::SampleKey},
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStream},
    live::{LiveFeed, LiveSession},
    preferences::diagnosis::{DiagnosisPreferences, DiagnosisStore, SpikeReading},
    tests::IntervalSandbox,
};
use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext, px, size, test::TestWindowExt};
use mactivity::{
    metrics::{Interval, Observation, Stamp},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{
    process::Command,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime},
};

fn local_midnight() -> SystemTime {
    // Resolve the fixture in the test process's time zone, independently of the UI.
    let output = Command::new("/bin/date")
        .args([
            "-j",
            "-f",
            "%Y-%m-%d %H:%M:%S",
            "2026-01-01 00:00:00",
            "+%s",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let seconds = String::from_utf8(output.stdout).unwrap();
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.trim().parse().unwrap())
}

#[test]
fn spike_times_cross_midnight_on_the_local_calendar() {
    let midnight = local_midnight();
    let times = [midnight - Duration::from_secs(1), midnight];
    assert_eq!(
        times.map(|at| clock_text(at).unwrap()),
        ["12월 31일 23:59:59", "1월 1일 00:00:00"]
    );
}

struct CpuSpikeFixture {
    window: AnyWindowHandle,
    session: LiveSession,
    event_key: SampleKey,
    observed_at: Instant,
}

const PUBLICATION_LAG: Duration = Duration::from_millis(100);

fn cpu_spike_before_midnight(
    cx: &mut TestAppContext,
    sandbox: &IntervalSandbox,
    midnight: SystemTime,
) -> CpuSpikeFixture {
    let now = Arc::new(Mutex::new(midnight - Duration::from_secs(40)));
    let clock = Arc::clone(&now);
    let (send, saved) = mpsc::channel();
    let store = DiagnosisStore::start(
        sandbox.path().parent().unwrap(),
        move || *clock.lock().unwrap(),
        move || send.send(()).unwrap(),
    )
    .unwrap();
    let (feed, publish) = LiveFeed::manual();
    let session = feed.session().clone();
    let window = cx.update(|cx| {
        crate::initialize(cx);
        assert!(crate::start_monitor(cx, None, |_| Ok(feed)));
        cx.windows()[0]
    });
    session.attach_store(store).unwrap();
    session
        .set_diagnosis_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..Default::default()
        })
        .unwrap();
    saved.recv_timeout(Duration::from_secs(3)).unwrap();

    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    let publication = cx.executor().now() - Duration::from_secs(2);
    let mut event_observation = None;
    for remaining in (0..=31).rev() {
        let offset = Duration::from_secs(remaining);
        let wall = midnight + Duration::from_secs(1) - offset;
        let stamp = Stamp {
            at: publication - offset,
            epoch: 0,
        };
        let end = Stamp {
            at: stamp.at - PUBLICATION_LAG,
            ..stamp
        };
        let start = Stamp {
            at: end.at - Duration::from_secs(1),
            ..end
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (
                    Interval::between(start, end).unwrap(),
                    Observation::Measured(if remaining == 0 { 95. } else { 90. }),
                ),
                used_bytes: Observation::Measured(8_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: None,
            },
        );
        *now.lock().unwrap() = wall;
        let sample = stream.present(frame.with_wall_time(wall)).unwrap();
        if remaining == 1 {
            event_observation = Some((sample.key(), end.at));
        }
        publish(stamp, Arc::new(Ok(sample)));
    }
    saved.recv_timeout(Duration::from_secs(3)).unwrap();
    cx.run_until_parked();
    let (event_key, observed_at) = event_observation.unwrap();
    CpuSpikeFixture {
        window,
        session,
        event_key,
        observed_at,
    }
}

#[gpui_kit::test]
fn spike_summary_and_detail_share_the_observation_before_midnight(cx: &mut TestAppContext) {
    let midnight = local_midnight();
    let sandbox = IntervalSandbox::new();
    let CpuSpikeFixture {
        window,
        session,
        event_key,
        ..
    } = cpu_spike_before_midnight(cx, &sandbox, midnight);
    let summary = cx
        .update_window(window, |_, win, cx| {
            win.press("cmd-2", cx);
            win.click("spike-summaries", cx);
            assert_eq!(
                win.find("spike-summaries").label(),
                Some("높은 사용량 기록 접기")
            );
            let row = win.find("spike-reading").label().unwrap().to_owned();
            win.click(("spike-history", event_key.sequence()), cx);
            row
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.render_frame(cx);
        let detail = win.find("history-time");
        assert_eq!(detail.value(), Some("23:59:59"));
        assert_eq!(win.find("history-total").value(), Some("90%"));
        assert_eq!(summary, "12월 31일 23:59:59 · 90%");
        assert_eq!(
            win.find("history-start").value(),
            Some("12월 31일 23:45:01")
        );
        assert_eq!(win.find("history-end").value(), Some("1월 1일 00:00:01"));
        win.press("escape", cx);
        assert!(win.find("spike-reading").visible());
        assert_eq!(win.find("spike-summaries").focused(), Some(true));
        win.press("escape", cx);
        assert!(win.try_find("spike-reading").is_none());
        assert_eq!(win.find("spike-summaries").focused(), Some(true));
    })
    .unwrap();
    let snapshot = session.diagnosis().unwrap();
    assert_eq!(
        snapshot.summaries[0].reading().first_at,
        midnight - PUBLICATION_LAG
    );
    session.finish_store().unwrap();
}

#[gpui_kit::test]
fn recovery8_observed_summary_link_expiry(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let CpuSpikeFixture {
        window,
        session,
        event_key,
        observed_at,
    } = cpu_spike_before_midnight(cx, &sandbox, local_midnight());
    let link = ("spike-history", event_key.sequence());
    let clock = cx.executor();
    let boundary = observed_at + Duration::from_secs(900);
    clock.advance_clock(boundary - clock.now());
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-2", cx);
        win.click("spike-summaries", cx);
        assert!(win.find(link).visible(), "detail link must survive at 900s");
        win.click("spike-summaries", cx);
    })
    .unwrap();

    // The observation is 900.050s old but its publication is only 899.950s old.
    clock.advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    let link_absent = cx
        .update_window(window, |_, win, cx| {
            win.click("spike-summaries", cx);
            assert!(win.find("spike-reading").visible());
            win.try_find(link).is_none()
        })
        .unwrap();
    session.finish_store().unwrap();
    assert!(link_absent, "expired observation must lose its detail link");
}

#[gpui_kit::test]
fn recovery9_open_summary_link_expiry(cx: &mut TestAppContext) {
    let sandbox = IntervalSandbox::new();
    let CpuSpikeFixture {
        window,
        session,
        event_key,
        observed_at,
    } = cpu_spike_before_midnight(cx, &sandbox, local_midnight());
    let link = ("spike-history", event_key.sequence());
    let clock = cx.executor();
    let boundary = observed_at + Duration::from_secs(900);
    cx.update(|cx| cx.set_reduce_motion(true));
    clock.advance_clock(boundary - clock.now());
    cx.run_until_parked();
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-2", cx);
        win.click("spike-summaries", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, win, _| {
        assert!(win.find("spike-reading").visible());
        assert!(win.find(link).visible(), "detail link must survive at 900s");
    })
    .unwrap();

    // The observation now expires before its publication does. Kit queries
    // only read the last completed frame: there is no input or forced repaint.
    clock.advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    let link_absent = cx
        .update_window(window, |_, win, _| {
            assert!(win.find("spike-reading").visible());
            win.try_find(link).is_none()
        })
        .unwrap();
    session.finish_store().unwrap();
    assert!(link_absent, "open panel must drop expired link");
}

#[gpui_kit::test]
fn spike_summary_exposes_local_date_and_missing_ram_at_narrow_width(cx: &mut TestAppContext) {
    let midnight = local_midnight();
    let sandbox = IntervalSandbox::new();
    let (send, saved) = mpsc::channel();
    let store = DiagnosisStore::start(
        sandbox.path().parent().unwrap(),
        move || midnight,
        move || send.send(()).unwrap(),
    )
    .unwrap();
    store
        .set_preferences(DiagnosisPreferences {
            record_spikes: true,
            ..Default::default()
        })
        .unwrap();
    saved.recv_timeout(Duration::from_secs(3)).unwrap();
    let recording = store.snapshot().unwrap().recording.unwrap();
    let reading = SpikeReading {
        first_at: midnight,
        measurement: SpikeMeasurement::RamPressureOnly,
        sustained_seconds: 30,
    };
    let summary = SpikeSummary::new(reading, &[]).unwrap();
    assert!(store.append(&recording, summary).unwrap());
    saved.recv_timeout(Duration::from_secs(3)).unwrap();

    let (feed, _) = LiveFeed::manual();
    let session = feed.session();
    session.attach_store(store).unwrap();
    let (window, _) = cx.update(|cx| {
        crate::initialize(cx);
        gpui_kit::open_window(crate::window_options(false, cx), cx, |win, cx| {
            cx.new(|cx| DashboardView::new(win, cx).with_history(Some(session.clone())))
        })
        .unwrap()
    });
    cx.simulate_window_resize(window, size(px(720.), px(600.)));
    cx.update_window(window, |_, win, cx| {
        win.press("cmd-4", cx);
        win.click("spike-summaries", cx);
        let rows = win.find_all("spike-reading");
        let readings: Vec<_> = rows.iter().filter_map(|row| row.label()).collect();
        assert_eq!(readings, ["1월 1일 00:00:00 · 메모리 압력 높음 · 사용량 —"]);
        assert!(rows[0].visible());
        assert!(rows[0].bounds().right() <= win.viewport_size().width);
    })
    .unwrap();
    session.finish_store().unwrap();
}
