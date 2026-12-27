use super::MonitorSession;
use crate::{IntervalConfig, preferences::IntervalPreferences};
use gpui_kit::{App, Task};
use mactivity::sampling::SampleInterval;
use std::{io, sync::mpsc, time::Duration};

#[cfg(all(test, debug_assertions))]
mod tests;

pub(super) struct Persistence {
    writer: IntervalPreferences,
    feedback: Option<Task<()>>,
}

impl Persistence {
    pub(super) fn start(config: IntervalConfig) -> io::Result<Self> {
        let writer = IntervalPreferences::start(
            config.path?,
            #[cfg(all(test, debug_assertions))]
            config.probe,
        )?;
        Ok(Self {
            writer,
            feedback: None,
        })
    }

    pub(super) fn save(&mut self, interval: SampleInterval, cx: &mut App) -> io::Result<()> {
        let Some(result) = self.writer.set_interval(interval)? else {
            return Ok(());
        };
        // Replacing the listener never interrupts a write. The result belongs
        // to the session, not necessarily the window that made the selection.
        self.feedback = Some(cx.spawn(async move |cx| {
            let failed = loop {
                match result.try_recv() {
                    Ok(failed) => break failed,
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
