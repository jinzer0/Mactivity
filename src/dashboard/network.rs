use super::{
    metric_motion::progress,
    visual::{
        Metrics, TraceUnit, fact, heading, hint, missing, panel, panel_title, scalar, system,
        trace, transfer, transfer_rate,
    },
};
use crate::dashboard_model::{DashboardSample, Resource, TrendKey, current_value};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, badge::Badge, h_flex, v_flex};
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
const PRIMARY_CONNECTION: &str = "기본 물리 연결";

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
    let mut route = panel(m)
        .id("network-primary")
        .role(Role::Group)
        .aria_label(PRIMARY_CONNECTION)
        .test_support()
        .child(panel_title(m, IconName::Network, PRIMARY_CONNECTION));
    let mut other = None;
    match system(sample) {
        Observation::Measured(native)
        | Observation::Partial {
            subtotal: native, ..
        } => {
            let (primary, identity) = match native.network.default.as_ref() {
                Observation::Measured(name) => (Some(name), name.clone()),
                Observation::Partial {
                    reason: Missing::Unavailable,
                    ..
                }
                | Observation::Missing(Missing::Unavailable) => {
                    (None, "기본 물리 연결을 확인할 수 없음".into())
                }
                Observation::Partial { reason, .. } | Observation::Missing(reason) => {
                    (None, missing(reason))
                }
            };
            let names = &native.network.display_names;
            let name = primary.and_then(|id| names.get(id));
            route = route.child(connection(m, primary.is_some(), name, identity, feedback));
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
                route = route
                    .child(interface(id))
                    .child(hint(m, "macOS 인터페이스 바이트 카운터 기준"));
            }
            let mut remaining = native
                .network
                .detail
                .iter()
                .filter(|id| Some(*id) != primary)
                .peekable();
            if remaining.peek().is_some() {
                other = Some(
                    panel(m)
                        .child(panel_title(
                            m,
                            IconName::Globe,
                            if primary.is_some() {
                                "다른 인터페이스"
                            } else {
                                "활성 인터페이스"
                            },
                        ))
                        .child(hint(
                            m,
                            "VPN 트래픽은 물리 인터페이스에도 포함될 수 있습니다.",
                        ))
                        .children(remaining.map(interface)),
                );
            }
        }
        Observation::Missing(reason) => {
            route = route.child(connection(m, false, None, missing(reason), None));
        }
    }
    v_flex()
        .gap_4()
        .child(route)
        .children(other)
        .child(app_transfers(sample, m))
}

fn connection(
    m: Metrics,
    verified: bool,
    name: Option<&String>,
    identity: String,
    feedback: Option<f32>,
) -> impl IntoElement {
    let glyph = h_flex().size_6().flex_shrink_0().justify_center().child(
        Icon::new(if verified {
            IconName::Globe
        } else {
            IconName::CircleAlert
        })
        .size_5()
        .text_color(m.muted),
    );
    let glyph = if verified {
        Badge::new()
            .dot()
            .color(m.normal)
            .child(glyph)
            .into_any_element()
    } else {
        glyph.into_any_element()
    };
    h_flex()
        .id("network-default-interface")
        .role(Role::Label)
        .aria_label(name.map_or(PRIMARY_CONNECTION, String::as_str).to_owned())
        .aria_value(identity.clone())
        .test_support()
        .min_w_0()
        .gap_3()
        .py_2()
        .child(glyph)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    heading(name.unwrap_or(&identity).clone()).text_size(if verified {
                        rems(1.375)
                    } else {
                        rems(1.)
                    }),
                )
                .children(name.map(|_| hint(m, identity))),
        )
        .children(feedback.filter(|_| verified).map(|t| {
            h_flex()
                .id("network-route-highlight")
                .test_support()
                .relative()
                .flex_shrink_0()
                .gap_1()
                .px_2()
                .py_1()
                .opacity(1. - t.powi(4))
                .child(
                    Icon::new(IconName::RefreshCw)
                        .size_3()
                        .text_color(m.network),
                )
                .child(hint(m, "연결 변경"))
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
        }))
}

fn app_transfers(sample: Option<&DashboardSample>, m: Metrics) -> impl IntoElement {
    let title = "앱별 전송 속도";
    let body = panel(m)
        .id("app-network-rates")
        .role(Role::Group)
        .aria_label(title)
        .test_support()
        .child(panel_title(m, IconName::LayoutDashboard, title));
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
        return body.child(hint(m, "표시할 앱 없음"));
    }

    let rate_at = |reading| current_value(reading, sample.stamp());
    if apps.clone().all(|(app, _)| {
        let usage = app.activity().usage();
        [&usage.received, &usage.sent]
            .into_iter()
            .all(|reading| matches!(rate_at(reading), Observation::Missing(Missing::Unsupported)))
    }) {
        let status = "앱별 전송 속도 · 미지원";
        return panel(m)
            .id("app-network-status")
            .role(Role::Label)
            .aria_label(status)
            .test_support()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(panel_title(m, IconName::LayoutDashboard, title))
                    .child(hint(m, "미지원")),
            );
    }

    body.child(hint(
        m,
        "앱별 수치는 소속이 확인된 프로세스의 측정값입니다.",
    ))
    .children(apps.map(|(app, path)| {
        let usage = app.activity().usage();
        let channels = [
            (
                "receive",
                "다운로드",
                &usage.received,
                TrendKey::AppReceived as fn(Owner) -> TrendKey,
                m.network,
            ),
            (
                "send",
                "업로드",
                &usage.sent,
                TrendKey::AppSent,
                m.trace(Resource::Gpu),
            ),
        ];
        v_flex()
            .min_w_0()
            .id(format!("network-app:{}", path.display()))
            .role(Role::Group)
            .aria_label(app.name().to_owned())
            .test_support()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(m.border)
            .child(heading(app.name().to_owned()))
            .child(h_flex().items_start().gap_3().children(channels.map(
                |(id, label, reading, key, color)| {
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
                        .min_w_0()
                        .flex_1()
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
                            trace(m, t, color, APP_TRACE_HEIGHT, TraceUnit::MegabytesPerSecond)
                        }))
                },
            )))
    }))
}
