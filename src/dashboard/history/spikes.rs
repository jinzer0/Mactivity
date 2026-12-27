use super::{
    DashboardView, Instant, Resource, SystemTime, expiry::expires, local_time, time_of_day,
};
use crate::{
    dashboard::visual::{Metrics, hint, megabytes, percent, section},
    preferences::diagnosis::{
        SpikeMeasurement, SpikeSummary, SpikeValue, StoreFailure, StoreStatus,
    },
};
use gpui_kit::component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[cfg(all(test, debug_assertions))]
mod tests;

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
                let text = "알림 당시 기록이 만료되었습니다.";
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
                    if !this.history.spikes_open {
                        this.history.expiry = None;
                    }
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
            self.reconcile_spike_expiry(resource, None, cx);
            return panel.child(hint(m, "요약 조회 실패"));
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
        let status = match (snapshot.settings_loaded, snapshot.status) {
            (false, _) => Some("설정 읽기 실패 · 앱 다시 열기"),
            (true, StoreStatus::Failed(StoreFailure::Access(_)))
                if !snapshot.summaries_restored =>
            {
                Some("요약 접근 실패 · 앱 다시 열기")
            }
            (true, StoreStatus::Failed(StoreFailure::Write(_))) if !snapshot.summaries_restored => {
                Some("요약 저장 실패 · 설정에서 저장 상태 확인")
            }
            (true, StoreStatus::Saving) => Some("저장 중"),
            (true, StoreStatus::Ready | StoreStatus::Failed(_)) => {
                if summaries.peek().is_some() {
                    None
                } else if snapshot.preferences.record_spikes {
                    Some("급등 요약 없음")
                } else {
                    Some("요약 저장 꺼짐")
                }
            }
        };
        let now = cx.background_executor().now();
        let mut next: Option<Instant> = None;
        let panel = panel.child(
            section(m, "최근 24시간")
                .children(status.map(|text| {
                    hint(m, text)
                        .id("spike-summary-status")
                        .role(Role::Status)
                        .aria_label(text)
                        .test_support()
                }))
                .children(summaries.map(|summary| {
                    let row = summary_row(m, &summary);
                    match session.summary_history_link(&summary, now) {
                        Some((key, observed_at)) => {
                            let due = expires(observed_at);
                            next = Some(next.map_or(due, |previous| previous.min(due)));
                            row.child(
                                Button::new(("spike-history", key.sequence()))
                                    .outline()
                                    .xsmall()
                                    .label("당시 사용량 보기")
                                    .disabled(disabled)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let now = cx.background_executor().now();
                                        let current =
                                            this.history.session.as_ref().and_then(|session| {
                                                session.summary_history_key(&summary, now)
                                            });
                                        if current == Some(key) {
                                            this.inspect_history_sample(resource, key, window, cx);
                                        }
                                    })),
                            )
                        }
                        None => row.child(hint(m, "상세 기록 없음")),
                    }
                })),
        );
        self.reconcile_spike_expiry(resource, next, cx);
        panel
    }

    fn reconcile_spike_expiry(
        &self,
        resource: Resource,
        deadline: Option<Instant>,
        cx: &mut Context<Self>,
    ) {
        if !self.window_visible || self.history.expiry.as_ref().map(|(due, _)| *due) == deadline {
            return;
        }
        // Use the rows actually rendered, including new writer completions,
        // without a second snapshot or a scan on the sample delivery path.
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |this, cx| {
                    if this.window_visible
                        && this.resource() == Some(resource)
                        && this.history.spikes_open
                        && !this.history.is_open()
                    {
                        this.schedule_history_expiry(deadline, cx);
                    }
                });
            }
        });
    }
}

fn clock_text(time: SystemTime) -> Option<String> {
    let local = local_time(time)?;
    Some(format!(
        "{}월 {}일 {}",
        local.tm_mon + 1,
        local.tm_mday,
        time_of_day(local)
    ))
}

fn summary_row(m: Metrics, summary: &SpikeSummary) -> Stateful<Div> {
    let reading = summary.reading();
    let time = clock_text(reading.first_at).unwrap_or_else(|| "시각 —".into());
    let value = match reading.measurement {
        SpikeMeasurement::Measured(value) => reading_value(value),
        SpikeMeasurement::RamPressureOnly => "메모리 압력 높음 · 사용량 —".into(),
    };
    let text = SharedString::from(format!("{time} · {value}"));
    v_flex()
        .id(format!("spike:{:?}", reading.first_at))
        .min_w_0()
        .gap_1()
        .py_2()
        .border_b_1()
        .border_color(m.border)
        .child(
            h_flex()
                .id("spike-reading")
                .role(Role::Label)
                .aria_label(text.clone())
                .test_support()
                .flex_wrap()
                .gap_2()
                .child(text),
        )
        .children(summary.leaders().iter().map(|leader| {
            hint(
                m,
                format!("{} · {}", leader.name, reading_value(leader.value)),
            )
        }))
}

fn reading_value(value: SpikeValue) -> String {
    match value {
        SpikeValue::CpuPercent(value) => percent(value),
        SpikeValue::RamBytes(bytes) => megabytes(bytes),
    }
}
