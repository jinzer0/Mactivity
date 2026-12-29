use super::{
    metric_motion::progress,
    visual::{
        Metrics, TraceUnit, fact, heading, hint, missing, scalar, section, system, trace, transfer,
        transfer_rate,
    },
};
use crate::dashboard_model::{DashboardSample, Resource, TrendKey, current_value};
use gpui_kit::component::{h_flex, v_flex};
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
    let mut route = section(m, "기본 연결");
    let mut other = None;
    match system(sample) {
        Observation::Measured(native)
        | Observation::Partial {
            subtotal: native, ..
        } => {
            let (primary, identity) = match native.network.default.as_ref() {
                Observation::Measured(name) => (Some(name), name.clone()),
                Observation::Partial { reason, .. } | Observation::Missing(reason) => {
                    (None, missing(reason))
                }
            };
            let names = &native.network.display_names;
            let name = primary.and_then(|id| names.get(id));
            let value = heading(name.unwrap_or(&identity).clone())
                .text_sm()
                .min_w_0()
                .relative();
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
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .child(value)
                    .children(name.map(|_| hint(m, identity.clone())))
                    .id("network-default-interface")
                    .role(Role::Label)
                    .aria_label(name.map_or("기본 연결", String::as_str).to_owned())
                    .aria_value(identity)
                    .test_support(),
            );
            let interface = |id: &String| {
                let scope = TransferScope::Interface(id.clone());
                let data = native.transfers.iter().find(|t| t.incoming.scope == scope);
                let title = (Some(id) != primary).then(|| match names.get(id) {
                    Some(name) => format!("{name} · {id}"),
                    None => id.clone(),
                });
                transfer(m, scope, title, data, sample)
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
                other = Some(section(m, "다른 연결").children(remaining.map(interface)));
            }
        }
        Observation::Missing(reason) => route = route.child(hint(m, missing(reason))),
    }
    v_flex()
        .gap_4()
        .child(route)
        .children(app_transfers(sample, m))
        .children(other)
}

fn app_transfers(sample: Option<&DashboardSample>, m: Metrics) -> Option<impl IntoElement> {
    let body = section(m, "앱별 전송 속도")
        .id("app-network-rates")
        .role(Role::Group)
        .aria_label("앱별 전송 속도")
        .test_support();
    let Some(sample) = sample else {
        return Some(body.child(hint(m, missing(Missing::Pending))));
    };
    if let Some(reason) = sample.apps_reason() {
        return Some(body.child(hint(m, missing(reason))));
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
        return Some(body.child(hint(m, "표시할 앱 없음")));
    }

    let rate_at = |reading| current_value(reading, sample.stamp());
    if apps.clone().all(|(app, _)| {
        let usage = app.activity().usage();
        [&usage.received, &usage.sent]
            .into_iter()
            .all(|reading| matches!(rate_at(reading), Observation::Missing(Missing::Unsupported)))
    }) {
        return None;
    }

    Some(body.children(apps.map(|(app, path)| {
        let usage = app.activity().usage();
        let channels = [
            (
                "receive",
                "다운로드",
                &usage.received,
                TrendKey::AppReceived as fn(Owner) -> TrendKey,
            ),
            ("send", "업로드", &usage.sent, TrendKey::AppSent),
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
                let value = rate_at(reading);
                let text = transfer_rate(value);
                let timeline = (!matches!(value, Observation::Missing(Missing::Unsupported)))
                    .then(|| sample.timeline(&key(app.owner().clone())))
                    .filter(|timeline| {
                        timeline
                            .points()
                            .iter()
                            .any(|p| scalar(p.value()).is_some())
                    });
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
                    .children(timeline.map(|t| {
                        trace(
                            m,
                            t,
                            m.trace(Resource::Cpu),
                            APP_TRACE_HEIGHT,
                            TraceUnit::MegabytesPerSecond,
                        )
                    }))
            }))
    })))
}
