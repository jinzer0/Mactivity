use super::{DashboardView, Entry, Target};
use crate::{
    dashboard::visual::{TracePlot, percent},
    dashboard_model::Timeline,
};
use gpui_kit::component::{Disableable, Sizable, button::Button};
use gpui_kit::*;

impl DashboardView {
    pub(super) fn history_peak(&self, live: Option<&Timeline>, cx: &mut Context<Self>) -> Button {
        let frozen = self.history.inspection.as_ref();
        // The frozen plot keeps each pixel's extrema, including single-sample peaks.
        let peak = frozen
            .iter()
            .flat_map(|i| i.chart.points.iter().map(|p| (p.key, p.value)))
            .chain(
                live.iter()
                    .flat_map(|trace| trace.points().iter().map(|p| (p.key(), p.value()))),
            )
            .filter_map(|(key, value)| TracePlot::measured(value).map(|n| (key, n)))
            .max_by(|(_, a), (_, b)| a.total_cmp(b));
        let live_range = live.map(|trace| (trace.span(), trace.end()));
        Button::new("history-peak")
            .outline()
            .xsmall()
            .label(peak.map_or_else(
                || "최고점 —".into(),
                |(_, value)| format!("최고점 {}", percent(value)),
            ))
            .disabled(self.settings.is_open() || peak.is_none())
            .track_focus(&self.history.peak)
            .on_click(cx.listener(move |this, _, win, cx| {
                let Some((key, _)) = peak else { return };
                let target = Target::Sample(key);
                if let Some(i) = &this.history.inspection {
                    if i.chart.keys.contains(&key) {
                        this.history.chart.focus(win, cx);
                        this.history_move(target, cx);
                    }
                } else if let Some((span, end)) = live_range {
                    this.open_history(
                        Entry {
                            span,
                            target,
                            painted_end: Some(end),
                            opener: this.history.peak.clone(),
                        },
                        win,
                        cx,
                    );
                }
            }))
    }
}
