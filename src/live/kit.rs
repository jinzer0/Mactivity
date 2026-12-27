use super::{Instant, LiveFeed, LiveSession, LiveUpdate, SharedSample, Updates};
use crate::dashboard_model::MAX_SAMPLE_GAP;
use gpui_kit::{App, BackgroundExecutor, Subscription, Task};
#[cfg(test)]
use gpui_kit::{Context, Window};
use mactivity::metrics::Stamp;
use std::{cell::Cell, future::poll_fn, pin::Pin, rc::Rc, task::Poll, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interruption {
    Delayed(Option<Stamp>),
    Stopped,
}

impl Interruption {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Delayed(_) => "갱신 지연",
            Self::Stopped => "수집 중단 · Mactivity를 종료한 뒤 다시 여세요.",
        }
    }
}

type Delivery = Result<LiveUpdate, Interruption>;

#[derive(Clone, Copy)]
enum Watch {
    First(Instant),
    Live(Stamp),
    Idle,
}

impl Watch {
    fn last(self) -> Option<Stamp> {
        match self {
            Self::Live(stamp) => Some(stamp),
            Self::First(_) | Self::Idle => None,
        }
    }
}

struct Freshness {
    clock: BackgroundExecutor,
    watch: Cell<Watch>,
}

impl Updates {
    // One consumer owns both waits. A queued publication (including close)
    // wins over the deadline, and no expiry task can outlive this binding.
    async fn listen(
        mut self,
        session: LiveSession,
        freshness: Rc<Freshness>,
        mut apply: impl FnMut(Delivery),
    ) {
        let Freshness { clock, watch } = &*freshness;
        let mut alarm = None;
        loop {
            let mut next = std::pin::pin!(self.next());
            let delivery = poll_fn(|cx| {
                if let Poll::Ready(update) = next.as_mut().poll(cx) {
                    return Poll::Ready(update.ok_or(Interruption::Stopped));
                }
                let since = match watch.get() {
                    Watch::First(start) => start,
                    Watch::Live(stamp) => stamp.at,
                    Watch::Idle => return Poll::Pending,
                };
                let due = since + session.display_age();
                let now = clock.now();
                if now >= due {
                    return Poll::Ready(Err(Interruption::Delayed(watch.get().last())));
                }
                // Reuse an earlier alarm across fast samples. On wake, only
                // the newest stamp and the current interval decide expiry.
                if alarm
                    .as_ref()
                    .is_some_and(|(at, _)| *at <= now || *at > due)
                {
                    alarm = None;
                }
                let (_, timer) = alarm.get_or_insert_with(|| (due, clock.timer(due - now)));
                if Pin::new(timer).poll(cx).is_ready() {
                    alarm = None;
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            })
            .await;
            match delivery {
                Err(Interruption::Stopped) => {
                    apply(delivery);
                    return;
                }
                Err(Interruption::Delayed(_)) => {
                    watch.set(Watch::Idle);
                    alarm = None;
                    apply(delivery);
                }
                Ok(update) => {
                    if !session.accepts(&update) {
                        continue;
                    }
                    let next = match update.sample().map(|sample| sample.as_ref()) {
                        Some(Ok(sample)) => {
                            let stamp = sample.stamp();
                            let start = stamp.at.min(update.started_at());
                            if clock.now().saturating_duration_since(start) > session.max_age() {
                                Err(Interruption::Delayed(Some(stamp)))
                            } else {
                                Ok(Watch::Live(stamp))
                            }
                        }
                        Some(Err(_)) => Err(Interruption::Delayed(watch.get().last())),
                        None if session.0.mailbox.lock().sleeping => Ok(Watch::Idle),
                        None => Ok(Watch::First(clock.now())),
                    };
                    if !matches!(next, Ok(Watch::Live(_))) {
                        alarm = None;
                    }
                    watch.set(next.unwrap_or(Watch::Idle));
                    apply(next.map(|_| update));
                }
            }
        }
    }
}

impl LiveSession {
    fn max_age(&self) -> Duration {
        MAX_SAMPLE_GAP.max(self.interval().duration())
    }

    // The next sweep starts one interval later. Only a sample already
    // accepted for display can bridge that sweep, never a late delivery.
    fn display_age(&self) -> Duration {
        MAX_SAMPLE_GAP.max(self.interval().duration() + Duration::from_secs(1))
    }
}

/// The application owns one consumer, including when it has no windows.
pub struct LiveBinding {
    session: LiveSession,
    freshness: Rc<Freshness>,
    _delivery: Task<()>,
    _power: [Subscription; 2],
    #[cfg(test)]
    window_scoped: bool,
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
        // Read the cadence before locking the mailbox, as lifecycle commands lock control first.
        let stamp = sample.stamp();
        let now = self.freshness.clock.now();
        let fresh = if self.freshness.watch.get().last() == Some(stamp) {
            now < stamp.at + self.session.display_age()
        } else {
            now.saturating_duration_since(stamp.at) <= self.session.max_age()
        };
        let state = self.session.0.mailbox.lock();
        !state.closed && !state.sleeping && stamp.epoch == state.epoch && fresh
    }
}

impl LiveFeed {
    pub(crate) fn bind_app(
        self,
        cx: &mut App,
        mut apply: impl FnMut(Delivery, &mut App) + 'static,
    ) -> LiveBinding {
        let Self { session, updates } = self;
        let sleep = cx.on_system_sleep({
            let session = session.clone();
            move |_| session.sleep()
        });
        let wake = cx.on_system_wake({
            let session = session.clone();
            move |_| session.wake()
        });
        let clock = cx.background_executor().clone();
        let freshness = Rc::new(Freshness {
            watch: Cell::new(Watch::First(clock.now())),
            clock,
        });
        let delivery = cx.spawn({
            let session = session.clone();
            let freshness = Rc::clone(&freshness);
            async move |cx| {
                updates
                    .listen(session, freshness, |update| {
                        cx.update(|cx| apply(update, cx))
                    })
                    .await;
            }
        });
        LiveBinding {
            session,
            freshness,
            _delivery: delivery,
            _power: [sleep, wake],
            #[cfg(test)]
            window_scoped: false,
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
            let Ok(update) = update else { return };
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    apply(view, update, cx);
                    cx.notify();
                });
            } else {
                session.cancel();
            }
        });
        binding.window_scoped = true;
        binding
    }
}

#[cfg(test)]
impl Drop for LiveBinding {
    fn drop(&mut self) {
        if self.window_scoped {
            self.session.cancel();
            let session = self.session.clone();
            self.freshness
                .clock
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
