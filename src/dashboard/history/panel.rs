use super::{
    DashboardView, Entry, ExitHistory, FirstSample, HISTORY_SPAN, Inspection, KEY_CONTEXT,
    LastSample, NextSample, PreviousSample, Resource, SHORT, Target,
};
use crate::dashboard::visual::{Metrics, TracePlot, heading, hint, scalar};
use crate::dashboard_model::{DashboardSample, TrendKey};
use gpui_kit::component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::metrics::Stamp;
use std::{rc::Rc, sync::Arc};

#[path = "summary.rs"]
mod summary;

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
        let toolbar = h_flex()
            .gap_1()
            .flex_wrap()
            .children(
                [
                    (SHORT, "history-60", "60초"),
                    (HISTORY_SPAN, "history-900", "15분"),
                ]
                .into_iter()
                .zip(&history.ranges)
                .map(|((range, id, label), focus)| {
                    let opener = focus.clone();
                    Button::new(id)
                        .outline()
                        .xsmall()
                        .selected(span == range)
                        .label(label)
                        .accessibility_label(if span == range {
                            format!("{label} · 선택됨")
                        } else {
                            label.into()
                        })
                        .disabled(disabled)
                        .track_focus(focus)
                        .on_click(cx.listener(move |this, _, win, cx| {
                            if range != SHORT || this.history.is_open() {
                                this.open_history(
                                    Entry {
                                        span: range,
                                        target: Target::Last,
                                        painted_end: None,
                                        opener: opener.clone(),
                                    },
                                    win,
                                    cx,
                                );
                            }
                        }))
                }),
            )
            .child(
                Button::new("history-inspect")
                    .ghost()
                    .xsmall()
                    .label("시점 보기")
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
                    })),
            )
            .when(inspection.is_some(), |d| {
                d.child(
                    Button::new("history-live")
                        .outline()
                        .xsmall()
                        .label("현재로")
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, win, cx| this.exit_history(win, cx))),
                )
            });

        let frozen = inspection.is_some();
        let points = inspection.map(|i| Arc::clone(&i.chart.points));
        let live = (!frozen)
            .then(|| sample.map(|s| s.timeline(&TrendKey::Resource(resource))))
            .flatten();
        let cursor = inspection.and_then(Inspection::cursor_x);
        let painted_end = inspection
            .map(|i| i.query.end)
            .or_else(|| live.as_ref().map(|trace| trace.end()));
        let layout = Rc::clone(&history.bounds);
        let plot = div()
            .id("history-chart")
            .role(Role::Group)
            .aria_label(format!(
                "{} · {} · 0–100% · 클릭하여 시점 선택",
                if frozen {
                    "고정된 추이"
                } else {
                    "시스템 추이"
                },
                if span == SHORT { "60초" } else { "15분" },
            ))
            .test_support()
            .track_focus(&history.chart)
            .border_1()
            .rounded(m.radius)
            .border_color(m.border)
            .focus(|s| s.border_color(m.focus))
            .on_click(cx.listener(move |this, event: &ClickEvent, win, cx| {
                if this.settings.is_open() {
                    return;
                }
                let x = TracePlot::fraction(this.history.bounds.get(), event.position().x);
                let target = painted_end
                    .and_then(|end| {
                        end.at
                            .checked_sub(span.mul_f64(1. - x))
                            .map(|at| Stamp { at, ..end })
                    })
                    .map_or(Target::First, Target::Cursor);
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
                canvas(
                    move |bounds, _, _| layout.set(bounds),
                    move |bounds, (), window, _| {
                        let plot = TracePlot::new(m, m.trace(resource), bounds);
                        if let Some(points) = points {
                            plot.paint(
                                points.iter().map(|p| {
                                    (
                                        p.x as f32,
                                        scalar(p.value).map(|v| (v / 100.) as f32),
                                        p.connects,
                                    )
                                }),
                                cursor,
                                window,
                            );
                        } else {
                            plot.paint(
                                live.iter().flat_map(|trace| trace.points()).map(|p| {
                                    (
                                        p.x() as f32,
                                        scalar(p.value()).map(|v| (v / 100.) as f32),
                                        p.connects(),
                                    )
                                }),
                                None,
                                window,
                            );
                        }
                    },
                )
                .w_full()
                .h(rems(2.)),
            );

        let graph = v_flex()
            .id("system-history")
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
            .gap_2()
            .child(heading(if frozen {
                "과거 시스템 사용량"
            } else {
                "시스템 추이"
            }))
            .child(toolbar)
            .child(plot)
            .child(
                h_flex()
                    .justify_between()
                    .child(hint(
                        m,
                        if span == SHORT {
                            "60초 전"
                        } else {
                            "15분 전"
                        },
                    ))
                    .child(hint(m, "0–100%"))
                    .child(hint(m, if frozen { "고정된 끝" } else { "현재" })),
            )
            .when(frozen, |d| {
                d.child(hint(
                    m,
                    "기록 범위 고정 · ← → 한 표본 · Home / End 양 끝 · Esc 현재로",
                ))
            })
            .children(inspection.map(|i| self.history_summary(i, m, cx)));
        Some(self.history_with_spikes(graph, resource, m, cx))
    }
}
