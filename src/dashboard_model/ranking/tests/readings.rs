use super::*;
use crate::{
    dashboard_model::{DashboardStream, ProducerFrame},
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
};
use Observation::{Measured, Missing as Gap, Partial};
use mactivity::apps::{AppGroup, AppSnapshot, Usage};

fn set_app(group: &mut AppGroup, id: Owner, cpu: Observation<f64>, ram: Observation<u64>) {
    group.owner = id.clone();
    group.usage.cpu.scope = id.clone();
    group.usage.footprint.scope = id;
    group.usage.cpu.value = cpu;
    group.usage.footprint.value = ram;
}

fn mixed_frame(clock: Clock, reverse: bool) -> ProducerFrame {
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    fixture.set_next(FixtureStep::RankCrossover);
    let mut frame = fixture.diagnosis_frame(clock.at(1_000), config(clock, 1_000));
    let snapshot = frame.apps.as_mut().unwrap();
    let browser = snapshot.groups.remove(0);
    let mut groups: Vec<_> = [
        (
            "/B/Twin.app",
            Measured(20.12),
            Measured(9_007_199_254_740_993),
        ),
        (
            "/A/Twin.app",
            Measured(20.12),
            Measured(9_007_199_254_740_992),
        ),
        ("/0/lower.app", Measured(20.11), Measured(2_000)),
        ("/Fixture/tail.app", Measured(1.0), Measured(1_000)),
        (
            "/Fixture/Partial.app",
            Partial {
                subtotal: 80.0,
                reason: Missing::PermissionDenied,
            },
            Partial {
                subtotal: u64::MAX,
                reason: Missing::PermissionDenied,
            },
        ),
        (
            "/0/Equal.app",
            Partial {
                subtotal: 20.12,
                reason: Missing::Stale,
            },
            Gap(Missing::Pending),
        ),
        (
            "/Fixture/Invalid.app",
            Measured(f64::NAN),
            Gap(Missing::Unavailable),
        ),
        (
            "/Fixture/Range.app",
            Measured(101.0),
            Gap(Missing::Unavailable),
        ),
        ("/Fixture/ZUnit.app", Measured(90.0), Measured(4_000)),
        ("/", Measured(0.0), Measured(0)),
    ]
    .into_iter()
    .map(|(id, cpu, ram)| {
        let usage = &browser.usage;
        let mut group = AppGroup {
            owner: browser.owner.clone(),
            usage: Usage {
                cpu: usage.cpu.clone(),
                footprint: usage.footprint.clone(),
                gpu: usage.gpu.clone(),
                received: usage.received.clone(),
                sent: usage.sent.clone(),
                read: usage.read.clone(),
                written: usage.written.clone(),
            },
            members: Vec::new(),
        };
        set_app(&mut group, owner(id), cpu, ram);
        if id.ends_with("ZUnit.app") {
            group.usage.cpu.unit = Unit::Nanoseconds;
            group.usage.footprint.unit = Unit::Nanoseconds;
        }
        group
    })
    .collect();
    let mut system = AppGroup {
        owner: Owner::System,
        usage: browser.usage,
        members: Vec::new(),
    };
    set_app(&mut system, Owner::System, Measured(3.0), Measured(500));
    let mut unattached = snapshot.groups.remove(1);
    set_app(
        &mut unattached,
        Owner::Unassigned,
        Measured(95.0),
        Measured(u64::MAX),
    );
    groups.extend([system, unattached]);
    if reverse {
        groups.reverse();
    }
    snapshot.groups = groups;
    frame.system = Gap(Missing::Unavailable);
    frame
}

