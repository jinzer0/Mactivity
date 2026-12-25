use super::*;
use MemoryPressure::{Normal, Warning};

fn native(frame: &mut ProducerFrame) -> &mut mactivity::system::SystemSample {
    let Measured(native) = &mut frame.system else {
        panic!("expected a complete fixture")
    };
    &mut native.system
}

pub(super) fn source_clocks(clock: &Clock) {
    for ticks in [
        vec![(10, 10), (20, 10), (30, 10), (40, 10)],
        vec![(10, 10), (20, 10), (25, 5), (30, 5), (40, 10)],
    ] {
        let mut stream = DashboardStream::default();
        for (second, step) in ticks {
            let mut frame = clock.frame(second, step);
            // Pressure reaches 30 seconds one tick later than CPU.
            if second == 10 {
                native(&mut frame).memory.pressure.value = Measured(Warning);
            }
            let sample = stream.present(frame).unwrap();
            let events = sample
                .events()
                .iter()
                .map(|e| e.resource)
                .collect::<Vec<_>>();
            if second == 40 {
                assert_eq!(events, [Resource::Cpu]);
            } else {
                assert!(events.is_empty());
            }
        }
        let next = stream.present(clock.frame(50, 10)).unwrap();
        assert_eq!(next.events().len(), 1);
        assert_eq!(next.events()[0].resource, Resource::Ram);
    }

    let mut stream = DashboardStream::default();
    for second in 10..=41 {
        let mut frame = clock.frame(second, 1);
        let system = native(&mut frame);
        system.memory.pressure.window = Window::Point(Stamp {
            at: clock.at(second - 5).at - Duration::from_millis(1),
            epoch: 0,
        });
        system.cpu.aggregate.value = Measured(84.6);
        let sample = stream.present(frame).unwrap();
        assert_eq!(sample.memory_pressure(), Gap(Missing::Stale));
        assert_eq!(sample.cpu_high_duration(), None);
        assert!(sample.events().is_empty());
    }

    let mut stream = DashboardStream::default();
    for second in 1..=31 {
        let mut frame = clock.frame(second, 1);
        if second == 31 {
            let end = Stamp {
                at: clock.at(31).at - Duration::from_millis(100),
                epoch: 0,
            };
            native(&mut frame).cpu.aggregate.window =
                Window::Interval(Interval::between(clock.at(30), end).unwrap());
            native(&mut frame).memory.pressure.window = Window::Point(end);
        }
        let sample = stream.present(frame).unwrap();
        assert!(
            sample.events().is_empty(),
            "publication time is not observation time"
        );
        if second == 31 {
            assert_eq!(
                sample.cpu_high_duration(),
                Some(Duration::from_millis(29_900))
            );
        }
    }
}

pub(super) fn interruptions(clock: &Clock) {
    for interruption in [
        "gap", "partial", "outer", "source", "unit", "interval", "late", "epoch",
    ] {
        let mut stream = DashboardStream::default();
        for second in 1..=30 {
            let sample = stream.present(clock.frame(second, 1)).unwrap();
            assert!(sample.events().is_empty());
        }
        let mut frame = clock.frame(31, 1);
        match interruption {
            "gap" => frame = clock.fixture(31, 1, FixtureStep::Gap),
            "outer" => {
                let Measured(subtotal) = frame.system else {
                    panic!("expected native fixture");
                };
                frame.system = Observation::Partial {
                    subtotal,
                    reason: Missing::Unavailable,
                };
            }
            "partial" => {
                let system = native(&mut frame);
                system.cpu.aggregate.value = Observation::Partial {
                    subtotal: 90.0,
                    reason: Missing::Pending,
                };
                system.memory.pressure.value = Observation::Partial {
                    subtotal: Critical,
                    reason: Missing::Unavailable,
                };
            }
            "source" => {
                let system = native(&mut frame);
                system.cpu.aggregate.source = "replacement".into();
                system.memory.pressure.source = "replacement";
            }
            "unit" => {
                native(&mut frame).cpu.aggregate.unit = Unit::Watts;
                native(&mut frame).memory.pressure.value = Measured(Warning);
            }
            "interval" => {
                native(&mut frame).cpu.aggregate.window =
                    Window::Interval(Interval::between(clock.at(29), clock.at(31)).unwrap());
                native(&mut frame).memory.pressure.value = Gap(Missing::Unavailable);
            }
            "late" => frame.stamp.at += Duration::from_millis(251),
            "epoch" => {
                frame.stamp.epoch = 1;
                let next = frame.stamp;
                let previous = Stamp {
                    epoch: 1,
                    ..clock.at(30)
                };
                native(&mut frame).cpu.aggregate.window =
                    Window::Interval(Interval::between(previous, next).unwrap());
                native(&mut frame).memory.pressure.window = Window::Point(next);
            }
            _ => unreachable!(),
        }
        let sample = stream.present(frame).unwrap();
        assert!(sample.events().is_empty(), "{interruption}");
        assert!(
            sample.cpu_high_duration().is_none_or(|d| d.is_zero()),
            "{interruption}"
        );
    }
}

pub(super) fn recovery(clock: &Clock, mut stream: DashboardStream, first: &DashboardSample) {
    let mut cooldown = NotificationCooldown::default();
    for event in first.events() {
        assert!(cooldown.admit(event, first.stamp().at));
    }
    for second in 71..=155 {
        let mut frame = clock.frame(second, 1);
        match second {
            // Nine seconds followed by missing is not ten seconds of recovery.
            71..=80 | 114..=124 => {
                let system = native(&mut frame);
                system.cpu.aggregate.value = Measured(79.9);
                system.memory.pressure.value = Measured(Normal);
            }
            81 => frame = clock.fixture(second, 1, FixtureStep::Gap),
            82 => native(&mut frame).cpu.aggregate.value = Measured(80.0),
            _ => {}
        }
        let sample = stream.present(frame).unwrap();
        if second < 155 {
            assert!(sample.events().is_empty(), "incorrect rearm at {second}");
        } else {
            assert_eq!(sample.events().len(), 2);
            for event in sample.events() {
                assert!(!cooldown.admit(event, sample.stamp().at));
                assert!(cooldown.admit(event, clock.at(331).at));
            }
        }
    }
}
