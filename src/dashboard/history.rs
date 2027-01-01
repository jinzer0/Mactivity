mod cursor;
mod expiry;
#[cfg(all(test, debug_assertions))]
mod expiry_tests;
mod panel;
mod spikes;
#[cfg(all(test, debug_assertions))]
mod tests;

use super::{DashboardView, resource_tab};
use crate::{
    dashboard_model::{
        Resource, TRACE_SPAN as SHORT,
        history::{HISTORY_SPAN, SampleKey},
    },
    live::{
        LiveSession,
        query::{ChartPoint, HistoryQuery, HistoryReply, Selection, Target},
    },
};
use expiry::{FrozenChart, history_pixels};
use gpui_kit::*;
use mactivity::metrics::Stamp;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

gpui_kit::actions!(
    mactivity_history,
    [
        ExitHistory,
        CollapseSpikeSummaries,
        PreviousSample,
        NextSample,
        FirstSample,
        LastSample
    ]
);

const KEY_CONTEXT: &str = "MactivityHistory";
const SPIKE_KEY_CONTEXT: &str = "MactivitySpikeSummaries";

fn local_time(time: SystemTime) -> Option<libc::tm> {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let seconds = libc::time_t::try_from(seconds).ok()?;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r initializes the caller-owned tm on success.
    let local = unsafe {
        if libc::localtime_r(&seconds, local.as_mut_ptr()).is_null() {
            return None;
        }
        local.assume_init()
    };
    Some(local)
}

fn time_of_day(local: libc::tm) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        local.tm_hour, local.tm_min, local.tm_sec
    )
}

struct Entry {
    span: Duration,
    target: Target,
    painted_end: Option<Stamp>,
    opener: FocusHandle,
}

struct Inspection {
    query: HistoryQuery,
    opener: FocusHandle,
    chart: FrozenChart,
    plot_pixels: Rc<Cell<Option<u32>>>,
    selection: Option<Selection>,
    request: Option<Task<()>>,
}

pub(super) struct History {
    session: Option<LiveSession>,
    inspection: Option<Inspection>,
    expiry: Option<(Instant, Task<()>)>,
    chart: FocusHandle,
    toggle: FocusHandle,
    peak: FocusHandle,
    spikes: FocusHandle,
    ranges: [FocusHandle; 2],
    bounds: Rc<Cell<Bounds<Pixels>>>,
    spikes_open: bool,
    alert_expired: bool,
}

impl History {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            session: None,
            inspection: None,
            expiry: None,
            chart: cx.focus_handle(),
            toggle: cx.focus_handle().tab_stop(true),
            peak: cx.focus_handle().tab_stop(true),
            spikes: cx.focus_handle().tab_stop(true),
            ranges: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            bounds: Rc::default(),
            spikes_open: false,
            alert_expired: false,
        }
    }

    pub(super) fn bind_keys(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("escape", ExitHistory, Some(KEY_CONTEXT)),
            KeyBinding::new("escape", CollapseSpikeSummaries, Some(SPIKE_KEY_CONTEXT)),
            KeyBinding::new("left", PreviousSample, Some(KEY_CONTEXT)),
            KeyBinding::new("right", NextSample, Some(KEY_CONTEXT)),
            KeyBinding::new("home", FirstSample, Some(KEY_CONTEXT)),
            KeyBinding::new("end", LastSample, Some(KEY_CONTEXT)),
        ]);
    }

    pub(super) fn is_open(&self) -> bool {
        self.inspection.is_some()
    }

    pub(super) fn clear(&mut self) {
        self.spikes_open = false;
        self.alert_expired = false;
        self.close_inspection();
    }

    fn close_inspection(&mut self) {
        self.expiry = None;
        if self.inspection.take().is_some()
            && let Some(session) = &self.session
        {
            session.cancel_history();
        }
    }

    pub(super) fn observe(&mut self, stamp: Stamp) {
        if self
            .inspection
            .as_ref()
            .is_some_and(|i| i.query.end.epoch != stamp.epoch)
        {
            self.clear();
        }
    }
}

impl DashboardView {
    pub(super) fn history_visibility_changed(&mut self, cx: &mut Context<Self>) {
        if !self.window_visible {
            self.history.expiry = None;
        } else if self.history.is_open() || self.history.spikes_open {
            self.refresh_history_chart(cx);
            cx.notify();
        }
    }

    pub(crate) fn with_history(mut self, session: Option<LiveSession>) -> Self {
        self.history.session = session;
        self
    }

    /// The selected publication, including a publication with a missing reading.
    pub(crate) fn selected_history_key(&self) -> Option<SampleKey> {
        match self.history.inspection.as_ref()?.selection.as_ref()? {
            Selection::Found { sample, .. } => Some(sample.key()),
            _ => None,
        }
    }

    fn open_history(
        &mut self,
        Entry {
            span,
            target,
            painted_end,
            opener,
        }: Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(resource)) = (&self.history.session, self.resource()) else {
            return;
        };
        self.history.alert_expired = false;
        let live = self.sample().map(|sample| sample.stamp());
        let end = self
            .history
            .inspection
            .as_ref()
            .map(|i| i.query.end)
            .or(painted_end)
            .or(live);
        let obsolete_frame =
            painted_end.is_some_and(|end| live.is_none_or(|stamp| stamp.epoch != end.epoch));
        let selection = match (end, target) {
            _ if obsolete_frame => Some(Selection::Expired),
            (Some(end), Target::Sample(key)) if key.epoch() != end.epoch => {
                Some(Selection::Expired)
            }
            (None, Target::Sample(_)) => Some(Selection::Expired),
            (None, _) => Some(Selection::Empty),
            _ => None,
        };
        let query = HistoryQuery {
            end: end.unwrap_or_else(|| Stamp {
                epoch: 0,
                at: cx.background_executor().now(),
            }),
            resource,
            span,
            // The destination plot may not have had a layout yet.
            pixels: history_pixels(window.viewport_size().width),
            target,
        };
        let session = session.clone();
        let previous = self.history.inspection.take();
        self.history.expiry = None;
        self.history.inspection = Some(Inspection {
            query,
            opener: previous.as_ref().map_or(opener, |i| i.opener.clone()),
            chart: FrozenChart::default(),
            plot_pixels: Rc::default(),
            selection,
            request: None,
        });
        drop(previous);
        self.history.chart.focus(window, cx);
        if self
            .history
            .inspection
            .as_ref()
            .is_some_and(|i| i.selection.is_none())
        {
            self.request_history(query, cx);
        } else {
            session.cancel_history();
            cx.notify();
        }
    }

    fn request_history(&mut self, mut query: HistoryQuery, cx: &mut Context<Self>) {
        let (Some(session), Some(inspection)) =
            (&self.history.session, &mut self.history.inspection)
        else {
            return;
        };
        query.pixels = inspection.plot_pixels.get().unwrap_or(query.pixels);
        inspection.query = query;
        inspection.selection = None;
        let view = cx.weak_entity();
        inspection.request = Some(session.request_history(query, cx, move |reply, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.apply_history(reply, cx));
            }
        }));
        if self.window_visible {
            self.refresh_history_chart(cx);
            cx.notify();
        }
    }

    fn apply_history(&mut self, reply: HistoryReply, cx: &mut Context<Self>) {
        let Some(inspection) = &mut self.history.inspection else {
            return;
        };
        inspection.receive(reply);
        if self.window_visible {
            self.refresh_history_chart(cx);
            cx.notify();
        }
    }
}
