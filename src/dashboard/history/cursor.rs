use super::{
    DashboardView, Entry, HISTORY_SPAN, HistoryQuery, Inspection, Resource, SampleKey, Selection,
    Target, resource_tab,
};
use gpui_kit::{Context, FocusHandle, Window};
use mactivity::metrics::Stamp;
use std::time::Duration;

impl DashboardView {
    pub(crate) fn open_alert_history(
        &mut self,
        resource: Resource,
        key: Option<SampleKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.close(&self.focus, window, cx);
        if let Some(key) = key {
            self.inspect_history_sample(resource, key, window, cx);
        } else {
            self.history.clear();
            self.switch_to(resource_tab(resource), window, cx);
            self.history.alert_expired = true;
            self.history.toggle.focus(window, cx);
            cx.notify();
        }
    }

    /// Select a retained publication by identity. An old epoch or an evicted
    /// publication opens the expired state instead of substituting live data.
    pub(crate) fn inspect_history_sample(
        &mut self,
        resource: Resource,
        key: SampleKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if resource == Resource::Gpu || self.settings.is_open() || self.history.session.is_none() {
            return;
        }
        if let Some(i) = self
            .history
            .inspection
            .as_ref()
            .filter(|i| i.query.resource == resource && i.chart.keys.contains(&key))
        {
            self.history.chart.focus(window, cx);
            self.request_history(
                HistoryQuery {
                    target: Target::Sample(key),
                    ..i.query
                },
                cx,
            );
            return;
        }
        self.history.clear();
        self.switch_to(resource_tab(resource), window, cx);
        self.open_history(
            Entry {
                span: HISTORY_SPAN,
                target: Target::Sample(key),
                painted_end: None,
                opener: self.history.toggle.clone(),
            },
            window,
            cx,
        );
    }

    pub(super) fn exit_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inspection) = &self.history.inspection {
            inspection.opener.focus(window, cx);
            self.history.close_inspection();
            cx.notify();
        }
    }

    pub(super) fn history_range(
        &mut self,
        span: Duration,
        opener: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match &self.history.inspection {
            Some(i) if i.query.span == span => return,
            Some(i) => i.target_for_range(span),
            None => Target::Last,
        };
        self.open_history(
            Entry {
                span,
                target,
                painted_end: None,
                opener,
            },
            window,
            cx,
        );
    }

    pub(super) fn history_move(&mut self, target: Target, cx: &mut Context<Self>) {
        if let Some(i) = &self.history.inspection {
            self.request_history(HistoryQuery { target, ..i.query }, cx);
        }
    }

    pub(super) fn history_step(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = &self.history.inspection
            && let Some(key) = i.adjacent(forward, self.selected_history_key())
        {
            self.inspect_history_sample(i.query.resource, key, window, cx);
        }
    }
}

impl Inspection {
    #[cfg(all(test, debug_assertions))]
    pub(super) fn cursor_x(&self) -> Option<f32> {
        self.cursor().map(|(x, _)| x)
    }

    fn target_for_range(&self, span: Duration) -> Target {
        let within_range = |at: Stamp| self.query.end.at.saturating_duration_since(at.at) <= span;
        match (&self.selection, self.query.target) {
            (Some(Selection::Found { at, sample, .. }), _) if within_range(*at) => {
                Target::Sample(sample.key())
            }
            (None | Some(Selection::Empty | Selection::Gap), Target::Cursor(at))
                if within_range(at) =>
            {
                Target::Cursor(at)
            }
            _ => Target::Last,
        }
    }

    pub(super) fn cursor(&self) -> Option<(f32, Option<SampleKey>)> {
        match (&self.selection, self.query.target) {
            (Some(Selection::Found { sample, x, .. }), _) => Some((*x as f32, Some(sample.key()))),
            (None | Some(Selection::Empty | Selection::Gap), Target::Cursor(at)) => {
                let x = (1.
                    - self
                        .query
                        .end
                        .at
                        .saturating_duration_since(at.at)
                        .as_secs_f64()
                        / self.query.span.as_secs_f64())
                .clamp(0., 1.) as f32;
                Some((x, None))
            }
            (None, Target::Sample(key)) => self
                .chart
                .points
                .iter()
                .find(|p| p.key == key)
                .map(|p| (p.x as f32, Some(key))),
            _ => None,
        }
    }

    pub(super) fn adjacent(&self, forward: bool, selected: Option<SampleKey>) -> Option<SampleKey> {
        let keys = &self.chart.keys;
        let anchor = match (&self.selection, self.query.target) {
            (Some(Selection::Expired), Target::Sample(key)) => Some(key),
            (
                None | Some(Selection::Empty | Selection::Expired | Selection::Gap),
                Target::Cursor(at),
            ) => {
                return self.chart.adjacent_observation(at, forward);
            }
            (None, Target::Sample(key)) if keys.contains(&key) => Some(key),
            _ => selected,
        };
        if let Some(anchor) = anchor {
            // Expiry follows observation time; arrows follow publication order.
            let index = if forward {
                keys.partition_point(|key| key.sequence() <= anchor.sequence())
            } else {
                keys.partition_point(|key| key.sequence() < anchor.sequence())
                    .checked_sub(1)?
            };
            return keys
                .get(index)
                .copied()
                .filter(|key| key.epoch() == anchor.epoch());
        }
        None
    }
}
