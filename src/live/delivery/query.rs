//! On-demand history. No timeline, point list or projection is cached by the session.
use super::LiveSession;
use crate::dashboard_model::{
    Resource, TimelinePoint, TrendKey,
    history::{HISTORY_SPAN, HistoricalSample, SampleKey},
};
use gpui_kit::{App, AppContext, Task};
use mactivity::metrics::{Observation, Stamp};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) enum Target {
    First,
    Last,
    Cursor(Stamp),
    Sample(SampleKey),
}

#[derive(Clone, Copy)]
pub(crate) struct HistoryQuery {
    pub resource: Resource,
    pub end: Stamp,
    pub span: Duration,
    pub pixels: u32,
    pub target: Target,
}

pub(crate) struct ChartPoint {
    pub key: SampleKey,
    pub x: f64,
    pub value: Observation<f64>,
    pub connects: bool,
}

pub(crate) enum Selection {
    Found {
        sample: Arc<HistoricalSample>,
        at: Stamp,
        x: f64,
    },
    Gap,
    Empty,
    Expired,
    InvalidRange,
}

pub(crate) struct HistoryReply {
    pub points: Vec<ChartPoint>,
    /// In publication order, including missing samples and subpixel peaks.
    pub keys: Vec<SampleKey>,
    pub selection: Selection,
}

impl LiveSession {
    /// Keep the returned task in the view. Dropping it cancels its callback.
    pub(crate) fn request_history(
        &self,
        query: HistoryQuery,
        cx: &mut App,
        apply: impl FnOnce(HistoryReply, &mut App) + 'static,
    ) -> Task<()> {
        let request = self.begin_query(query);
        let worker = request.clone();
        let result = cx.background_spawn(async move { worker.project(Instant::now()) });
        cx.spawn(async move |cx| {
            if let Some(reply) = result.await {
                cx.update(|cx| {
                    if let Some(reply) = request.accept(reply, Instant::now()) {
                        apply(reply, cx);
                    }
                });
            }
        })
    }

    pub(crate) fn cancel_history(&self) {
        self.0.mailbox.lock().invalidate_query();
    }

    pub(super) fn begin_query(&self, query: HistoryQuery) -> Request {
        let mut state = self.0.mailbox.lock();
        state.invalidate_query();
        Request {
            session: self.clone(),
            number: state.request,
            query,
        }
    }
}

#[derive(Clone)]
pub(super) struct Request {
    session: LiveSession,
    number: u64,
    query: HistoryQuery,
}

impl Request {
    fn current(&self, state: &super::delivery::State) -> bool {
        !state.closed
            && !state.sleeping
            && state.epoch == self.query.end.epoch
            && state.request == self.number
    }

    pub(super) fn project(&self, now: Instant) -> Option<HistoryReply> {
        let mut state = self.session.0.mailbox.lock();
        if !self.current(&state) {
            return None;
        }
        let q = self.query;
        if q.end.at > now || q.span.is_zero() || q.resource == Resource::Gpu {
            return Some(HistoryReply {
                points: Vec::new(),
                keys: Vec::new(),
                selection: Selection::InvalidRange,
            });
        }
        let view = state.history.view(Stamp { at: now, ..q.end });
        let trace = view.timeline(&TrendKey::Resource(q.resource), q.end, q.span);
        let points = trace.points();
        let point = match q.target {
            Target::First => points.first(),
            Target::Last => points.last(),
            Target::Cursor(cursor) => trace.at(cursor),
            Target::Sample(key) => points.iter().find(|point| point.key() == key),
        };
        let selection = match point {
            Some(point) => match view.get(point.key()) {
                Some(sample) => Selection::Found {
                    sample,
                    at: point.at(),
                    x: point.x(),
                },
                None => Selection::Expired,
            },
            None if matches!(q.target, Target::Sample(_))
                || now.saturating_duration_since(q.end.at) > HISTORY_SPAN
                || matches!(q.target, Target::Cursor(s) if now.saturating_duration_since(s.at) > HISTORY_SPAN) =>
            {
                Selection::Expired
            }
            None if points.is_empty() => Selection::Empty,
            None => Selection::Gap,
        };
        drop(state);
        Some(HistoryReply {
            selection,
            keys: points.iter().map(TimelinePoint::key).collect(),
            points: compact(points, q.pixels),
        })
    }

    pub(super) fn accept(&self, mut reply: HistoryReply, now: Instant) -> Option<HistoryReply> {
        if !self.current(&self.session.0.mailbox.lock()) {
            return None;
        }
        if let Selection::Found { at, .. } = &reply.selection
            && now.saturating_duration_since(at.at) > HISTORY_SPAN
        {
            reply.selection = Selection::Expired;
        }
        Some(reply)
    }
}

// Reduce only connected runs within a pixel. Keep both edges and extrema in
// temporal order; a missing observation is its own break even in a dense bin.
fn compact(points: &[TimelinePoint], pixels: u32) -> Vec<ChartPoint> {
    let width = f64::from(pixels.max(1));
    let bin = |point: &TimelinePoint| (point.x() * width).floor().min(width - 1.0);
    let mut chart = Vec::new();
    let mut start = 0;
    while start < points.len() {
        let mut end = start + 1;
        let mut low = start;
        let mut high = start;
        if let Observation::Measured(first) = points[start].value() {
            let (mut min, mut max) = (first, first);
            while let Some(point) = points.get(end)
                && point.connects()
                && bin(point) == bin(&points[start])
                && let Observation::Measured(n) = point.value()
            {
                if n < min {
                    (min, low) = (n, end);
                }
                if n > max {
                    (max, high) = (n, end);
                }
                end += 1;
            }
        }
        let mut indices = [start, low, high, end - 1];
        indices.sort_unstable();
        for (i, &index) in indices.iter().enumerate() {
            if i == 0 || indices[i - 1] != index {
                let point = &points[index];
                chart.push(ChartPoint {
                    key: point.key(),
                    x: point.x(),
                    value: point.value(),
                    connects: point.connects(),
                });
            }
        }
        start = end;
    }
    chart
}
