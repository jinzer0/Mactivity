use super::MonitorSession;
use crate::{IntervalConfig, preferences::IntervalPreferences};
use gpui_kit::{App, Task};
use mactivity::sampling::SampleInterval;
use std::{io, rc::Rc, sync::mpsc, time::Duration};

pub(super) struct Persistence {
    writer: IntervalPreferences,
    results: Rc<mpsc::Receiver<(SampleInterval, bool)>>,
    feedback: Option<Task<()>>,
}

impl Persistence {
    pub(super) fn start(config: IntervalConfig) -> io::Result<Self> {
        let path = config.path?;
        let (send, results) = mpsc::channel();
        let notify = move |interval, result: io::Result<()>| {
            if send.send((interval, result.is_err())).is_err() {
                // Shutdown reports the final result independently.
            }
        };
        let writer = {
            #[cfg(all(test, debug_assertions))]
            if let Some(probe) = config.probe {
                IntervalPreferences::start_with_probe(&path, notify, probe)
            } else {
                IntervalPreferences::start(&path, notify)
            }
            #[cfg(not(all(test, debug_assertions)))]
            IntervalPreferences::start(&path, notify)
        }?;
        Ok(Self {
            writer,
            results: Rc::new(results),
            feedback: None,
        })
    }

    pub(super) fn save(&mut self, interval: SampleInterval, cx: &mut App) -> io::Result<()> {
        self.writer.set_interval(interval)?;
        // Replacing the listener never interrupts a write. The result belongs
        // to the session, not necessarily the window that made the selection.
        let results = Rc::clone(&self.results);
        self.feedback = Some(cx.spawn(async move |cx| {
            let failed = loop {
                match results.try_recv() {
                    Ok((saved, failed)) if saved == interval => break failed,
                    Ok(_) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => break true,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            cx.update_global::<MonitorSession, _>(|monitor, cx| {
                monitor.report_save(interval, failed, cx);
            });
        }));
        Ok(())
    }

    pub(super) fn finish(self) -> io::Result<()> {
        self.writer.shutdown(Duration::from_secs(2))
    }
}
