use super::*;
use gpui_kit::{AppContext, KeyBinding, TestAppContext, test::TestWindowExt};
use std::{cell::RefCell, rc::Rc};

pub(super) fn fixture_frame(stamp: Stamp, cadence: SampleInterval, high: bool) -> ProducerFrame {
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    if high {
        fixture.set_next(FixtureStep::RankCrossover);
    }
    let start = Stamp {
        at: stamp.at - cadence.duration(),
        ..stamp
    };
    fixture.diagnosis_frame(
        stamp,
        DiagnosisFixture {
            cadence,
            cpu: (
                Interval::between(start, stamp).unwrap(),
                Observation::Measured(if high { 90.0 } else { 40.0 }),
            ),
            used_bytes: Observation::Measured(8_000_000_000),
            pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
            absent_app: (!high).then(|| Owner::App("/Fixture/Editor.app".into())),
        },
    )
}

#[gpui_kit::test]
fn qa_sustained_action_recovers_and_resets(cx: &mut TestAppContext) {
    let mut feed = LiveFeed::start_fixture(SampleInterval::default(), FixtureKind::Cpu40).unwrap();
    let session = feed.session().clone();
    let (window, view) = cx.update(|cx| {
        crate::initialize(cx);
        // Dispatch the menu-only action through Kit's keyboard path.
        cx.bind_keys([KeyBinding::new("cmd-alt-s", crate::SustainedQaSample, None)]);
        crate::bind_fixture_keys(cx, session.clone());
        crate::open_dashboard(cx).unwrap()
    });
    let initial = receive(&mut feed).unwrap().into_sample().unwrap();
    cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(initial, cx)));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.press("cmd-alt-s", cx);
    })
    .unwrap();
    let update = receive(&mut feed).unwrap();
    assert_eq!(update.epoch(), 1);
    let recovery = update
        .into_sample()
        .unwrap_or_else(|| receive(&mut feed).unwrap().into_sample().unwrap());
    let sample = recovery.as_ref().as_ref().unwrap();
    let end = sample.stamp();
    assert_eq!(sample.visible_frame_count(), 33);
    let q = HistoryQuery {
        resource: Resource::Cpu,
        end,
        span: HISTORY_SPAN,
        pixels: 100,
        target: Target::Last,
    };
    let replies = Rc::new(RefCell::new(Vec::new()));
    let _tasks = cx.update(|cx| {
        view.update(cx, |view, cx| view.update_snapshot(recovery, cx));
        [
            Target::Last,
            Target::Cursor(Stamp {
                at: end.at - Duration::from_secs(1),
                ..end
            }),
        ]
        .map(|target| {
            let replies = Rc::clone(&replies);
            session.request_history(HistoryQuery { target, ..q }, cx, move |reply, _| {
                replies.borrow_mut().push(reply);
            })
        })
    });
    cx.run_until_parked();
    assert_eq!(replies.borrow().len(), 1);
    let reply = replies.borrow_mut().pop().unwrap();
    let Selection::Found { sample, .. } = reply.selection else {
        panic!("sustained interval missing");
    };
    assert_eq!(sample.cpu_percent(), Observation::Measured(90.0));
    assert_eq!(sample.cpu_ranking().leaders[0].app.name, "Editor");
    assert_eq!(sample.cpu_ranking().leaders[0].value, 32.0);
    assert_eq!(sample.key(), reply.keys[31]);
    let next = receive(&mut feed).unwrap().into_sample().unwrap();
    let next_sample = next.as_ref().as_ref().unwrap();
    assert!(next_sample.stamp().at > end.at);
    let editor = Owner::App("/Fixture/Editor.app".into());
    assert!(next_sample.app(&editor).is_none());
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
        window.press("cmd-alt-0", cx);
    })
    .unwrap();
    let reset = receive(&mut feed).unwrap().into_sample().unwrap();
    assert!(reset.as_ref().as_ref().unwrap().app(&editor).is_some());
    session.shutdown().unwrap();
}