pub(super) fn only_valid_complete_positive_apps_lead(clock: Clock) {
    for reverse in [false, true] {
        let sample = DashboardStream::default()
            .present(mixed_frame(clock, reverse))
            .unwrap();
        let ranking = sample.cpu_ranking();
        let a = owner("/A/Twin.app");
        let b = owner("/B/Twin.app");
        let lower = owner("/0/lower.app");
        assert_eq!(
            leaders(&ranking),
            [
                (a.clone(), 20.12),
                (b.clone(), 20.12),
                (lower.clone(), 20.11)
            ]
        );
        assert_eq!(ranking.status, LeaderStatus::Ranked);
        assert_eq!(ranking.system, Measured(3.0));
        assert_eq!(ranking.unassigned, Measured(95.0));
        assert_eq!(ranking.missing, [(Missing::Unavailable, 3)]);
        assert_eq!(
            ranking
                .partial
                .iter()
                .map(|p| (p.app.owner.clone(), p.subtotal, p.reason))
                .collect::<Vec<_>>(),
            [
                (
                    owner("/Fixture/Partial.app"),
                    80.0,
                    Missing::PermissionDenied
                ),
                (owner("/0/Equal.app"), 20.12, Missing::Stale)
            ]
        );
        assert_eq!(sample.app(&a).unwrap().name(), "Twin (1)");
        assert_eq!(sample.app(&b).unwrap().name(), "Twin (2)");
        assert_eq!(sample.app(&owner("/")).unwrap().name(), "App");
        assert_eq!(
            leaders(&sample.ram_ranking()),
            [
                (b.clone(), 9_007_199_254_740_993),
                (a.clone(), 9_007_199_254_740_992),
                (lower.clone(), 2_000)
            ]
        );
        let mut window = WindowState::default();
        window.apply(&sample);
        window.set_sort_mode(Resource::Cpu, SortMode::Usage);
        assert_eq!(
            rows(&window, Resource::Cpu, &sample, ""),
            [
                Owner::Unassigned,
                owner("/Fixture/Partial.app"),
                a.clone(),
                b.clone(),
                owner("/0/Equal.app"),
                lower.clone(),
                Owner::System,
                owner("/Fixture/tail.app"),
                owner("/"),
                owner("/Fixture/Invalid.app"),
                owner("/Fixture/Range.app"),
                owner("/Fixture/ZUnit.app")
            ]
        );
        window.set_sort_mode(Resource::Cpu, SortMode::Name);
        assert_eq!(rows(&window, Resource::Cpu, &sample, "twin"), [a, b]);
        assert_eq!(rows(&window, Resource::Cpu, &sample, "")[3], lower);
    }
}

pub(super) fn exact_freshness_and_empty_states(clock: Clock) {
    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    for (end, epoch, status) in [
        (5_000, 0, LeaderStatus::Ranked),
        (4_999, 0, LeaderStatus::Missing(Missing::Stale)),
        (10_001, 0, LeaderStatus::Missing(Missing::Stale)),
        (5_000, 1, LeaderStatus::Missing(Missing::Stale)),
    ] {
        let mut now = clock.at(10_000);
        now.epoch = epoch;
        let frame = fixture.diagnosis_frame(now, config(clock, end));
        let sample = DashboardStream::default().present(frame).unwrap();
        assert_eq!(sample.cpu_ranking().status, status, "{end}/{epoch}");
        assert_eq!(sample.ram_ranking().status, LeaderStatus::Ranked);
    }
    for (value, status) in [
        (Measured(0.0), LeaderStatus::NoActivity),
        (
            Gap(Missing::PermissionDenied),
            LeaderStatus::Missing(Missing::PermissionDenied),
        ),
        (
            Partial {
                subtotal: 3.0,
                reason: Missing::PermissionDenied,
            },
            LeaderStatus::Partial,
        ),
    ] {
        let mut frame = fixture.diagnosis_frame(clock.at(1_000), config(clock, 1_000));
        let AppSnapshot { groups, .. } = frame.apps.as_mut().unwrap();
        for group in groups
            .iter_mut()
            .filter(|g| matches!(g.owner, Owner::App(_)))
        {
            group.usage.cpu.value = value;
        }
        let sample = DashboardStream::default().present(frame).unwrap();
        let ranking = sample.cpu_ranking();
        assert!(ranking.leaders.is_empty());
        assert_eq!(ranking.status, status);
    }
}
