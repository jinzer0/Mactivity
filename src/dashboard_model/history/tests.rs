use super::*;
use crate::fixtures::{DiagnosisFixture, FixtureKind, FixtureStep, FixtureStream};
use Observation::{Measured, Missing as Gap};
use mactivity::system::MemoryPressure::Critical;

mod load;

struct Clock(Instant);

impl Clock {
    fn at(&self, seconds: u64) -> Stamp {
        Stamp {
            at: self.0 + Duration::from_secs(seconds),
            epoch: 0,
        }
    }

    fn frame(&self, seconds: u64, step: u64) -> ProducerFrame {
        self.fixture(seconds, step, FixtureStep::Steady)
    }

    fn fixture(&self, seconds: u64, step: u64, scenario: FixtureStep) -> ProducerFrame {
        let at = self.at(seconds);
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        fixture.set_next(scenario);
        fixture.diagnosis_frame(
            at,
            DiagnosisFixture {
                cadence: SampleInterval::from_millis(step * 1_000).unwrap(),
                cpu: (
                    Interval::between(self.at(seconds - step), at).unwrap(),
                    Measured(85.0),
                ),
                pressure: (at, Measured(Critical)),
                used_bytes: Measured(6_400_000_000),
                absent_app: None,
            },
        )
    }
}

#[test]
fn diagnosis_history_clock() {
    let clock = Clock(Instant::now());
    cursor_and_retention(&clock);
    load::source_clocks(&clock);
    load::interruptions(&clock);
    let mut stream = DashboardStream::default();
    for second in 1..=30 {
        let sample = stream.present(clock.frame(second, 1)).unwrap();
        assert_eq!(
            sample.cpu_high_duration(),
            Some(Duration::from_secs(second - 1))
        );
        assert!(sample.events().is_empty(), "premature event at {second}");
    }
    let triggered = stream.present(clock.frame(31, 1)).unwrap();
    assert_eq!(
        triggered.events().len(),
        2,
        "30 elapsed seconds of 85% CPU and Critical pressure must emit both events"
    );
    assert_eq!(triggered.events()[0].resource, Resource::Cpu);
    assert_eq!(triggered.events()[1].resource, Resource::Ram);
    for event in triggered.events() {
        assert_eq!(event.duration, Duration::from_secs(30));
        assert_eq!(event.sample.key(), triggered.key());
        assert!(Arc::ptr_eq(
            &event.sample,
            &stream.history(clock.at(31)).get(triggered.key()).unwrap()
        ));
    }
    for second in 32..=70 {
        let sample = stream.present(clock.frame(second, 1)).unwrap();
        assert!(sample.events().is_empty(), "duplicate at {second}");
    }
    load::recovery(&clock, stream, &triggered);
    discharge(&clock);
}

fn discharge(clock: &Clock) {
    use mactivity::power::{Charge, Supply};

    for interruption in ["none", "missing", "source", "charge", "partial", "late"] {
        let mut stream = DashboardStream::default();
        for second in [10, 20, 30, 40, 50, 60, 70, 75] {
            let step = if second == 75 { 5 } else { 10 };
            let mut frame = clock.frame(second, step);
            let power = frame.power.as_mut().unwrap();
            power.status.charge = Measured(Charge::Discharging);
            power.status.supply = Measured(Supply::Battery);
            power.battery.value = Measured(match second {
                10..=30 => -10.0,
                40..=60 => -20.0,
                _ => -40.0,
            });
            // Native SMC measures during a short acquisition, not the full tick.
            let end = clock.at(second);
            let start = Stamp {
                at: end.at - Duration::from_millis(3),
                ..end
            };
            power.battery.window = Window::Interval(Interval::between(start, end).unwrap());
            if second == 40 {
                match interruption {
                    "missing" => power.battery.value = Gap(Missing::Unavailable),
                    "source" => power.battery.source = "other battery sensor".into(),
                    "charge" => {
                        power.battery.value = Measured(10.0);
                        power.status.charge = Measured(Charge::Charging);
                    }
                    "partial" => {
                        power.battery.value = Observation::Partial {
                            subtotal: -10.0,
                            reason: Missing::PermissionDenied,
                        };
                    }
                    "late" => frame.stamp.at += Duration::from_millis(251),
                    "none" => {}
                    _ => unreachable!(),
                }
            }
            let sample = stream.present(frame).unwrap();
            let average = sample.discharge_average_watts();
            if interruption == "none" && second >= 70 {
                // At 75s the 10s point has left the visible graph, but owns
                // the first five seconds of the trailing minute.
                let expected = if second == 70 { 15.0 } else { 17.5 };
                assert_eq!(
                    average,
                    Some(expected),
                    "trailing minute ending at {second}"
                );
                assert_eq!(sample.discharge_watts(), Some(40.0));
            } else {
                assert_eq!(average, None, "{interruption} at {second}");
            }
        }
    }
}

