//! Accelerated 10 Hz production projection. No scheduler, native sampling or UI.
use super::*;
use crate::fixtures::{DiagnosisFixture, FixtureKind, FixtureStream};
use Observation::{Measured, Missing as Gap};
use mactivity::{
    apps::{AppGroup, ProcessRow},
    system::MemoryPressure,
};
use std::time::Instant;

#[path = "retention.rs"]
mod retention;

const OWNERS: u32 = 64;
const WINDOW: u32 = 9_000;
const STEP: Duration = Duration::from_millis(100);

fn owner(id: u32) -> Owner {
    Owner::App(format!("/Applications/Workspace/Editor-{id:04}.app").into())
}

fn group(id: u32, tick: u32, interval: Interval) -> AppGroup {
    let stamp = interval.end();
    let owner = owner(id);
    let cpu = Measured(f64::from((id + tick) % 8) / 8.0);
    let mut usage = tests::raw_usage(owner.clone(), stamp, cpu);
    usage.cpu.window = Window::Interval(interval);
    usage.footprint.value = Measured(80_000_000);
    // Most native owners have unsupported GPU and network counters. A
    // different clock and source on the inspected owner must survive sharing.
    if id == OWNERS - 1 {
        usage.received.window = Window::Interval(interval);
        usage.received.source = "fixture:rx".into();
        usage.received.value = Measured(f64::from(tick));
        usage.sent.value = Observation::Partial {
            subtotal: 11.0,
            reason: Missing::PermissionDenied,
        };
    }
    let members = (0..3)
        .map(|child| {
            let pid = ProcessId {
                pid: i32::try_from(1_000 + id * 3 + child).unwrap(),
                start_unix_micros: 1,
            };
            let mut activity = tests::raw_usage(pid, stamp, cpu.map(|n| n / 3.0));
            activity.cpu.window = usage.cpu.window;
            activity.footprint.value = Measured(if child == 0 { 40_000_000 } else { 20_000_000 });
            ProcessRow {
                id: pid,
                basename: format!("Editor Helper {child}"),
                path_error: None,
                usage: activity,
            }
        })
        .collect();
    AppGroup {
        owner,
        usage,
        members,
    }
}

fn frame(fixture: &FixtureStream, tick: u32, stamp: Stamp) -> ProducerFrame {
    let start = Stamp {
        at: stamp.at - STEP,
        ..stamp
    };
    let interval = Interval::between(start, stamp).unwrap();
    let mut frame = fixture.diagnosis_frame(
        stamp,
        DiagnosisFixture {
            cadence: SampleInterval::from_millis(100).unwrap(),
            cpu: (interval, Measured(40.0)),
            used_bytes: Measured(8_000_000_000),
            pressure: (stamp, Measured(MemoryPressure::Normal)),
            absent_app: None,
        },
    );
    let groups = &mut frame.apps.as_mut().unwrap().groups;
    groups.clear();
    groups.extend((0..OWNERS).map(|id| group(id, tick, interval)));
    // Replace one short-lived helper app each minute.
    groups.push(group(OWNERS + tick / 600, tick, interval));
    frame.with_wall_time(SystemTime::UNIX_EPOCH + STEP * tick)
}

fn check_history(view: history::HistoryView<'_>, now: Stamp) {
    assert_eq!(view.len(), 9_001);
    let inspected = owner(OWNERS - 1);
    for (key, value) in [
        (
            TrendKey::App(inspected.clone(), Resource::Cpu),
            Measured(0.875),
        ),
        (
            TrendKey::App(inspected.clone(), Resource::Ram),
            Measured(0.5),
        ),
        (
            TrendKey::App(inspected.clone(), Resource::Gpu),
            Gap(Missing::Unsupported),
        ),
        (
            TrendKey::AppSent(inspected.clone()),
            Observation::Partial {
                subtotal: 11.0,
                reason: Missing::PermissionDenied,
            },
        ),
    ] {
        let trace = view.timeline(&key, now, history::HISTORY_SPAN);
        assert_eq!(trace.points().len(), 9_001);
        assert_eq!(trace.points()[0].value(), value, "{key:?}");
    }
    let rx = view.timeline(
        &TrendKey::AppReceived(inspected),
        now,
        history::HISTORY_SPAN,
    );
    assert_eq!(rx.points().len(), 9_001);
    for (ix, point) in rx.points().iter().enumerate() {
        let tick = u32::try_from(point.key().sequence() - 1).unwrap();
        assert_eq!(point.value(), Measured(f64::from(tick)));
        assert_eq!(point.source(), "fixture:rx");
        assert_eq!(point.connects(), ix != 0);
    }
}

#[test]
fn repeated_rankings_share_leaders_for_the_same_sample() {
    let at = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let input = frame(&FixtureStream::new(FixtureKind::Cpu40), 0, at);
    let sample = DashboardStream::default().present(input).unwrap();

    // Keep both readers alive. App identities alone are shared even on a rebuild.
    let cpu = sample.cpu_ranking();
    let ram = sample.ram_ranking();
    let next_cpu = sample.cpu_ranking();
    let next_ram = sample.ram_ranking();

    assert_eq!((cpu.leaders.len(), ram.leaders.len()), (3, 3));
    let shared_cpu = std::ptr::eq(&cpu.leaders[..], &next_cpu.leaders[..]);
    let shared_ram = std::ptr::eq(&ram.leaders[..], &next_ram.leaders[..]);
    assert_eq!(
        (shared_cpu, shared_ram),
        (true, true),
        "repeated queries must reuse nonempty leader storage (CPU, RAM)"
    );
}

