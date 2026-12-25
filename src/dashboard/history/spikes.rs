use super::{DashboardView, Resource};
use crate::{
    dashboard::visual::{Metrics, hint, section},
    preferences::diagnosis::{SpikeMeasurement, SpikeSummary, SpikeValue, StoreStatus},
};
use gpui_kit::component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::SystemTime;

impl DashboardView {
    pub(super) fn history_with_spikes(
        &self,
        graph: impl IntoElement,
        resource: Resource,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .gap_2()
            .min_w_0()
            .px_4()
            .when(self.history.alert_expired, |d| {
                let text = "알림이 가리킨 시점의 기록이 만료되었습니다. 현재 사용량을 표시합니다.";
                d.child(
                    hint(m, text)
                        .id("alert-history-expired")
                        .role(Role::Status)
                        .aria_label(text)
                        .test_support(),
                )
            })
            .child(graph)
            .when(!self.history.is_open(), |d| {
                d.child(self.spike_summaries(resource, m, cx))
            })
    }

    fn spike_summaries(&self, resource: Resource, m: Metrics, cx: &mut Context<Self>) -> Div {
        let disabled = self.settings.is_open();
        let open = self.history.spikes_open;
        let panel = v_flex().gap_2().child(
            Button::new("spike-summaries")
                .ghost()
                .small()
                .label(if open {
                    "급등 요약 접기"
                } else {
                    "급등 요약"
                })
                .selected(open)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.history.spikes_open = !this.history.spikes_open;
                    cx.notify();
                })),
        );
        if !open {
            return panel;
        }
        let Some(session) = &self.history.session else {
            return panel;
        };
        let Ok(snapshot) = session.diagnosis() else {
            return panel.child(hint(m, "요약 저장소를 열지 못했습니다. 설정을 확인하세요."));
        };
        let mut summaries = snapshot
            .summaries
            .into_iter()
            .filter(|summary| {
                let measured = match summary.reading().measurement {
                    SpikeMeasurement::Measured(SpikeValue::CpuPercent(_)) => Resource::Cpu,
                    SpikeMeasurement::Measured(SpikeValue::RamBytes(_))
                    | SpikeMeasurement::RamPressureOnly => Resource::Ram,
                };
                measured == resource
            })
            .peekable();
        let status = match snapshot.status {
            StoreStatus::Failed(_) => {
                Some("요약을 저장하거나 삭제하지 못했습니다. 설정의 ‘기록 삭제’로 다시 시도하세요.")
            }
            StoreStatus::Saving => Some("변경 적용 중"),
            StoreStatus::Ready
                if summaries.peek().is_none() && snapshot.preferences.record_spikes =>
            {
                Some("남아 있는 급등 요약이 없습니다.")
            }
            StoreStatus::Ready if summaries.peek().is_none() => Some("요약 저장이 꺼져 있습니다."),
            StoreStatus::Ready => None,
        };
        let now = cx.background_executor().now();
        panel.child(
            section(m, "최근 24시간")
                .children(status.map(|text| {
                    hint(m, text)
                        .id("spike-summary-status")
                        .role(Role::Status)
                        .aria_label(text)
                        .test_support()
                }))
                .children(summaries.map(|summary| {
                    let key = session.summary_history_key(&summary, now);
                    let row = summary_row(m, &summary);
                    match key {
                        Some(key) => row.child(
                            Button::new(("spike-history", key.sequence()))
                                .outline()
                                .xsmall()
                                .label("당시 표본 보기")
                                .disabled(disabled)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.inspect_history_sample(resource, key, window, cx);
                                })),
                        ),
                        None => row.child(hint(m, "요약만 남아 있음")),
                    }
                })),
        )
    }
}

fn summary_row(m: Metrics, summary: &SpikeSummary) -> Div {
    let reading = summary.reading();
    let utc = reading.first_at.duration_since(SystemTime::UNIX_EPOCH).ok();
    let time = utc.map_or_else(
        || "시각 미확인".into(),
        |time| {
            let sec = time.as_secs() % 86_400;
            format!(
                "{:02}:{:02}:{:02} UTC",
                sec / 3_600,
                sec / 60 % 60,
                sec % 60
            )
        },
    );
    let value = match reading.measurement {
        SpikeMeasurement::Measured(value) => reading_value(value),
        SpikeMeasurement::RamPressureOnly => "메모리 압력 높음 · 사용량 미측정".into(),
    };
    v_flex()
        .min_w_0()
        .gap_1()
        .py_2()
        .border_b_1()
        .border_color(m.border)
        .child(h_flex().flex_wrap().gap_2().child(format!(
            "{time} · {value} · {}초",
            reading.sustained_seconds
        )))
        .children(summary.leaders().iter().map(|leader| {
            hint(
                m,
                format!("{} · {}", leader.name, reading_value(leader.value)),
            )
        }))
}

fn reading_value(value: SpikeValue) -> String {
    match value {
        SpikeValue::CpuPercent(percent) => format!("{percent:.1}%"),
        SpikeValue::RamBytes(bytes) => format!("{:.0} MB", bytes as f64 / 1_000_000.),
    }
}
