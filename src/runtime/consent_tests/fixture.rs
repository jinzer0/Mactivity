use super::Simulated;
use crate::{
    dashboard_model::{DashboardStream, history::SampleKey},
    fixtures::{DiagnosisFixture, FixtureStream},
    live::{LiveSession, SharedSample},
    preferences::diagnosis::StoreStatus,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, ScrollDelta, TestAppContext, Window, point, px,
    test::TestWindowExt,
};
use mactivity::{
    mac_status::NotificationAuthorization as Authorization,
    metrics::{Interval, Observation, Stamp},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

pub(super) const UTC: Duration = Duration::from_secs(2_000_000_000);
pub(super) const WAIT: Duration = Duration::from_secs(3);

pub(super) fn drive(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    input: impl FnOnce(&mut Window, &mut App),
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        input(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

pub(super) fn click_setting(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    drive(cx, handle, |window, cx| {
        let target = window.find(id).bounds().center().y;
        let viewport = window.find("interval-settings").bounds();
        // A clipped control can be visible without its click center being reachable.
        if target <= viewport.top() || target >= viewport.bottom() {
            window.scroll(
                "interval-settings",
                ScrollDelta::Pixels(point(px(0.), viewport.center().y - target)),
                cx,
            );
        }
        window.click(id, cx);
    });
}

pub(super) struct Samples {
    pub(super) clock: Arc<AtomicU64>,
    pub(super) stream: DashboardStream,
    pub(super) fixture: FixtureStream,
    pub(super) base: Instant,
    pub(super) next: u64,
}

impl Samples {
    pub(super) fn publish(
        &mut self,
        count: u64,
        high: bool,
        publish: &impl Fn(Stamp, SharedSample),
    ) -> Option<SampleKey> {
        let mut event = None;
        for _ in 0..count {
            self.next += 1;
            self.clock.store(self.next, Ordering::SeqCst);
            let stamp = Stamp {
                at: self.base + Duration::from_secs(self.next),
                epoch: 0,
            };
            let input = DiagnosisFixture {
                cadence: SampleInterval::default(),
                cpu: (
                    Interval::between(
                        Stamp {
                            at: stamp.at - Duration::from_secs(1),
                            ..stamp
                        },
                        stamp,
                    )
                    .unwrap(),
                    Observation::Measured(if high { 90. } else { 40. }),
                ),
                used_bytes: Observation::Measured(8_000_000_000),
                pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                absent_app: None,
            };
            let frame = self
                .fixture
                .diagnosis_frame(stamp, input)
                .with_wall_time(SystemTime::UNIX_EPOCH + UTC + Duration::from_secs(self.next));
            let sample = Arc::new(self.stream.present(frame));
            if let Some(load) = sample.as_ref().as_ref().unwrap().events().first() {
                assert!(event.replace(load.sample.key()).is_none());
            }
            publish(stamp, sample);
        }
        event
    }
}

pub(super) fn exercise_authorization(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    sim: &Simulated,
    wait: impl Fn(),
) {
    sim.set_authorization(Authorization::Denied);
    click_setting(cx, window, "notify-sustained");
    wait();
    assert_eq!(
        sim.prompts(),
        0,
        "denied OS permission must not be prompted again"
    );
    click_setting(cx, window, "notify-sustained");
    wait();
    sim.set_authorization(Authorization::NotDetermined);
    sim.hold_replies();
    click_setting(cx, window, "notify-sustained");
    wait();
    cx.update(|cx| sim.reply(cx)); // undetermined; queues the user's prompt result
    click_setting(cx, window, "notify-sustained");
    wait();
    sim.set_authorization(Authorization::Denied);
    click_setting(cx, window, "notify-sustained");
    wait();
    cx.update(|cx| sim.reply(cx)); // old grant: a new opt-in is still awaiting its own query
    drive(cx, window, |window, _| {
        assert!(
            window
                .find("alert-status")
                .label()
                .unwrap()
                .contains("확인하고 있습니다")
        );
    });
    cx.update(|cx| sim.reply(cx)); // current query: denied
    sim.release_replies();
    assert_eq!(sim.prompts(), 1);

    click_setting(cx, window, "notify-sustained");
    wait();
    sim.set_authorization(Authorization::NotDetermined);
    click_setting(cx, window, "notify-sustained");
    wait();
    assert_eq!(sim.prompts(), 2);
}

pub(super) fn exercise_erasure(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    (session, summaries_path): (&LiveSession, &Path),
    wait: impl Fn(),
) {
    let before = session.diagnosis().unwrap();
    let saved = std::fs::read(summaries_path).unwrap();
    click_setting(cx, window, "clear-spike-summaries");
    assert_eq!(
        session.diagnosis().unwrap().summaries,
        before.summaries,
        "opening confirmation must not clear saved summaries"
    );
    drive(cx, window, |window, cx| {
        assert_eq!(window.find("cancel-clear-summaries").focused(), Some(true));
        window.click("cancel-clear-summaries", cx);
        assert_eq!(window.find("clear-spike-summaries").focused(), Some(true));
    });
    assert_eq!(session.diagnosis().unwrap().summaries, before.summaries);
    assert_eq!(std::fs::read(summaries_path).unwrap(), saved);
    drive(cx, window, |window, cx| {
        window.press("space", cx);
        assert!(window.find("confirm-clear-summaries").visible());
        window.press("escape", cx);
        assert_eq!(window.find("clear-spike-summaries").focused(), Some(true));
    });
    assert_eq!(session.diagnosis().unwrap().summaries, before.summaries);
    click_setting(cx, window, "clear-spike-summaries");
    drive(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(session.diagnosis().unwrap().summaries, before.summaries);
    drive(cx, window, |window, cx| {
        window.press("tab", cx);
        assert_eq!(window.find("confirm-clear-summaries").focused(), Some(true));
        window.click("confirm-clear-summaries", cx);
    });
    let cleared = session.diagnosis().unwrap();
    assert!(cleared.summaries.is_empty() && cleared.preferences.record_spikes);
    assert_eq!(cleared.preferences, before.preferences);
    wait();
    assert!(!summaries_path.exists());
    drive(cx, window, |window, _| {
        assert_eq!(window.find("clear-spike-summaries").disabled(), Some(true));
        assert_eq!(window.find("clear-spike-summaries").focused(), Some(true));
        assert!(window.try_find("confirm-clear-summaries").is_none());
    });

    // Empty stores no longer offer a UI delete. Exercise the existing store
    // failure and retry contract directly, observing its reports in Settings.
    std::fs::create_dir(summaries_path).unwrap();
    session.clear_summaries().unwrap();
    wait();
    assert!(matches!(
        session.diagnosis().unwrap().status,
        StoreStatus::Failed(_)
    ));
    assert!(session.diagnosis().unwrap().recording.is_none());
    drive(cx, window, |window, _| {
        let status = window.find("record-status");
        let label = status.label().unwrap();
        assert!(label.contains("기록이 중지되었습니다."));
        assert!(label.contains("저장 실패"));
        assert_eq!(window.find("clear-spike-summaries").disabled(), Some(true));
    });
    std::fs::remove_dir(summaries_path).unwrap();
    session.clear_summaries().unwrap();
    wait();
    assert!(session.diagnosis().unwrap().recording.is_some());
}
