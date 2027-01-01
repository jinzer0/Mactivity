use super::{DashboardView, FixtureKind, FixtureStream};
use crate::{
    dashboard_model::DashboardStream,
    fixtures::{DiagnosisFixture, FixtureStep},
    live::SharedSample,
};
use gpui_kit::{AnyWindowHandle, Entity, HeadlessAppContext, Window, test::TestWindowExt};
use mactivity::{
    metrics::{Interval, Observation, Stamp},
    sampling::SampleInterval,
    system::MemoryPressure,
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub(super) fn publish_history(
    cx: &mut HeadlessAppContext,
    view: &Entity<DashboardView>,
    publish: impl Fn(Stamp, SharedSample),
) {
    let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
    let mut stream = DashboardStream::default();
    let end = Instant::now();
    // One warmup tick outside the chart. The center is a distinct historical
    // peak with Editor leading, unlike the live Browser sample at the right.
    for age in (0..=61).rev() {
        let stamp = Stamp {
            at: end - Duration::from_secs(age),
            epoch: 0,
        };
        let sample = if age == 30 {
            let previous = Stamp {
                at: stamp.at - Duration::from_secs(1),
                ..stamp
            };
            fixture.set_next(FixtureStep::RankCrossover);
            let frame = fixture.diagnosis_frame(
                stamp,
                DiagnosisFixture {
                    cadence: SampleInterval::default(),
                    cpu: (
                        Interval::between(previous, stamp).expect("one second"),
                        Observation::Measured(90.),
                    ),
                    used_bytes: Observation::Measured(8_000_000_000),
                    pressure: (stamp, Observation::Measured(MemoryPressure::Normal)),
                    absent_app: None,
                },
            );
            fixture.set_next(FixtureStep::Steady);
            stream.present(
                frame.with_wall_time(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)),
            )
        } else {
            fixture.sample_in(&mut stream, stamp)
        };
        assert!(sample.is_ok(), "fixture failed at age {age}");
        let sample = Arc::new(sample);
        publish(stamp, Arc::clone(&sample));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
    }
}

pub(super) enum Destination {
    Cpu,
    Gpu,
    Ram,
    Battery,
    Network,
    Storage,
    Past,
    Settings,
}

use Destination::*;

// Leave room for the full inspector below the chart, including when stacked.
const INSPECTORS: [Destination; 4] = [Cpu, Gpu, Ram, Storage];
const PAGES: [Destination; 4] = [Battery, Network, Past, Settings];
pub(super) const CASES: [((u16, u16), [Destination; 4]); 4] = [
    ((1100, 1200), INSPECTORS),
    ((720, 1400), INSPECTORS),
    ((1100, 900), PAGES),
    ((720, 1000), PAGES),
];

fn reading(window: &Window, id: &'static str, value: &str) {
    let target = window.find(id);
    assert!(target.visible(), "{id} offscreen: {:?}", target.bounds());
    assert_eq!(target.value(), Some(value), "{id}");
}

impl Destination {
    pub(super) const fn name(&self) -> &'static str {
        match self {
            Cpu => "cpu",
            Gpu => "gpu",
            Ram => "ram",
            Battery => "battery",
            Network => "network",
            Storage => "storage",
            Past => "past",
            Settings => "settings",
        }
    }

    pub(super) fn open(&self, cx: &mut HeadlessAppContext, handle: AnyWindowHandle) {
        let key = match self {
            Cpu | Past => "cmd-2",
            Gpu => "cmd-3",
            Ram => "cmd-4",
            Battery => "cmd-5",
            Network => "cmd-6",
            Storage => "cmd-7",
            Settings => "cmd-,",
        };
        cx.update_window(handle, |_, win, cx| {
            win.render_frame(cx);
            win.press(key, cx);
            match self {
                Cpu | Ram => {
                    win.click("app-row:/Fixture/Browser.app", cx);
                    win.click("process-101-1", cx);
                }
                Storage => win.click("storage-app:/Fixture/Browser.app", cx),
                Past => win.click("history-chart", cx),
                Gpu | Battery | Network | Settings => {}
            }
        })
        .expect("navigate dashboard");
        cx.run_until_parked();
        cx.update_window(handle, |_, win, cx| {
            win.render_frame(cx);
            self.verify(win);
        })
        .expect("paint destination");
    }

    fn verify(&self, win: &Window) {
        assert_eq!(
            win.try_find("interval-settings").is_some(),
            matches!(self, Settings)
        );
        if matches!(self, Cpu | Ram) {
            let inspector = win.find("process-inspector");
            assert_eq!(inspector.label(), Some("Browser"));
            assert!(inspector.bounds().bottom() <= win.viewport_size().height);
            assert!(win.find("selected-process").visible());
            reading(win, "app-total-cpu", "24%");
            reading(win, "app-total-memory", "953.7 MB");
        }
        match self {
            Cpu => {
                reading(win, "cpu-device-usage", "40%");
                let first_core = win.find("core-fill-0");
                assert!(
                    first_core.visible(),
                    "CPU core meter {:?} outside {:?}",
                    first_core.bounds(),
                    win.viewport_size(),
                );
                assert!(win.find("history-chart").visible());
            }
            Gpu => {
                reading(win, "gpu-device-usage", "25%");
                assert!(win.try_find("app-search").is_none());
                assert!(win.try_find("process-inspector").is_none());
            }
            Ram => {
                reading(win, "ram-capacity-percent", "50%");
                reading(win, "ram-used-capacity", "7.5 GB / 14.9 GB");
                assert!(win.find("history-chart").visible());
            }
            Battery => {
                reading(win, "battery-dc-input", "52.0 W");
                reading(win, "battery-consumption", "29.0 W");
                reading(win, "battery-flow", "17.0 W");
            }
            Network => {
                reading(win, "network-default-interface", "fixture-en0");
                reading(win, "network-receive", "2.00 MB/s");
                reading(win, "network-send", "0.50 MB/s");
                assert!(win.try_find("app-network-rates").is_none());
            }
            Storage => {
                reading(win, "physical-read-7", "2.00 MB/s");
                reading(win, "physical-write-7", "1.00 MB/s");
                let inspector = win.find("storage-process-inspector");
                assert!(inspector.visible());
                assert!(inspector.bounds().bottom() <= win.viewport_size().height);
                assert_eq!(inspector.label(), Some("Browser"));
            }
            Past => {
                assert!(win.find("history-live").visible());
                assert!(win.try_find("process-inspector").is_none());
                reading(win, "history-total", "90%");
                reading(win, "history-leader:/Fixture/Editor.app", "32%");
            }
            Settings => {
                assert!(win.find("interval-settings").visible());
                assert_eq!(win.find("interval-1000").selected(), Some(true));
                assert_eq!(win.find("menu-bar-visible").checked(), Some(true));
                assert_eq!(win.find("menu-metric-ram").selected(), Some(true));
                assert_eq!(win.find("login-at-startup").checked(), Some(false));
                assert_eq!(win.find("notify-sustained").checked(), Some(false));
                assert_eq!(win.find("record-spikes").checked(), Some(true));
                assert_eq!(win.find("clear-spike-summaries").disabled(), Some(true));
            }
        }
    }
}
