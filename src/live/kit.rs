use super::{LiveFeed, LiveSession, LiveUpdate};
use gpui_kit::{App, AppContext, BackgroundExecutor, Context, Subscription, Task, Window};

/// Retain beside the view's latest immutable sample, never inside `render`.
pub struct LiveBinding {
    session: LiveSession,
    _delivery: Task<()>,
    _subscriptions: Vec<Subscription>,
    executor: BackgroundExecutor,
}
impl LiveBinding {
    pub fn session(&self) -> &LiveSession {
        &self.session
    }
    pub fn request_quit(&self, cx: &mut App) {
        self.session.cancel();
        let session = self.session.clone();
        let joined = cx.background_spawn(async move { session.shutdown() });
        cx.spawn(async move |cx| {
            report(joined.await);
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
}
impl Drop for LiveBinding {
    fn drop(&mut self) {
        self.session.cancel();
        let session = self.session.clone();
        self.executor
            .spawn(async move { report(session.shutdown()) })
            .detach();
    }
}
impl LiveFeed {
    /// Installs native events once and applies completed updates on the main thread.
    /// `apply` owns the latest sample; the binding notifies once after it returns.
    pub fn bind<T: 'static>(
        self,
        window: &mut Window,
        cx: &mut Context<T>,
        mut apply: impl FnMut(&mut T, LiveUpdate, &mut Context<T>) + 'static,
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
        let delivery = cx.spawn({
            let session = session.clone();
            async move |view, cx| {
                while let Some(update) = updates.next().await {
                    if !session.accepts(&update) {
                        continue;
                    }
                    if view
                        .update(cx, |view, cx| {
                            apply(view, update, cx);
                            cx.notify();
                        })
                        .is_err()
                    {
                        session.cancel();
                        break;
                    }
                }
            }
        });
        LiveBinding {
            session,
            _delivery: delivery,
            _subscriptions: vec![sleep, wake],
            executor: cx.background_executor().clone(),
        }
    }
}

fn report(result: Result<(), super::ShutdownError>) {
    if let Err(error) = result {
        eprintln!("Mactivity telemetry shutdown failed: {error}");
    }
}
