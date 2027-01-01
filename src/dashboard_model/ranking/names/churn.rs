use super::*;
use crate::dashboard_model::{DashboardStream, ProducerFrame, tests::raw_usage};
use mactivity::{
    apps::{AppGroup, AppSnapshot},
    metrics::{Observation::Measured, Stamp},
};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

fn twin(id: u64) -> Owner {
    Owner::App(format!("/Fixture/{id}/Twin.app").into())
}

fn frame(stamp: Stamp, owners: impl IntoIterator<Item = (Owner, f64)>) -> ProducerFrame {
    let groups = owners
        .into_iter()
        .map(|(owner, cpu)| {
            let mut usage = raw_usage(owner.clone(), stamp, Measured(cpu));
            if cpu <= 0.0 {
                usage.footprint.value = Measured(0);
            }
            AppGroup {
                owner,
                usage,
                members: Vec::new(),
            }
        })
        .collect();
    ProducerFrame::new(stamp).with_apps(Ok(AppSnapshot {
        stamp,
        logical_cpus: Ok(4),
        groups,
        skipped_denied: 0,
        skipped_stale: 0,
        skipped_unavailable: 0,
        unreadable_pids: Vec::new(),
    }))
}

// Count both retained paths and the backing name/number reservations. Frame
// counts alone miss a registry that owns expired leaders or idle apps forever.
fn retained(names: &AppNames) -> (usize, usize, usize) {
    let scheduled: usize = names.checks.values().map(Vec::len).sum();
    assert_eq!(scheduled, names.identities.len(), "one check per owner");
    assert_eq!(
        names.labels.len(),
        names.identities.len(),
        "one label per owner"
    );
    (
        names.identities.len(),
        names.groups.len(),
        names.groups.values().map(|group| group.count).sum(),
    )
}

#[test]
fn diagnosis_identity_churn() {
    let mut stream = DashboardStream::default();
    let start = Instant::now();
    let at = |second| Stamp {
        at: start + Duration::from_secs(second),
        epoch: 0,
    };
    let mut retained_leaders = Vec::new();
    let mut expired = std::sync::Weak::new();
    for tick in 0..=1_800 {
        let idle = Owner::App(format!("/Fixture/Idle-{tick}.app").into());
        let rotating = twin(tick + 1);
        let sample = stream
            .present(frame(
                at(tick),
                [(rotating.clone(), 20.0), (idle, 0.0), (twin(0), 10.0)],
            ))
            .unwrap();
        assert_eq!(sample.app(&twin(0)).unwrap().name(), "Twin (1)");
        let leaders = sample.cpu_ranking().leaders;
        assert_eq!(leaders[0].app.owner, rotating);
        assert_ne!(leaders[0].app.name, leaders[1].app.name);
        if tick == 0 {
            expired = Arc::downgrade(&leaders[0].app);
        }
        if tick >= 900 {
            retained_leaders.push((sample.key(), rotating, leaders[0].app.name.clone()));
        }
        if tick == 900 {
            assert!(expired.upgrade().is_some());
        }
        if tick == 900 || tick == 1_800 {
            let counts = retained(&stream.names);
            println!("tick {tick}: paths, groups, slots = {counts:?}");
            assert_eq!(counts, (1_803, 902, 1_803));
        }
    }
    assert!(expired.upgrade().is_none());
    let history = stream.history(at(1_800));
    let mut labels = BTreeSet::new();
    for (key, owner, label) in retained_leaders {
        let old = history.get(key).unwrap();
        let leader = &old.cpu_ranking().leaders[0];
        assert_eq!(leader.app.owner, owner);
        assert_eq!(leader.app.name, label);
        assert!(labels.insert(label), "reused a retained collision number");
    }

    stream.present(ProducerFrame::new(at(2_701))).unwrap();
    assert_eq!(retained(&stream.names), (0, 0, 0));
}

#[test]
fn later_collision_preserves_published_identity_until_epoch_change() {
    let mut stream = DashboardStream::default();
    let mut stamp = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let first = stream.present(frame(stamp, [(twin(1), 10.0)])).unwrap();
    stamp.at += Duration::from_secs(1);
    let other = stream.present(frame(stamp, [(twin(2), 20.0)])).unwrap();
    stamp.at += Duration::from_secs(899);
    let both = stream
        .present(frame(stamp, [(twin(2), 20.0), (twin(1), 10.0)]))
        .unwrap();
    let history = stream.history(stamp).get(first.key()).unwrap();
    let original = &history.cpu_ranking().leaders[0].app;
    assert_eq!(original.name, "Twin");
    assert_ne!(other.apps()[0].name(), original.name);
    assert_eq!(both.app(&twin(1)).unwrap().name(), original.name);
    assert_eq!(both.app(&twin(2)).unwrap().name(), other.apps()[0].name());
    stamp.epoch = 1;
    stamp.at += Duration::from_secs(1);
    let reset = stream.present(frame(stamp, [(twin(3), 30.0)])).unwrap();
    assert_eq!(reset.apps()[0].name(), "Twin");
    assert_eq!(retained(&stream.names), (1, 1, 1));
}
