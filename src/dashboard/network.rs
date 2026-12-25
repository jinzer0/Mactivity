use super::{
    metric_motion::progress,
    visual::{
        Metrics, TraceUnit, fact, fact_with_value, heading, hint, missing, number,
        reading_provenance, scalar, section, system, trace, transfer, transfer_rate, window_text,
    },
};
use crate::dashboard_model::{DashboardSample, Resource, TrendKey, current_value};
use gpui_kit::component::v_flex;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation},
    system::TransferScope,
};
use std::time::{Duration, Instant};

#[cfg(all(test, debug_assertions))]
#[path = "network_route_tests.rs"]
mod route_tests;

const APP_TRACE_HEIGHT: Rems = Rems(3.);
const ROUTE_HIGHLIGHT: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct RouteFeedback {
    epoch: Option<u64>,
    last_measured: Option<String>,
    started: Option<Instant>,
}

impl RouteFeedback {
    pub(super) fn update(
        &mut self,
        sample: Option<&DashboardSample>,
        now: Instant,
        eligible: bool,
    ) {
        let epoch = sample.map(|sample| sample.stamp().epoch);
        if self.epoch != epoch {
            self.clear();
            self.epoch = epoch;
        }
        let route = match system(sample) {
            Observation::Measured(native)
            | Observation::Partial {
                subtotal: native, ..
            } => match &native.network.default {
                Observation::Measured(name) => Some(name),
                Observation::Partial { .. } | Observation::Missing(_) => None,
            },
            Observation::Missing(_) => None,
        };
        if !eligible || route.is_none() {
            self.cancel();
        }
        // A gap may suppress feedback, but it cannot establish a new route.
        if let Some(name) = route
            && self.last_measured.as_deref() != Some(name.as_str())
        {
            self.started = (eligible && self.last_measured.is_some()).then_some(now);
            self.last_measured = Some(name.clone());
        }
    }

    pub(super) fn cancel(&mut self) {
        self.started = None;
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn at(&self, now: Instant) -> Option<f32> {
        self.started
            .and_then(|start| progress(start, now, ROUTE_HIGHLIGHT))
    }
}

pub(super) fn page(sample: Option<&DashboardSample>, m: Metrics, feedback: Option<f32>) -> Div {
    let mut route = section(m, "기본 물리 경로");
    let mut other = None;
    match system(sample) {
        Observation::Measured(native)
        | Observation::Partial {
            subtotal: native, ..
        } => {
            let (primary, label) = match native.network.default.as_ref() {
                Observation::Measured(name) => (Some(name), name.clone()),
                Observation::Partial { reason, .. } | Observation::Missing(reason) => {
                    (None, missing(reason))
                }
            };
            let value = number(label.clone()).text_sm().relative();
            let value = if let Some(t) = primary.and(feedback) {
                value
                    .bg(m.trace(Resource::Cpu).opacity(0.26 * (1. - t)))
                    .child(
                        canvas(
                            |bounds, window, cx| {
                                if !cx.reduce_motion()
                                    && window.is_visible()
                                    && window.content_mask().bounds.intersects(&bounds)
                                {
                                    window.request_animation_frame();
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .id("network-route-highlight")
                    .test_support()
                    .into_any_element()
            } else {
                value.into_any_element()
            };
            route = route.child(
                fact_with_value(m, "기본 경로 물리 인터페이스", value)
                    .id("network-default-interface")
                    .role(Role::Label)
                    .aria_value(label)
                    .test_support(),
            );
            let interface = |id: &String| {
                let scope = TransferScope::Interface(id.clone());
                let data = native.transfers.iter().find(|t| t.incoming.scope == scope);
                transfer(m, scope, data, sample)
            };
            if let Some(id) = primary {
                route = route.child(interface(id));
            }
            let mut remaining = native
                .network
                .detail
                .iter()
                .filter(|id| Some(*id) != primary)
                .peekable();
            if remaining.peek().is_some() {
                other = Some(
                    section(m, "그 외 활성 인터페이스")
                        .child(hint(
                            m,
                            "VPN과 기반 인터페이스의 전송량은 합산하지 않습니다.",
                        ))
                        .children(remaining.map(interface)),
                );
            }
        }
        Observation::Missing(reason) => route = route.child(hint(m, missing(reason))),
    }
    v_flex()
        .gap_4()
        .child(route.child(hint(
            m,
            "이 물리 인터페이스를 지나는 전체 트래픽입니다. 누적량은 인터페이스 카운터 값이며, 속도는 실제 측정 구간의 증가량을 초당으로 환산한 값입니다.",
        )))
        .child(app_transfers(sample, m))
        .children(other)
}

fn app_transfers(sample: Option<&DashboardSample>, m: Metrics) -> Div {
    let mut body = section(m, "앱별 전송").child(hint(
        m,
        "같은 앱으로 확인된 프로세스의 초당 전송량입니다. 인터페이스별 사용량이나 물리 경로의 점유율이 아닙니다.",
    ));
    let Some(sample) = sample else {
        return body.child(hint(m, missing(Missing::Pending)));
    };
    if let Some(reason) = sample.apps_reason() {
        return body.child(hint(m, missing(reason)));
    }

    let mut apps = sample
        .apps()
        .iter()
        .filter_map(|app| match app.owner() {
            Owner::App(path) => Some((app, path)),
            Owner::System | Owner::Unassigned => None,
        })
        .peekable();
    if apps.peek().is_none() {
        body = body.child(hint(m, "소속을 확인한 실행 중인 앱이 없습니다."));
    }

    body.children(apps.map(|(app, path)| {
        let usage = app.activity().usage();
        let channels = [
            (
                "receive",
                "수신",
                &usage.received,
                TrendKey::AppReceived as fn(Owner) -> TrendKey,
            ),
            ("send", "송신", &usage.sent, TrendKey::AppSent),
        ];
        v_flex()
            .min_w_0()
            .id(format!("network-app:{}", path.display()))
            .role(Role::Group)
            .aria_label(app.name().to_owned())
            .test_support()
            .gap_1()
            .py_2()
            .child(heading(app.name().to_owned()))
            .children(channels.map(|(id, label, reading, key)| {
                let value = current_value(reading, sample.stamp());
                let unsupported = matches!(value, Observation::Missing(Missing::Unsupported));
                let text = if unsupported {
                    "— · 검증된 앱 프로세스 카운터 없음".into()
                } else {
                    transfer_rate(value)
                };
                let timeline = (!unsupported).then(|| sample.timeline(&key(app.owner().clone())));
                let last = timeline
                    .as_ref()
                    .and_then(|t| t.points().iter().rfind(|p| scalar(p.value()).is_some()));
                let provenance = if scalar(value).is_some() {
                    Some(reading_provenance(reading, sample.stamp()))
                } else {
                    last.map(|p| {
                        format!(
                            "마지막 추세 표본 · {} · {}",
                            p.source(),
                            window_text(p.window(), sample.stamp()),
                        )
                    })
                };
                let has_history = last.is_some();
                v_flex()
                    .id(id)
                    .gap_1()
                    .child(
                        fact(m, label, text.clone())
                            .id("app-network-rate")
                            .role(Role::Label)
                            .aria_label(label)
                            .aria_value(text)
                            .test_support(),
                    )
                    .children(provenance.map(|text| hint(m, text)))
                    .children(timeline.filter(|_| has_history).map(|t| {
                        trace(
                            m,
                            t,
                            m.trace(Resource::Cpu),
                            APP_TRACE_HEIGHT,
                            TraceUnit::MegabytesPerSecond,
                        )
                    }))
            }))
    }))
}
