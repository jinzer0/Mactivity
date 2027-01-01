use super::{
    ChartPoint, DashboardView, Entry, ExitHistory, FirstSample, HISTORY_SPAN, Inspection,
    KEY_CONTEXT, LastSample, NextSample, PreviousSample, Resource, SHORT, SampleKey, Target,
};
use crate::dashboard::visual::{Metrics, TracePlot, hint, panel, panel_title, scalar};
use crate::dashboard_model::{DashboardSample, Timeline, TrendKey};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonGroup, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::metrics::Stamp;
use std::{rc::Rc, sync::Arc};

#[path = "peak.rs"]
mod peak;
#[path = "summary.rs"]
mod summary;

fn trace_points<'a>(
    frozen: Option<&'a [ChartPoint]>,
    live: Option<&'a Timeline>,
    resource: Resource,
) -> impl Iterator<Item = (SampleKey, (f32, Option<f32>, bool))> + 'a {
    frozen
        .into_iter()
        .flatten()
        .map(|p| (p.key, p.x, p.value, p.connects))
        .chain(
            live.into_iter()
                .flat_map(Timeline::points)
                .map(|p| (p.key(), p.x(), p.value(), p.connects())),
        )
        .map(move |(key, x, value, connects)| {
            let ratio = match resource {
                Resource::Cpu => TracePlot::measured(value),
                Resource::Ram | Resource::Gpu => scalar(value),
            }
            .map(|v| (v / 100.) as f32);
            (key, (x as f32, ratio, connects))
        })
}

