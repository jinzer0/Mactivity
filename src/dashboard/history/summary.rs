use super::super::{
    DashboardView, Inspection, Resource, Selection, Target, local_time, time_of_day,
};
use crate::{
    dashboard::{
        insight::{measured_fact, measured_value, pressure_text},
        visual::{
            Metrics, hint, megabytes, memory_capacity, number, percent, resource_percent, section,
        },
    },
    dashboard_model::{LeaderStatus, history::HistoricalRanking, missing_text},
};
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation, Stamp},
};
use std::{
    cell::Cell,
    time::{Duration, Instant, SystemTime},
};

#[derive(IntoElement)]
pub(super) struct FrozenTimeAxis {
    metrics: Metrics,
    end: Stamp,
    span: Duration,
    recorded_end: Option<SystemTime>,
    can_estimate: bool,
    gap: Option<Stamp>,
}

impl FrozenTimeAxis {
    pub(super) fn new(i: &Inspection, metrics: Metrics, can_estimate: bool) -> Self {
        let end = i.query.end;
        let recorded_end = match &i.selection {
            Some(Selection::Found { sample, .. }) => {
                let stamp = sample.stamp();
                sample
                    .wall_time()
                    .checked_add(end.at.saturating_duration_since(stamp.at))
            }
            _ => None,
        };
        let gap = match (&i.selection, i.query.target) {
            (Some(Selection::Gap), Target::Cursor(at)) => Some(at),
            _ => None,
        };
        Self {
            metrics,
            end,
            span: i.query.span,
            recorded_end,
            can_estimate,
            gap,
        }
    }
}

impl RenderOnce for FrozenTimeAxis {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = self.metrics;
        // Axis metadata belongs to this frozen endpoint, not the moving cursor
        // or the selected duration. Keep the first recorded clock through gaps.
        let clock = window.use_keyed_state(format!("history-clock:{:?}", self.end), cx, |_, _| {
            let estimated = self
                .can_estimate
                .then(|| Instant::now().checked_duration_since(self.end.at))
                .flatten()
                .and_then(|age| SystemTime::now().checked_sub(age));
            (Cell::new(None), estimated)
        });
        let (recorded, estimated) = clock.read(cx);
        let recorded_end = recorded.get().or(self.recorded_end);
        recorded.set(recorded_end);
        let end = recorded_end.or(*estimated);
        let at = |offset| {
            end.and_then(|end| end.checked_sub(offset))
                .and_then(local_time)
                .map(time_of_day)
                .unwrap_or_else(|| "—".into())
        };
        let marker = |id, label, offset| {
            let time = at(offset);
            measured_value(hint(m, format!("{label} {time}")), id, label, time)
        };
        v_flex()
            .min_w_0()
            .gap_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(marker("history-start", "시작", self.span))
                    .child(marker("history-end", "끝", Duration::ZERO)),
            )
            .child(hint(
                m,
                if recorded_end.is_none() && end.is_some() {
                    "0–100% · 현지 시각 (추정)"
                } else {
                    "0–100% · 현지 시각"
                },
            ))
            .child(
                hint(m, "선이 비어 있는 구간은 기록 없음")
                    .id("history-gap-legend")
                    .role(Role::Label)
                    .aria_label("선이 비어 있는 구간은 기록 없음")
                    .test_support(),
            )
            .children(self.gap.map(|gap| {
                measured_fact(
                    m,
                    "history-gap-time",
                    "선택한 시각",
                    at(self.end.at.saturating_duration_since(gap.at)),
                )
            }))
    }
}