fn cursor_and_retention(clock: &Clock) {
    let mut stream = DashboardStream::default();
    let mut index = HistoryIndex::default();
    let cpu = TrendKey::Resource(Resource::Cpu);
    let ram = TrendKey::Resource(Resource::Ram);
    let mut frame = clock.frame(1, 1);
    frame.stamp.at += Duration::from_millis(100);
    let utc = SystemTime::UNIX_EPOCH + Duration::from_secs(42);
    let first = stream.present(frame.with_wall_time(utc)).unwrap();
    assert!(index.record(&first));
    assert!(!index.record(&first));
    let mut ids = vec![first.key()];
    for (second, scenario) in [
        (2, FixtureStep::RankCrossover),
        (3, FixtureStep::Gap),
        (4, FixtureStep::DeniedHelper),
        (10, FixtureStep::Steady),
    ] {
        let sample = stream.present(clock.fixture(second, 1, scenario)).unwrap();
        assert!(index.record(&sample));
        ids.push(sample.key());
    }
    let end = clock.at(10);
    let view = index.view(end);
    let trace = view.timeline(&cpu, end, HISTORY_SPAN);
    assert_eq!(
        trace
            .points()
            .iter()
            .map(TimelinePoint::key)
            .collect::<Vec<_>>(),
        ids
    );
    assert!(trace.at(clock.at(0)).is_none());
    assert_eq!(trace.at(first.stamp()).unwrap().key(), ids[0]);
    assert!(
        trace
            .at(Stamp {
                at: clock.at(3).at - Duration::from_millis(1),
                ..end
            })
            .is_none()
    );
    assert_eq!(
        trace.at(clock.at(3)).unwrap().value(),
        Gap(Missing::Unavailable)
    );
    assert!(trace.at(clock.at(5)).is_none());
    assert!(trace.at(Stamp { epoch: 1, ..end }).is_none());
    let old = view.get(trace.at(clock.at(1)).unwrap().key()).unwrap();
    assert_eq!(old.wall_time(), utc);
    assert_eq!(old.cpu_ranking().leaders[0].value, 24.0);
    assert_eq!(old.ram_ranking().leaders[0].value, 2_000_000_000);
    assert_eq!(old.cpu_ranking().leaders[0].window, old.cpu_window());
    assert_eq!(
        old.ram_ranking().leaders[0].window,
        Window::Point(clock.at(1))
    );
    assert_eq!(old.used_bytes(), Measured(6_400_000_000));
    let crossed = view.get(ids[1]).unwrap();
    assert_eq!(crossed.cpu_ranking().leaders[0].value, 32.0);
    assert_eq!(crossed.ram_ranking().leaders[0].value, 3_000_000_000);
    assert!(view.get(ids[2]).unwrap().cpu_ranking().leaders.is_empty());
    let partial = view.get(ids[3]).unwrap();
    assert_eq!(partial.skipped(), [1, 0, 0]);
    assert_eq!(
        partial.ram_ranking().partial,
        [(Missing::PermissionDenied, 1)]
    );
    assert!(Arc::ptr_eq(
        &old,
        &stream.history(end).get(first.key()).unwrap()
    ));
    assert_eq!(
        view.timeline(&ram, clock.at(2), TRACE_SPAN).points().len(),
        2
    );
    for (age, span) in [(60, TRACE_SPAN), (900, HISTORY_SPAN)] {
        let end = clock.at(1 + age);
        let trace = index.view(end).timeline(&cpu, end, span);
        assert_eq!(trace.at(clock.at(1)).unwrap().x(), 0.0);
        let later = Stamp {
            at: end.at + Duration::from_millis(1),
            ..end
        };
        assert!(
            index
                .view(later)
                .timeline(&cpu, later, span)
                .at(clock.at(1))
                .is_none()
        );
    }
    let mut expiry = clock.at(901);
    expiry.at += Duration::from_millis(100);
    assert!(index.view(expiry).get(first.key()).is_some());
    expiry.at += Duration::from_millis(1);
    assert!(index.view(expiry).get(first.key()).is_none());
    assert!(
        index
            .view(Stamp { epoch: 1, ..expiry })
            .get(ids[1])
            .is_none()
    );
}
