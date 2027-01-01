use crate::{
    dashboard::tests::open,
    dashboard_model::{ClockError, DashboardStream, ProducerFrame},
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStream},
};
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
use mactivity::{
    metrics::{Interval, Missing, Observation, PowerPoint, Stamp},
    system::MemoryPressure,
};
use std::{sync::Arc, time::Duration};

#[gpui_kit::test]
fn ram_capacity_ring_is_independent_of_memory_pressure(cx: &mut TestAppContext) {
    use Observation::{Measured, Missing as Gap};

    let (handle, view, fixture, at) = open(cx);
    let mut stream = DashboardStream::default();
    let mut previous = Stamp { at, epoch: 1 };
    for (used_bytes, pressure, ring, status) in [
        (
            Measured(13_600_000_000),
            Measured(MemoryPressure::Normal),
            "85%",
            "낮음",
        ),
        (
            Measured(13_600_000_000),
            Measured(MemoryPressure::Warning),
            "85%",
            "상승",
        ),
        (Measured(0), Measured(MemoryPressure::Warning), "0%", "상승"),
        (
            Gap(Missing::Unavailable),
            Measured(MemoryPressure::Critical),
            "—",
            "높음",
        ),
        (
            Measured(0),
            Gap(Missing::Unavailable),
            "0%",
            "— · 측정 불가",
        ),
    ] {
        let stamp = Stamp {
            at: previous.at + Duration::from_secs(1),
            ..previous
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: Default::default(),
                cpu: (Interval::between(previous, stamp).unwrap(), Measured(20.)),
                used_bytes,
                pressure: (stamp, pressure),
                absent_app: None,
            },
        );
        previous = stamp;
        let sample = Arc::new(stream.present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let card = window.within("overview-RAM");
            let missing = if ring == "—" {
                " · 측정값 없음"
            } else {
                ""
            };
            assert_eq!(
                card.find("ram-ring").label(),
                Some(format!("RAM 용량 사용률 {ring}{missing}").as_str())
            );
            let pressure = card.find("memory-pressure");
            assert_eq!(pressure.label(), Some("메모리 압력"));
            assert_eq!(pressure.value(), Some(status));
        })
        .unwrap();
    }
}

#[test]
fn memory_sizes_match_macos_without_hiding_zero_or_gaps() {
    use super::super::visual::{megabytes, memory_capacity};
    use Observation::{Measured, Missing as Gap};

    for (bytes, expected) in [
        (0, "0 MB"),
        (263 << 19, "131.5 MB"),
        (5 << 28, "1.2 GB"),
        (51_539_607_552, "48 GB"),
    ] {
        assert_eq!(megabytes(bytes), expected);
    }
    assert_eq!(
        memory_capacity(Measured(263 << 19), Measured(16 << 30)),
        "131.5 MB / 16 GB"
    );
    assert_eq!(
        memory_capacity(Measured(0), Measured(16 << 30)),
        "0 MB / 16 GB"
    );
    assert_eq!(
        memory_capacity(Gap(Missing::Unavailable), Measured(16 << 30)),
        "— · 측정 불가 / 16 GB"
    );
}

#[gpui_kit::test]
fn partial_cpu_ratio_does_not_add_a_device_trace_point(cx: &mut TestAppContext) {
    let (handle, view, fixture, at) = open(cx);
    let mut stream = DashboardStream::default();
    let mut previous = Stamp { at, epoch: 1 };
    let mut trace = |cpu| {
        let stamp = Stamp {
            at: previous.at + Duration::from_secs(1),
            ..previous
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: Default::default(),
                cpu: (Interval::between(previous, stamp).unwrap(), cpu),
                used_bytes: Observation::Measured(8_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: None,
            },
        );
        previous = stamp;
        let sample = Arc::new(stream.present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("overview-CPU").find("trace")
        })
        .unwrap()
    };
    let measured = trace(Observation::Measured(60.));
    let partial = trace(Observation::Partial {
        subtotal: 90.,
        reason: Missing::Pending,
    });
    assert_eq!(partial.label().unwrap(), measured.label().unwrap());
    assert_ne!(trace(Observation::Measured(90.)).label(), measured.label());
}

#[test]
fn core_percentage_keeps_subpercent_activity_in_the_visible_label() {
    for (value, expected) in [
        (0., "0%"),
        (0.04, "<0.1%"),
        (0.2, "0.2%"),
        (0.5, "0.5%"),
        (23.8, "24%"),
        (100., "100%"),
    ] {
        assert_eq!(
            super::core_percentage(Observation::Measured(value)),
            expected
        );
    }
}