impl DashboardView {
    pub(in crate::dashboard::history) fn history_summary(
        &self,
        i: &Inspection,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = match &i.selection {
            None => ("history-loading", "기록 불러오는 중"),
            Some(Selection::Gap) => ("history-gap", "해당 시점의 기록 없음"),
            Some(Selection::Empty) => ("history-empty", "선택한 기간에 기록 없음"),
            Some(Selection::Expired) => ("history-expired", "기록 만료"),
            Some(Selection::InvalidRange) => ("history-error", "기록 조회 실패"),
            Some(Selection::Found { sample, at, .. }) => {
                let resource = i.query.resource;
                let total = match resource {
                    Resource::Cpu => sample.cpu_percent(),
                    Resource::Ram => sample.ram_percent(),
                    Resource::Gpu => return v_flex(),
                };
                let (label, total, text) = resource_percent(resource, total);
                let offset = sample.stamp().at.saturating_duration_since(at.at);
                let clock = sample
                    .wall_time()
                    .checked_sub(offset)
                    .and_then(local_time)
                    .map(time_of_day)
                    .unwrap_or_else(|| "—".into());
                let usage = match total {
                    Observation::Missing(reason) => {
                        let text = format!("{label} — · {}", missing_text(reason));
                        hint(m, text.clone())
                            .id("history-missing")
                            .role(Role::Status)
                            .aria_label(text)
                            .test_support()
                            .into_any_element()
                    }
                    Observation::Measured(_) | Observation::Partial { .. } => {
                        measured_fact(m, "history-total", label, text).into_any_element()
                    }
                };
                let skipped = sample.skipped();
                return section(m, "선택한 시점")
                    .child(measured_fact(m, "history-time", "시각", clock))
                    .child(usage)
                    .when(resource == Resource::Ram, |d| {
                        d.child(measured_fact(
                            m,
                            "history-memory-pressure",
                            "메모리 압력",
                            pressure_text(sample.pressure().value),
                        ))
                        .child(measured_fact(
                            m,
                            "history-memory-capacity",
                            "사용량 / 전체 용량",
                            memory_capacity(sample.used_bytes(), sample.physical_bytes()),
                        ))
                    })
                    .child(match resource {
                        Resource::Cpu => self.historical_leaders(
                            resource,
                            sample.cpu_ranking(),
                            skipped,
                            percent,
                            m,
                            cx,
                        ),
                        Resource::Ram => self.historical_leaders(
                            resource,
                            sample.ram_ranking(),
                            skipped,
                            megabytes,
                            m,
                            cx,
                        ),
                        Resource::Gpu => v_flex(),
                    });
            }
        };
        v_flex().child(
            hint(m, status.1)
                .id(status.0)
                .role(Role::Status)
                .aria_label(status.1)
                .test_support(),
        )
    }

    fn historical_leaders<T: Copy>(
        &self,
        resource: Resource,
        ranking: &HistoricalRanking<T>,
        skipped: [usize; 3],
        display: impl Fn(T) -> String,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = match ranking.status {
            status @ (LeaderStatus::Ranked | LeaderStatus::Partial) => {
                let reason = match skipped {
                    [0, 0, 0] => ranking
                        .partial
                        .first()
                        .or(ranking.missing.first())
                        .map(|&(reason, _)| reason),
                    [0, 0, _] => Some(Missing::Unavailable),
                    [0, _, _] => Some(Missing::Stale),
                    [_, _, _] => Some(Missing::PermissionDenied),
                };
                reason
                    .map(|reason| format!("일부 측정 · {}", missing_text(reason)))
                    .or_else(|| (status == LeaderStatus::Partial).then(|| "일부 측정".into()))
            }
            LeaderStatus::NoActivity => Some("앱 활동 없음".into()),
            LeaderStatus::Missing(reason) => {
                Some(format!("앱 사용량 — · {}", missing_text(reason)))
            }
        };
        section(m, "측정된 사용량이 높은 앱")
            .children(status.map(|text| hint(m, text)))
            .children(ranking.leaders.iter().filter_map(|entry| {
                let Owner::App(path) = &entry.app.owner else {
                    return None;
                };
                let owner = entry.app.owner.clone();
                let name = entry.app.name.clone();
                let value = display(entry.value);
                let present = self
                    .sample()
                    .is_some_and(|sample| sample.app(&owner).is_some());
                Some(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            number(format!("{name} · {value}"))
                                .text_sm()
                                .id(format!("history-leader:{}", path.display()))
                                .role(Role::Label)
                                .aria_label(name.clone())
                                .aria_value(value)
                                .test_support(),
                        )
                        .when(present, |row| {
                            row.child(
                                Button::new(format!("history-open:{}", path.display()))
                                    .ghost()
                                    .xsmall()
                                    .label("현재 사용량 보기")
                                    .accessibility_label(format!("{name} · 현재 사용량 보기"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.sample().is_some_and(|s| s.app(&owner).is_some()) {
                                            this.navigate_to_owner(
                                                resource,
                                                owner.clone(),
                                                window,
                                                cx,
                                            );
                                        }
                                    })),
                            )
                        }),
                )
            }))
    }
}
