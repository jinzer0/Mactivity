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
use expiry::FrozenChart;
use gpui_kit::*;
use mactivity::metrics::Stamp;
use std::{cell::Cell, rc::Rc, time::Duration};

gpui_kit::actions!(
    mactivity_history,
    [
        ExitHistory,
        PreviousSample,
        NextSample,
        FirstSample,
        LastSample
    ]
);

const KEY_CONTEXT: &str = "MactivityHistory";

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
    selection: Option<Selection>,
    request: Option<Task<()>>,
    expiry: Option<Task<()>>,
}

pub(super) struct History {
    session: Option<LiveSession>,
    inspection: Option<Inspection>,
    chart: FocusHandle,
    toggle: FocusHandle,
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
            chart: cx.focus_handle(),
            toggle: cx.focus_handle().tab_stop(true),
            ranges: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            bounds: Rc::default(),
            spikes_open: false,
            alert_expired: false,
        }
    }

    pub(super) fn bind_keys(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("escape", ExitHistory, Some(KEY_CONTEXT)),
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
        if self.inspection.take().is_some()
            && let Some(session) = &self.session
        {
            session.cancel_history();
        }
    }

    pub(super) fn observe(&mut self, stamp: Stamp) {
        if let Some(i) = &mut self.inspection {
            if i.query.end.epoch != stamp.epoch {
                self.clear();
            } else if i.deadline().is_some_and(|due| stamp.at >= due) {
                i.advance(stamp.at);
            }
        }
    }
}

impl DashboardView {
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
            pixels: f32::from(self.history.bounds.get().size.width).max(1.) as u32,
            target,
        };
        let session = session.clone();
        let previous = self.history.inspection.take();
        self.history.inspection = Some(Inspection {
            query,
            opener: previous.as_ref().map_or(opener, |i| i.opener.clone()),
            chart: FrozenChart::default(),
            selection,
            request: None,
            expiry: None,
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

    fn request_history(&mut self, query: HistoryQuery, cx: &mut Context<Self>) {
        let (Some(session), Some(inspection)) =
            (&self.history.session, &mut self.history.inspection)
        else {
            return;
        };
        inspection.query = query;
        inspection.selection = None;
        let view = cx.weak_entity();
        inspection.request = Some(session.request_history(query, cx, move |reply, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| view.apply_history(reply, cx));
            }
        }));
        self.refresh_history(cx);
    }

    fn apply_history(&mut self, reply: HistoryReply, cx: &mut Context<Self>) {
        let Some(inspection) = &mut self.history.inspection else {
            return;
        };
        inspection.chart = FrozenChart::from_reply(reply.points, reply.keys, &reply.selection);
        inspection.selection = Some(reply.selection);
        self.refresh_history(cx);
    }
}