#[gpui_kit::test]
fn core_meters_distinguish_idle_tiny_partial_and_missing_on_both_tabs(cx: &mut TestAppContext) {
    use Observation::{Measured, Missing as Gap, Partial};

    let (handle, view, fixture, at) = open(cx);
    let mut stream = DashboardStream::default();
    let mut previous = Stamp { at, epoch: 1 };
    for (reading, expected) in [
        (Measured(0.), "0%"),
        (Measured(0.04), "<0.1%"),
        (Measured(0.2), "0.2%"),
        (
            Partial {
                subtotal: 0.04,
                reason: Missing::Pending,
            },
            "<0.1% · 일부 측정: 측정 중",
        ),
        (Gap(Missing::Unavailable), "— · 측정 불가"),
        (Measured(100.), "100%"),
    ] {
        let stamp = Stamp {
            at: previous.at + Duration::from_secs(1),
            ..previous
        };
        let frame = fixture.diagnosis_frame(
            stamp,
            DiagnosisFixture {
                cadence: Default::default(),
                cpu: (Interval::between(previous, stamp).unwrap(), reading),
                used_bytes: Measured(8_000_000_000),
                pressure: (stamp, Measured(MemoryPressure::Normal)),
                absent_app: None,
            },
        );
        previous = stamp;
        let sample = Arc::new(stream.present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(handle, |_, window, cx| {
            for key in ["cmd-1", "cmd-2"] {
                window.press(key, cx);
                let meter = window.find("core-meter-0");
                assert_eq!(meter.label(), Some(format!("P1 · {expected}").as_str()));
                assert_eq!(
                    window.try_find("core-fill-0").is_some(),
                    !matches!(reading, Gap(_))
                );
            }
        })
        .unwrap();
    }
}

#[test]
fn directional_battery_readings_show_magnitude_without_losing_the_flow() {
    let mut fixture = FixtureStream::new(FixtureKind::PowerTransitions);
    let mut stamp = Stamp {
        at: std::time::Instant::now(),
        epoch: 1,
    };
    for (direction, watts) in [("배터리 충전", "17 W"), ("배터리 방전", "12 W")] {
        let sample = fixture.sample(stamp).unwrap();
        let power = sample.power().unwrap();
        assert_eq!(super::actual(power, PowerPoint::BatteryFlow), watts);
        assert!(super::power_summary(Ok(power)).contains(&format!("{direction} {watts}")));
        stamp.at += Duration::from_secs(1);
    }
}

#[gpui_kit::test]
fn power_loading_ends_on_missing_data_or_clock_failure(cx: &mut TestAppContext) {
    let (handle, view, mut fixture, at) = open(cx);
    let mut stream = DashboardStream::default();
    let stamp = Stamp { at, epoch: 1 };
    let missing = stream.present(ProducerFrame::new(stamp));
    let duplicate = stream.present(ProducerFrame::new(stamp));
    assert!(matches!(duplicate, Err(ClockError::NonAdvancing)));
    let next = Stamp {
        at: at + Duration::from_secs(1),
        ..stamp
    };
    for (update, direction, summary, channels) in [
        (
            None,
            "공급 방향 확인 중",
            "전원 상태 확인 중 · Mac 소비전력 측정 중",
            ["— · 측정 중"; 3],
        ),
        (
            Some(missing),
            "공급 방향 —",
            "전원 — · Mac 소비전력 —",
            ["— · 측정 불가"; 3],
        ),
        (
            Some(duplicate),
            "공급 방향 갱신 지연",
            "전원 갱신 지연 · Mac 소비전력 —",
            ["— · 갱신 지연"; 3],
        ),
        (
            Some(fixture.sample_in(&mut stream, next)),
            "어댑터 → Mac · 어댑터 → 배터리",
            "어댑터 → Mac · 어댑터 → 배터리 · 배터리 75% · 충전 중 · Mac 소비전력 29 W · 어댑터 DC 입력 52 W · 배터리 충전 17 W",
            ["52.0 W", "29.0 W", "17.0 W"],
        ),
    ] {
        if let Some(update) = update {
            cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(Arc::new(update), cx)));
        }
        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-1", cx);
            assert_eq!(
                window.find("power-overview-direction").label(),
                Some(direction)
            );
            assert_eq!(window.find("power-flow").label(), Some(summary));
            window.press("cmd-5", cx);
            assert_eq!(window.find("power-flow").label(), Some(summary));
            for (id, expected) in ["battery-dc-input", "battery-consumption", "battery-flow"]
                .into_iter()
                .zip(channels)
            {
                assert_eq!(window.find(id).value(), Some(expected), "{id}");
            }
        })
        .unwrap();
    }

    use crate::live::Interruption;
    for (reason, expected) in [
        (Interruption::Stopped, "— · 측정 불가"),
        (Interruption::Delayed(None), "— · 갱신 지연"),
        (Interruption::Delayed(Some(next)), "— · 갱신 지연"),
    ] {
        cx.update(|cx| view.update(cx, |view, cx| view.clear_live(Some(reason), cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("battery-consumption").value(),
                Some(expected),
                "interruption {reason:?}"
            );
            window.press("cmd-1", cx);
            let status = window.find("power-overview-direction");
            assert!(!status.label().unwrap().contains("확인 중"));
            assert!(window.try_find("leader-disclosure").is_none());
            for shortcut in ["cmd-6", "cmd-7"] {
                window.press(shortcut, cx);
                assert_eq!(window.find("sample-status").label(), Some(reason.message()));
                assert!(window.try_find("logical-io").is_none());
                assert!(window.try_find("network-default-interface").is_none());
            }
            window.press("cmd-5", cx);
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn power_charge_level_renders_for_real_zero_and_hides_when_unavailable(cx: &mut TestAppContext) {
    use Observation::{Measured, Missing as Gap};

    let (handle, view, mut fixture, at) = open(cx);
    let mut stream = DashboardStream::default();
    for (second, (present, level, shows_bar)) in [
        (true, Measured(75.), true),
        (true, Measured(0.), true),
        (true, Gap(Missing::Unavailable), false),
        (false, Measured(75.), false),
    ]
    .into_iter()
    .enumerate()
    {
        let stamp = Stamp {
            at: at + Duration::from_secs(second as u64),
            epoch: 1,
        };
        let frame = fixture.sample(stamp).unwrap();
        let mut power = frame.power().unwrap().raw().clone();
        power.status.present = Measured(present);
        power.status.percent = level;
        let sample = Arc::new(stream.present(ProducerFrame::new(stamp).with_power(power)));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(handle, |_, window, cx| {
            window.press("cmd-5", cx);
            window.render_frame(cx);
            assert_eq!(
                window
                    .try_find("power-charge-level")
                    .is_some_and(|bar| bar.visible()),
                shows_bar,
                "battery present: {present}, charge: {level:?}"
            );
        })
        .unwrap();
    }
}
