use super::super::{DashboardView, Inspection, Resource, Selection};
use crate::{
    dashboard::{
        insight::measured_fact,
        visual::{Metrics, hint, number, quantity, section, window_text},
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
    metrics::{Observation, Stamp},
};
use std::time::SystemTime;

impl DashboardView {
    pub(in crate::dashboard::history) fn history_summary(
        &self,
        i: &Inspection,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = match &i.selection {
            None => ("history-loading", "기록을 불러오는 중…"),
            Some(Selection::Gap) => (
                "history-gap",
                "이 시점에는 측정값이 없습니다. 끊긴 구간은 이어서 표시하지 않습니다.",
            ),
            Some(Selection::Empty) => ("history-empty", "이 범위에 남아 있는 기록이 없습니다."),
            Some(Selection::Expired) => ("history-expired", "이 시점의 기록이 만료되었습니다."),
            Some(Selection::InvalidRange) => (
                "history-error",
                "기록을 조회할 수 없습니다. 현재로 돌아간 뒤 다시 시도하세요.",
            ),
            Some(Selection::Found { sample, at, .. }) => {
                let resource = i.query.resource;
                let (total, window) = match resource {
                    Resource::Cpu => (sample.cpu_percent(), sample.cpu_window()),
                    Resource::Ram => (sample.ram_percent(), sample.ram_window()),
                    Resource::Gpu => return v_flex(),
                };
                let clock = time_at(sample.wall_time(), sample.stamp(), *at);
                let observed = match total {
                    Observation::Missing(reason) => hint(
                        m,
                        format!("당시 기기 사용률 미측정 · {}", missing_text(reason)),
                    )
                    .id("history-missing")
                    .role(Role::Status)
                    .test_support()
                    .into_any_element(),
                    _ => measured_fact(
                        m,
                        "history-total",
                        "당시 기기 사용률",
                        quantity(total, 0, "%"),
                    )
                    .into_any_element(),
                };
                let [denied, stale, unavailable] = sample.skipped();
                return section(m, "선택한 과거 표본")
                    .child(measured_fact(m, "history-time", "측정 시각", clock))
                    .child(hint(m, window_text(window, sample.stamp())))
                    .child(observed)
                    .when(resource == Resource::Ram, |d| {
                        let bytes = |value: Observation<u64>| {
                            quantity(value.map(|n| n as f64 / 1_000_000_000.), 1, " GB")
                        };
                        d.child(measured_fact(
                            m,
                            "history-memory-capacity",
                            "당시 사용 / 물리 용량",
                            format!(
                                "{} / {}",
                                bytes(sample.used_bytes()),
                                bytes(sample.physical_bytes())
                            ),
                        ))
                    })
                    .when(denied + stale + unavailable > 0, |d| {
                        d.child(hint(
                            m,
                            format!(
                                "표본 제외 · 권한 {denied} · 오래됨 {stale} · 미측정 {unavailable}"
                            ),
                        ))
                    })
                    .child(match resource {
                        Resource::Cpu => self.historical_leaders(
                            resource,
                            sample.cpu_ranking(),
                            |n| format!("{n:.0}%"),
                            m,
                            cx,
                        ),
                        Resource::Ram => self.historical_leaders(
                            resource,
                            sample.ram_ranking(),
                            |n| format!("{:.0} MB", n as f64 / 1_000_000.),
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
        display: impl Fn(T) -> String,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = match ranking.status {
            LeaderStatus::Ranked => None,
            LeaderStatus::NoActivity => Some("당시 측정된 앱 활동 없음".into()),
            LeaderStatus::Partial => Some("당시 일부 앱만 측정됨".into()),
            LeaderStatus::Missing(reason) => {
                Some(format!("당시 앱 사용량 미측정 · {}", missing_text(reason)))
            }
        };
        section(m, "당시 상위 앱")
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
                                    .label("현재 앱 보기")
                                    .accessibility_label(format!("{name} · 현재 앱 보기"))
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
            .children(ranking.partial.iter().map(|(reason, count)| {
                hint(
                    m,
                    format!("일부 측정 {count}개 앱 · {}", missing_text(*reason)),
                )
            }))
            .children(ranking.missing.iter().map(|(reason, count)| {
                hint(
                    m,
                    format!("미측정 {count}개 앱 · {}", missing_text(*reason)),
                )
            }))
    }
}

fn time_at(wall: SystemTime, publication: Stamp, observed: Stamp) -> String {
    let offset = publication.at.saturating_duration_since(observed.at);
    let Some(time) = wall
        .checked_sub(offset)
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
    else {
        return "시각 미확인".into();
    };
    let sec = time.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03} UTC",
        sec / 3_600,
        sec / 60 % 60,
        sec % 60,
        time.subsec_millis()
    )
}
