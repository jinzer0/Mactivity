use super::*;
use crate::{
    dashboard_model::{DashboardStream, ProcessSelection},
    fixtures::{FixtureKind, FixtureStep, FixtureStream},
};
use Observation::Measured;

pub(super) fn crossover_ignores_browsing(clock: Clock) {
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut window = WindowState::default();
    let first = fixture.sample(clock.at(0)).unwrap();
    window.apply(&first);
    assert_eq!(
        leaders(&first.cpu_ranking()).first(),
        Some(&(browser(), 24.0)),
        "the first measured CPU leader is Browser at 24% before any browsing"
    );
    assert_eq!(
        leaders(&first.ram_ranking()).first(),
        Some(&(editor(), 2_000_000_000))
    );
    window.select_app(Resource::Cpu, browser());
    window.pin(editor());
    window.pin(browser());
    window.pin(editor());
    assert_eq!(window.sort_mode(Resource::Cpu), SortMode::Fixed);
    fixture.set_next(FixtureStep::RankCrossover);
    let crossed = fixture.sample(clock.at(1_000)).unwrap();
    window.apply(&crossed);
    assert_eq!(
        rows(&window, Resource::Cpu, &crossed, "renderer"),
        [browser()]
    );
    assert_eq!(
        rows(&window, Resource::Ram, &crossed, ""),
        [
            editor(),
            browser(),
            Owner::Unassigned,
            owner("/Fixture/New.app")
        ]
    );
    assert_eq!(
        rows(&window, Resource::Cpu, &crossed, ""),
        [
            editor(),
            browser(),
            Owner::Unassigned,
            owner("/Fixture/New.app")
        ]
    );
    window.unpin(&editor());
    window.unpin(&browser());
    assert!(!window.is_pinned(&browser()));
    window.set_sort_mode(Resource::Cpu, SortMode::Usage);
    assert_eq!(
        rows(&window, Resource::Cpu, &crossed, ""),
        [
            editor(),
            browser(),
            Owner::Unassigned,
            owner("/Fixture/New.app")
        ]
    );
    window.set_sort_mode(Resource::Cpu, SortMode::Name);
    assert_eq!(
        rows(&window, Resource::Cpu, &crossed, ""),
        [
            browser(),
            editor(),
            owner("/Fixture/New.app"),
            Owner::Unassigned
        ]
    );
    assert_eq!(window.sort_mode(Resource::Ram), SortMode::Fixed);
    window.set_sort_mode(Resource::Cpu, SortMode::Fixed);
    assert_eq!(
        rows(&window, Resource::Cpu, &crossed, ""),
        [
            browser(),
            Owner::Unassigned,
            editor(),
            owner("/Fixture/New.app")
        ]
    );
    assert_eq!(window.selected_app(Resource::Cpu), Some(&browser()));
    assert_eq!(
        leaders(&crossed.cpu_ranking()),
        [
            (editor(), 32.0),
            (browser(), 6.0),
            (owner("/Fixture/New.app"), 1.0)
        ]
    );
    assert_eq!(
        leaders(&crossed.ram_ranking()).first(),
        Some(&(browser(), 3_000_000_000))
    );
}

pub(super) fn selection_and_order_cache_age_independently(clock: Clock) {
    let mut window = WindowState::default();
    let mut stream = DashboardStream::default();
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let first = stream
        .present(fixture.diagnosis_frame(clock.at(1_000), config(clock, 1_000)))
        .unwrap();
    let native = match first.system() {
        Measured(native) => native,
        other => panic!("expected independent pressure and CPU fixture, got {other:?}"),
    };
    assert_eq!(
        native.system.cpu.aggregate.window,
        Window::Interval(config(clock, 1_000).cpu.0)
    );
    assert_eq!(native.system.cpu.aggregate.value, Measured(90.0));
    assert_eq!(native.system.memory.used_percent.value, Measured(40.0));
    assert_eq!(
        native.system.memory.pressure.window,
        Window::Point(clock.at(900))
    );
    assert_eq!(
        native.system.memory.pressure.value,
        Measured(MemoryPressure::Critical)
    );
    window.apply(&first);
    window.select_app(Resource::Cpu, browser());
    let helper = ProcessId {
        pid: 102,
        start_unix_micros: 1,
    };
    window.select_process(Resource::Cpu, helper);
    window.pin(browser());
    fixture.set_next(FixtureStep::Gap);
    let now = 901_001;
    let failed = stream
        .present(fixture.diagnosis_frame(clock.at(now), config(clock, now)))
        .unwrap();
    window.apply(&failed);
    assert!(matches!(
        window.process_selection(Resource::Cpu, &failed),
        ProcessSelection::Unavailable(Missing::Unavailable)
    ));
    fixture.set_next(FixtureStep::ExitAndReuse);
    let replaced = stream
        .present(fixture.diagnosis_frame(clock.at(now + 1), config(clock, now + 1)))
        .unwrap();
    window.apply(&replaced);
    assert!(
        matches!(window.process_selection(Resource::Cpu, &replaced), ProcessSelection::Exited(id) if id == helper)
    );
    assert_eq!(
        window
            .processes(Resource::Cpu, &replaced, "")
            .last()
            .unwrap()
            .id(),
        ProcessId {
            pid: 102,
            start_unix_micros: 2
        }
    );
    fixture.set_next(FixtureStep::Steady);
    let restored = stream
        .present(fixture.diagnosis_frame(clock.at(now + 2), config(clock, now + 2)))
        .unwrap();
    window.apply(&restored);
    assert_eq!(
        window
            .processes(Resource::Cpu, &restored, "")
            .last()
            .unwrap()
            .id(),
        helper
    );
    assert!(window.is_pinned(&browser()));
    window.unpin(&browser());
    assert_eq!(
        rows(&window, Resource::Cpu, &restored, ""),
        [browser(), Owner::Unassigned, editor()]
    );

    for (ms, absent) in [
        (now + 3, true),
        (now + 900_002, false),
        (now + 900_003, true),
        (now + 1_800_003, false),
    ] {
        let mut input = config(clock, ms);
        input.absent_app = absent.then(browser);
        let sample = stream
            .present(fixture.diagnosis_frame(clock.at(ms), input))
            .unwrap();
        window.apply(&sample);
        let owners = rows(&window, Resource::Cpu, &sample, "");
        assert_eq!(
            owners,
            if absent {
                vec![Owner::Unassigned, editor()]
            } else if ms == now + 900_002 {
                vec![browser(), Owner::Unassigned, editor()]
            } else {
                vec![Owner::Unassigned, editor(), browser()]
            }
        );
        assert_eq!(window.selected_app(Resource::Cpu), Some(&browser()));
    }
}