#[test]
fn a_distinct_first_owner_does_not_multiply_history_storage() {
    let at = Stamp {
        at: Instant::now(),
        epoch: 0,
    };
    let mut input = frame(&FixtureStream::new(FixtureKind::Cpu40), 0, at);
    let groups = &mut input.apps.as_mut().unwrap().groups;
    groups.swap(0, usize::try_from(OWNERS - 1).unwrap());
    let mut stream = DashboardStream::default();
    let sample = stream.present(input).unwrap();
    for (id, expected) in [(0, Gap(Missing::Unsupported)), (OWNERS - 1, Measured(0.0))] {
        let trace = sample.timeline(&TrendKey::AppReceived(owner(id)));
        assert_eq!(trace.points()[0].value(), expected);
    }
    let bytes = retained_bytes(&mut stream, at);
    assert!(
        bytes <= 128 * 1024 * 1024 / 9_001,
        "per-frame budget: {bytes}"
    );
}

#[test]
#[ignore = "dedicated 45-minute projection and history budget; run alone"]
fn sustained_many_owners() {
    let fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    let mut delivery = HistoryIndex::default();
    let mut projection = Vec::new();
    let mut inspector = Vec::new();
    let key = TrendKey::App(owner(OWNERS - 1), Resource::Cpu);
    let base = Instant::now();
    let mut checkpoints = Vec::new();
    let mut expired = std::sync::Weak::new();
    for tick in 0..=3 * WINDOW {
        let stamp = Stamp {
            at: base + STEP * tick,
            epoch: 0,
        };
        let input = frame(&fixture, tick, stamp);
        let start = Instant::now();
        let sample = stream.present(input).unwrap();
        assert!(delivery.record(&sample));
        projection.push(start.elapsed());
        if tick >= 600 && tick % 100 == 0 {
            let start = Instant::now();
            let trace = sample.timeline(&key);
            inspector.push(start.elapsed());
            assert_eq!(trace.points().len(), 601);
            assert_eq!(trace.points()[600].key(), sample.key());
        }
        if tick != 0 && tick % WINDOW == 0 {
            assert!(expired.upgrade().is_none(), "expired frame still pinned");
            expired = Arc::downgrade(sample.history.first().unwrap());
            projection.sort_unstable();
            inspector.sort_unstable();
            let p95 = projection[projection.len() * 95 / 100];
            let median = inspector[inspector.len() / 2];
            assert_eq!(stream.history(stamp).len(), 9_001);
            let retained = retained_bytes(&mut stream, stamp);
            println!(
                "tick={tick} owners=65 projection_p95={p95:?} inspector_median={median:?} retained={retained}"
            );
            checkpoints.push((p95, median, retained));
            check_history(delivery.view(stamp), stamp);
            projection.clear();
            inspector.clear();
        }
    }
    for (p95, median, retained) in checkpoints.iter().copied() {
        // Fractions of a 100 ms tick in the unoptimized test profile. Use
        // distributions, not a single wall-clock deadline or the slowest tick.
        assert!(retained <= 128 * 1024 * 1024, "history budget: {retained}");
        assert!(p95 <= Duration::from_millis(3), "projection p95: {p95:?}");
        assert!(median <= Duration::from_millis(4), "inspector: {median:?}");
    }
    let [_, steady, late] = checkpoints.as_slice() else {
        panic!("missing history window");
    };
    assert!(late.0 <= steady.0 * 2, "projection slowed: {checkpoints:?}");
    assert!(late.1 <= steady.1 * 2, "inspector slowed: {checkpoints:?}");
    assert!(late.2 <= steady.2 + 1024 * 1024, "growth: {checkpoints:?}");
}

fn buffer<T>(values: &Vec<T>) -> usize {
    values.capacity() * size_of::<T>()
}

fn ranking<T>(rank: &history::HistoricalRanking<T>) -> usize {
    buffer(&rank.leaders) + buffer(&rank.missing) + buffer(&rank.partial)
}

fn retained_bytes(stream: &mut DashboardStream, now: Stamp) -> usize {
    let frames = stream.history.entries(now.at);
    // Payload capacity, including slack, not allocator overhead or RSS.
    // Delivery and the visible suffix reference these same frames. Shared
    // session identities and the two index deques are outside this budget.
    frames
        .iter()
        .map(|(_, frame)| {
            let paths: usize = frame
                .values
                .iter()
                .map(|datum| match &datum.key {
                    TrendKey::App(Owner::App(path), _)
                    | TrendKey::AppSent(Owner::App(path))
                    | TrendKey::AppReceived(Owner::App(path)) => path.capacity(),
                    TrendKey::Incoming(TransferScope::Interface(name))
                    | TrendKey::Outgoing(TransferScope::Interface(name)) => name.capacity(),
                    _ => 0,
                })
                .sum();
            size_of::<TrendFrame>()
                + size_of::<HistoricalSample>()
                + ranking(frame.sample.cpu_ranking())
                + ranking(frame.sample.ram_ranking())
                + buffer(&frame.values)
                + frame.transfers.payload_bytes()
                + frame.apps.payload_bytes()
                + paths
        })
        .sum()
}