impl DashboardView {
    pub(in crate::dashboard) fn history_graph(
        &self,
        resource: Resource,
        sample: Option<&DashboardSample>,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if resource == Resource::Gpu || self.history.session.is_none() {
            return None;
        }
        let history = &self.history;
        let inspection = history.inspection.as_ref();
        let span = inspection.map_or(SHORT, |i| i.query.span);
        let disabled = self.settings.is_open();
        let points = inspection.map(|i| Arc::clone(&i.chart.points));
        let live = sample
            .filter(|_| inspection.is_none())
            .map(|s| Rc::new(s.timeline(&TrendKey::Resource(resource))));
        let painted_end = inspection
            .map(|i| i.query.end)
            .or_else(|| live.as_ref().map(|trace| trace.end()));
        let peak = self.history_peak(live.as_deref(), cx);
        let frozen = inspection.is_some();
        let ranges = [
            (SHORT, "history-60", "60초"),
            (HISTORY_SPAN, "history-900", "15분"),
        ]
        .into_iter()
        .zip(&history.ranges)
        .filter(|((range, _, _), _)| frozen || *range == HISTORY_SPAN)
        .map(|((range, id, label), focus)| {
            let opener = focus.clone();
            let selected = frozen && span == range;
            let label = if !frozen {
                "15분 기록 보기"
            } else {
                label
            };
            Button::new(id)
                .outline()
                .xsmall()
                .selected(selected)
                .label(label)
                .accessibility_label(if selected {
                    format!("{label} · 선택됨")
                } else {
                    label.into()
                })
                .disabled(disabled)
                .track_focus(focus)
                .on_click(cx.listener(move |this, _, win, cx| {
                    this.history_range(range, opener.clone(), win, cx);
                }))
        });
        let inspect = Button::new("history-inspect")
            .ghost()
            .xsmall()
            .label(if frozen {
                "마지막 시점"
            } else {
                "60초 기록 보기"
            })
            .disabled(disabled)
            .track_focus(&history.toggle)
            .on_click(cx.listener(move |this, _, win, cx| {
                this.open_history(
                    Entry {
                        span,
                        target: Target::Last,
                        painted_end: None,
                        opener: this.history.toggle.clone(),
                    },
                    win,
                    cx,
                );
            }));
        let toolbar = h_flex().gap_2().flex_wrap();
        let (toolbar, navigation) = if let Some(i) = inspection {
            let selected = self.selected_history_key();
            let steps = [
                (
                    false,
                    "history-previous",
                    "이전 시점",
                    IconName::ChevronLeft,
                ),
                (true, "history-next", "다음 시점", IconName::ChevronRight),
            ]
            .map(|(forward, id, label, icon)| {
                Button::new(id)
                    .xsmall()
                    .outline()
                    .icon(icon)
                    .accessibility_label(label)
                    .tooltip(label)
                    .disabled(disabled || i.adjacent(forward, selected).is_none())
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.history_step(forward, win, cx);
                    }))
            });
            (
                toolbar
                    .child(ButtonGroup::new("history-ranges").children(ranges))
                    .child(
                        Button::new("history-live")
                            .outline()
                            .xsmall()
                            .icon(IconName::Activity)
                            .label("실시간으로 돌아가기")
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, win, cx| this.exit_history(win, cx))),
                    ),
                Some(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(h_flex().gap_1().children(steps))
                        .child(inspect)
                        .child(peak),
                ),
            )
        } else {
            (toolbar.children(ranges).child(inspect).child(peak), None)
        };

        let mode = if frozen {
            "과거 사용량"
        } else {
            "실시간 사용량"
        };
        let range = if span == SHORT { "60초" } else { "15분" };
        let cursor = inspection.and_then(Inspection::cursor);
        let layout = self.history_plot_layout(cx);
        let (hit_points, hit_live) = (points.clone(), live.clone());
        let plot = div()
            .id("history-chart")
            .role(Role::Group)
            .aria_label(format!("{mode} · {range} · 0–100% · 시점 선택"))
            .test_support()
            .track_focus(&history.chart)
            .border_b_1()
            .border_color(m.border)
            .focus(|s| s.border_color(m.focus))
            .when(!disabled, |plot| plot.cursor_crosshair())
            .on_click(cx.listener(move |this, event: &ClickEvent, win, cx| {
                if this.settings.is_open() {
                    return;
                }
                let bounds = this.history.bounds.get();
                let at = event.position();
                let target = TracePlot::hit_observation(
                    bounds,
                    at,
                    trace_points(hit_points.as_deref(), hit_live.as_deref(), resource),
                )
                .or_else(|| {
                    let (x, key) = cursor?;
                    key.filter(|_| TracePlot::hit_marker(bounds, at, x))
                })
                .map_or_else(
                    || {
                        let x = TracePlot::fraction(bounds, at.x);
                        painted_end
                            .and_then(|end| {
                                end.at
                                    .checked_sub(span.mul_f64(1. - x))
                                    .map(|at| Stamp { at, ..end })
                            })
                            .map_or(Target::First, Target::Cursor)
                    },
                    Target::Sample,
                );
                if let Some(i) = this.history.inspection.as_ref() {
                    this.history.chart.focus(win, cx);
                    this.request_history(super::HistoryQuery { target, ..i.query }, cx);
                } else {
                    this.open_history(
                        Entry {
                            span,
                            target,
                            painted_end,
                            opener: this.history.chart.clone(),
                        },
                        win,
                        cx,
                    );
                }
            }))
            .child(
                canvas(layout, move |bounds, (), window, _| {
                    TracePlot::new(m, m.trace(resource), bounds).paint(
                        trace_points(points.as_deref(), live.as_deref(), resource)
                            .map(|(_, value)| value),
                        cursor.map(|(x, _)| x),
                        window,
                    );
                })
                .w_full()
                .h(rems(if frozen { 5. } else { 2.25 })),
            );

        let chart_panel = panel(m)
            .when(!frozen, |panel| {
                panel.gap_1().border_t_1().border_color(m.border)
            })
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .justify_between()
                    .child(panel_title(
                        m,
                        if frozen {
                            IconName::Clock
                        } else {
                            IconName::Activity
                        },
                        mode,
                    ))
                    .child(toolbar),
            )
            .child(plot)
            .when(!frozen, |d| {
                d.child(
                    h_flex()
                        .justify_between()
                        .flex_wrap()
                        .child(hint(m, "60초 전"))
                        .child(hint(m, "0–100%"))
                        .child(hint(m, "현재")),
                )
            })
            .children(inspection.map(|i| summary::FrozenTimeAxis::new(i, m, sample.is_some())))
            .children(navigation);
        let graph = v_flex()
            .id("system-history")
            .min_w_0()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &ExitHistory, win, cx| this.exit_history(win, cx)))
            .on_action(
                cx.listener(|this, _: &FirstSample, _, cx| this.history_move(Target::First, cx)),
            )
            .on_action(
                cx.listener(|this, _: &LastSample, _, cx| this.history_move(Target::Last, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousSample, win, cx| this.history_step(false, win, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextSample, win, cx| this.history_step(true, win, cx)),
            )
            .gap_3()
            .child(chart_panel)
            .children(inspection.map(|i| self.history_summary(i, m, cx)));
        Some(self.history_with_spikes(graph, resource, m, cx))
    }
}
