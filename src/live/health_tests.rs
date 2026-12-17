use super::*;
use crate::dashboard_model::Resource;
use mactivity::{
    metrics::{Missing, Observation, PowerPoint},
    power::SensorAccess,
    sampling::SampleInterval,
};
use std::{collections::HashSet, time::Duration};

#[test]
#[ignore = "bounded read-only physical Mac telemetry; invoke explicitly"]
fn live_health_probe() {
    let started = Instant::now();
    let mut feed = LiveFeed::start(SampleInterval::default()).unwrap();
    for index in 0..2 {
        let update = lifecycle_tests::receive_with(&mut feed, Duration::from_secs(5)).unwrap();
        let snapshot = update.into_sample().expect("unexpected startup reset");
        let sample = snapshot
            .as_ref()
            .as_ref()
            .expect("native projection failed");
        let native = match sample.system() {
            Observation::Measured(native) => native,
            _ => panic!("system acquisition did not produce a real native sample"),
        };
        assert!(native.started.at <= native.finished.at);
        assert!(native.finished.at <= sample.stamp().at);
        assert_eq!(native.started.epoch, sample.stamp().epoch);
        assert!(!native.system.cpu.cores.is_empty());
        assert!(
            native
                .system
                .sensors
                .iter()
                .all(|sensor| { matches!(sensor.value, Observation::Missing(Missing::Disabled)) })
        );
        let power = sample.power().expect("power adapter was omitted").raw();
        assert_eq!(power.sensors, SensorAccess::Off);
        let unique: HashSet<_> = sample
            .apps()
            .iter()
            .flat_map(|app| app.processes())
            .map(|process| process.id())
            .collect();
        let processes = sample
            .apps()
            .iter()
            .map(|app| app.processes().len())
            .sum::<usize>();
        assert_eq!(unique.len(), processes);
        assert!(sample.apps_reason().is_none());
        if index == 0 {
            assert_eq!(
                sample.ring(Resource::Cpu).value(),
                Observation::Missing(Missing::Pending)
            );
        } else {
            assert!(matches!(
                sample.ring(Resource::Cpu).value(),
                Observation::Measured(_)
            ));
        }
        println!(
            "native sample={index} epoch={} cores={} groups={} unique_processes={} skipped={:?} sensors_disabled={} power_access={:?} collection_ms={} source_windows_preserved=true",
            sample.stamp().epoch,
            native.system.cpu.cores.len(),
            sample.apps().len(),
            unique.len(),
            sample.skipped(),
            native.system.sensors.len(),
            power.sensors,
            native
                .finished
                .at
                .saturating_duration_since(native.started.at)
                .as_millis()
        );
        for point in [
            PowerPoint::BatteryFlow,
            PowerPoint::MacInputDc,
            PowerPoint::WholeMacConsumption,
        ] {
            println!(
                "power channel={point:?} observation={:?}",
                power.reading(point).value
            );
        }
    }
    feed.session()
        .set_interval(SampleInterval::from_millis(5_000).unwrap());
    feed.session().wake();
    let update = lifecycle_tests::receive_with(&mut feed, Duration::from_secs(5)).unwrap();
    let update = if update.sample().is_none() {
        lifecycle_tests::receive_with(&mut feed, Duration::from_secs(5)).unwrap()
    } else {
        update
    };
    assert_eq!(update.epoch(), 1);
    let snapshot = update.into_sample().unwrap();
    let after_wake = snapshot.as_ref().as_ref().unwrap();
    assert_eq!(
        after_wake.ring(Resource::Cpu).value(),
        Observation::Missing(Missing::Pending)
    );
    assert!(after_wake.apps().iter().all(|app| {
        matches!(
            app.activity().percent(Resource::Cpu),
            Observation::Missing(_)
        )
    }));
    feed.session().shutdown().unwrap();
    assert!(lifecycle_tests::receive(&mut feed).is_none());
    assert!(started.elapsed() < Duration::from_secs(20));
    println!(
        "live health complete: wake_epoch=1 fresh_baselines=true default_sensors=off worker_joined=true delivery_closed=true elapsed_ms={}",
        started.elapsed().as_millis()
    );
}
