use super::{LiveFeed, LiveSession, LiveUpdate, SharedSample};
use gpui_kit::{App, Subscription, Task};
#[cfg(test)]
use gpui_kit::{BackgroundExecutor, Context, Window};

/// The application owns one consumer, including when it has no windows.
pub struct LiveBinding {
    session: LiveSession,
    _delivery: Task<()>,
    _power: [Subscription; 2],
    #[cfg(test)]
    view_executor: Option<BackgroundExecutor>,
}

impl LiveBinding {
    pub fn session(&self) -> &LiveSession {
        &self.session
    }

    pub(crate) fn shutdown(&self) {
        report(self.session.shutdown());
    }

    pub(crate) fn advanced(&self) -> bool {
        self.session.0.mailbox.lock().options.advanced
    }

    /// A window can reopen before the queued sleep/wake reset is delivered.
    pub(crate) fn is_current(&self, sample: &SharedSample) -> bool {
        let Ok(sample) = sample.as_ref() else {
            return false;
        };
        // A published sample can be reused until the next scheduled tick.
        // Read the cadence before locking the mailbox, as lifecycle commands lock control first.
        let max_age =
            crate::dashboard_model::MAX_SAMPLE_GAP.max(self.session.interval().duration());
        let state = self.session.0.mailbox.lock();
        let stamp = sample.stamp();
        !state.closed
            && !state.sleeping
            && stamp.epoch == state.epoch
            && stamp.at.elapsed() <= max_age
    }
}

impl LiveFeed {
    pub(crate) fn bind_app(
        self,
        cx: &mut App,
        mut apply: impl FnMut(LiveUpdate, &mut App) + 'static,
    ) -> LiveBinding {
        let Self {
            session,
            mut updates,
        } = self;
        let sleep = cx.on_system_sleep({
            let session = session.clone();
            move |_| session.sleep()
        });
        let wake = cx.on_system_wake({
            let session = session.clone();
            move |_| session.wake()
        });
        let delivery = cx.spawn({
            let session = session.clone();
            async move |cx| {
                while let Some(update) = updates.next().await {
                    if session.accepts(&update) {
                        cx.update(|cx| apply(update, cx));
                    }
                }
            }
        });
        LiveBinding {
            session,
            _delivery: delivery,
            _power: [sleep, wake],
            #[cfg(test)]
            view_executor: None,
        }
    }

    /// A deliberately window-scoped binding for the standalone Kit tests.
    #[cfg(test)]
    pub fn bind<T: 'static>(
        self,
        window: &mut Window,
        cx: &mut Context<T>,
        mut apply: impl FnMut(&mut T, LiveUpdate, &mut Context<T>) + 'static,
    ) -> LiveBinding {
        let session = self.session.clone();
        let id = window.window_handle().window_id();
        // These app-lifetime guards must survive the view being released first.
        cx.on_window_closed({
            let session = session.clone();
            move |_, closed| {
                if closed == id {
                    report(session.shutdown());
                }
            }
        })
        .detach();
        App::on_app_quit(cx, {
            let session = session.clone();
            move |_| {
                // The pinned runtime gives quit futures 200ms. Join in the
                // synchronous hook phase instead of letting that timeout detach it.
                report(session.shutdown());
                std::future::ready(())
            }
        })
        .detach();
        let view = cx.weak_entity();
        let mut binding = self.bind_app(cx, move |update, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    apply(view, update, cx);
                    cx.notify();
                });
            } else {
                session.cancel();
            }
        });
        binding.view_executor = Some(cx.background_executor().clone());
        binding
    }
}

#[cfg(test)]
impl Drop for LiveBinding {
    fn drop(&mut self) {
        if let Some(executor) = &self.view_executor {
            self.session.cancel();
            let session = self.session.clone();
            executor
                .spawn(async move { report(session.shutdown()) })
                .detach();
        }
    }
}

fn report(result: Result<(), super::ShutdownError>) {
    if let Err(error) = result {
        eprintln!("Mactivity telemetry shutdown failed: {error}");
    }
}
