use super::{
    ChartPoint, DashboardView, HISTORY_SPAN, HistoryReply, Inspection, SampleKey, Selection, Target,
};
use crate::live::query::{ChartObservation, compact};
use gpui_kit::{App, Bounds, Context, Pixels, Window, px};
use mactivity::metrics::Stamp;
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(all(test, debug_assertions))]
mod adjacent;

#[derive(Default)]
pub(super) struct FrozenChart {
    pub(super) points: Arc<[ChartPoint]>,
    pub(super) keys: Vec<SampleKey>,
    observations: Vec<ChartObservation>,
    next: Option<Instant>,
}

// An observation exactly 900 seconds old still belongs to the retained range.
pub(super) fn expires(at: Instant) -> Instant {
    at + HISTORY_SPAN + Duration::from_nanos(1)
}

pub(super) fn history_pixels(width: Pixels) -> u32 {
    f32::from(width).max(1.) as u32
}

impl FrozenChart {
    pub(super) fn from_reply(
        points: Vec<ChartPoint>,
        keys: Vec<SampleKey>,
        observations: Vec<ChartObservation>,
    ) -> Self {
        let next = observations.iter().map(|p| expires(p.at())).min();
        Self {
            points: points.into(),
            keys,
            observations,
            next,
        }
    }

    pub(super) fn adjacent_observation(&self, cursor: Stamp, forward: bool) -> Option<SampleKey> {
        // Compaction can hide neighbors, and publication order need not match time order.
        let same_epoch = self
            .observations
            .iter()
            .filter(|observation| observation.key().epoch() == cursor.epoch);
        if forward {
            same_epoch
                .filter(|observation| observation.at() > cursor.at)
                .min_by_key(|observation| observation.at())
        } else {
            same_epoch
                .filter(|observation| observation.at() < cursor.at)
                .max_by_key(|observation| observation.at())
        }
        .map(ChartObservation::key)
    }

    fn advance(&mut self, pixels: u32, now: Instant) {
        if self.next.is_none_or(|due| now < due) {
            return;
        }

        ChartObservation::retain_live(&mut self.observations, now);
        self.keys.clear();
        self.keys
            .extend(self.observations.iter().map(ChartObservation::key));
        self.next = self.observations.iter().map(|p| expires(p.at())).min();
        self.reproject(pixels);
    }

    fn reproject(&mut self, pixels: u32) {
        self.points = compact(&self.observations, pixels).into();
    }
}

impl Inspection {
    pub(super) fn receive(&mut self, reply: HistoryReply) {
        self.chart = FrozenChart::from_reply(reply.points, reply.keys, reply.observations);
        if let Some(key) = reply.expired_key {
            self.query.target = Target::Sample(key);
        }
        self.selection = Some(reply.selection);
        if let Some(pixels) = self.plot_pixels.get()
            && pixels != self.query.pixels
        {
            self.chart.reproject(pixels);
        }
    }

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
            if let Some(Selection::Found { sample, .. }) = &self.selection {
                // Keep only the resolved publication as an anchor for the arrows.
                self.query.target = Target::Sample(sample.key());
            }
            self.selection = Some(Selection::Expired);
        }
        self.chart
            .advance(self.plot_pixels.get().unwrap_or(self.query.pixels), now);
    }
}

impl DashboardView {
    pub(super) fn history_plot_layout(
        &self,
        cx: &Context<Self>,
    ) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + use<> {
        let bounds_cell = Rc::clone(&self.history.bounds);
        let plot_pixels = self
            .history
            .inspection
            .as_ref()
            .map(|i| Rc::clone(&i.plot_pixels));
        let view = cx.weak_entity();
        move |bounds, _, cx| {
            bounds_cell.set(bounds);
            let Some(plot_pixels) = plot_pixels.filter(|_| bounds.size.width > px(0.)) else {
                return;
            };
            let pixels = history_pixels(bounds.size.width);
            if plot_pixels.replace(Some(pixels)) == Some(pixels) {
                return;
            }
            // Layout changes only the projection of the retained observations, not the query.
            cx.defer(move |cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |view, cx| {
                        if let Some(i) = &mut view.history.inspection
                            && Rc::ptr_eq(&i.plot_pixels, &plot_pixels)
                            && plot_pixels.get() == Some(pixels)
                            && !i.chart.points.is_empty()
                        {
                            i.chart.reproject(pixels);
                            if view.window_visible {
                                cx.notify();
                            }
                        }
                    });
                }
            });
        }
    }

    pub(in crate::dashboard) fn refresh_history_chart(&mut self, cx: &mut Context<Self>) {
        if !self.window_visible || !self.history.is_open() {
            return;
        }
        let now = cx.background_executor().now();
        let latest = self
            .sample()
            .map_or(now, |sample| now.max(sample.stamp().at));
        let Some(inspection) = &mut self.history.inspection else {
            return;
        };
        inspection.advance(latest);
        let deadline = inspection.deadline();
        self.schedule_history_expiry(deadline, cx);
    }

    pub(super) fn schedule_history_expiry(
        &mut self,
        deadline: Option<Instant>,
        cx: &mut Context<Self>,
    ) {
        if self.history.expiry.as_ref().map(|(due, _)| *due) == deadline {
            return;
        }
        self.history.expiry = deadline.map(|due| {
            let executor = cx.background_executor();
            let timer = executor.timer(due.saturating_duration_since(executor.now()));
            let task = cx.spawn(async move |view, cx| {
                timer.await;
                if let Some(view) = view.upgrade() {
                    view.update(cx, |view, cx| {
                        view.history.expiry = None;
                        view.refresh_history_chart(cx);
                        cx.notify();
                    });
                }
            });
            (due, task)
        });
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{ChartObservation, FrozenChart, compact};
    use crate::{
        dashboard_model::{DashboardStream, Resource, TrendKey},
        fixtures::{FixtureKind, FixtureStep, FixtureStream},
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
        let pixels = 1;
        // One flat pixel retains the two edges, but all four navigation keys.
        let observations: Vec<_> = points.iter().map(ChartObservation::from).collect();
        let mut chart = FrozenChart::from_reply(
            compact(&observations, pixels),
            points.iter().map(|p| p.key()).collect(),
            observations,
        );
        chart.advance(pixels, end.at + Duration::from_secs(897));
        assert_eq!(chart.points.len(), 2);
        assert_eq!(chart.keys.len(), 4);
        chart.advance(pixels, end.at + Duration::from_secs(899));
        assert_eq!(chart.keys, [points[2].key(), sample.key()]);
        chart.advance(pixels, end.at + Duration::from_millis(899_001));
        assert_eq!(chart.keys, [sample.key()], "expired subpixel keys");
        assert_eq!(chart.points.len(), 1);
        assert_eq!(chart.points[0].key, sample.key());
        assert_eq!(chart.points[0].x, 1.);
        chart.advance(pixels, end.at + Duration::from_secs(900));
        assert_eq!(chart.keys, [sample.key()]);
        chart.advance(pixels, end.at + Duration::from_millis(900_001));
        assert!(chart.points.is_empty() && chart.keys.is_empty());
    }
}
