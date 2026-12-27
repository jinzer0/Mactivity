use super::super::DashboardView;
use crate::{
    dashboard_model::{DashboardStream, ProducerFrame},
    fixtures::{DiagnosisFixture, FixtureKind, FixtureStream},
};
use gpui_kit::{AnyWindowHandle, AppContext, Entity, TestAppContext, test::TestWindowExt};
use mactivity::{
    metrics::{Interval, Method, Missing, Observation, PowerPoint, Reading, Stamp, Unit, Window},
    power::{Charge, PowerSnapshot, SensorAccess, Supply, SupplyStatus},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) fn check(
    cx: &mut TestAppContext,
    (handle, view): (AnyWindowHandle, Entity<DashboardView>),
    at: Instant,
) {
    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    for (second, used, pressure_at, pressure, expected) in [
        (10, 14_560_000_000, 10, MemoryPressure::Normal, "낮음"),
        (11, 6_400_000_000, 11, MemoryPressure::Critical, "높음"),
        (12, 6_400_000_000, 6, MemoryPressure::Normal, "갱신 지연"),
    ] {
        let stamp = |seconds| Stamp {
            at: at + Duration::from_secs(seconds),
            epoch: 1,
        };
        let frame = fixture.diagnosis_frame(
            stamp(second),
            DiagnosisFixture {
                cadence: Default::default(),
                cpu: (
                    Interval::between(stamp(second - 1), stamp(second)).unwrap(),
                    Observation::Measured(90.),
                ),
                used_bytes: Observation::Measured(used),
                pressure: (stamp(pressure_at), Observation::Measured(pressure)),
                absent_app: None,
            },
        );
        let sample = Arc::new(stream.present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-4", cx);
            let pressure = window.find("memory-pressure");
            assert!(pressure.value().unwrap().contains(expected));
            assert!(
                window
                    .find("ram-capacity-percent")
                    .value()
                    .unwrap()
                    .contains(if second == 10 { "91%" } else { "40%" })
            );
            window.press("cmd-2", cx);
            let elapsed = window.find("cpu-high-duration");
            assert_eq!(
                elapsed.value(),
                Some(["0초", "1초", "2초"][usize::try_from(second - 10).unwrap()])
            );
        })
        .unwrap();
    }
    for (second, watts) in [
        (20, -10.),
        (30, -10.),
        (40, -10.),
        (50, -20.),
        (60, -20.),
        (70, -20.),
        (80, -40.),
        (90, 15.),
    ] {
        let stamp = Stamp {
            at: at + Duration::from_secs(second),
            epoch: 1,
        };
        let sample = stream.present(
            ProducerFrame::new(stamp)
                .with_interval(SampleInterval::from_millis(10_000).unwrap())
                .with_power(battery_fixture(stamp, watts)),
        );
        if !matches!(second, 20 | 80 | 90) {
            assert!(sample.is_ok());
            continue;
        }
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(Arc::new(sample), cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            if second == 20 {
                assert!(window.try_find("cpu-high-duration").is_none());
            }
            window.press("cmd-5", cx);
            if second == 80 {
                assert_eq!(
                    window.find("battery-discharge-current").value(),
                    Some("40.0 W")
                );
                assert_eq!(
                    window.find("battery-discharge-average").value(),
                    Some("15.0 W")
                );
            } else {
                assert!(window.try_find("battery-discharge-average").is_none());
            }
        })
        .unwrap();
    }
}

fn battery_fixture(stamp: Stamp, watts: f64) -> PowerSnapshot {
    let reading = |scope, value| Reading {
        scope,
        value,
        unit: Unit::Watts,
        window: Window::Point(stamp),
        source: "fixture:terminal".into(),
        method: Method::Observed,
    };
    let missing = Observation::Missing(Missing::Unavailable);
    PowerSnapshot {
        sensors: SensorAccess::Connected,
        status: SupplyStatus {
            window: Window::Point(stamp),
            supply: Observation::Measured(Supply::Battery),
            present: Observation::Measured(true),
            charge: Observation::Measured(if watts < 0. {
                Charge::Discharging
            } else {
                Charge::Charging
            }),
            percent: Observation::Measured(75.),
        },
        battery: reading(PowerPoint::BatteryFlow, Observation::Measured(watts)),
        input: reading(PowerPoint::MacInputDc, missing),
        consumption: reading(PowerPoint::WholeMacConsumption, missing),
        rating: reading(PowerPoint::AdapterRating, missing),
    }
}
