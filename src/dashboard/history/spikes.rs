use super::{
    CollapseSpikeSummaries, DashboardView, Entry, HISTORY_SPAN, Instant, Resource,
    SPIKE_KEY_CONTEXT, SystemTime, Target, expiry::expires, local_time, time_of_day,
};
use crate::{
    dashboard::visual::{Metrics, hint, megabytes, number, panel, panel_title, percent},
    preferences::diagnosis::{
        SpikeMeasurement, SpikeSummary, SpikeValue, StoreFailure, StoreStatus,
    },
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;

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
            .gap_1()
            .min_w_0()
            .when(self.history.alert_expired, |d| {
                let text =
                    "알림 당시 상세 사용량이 만료되었습니다. 상세 사용량은 최근 15분만 볼 수 있습니다.";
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
        let disclosure = v_flex()
            .key_context(SPIKE_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &CollapseSpikeSummaries, window, cx| {
                if this.history.spikes_open {
                    this.history.spikes_open = false;
                    this.history.expiry = None;
                    this.history.spikes.focus(window, cx);
                    cx.notify();
                }
            }))
            .gap_2()
            .child(
                h_flex().px_1().child(
                    Button::new("spike-summaries")
                        .ghost()
                        .xsmall()
                        .icon(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .label(if open {
                            "높은 사용량 기록 접기"
                        } else {
                            "높은 사용량 기록"
                        })
                        .selected(open)
                        .aria_expanded(open)
                        .disabled(disabled)
                        .track_focus(&self.history.spikes)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.history.spikes_open = !this.history.spikes_open;
                            if !this.history.spikes_open {
                                this.history.expiry = None;
                            }
                            cx.notify();
                        })),
                ),
            );
        if !open {
            return disclosure;
        }
        let Some(session) = &self.history.session else {
            return disclosure;
        };
        let Ok(snapshot) = session.diagnosis() else {
            self.reconcile_spike_expiry(resource, None, cx);
            return disclosure.child(hint(
                m,
                "높은 사용량 기록을 불러오지 못했습니다. 앱을 다시 여세요.",
            ));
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
            (false, _) => Some("설정을 읽지 못했습니다. 앱을 다시 여세요."),
            (true, StoreStatus::Failed(StoreFailure::Access(_)))
                if !snapshot.summaries_restored =>
            {
                Some("높은 사용량 기록을 읽지 못했습니다. 앱을 다시 여세요.")
            }
            (true, StoreStatus::Failed(StoreFailure::Write(_))) if !snapshot.summaries_restored => {
                Some("높은 사용량 기록을 저장하지 못했습니다. 설정에서 저장 상태를 확인하세요.")
            }
            (true, StoreStatus::Saving) => Some("높은 사용량 기록을 저장하고 있습니다."),
            (true, StoreStatus::Ready | StoreStatus::Failed(_)) => {
                if summaries.peek().is_some() {
                    None
                } else if snapshot.preferences.record_spikes {
                    Some(
                        "최근 24시간에 저장된 높은 사용량 기록이 없습니다. CPU 사용률이나 메모리 압력이 30초 이상 높게 유지되면 기록합니다.",
                    )
                } else {
                    Some("기록 저장이 꺼져 있습니다. 설정에서 ‘높은 사용량 기록 저장’을 켜세요.")
                }
            }
        };
        let now = cx.background_executor().now();
        let mut next: Option<Instant> = None;
        let content = panel(m)
            .child(panel_title(m, IconName::Archive, "최근 24시간 저장 요약"))
            .child(hint(
                m,
                "상세 사용량은 현재 수집 세션의 최근 15분 동안 볼 수 있습니다.",
            ))
            .children(status.map(|text| {
                hint(m, text)
                    .p_2()
                    .rounded_md()
                    .bg(m.background)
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
                            h_flex().child(
                                Button::new(("spike-history", key.sequence()))
                                    .outline()
                                    .xsmall()
                                    .icon(IconName::ArrowUpRight)
                                    .label("당시 사용량 보기")
                                    .accessibility_label(
                                        clock_text(summary.reading().first_at).map_or_else(
                                            || "당시 사용량 보기".into(),
                                            |time| format!("{time} · 당시 사용량 보기"),
                                        ),
                                    )
                                    .disabled(disabled)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let now = cx.background_executor().now();
                                        let current =
                                            this.history.session.as_ref().and_then(|session| {
                                                session.summary_history_key(&summary, now)
                                            });
                                        if current == Some(key) {
                                            this.open_history(
                                                Entry {
                                                    span: HISTORY_SPAN,
                                                    target: Target::Sample(key),
                                                    painted_end: None,
                                                    opener: this.history.spikes.clone(),
                                                },
                                                window,
                                                cx,
                                            );
                                        }
                                    })),
                            ),
                        )
                    }
                    None => row.child(hint(m, "당시 상세 사용량이 남아 있지 않습니다.")),
                }
            }));
        self.reconcile_spike_expiry(resource, next, cx);
        if self.window_visible && self.allows_motion(cx) {
            disclosure.child(content.with_animation(
                "spike-summaries-disclosure",
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                |content, t| content.opacity(0.72 + 0.28 * t),
            ))
        } else {
            disclosure.child(content)
        }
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
        .gap_2()
        .py_2()
        .border_t_1()
        .border_color(m.border)
        .child(
            h_flex()
                .id("spike-reading")
                .role(Role::Label)
                .aria_label(text.clone())
                .test_support()
                .flex_wrap()
                .gap_2()
                .child(number(value).text_base().text_color(m.caution))
                .child(hint(m, time))
                .child(hint(
                    m,
                    format!("{}초 이상 지속", reading.sustained_seconds),
                )),
        )
        .when(!summary.leaders().is_empty(), |row| {
            row.child(hint(m, "당시 사용량이 높은 앱"))
        })
        .children(summary.leaders().iter().map(|leader| {
            h_flex()
                .min_w_0()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(leader.name.clone()),
                )
                .child(number(reading_value(leader.value)).flex_shrink_0())
        }))
}

fn reading_value(value: SpikeValue) -> String {
    match value {
        SpikeValue::CpuPercent(value) => percent(value),
        SpikeValue::RamBytes(bytes) => megabytes(bytes),
    }
}
