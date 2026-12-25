use super::{
    ChartPoint, DashboardView, HISTORY_SPAN, HistoryQuery, Inspection, SampleKey, Selection, Target,
};
use gpui_kit::Context;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct FrozenChart {
    pub(super) points: Arc<[ChartPoint]>,
    pub(super) keys: Vec<SampleKey>,
    anchor: Option<(SampleKey, Instant)>,
    next: Option<Instant>,
}

// An observation exactly 900 seconds old still belongs to the retained range.
fn expires(at: Instant) -> Instant {
    at + HISTORY_SPAN + Duration::from_nanos(1)
}

impl FrozenChart {
    pub(super) fn from_reply(
        points: Vec<ChartPoint>,
        keys: Vec<SampleKey>,
        selection: &Selection,
    ) -> Self {
        let anchor = match selection {
            Selection::Found { sample, at, .. } => Some((sample.key(), expires(at.at))),
            Selection::Gap | Selection::Empty | Selection::Expired | Selection::InvalidRange => {
                None
            }
        };
        Self {
            points: points.into(),
            keys,
            anchor,
            next: None,
        }
    }

    fn advance(&mut self, query: HistoryQuery, now: Instant) {
        // Invert the timeline's observation coordinate, not the publication
        // sequence. A producer can finish before publication or after a gap.
        let deadline = |p: &ChartPoint| expires(query.end.at) - query.span.mul_f64(1. - p.x);
        let earliest = |points: &[ChartPoint], anchor: Option<(SampleKey, Instant)>| {
            points
                .iter()
                .map(deadline)
                .chain(anchor.map(|(_, due)| due))
                .min()
        };
        self.next = earliest(&self.points, self.anchor);
        if self.next.is_none_or(|due| now < due) {
            return;
        }

        // Compaction emits both edges of every connected run. Interior keys
        // have no timestamp; only keep them while their left edge is valid,
        // or from a timed selection, even during a subsequent request.
        let mut points = self.points.iter().peekable();
        let mut retained = false;
        self.keys.retain(|key| {
            if let Some(point) = points.next_if(|point| point.key == *key) {
                retained = now < deadline(point);
            } else if let Some((anchor, due)) = self.anchor
                && anchor == *key
            {
                retained = now < due;
            }
            retained
        });
        self.points = self
            .points
            .iter()
            .filter(|point| now < deadline(point))
            .map(|point| ChartPoint { ..*point })
            .collect();
        self.anchor = self.anchor.filter(|(_, due)| now < *due);
        self.next = earliest(&self.points, self.anchor);
    }
}

impl Inspection {
    fn selection_deadline(&self) -> Option<Instant> {
        match (&self.selection, self.query.target) {
            (Some(Selection::Found { at, .. }), _) => Some(expires(at.at)),
            (None | Some(Selection::Gap), Target::Cursor(at)) => Some(expires(at.at)),
            _ => None,
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.chart
            .next
            .into_iter()
            .chain(self.selection_deadline())
            .min()
    }

    pub(super) fn advance(&mut self, now: Instant) {
        if self.selection_deadline().is_some_and(|due| now >= due) {
            self.selection = Some(Selection::Expired);
        }
        self.chart.advance(self.query, now);
    }
}

impl DashboardView {
    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let latest = self
            .sample()
            .map_or(now, |sample| now.max(sample.stamp().at));
        let Some(inspection) = &mut self.history.inspection else {
            return;
        };
        inspection.advance(latest);
        inspection.expiry = inspection.deadline().map(|due| {
            let timer = cx.background_executor().timer(due.duration_since(now));
            cx.spawn(async move |view, cx| {
                timer.await;
                if let Some(view) = view.upgrade() {
                    view.update(cx, |view, cx| view.refresh_history(cx));
                }
            })
        });
        cx.notify();
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{ChartPoint, FrozenChart, HistoryQuery, Selection};
    use crate::{
        dashboard_model::{DashboardStream, Resource, TrendKey},
        fixtures::{FixtureKind, FixtureStep, FixtureStream},
        live::query::Target,
    };
    use mactivity::metrics::Stamp;
    use std::time::{Duration, Instant};

    #[test]
    fn diagnosis_frozen_chart_retains_only_live_observations() {
        let end = Stamp {
            at: Instant::now(),
            epoch: 0,
        };
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let mut stream = DashboardStream::default();
        fixture.set_next(FixtureStep::Rings(Some(40)));
        for seconds in (1..=3).rev() {
            let stamp = Stamp {
                at: end.at - Duration::from_secs(seconds),
                ..end
            };
            fixture.sample_in(&mut stream, stamp).unwrap();
        }
        let sample = fixture.sample_in(&mut stream, end).unwrap();
        let trace = sample.timeline(&TrendKey::Resource(Resource::Ram));
        let points = trace.points();
        let interior = &points[2];
        let query = HistoryQuery {
            end,
            resource: Resource::Ram,
            span: trace.span(),
            pixels: 1,
            target: Target::Sample(interior.key()),
        };
        // One flat pixel retains the two edges, but all four navigation keys.
        let edges = [&points[0], &points[3]].map(|p| ChartPoint {
            key: p.key(),
            x: p.x(),
            value: p.value(),
            connects: p.connects(),
        });
        let mut chart = FrozenChart::from_reply(
            edges.into(),
            points.iter().map(|p| p.key()).collect(),
            &Selection::Found {
                sample: stream.history(end).get(interior.key()).unwrap(),
                at: interior.at(),
                x: interior.x(),
            },
        );
        chart.advance(query, end.at + Duration::from_secs(897));
        assert_eq!(chart.points.len(), 2);
        assert_eq!(chart.keys.len(), 4);
        chart.advance(query, end.at + Duration::from_secs(899));
        assert_eq!(chart.keys, [points[2].key(), sample.key()]);
        chart.advance(query, end.at + Duration::from_millis(899_001));
        assert_eq!(chart.keys, [sample.key()], "expired subpixel keys");
        assert_eq!(chart.points.len(), 1);
        assert_eq!(chart.points[0].key, sample.key());
        assert_eq!(chart.points[0].x, 1.);
        chart.advance(query, end.at + Duration::from_secs(900));
        assert_eq!(chart.keys, [sample.key()]);
        chart.advance(query, end.at + Duration::from_millis(900_001));
        assert!(chart.points.is_empty() && chart.keys.is_empty());
    }
}
