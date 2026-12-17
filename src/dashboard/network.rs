use super::visual::{
    Metrics, TraceUnit, fact, heading, hint, missing, reading_provenance, scalar, section, system,
    trace, transfer, transfer_rate, window_text,
};
use crate::dashboard_model::{DashboardSample, Resource, TrendKey, current_value};
use gpui_kit::component::v_flex;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation},
    system::TransferScope,
};

const APP_TRACE_HEIGHT: Rems = Rems(3.);

pub(super) fn page(sample: Option<&DashboardSample>, m: Metrics) -> Div {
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
            route = route.child(
                fact(m, "기본 경로 물리 인터페이스", label.clone())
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
        let channels: [(_, _, _, fn(Owner) -> TrendKey); 2] = [
            ("receive", "수신", &usage.received, TrendKey::AppReceived),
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
