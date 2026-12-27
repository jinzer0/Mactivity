use super::{
    leaders::ranking_notice,
    visual::{Metrics, hint, megabytes, missing, number, percent},
};
use crate::{
    dashboard_model::{AppRanking, DashboardSample, LeaderStatus, Resource, missing_text},
    preferences::diagnosis::MenuMetric,
    runtime::MonitorSession,
};
use gpui_kit::component::{
    ActiveTheme, Sizable, Theme,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation, PowerPoint},
};

pub(crate) struct MiniView {
    focus: FocusHandle,
}

impl MiniView {
    pub(crate) fn open(cx: &mut App) -> Option<(AnyWindowHandle, Entity<Self>)> {
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Mactivity 미니".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(340.), px(204.)),
                cx,
            ))),
            is_resizable: false,
            ..Default::default()
        };
        match gpui_kit::open_window(options, cx, |window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
            window
                .observe_window_appearance(|window, cx| {
                    Theme::sync_system_appearance(Some(window), cx);
                })
                .detach();
            cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                Self { focus }
            })
        }) {
            Ok(opened) => Some(opened),
            Err(error) => {
                eprintln!("Mactivity 미니 창을 열 수 없습니다: {error}");
                None
            }
        }
    }
}

impl Render for MiniView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let monitor = cx.global::<MonitorSession>();
        let status = monitor.collection_status();
        let sample = monitor.latest().cloned();
        let sample = sample.as_deref().and_then(|sample| sample.as_ref().ok());
        let m = Metrics::new(window, cx);
        let theme = cx.theme();
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .p_3()
            .gap_2()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(status.unwrap_or(if sample.is_some() {
                        "현재 사용량"
                    } else {
                        "측정 중"
                    })),
            )
            .child(lane(
                sample,
                MenuMetric::Cpu,
                m,
                DashboardSample::cpu_ranking,
                percent,
            ))
            .child(lane(
                sample,
                MenuMetric::Memory,
                m,
                DashboardSample::ram_ranking,
                megabytes,
            ))
    }
}

fn lane<T: Copy>(
    sample: Option<&DashboardSample>,
    metric: MenuMetric,
    m: Metrics,
    rank: fn(&DashboardSample) -> AppRanking<T>,
    value: fn(T) -> String,
) -> Div {
    let (resource, id) = match metric {
        MenuMetric::Cpu => (Resource::Cpu, "mini-cpu"),
        MenuMetric::Memory => (Resource::Ram, "mini-ram"),
        MenuMetric::Power => unreachable!("the mini window has only CPU and RAM lanes"),
    };
    let label = metric_name(metric);
    let (total, reason) = metric_value(sample, metric);
    let row = v_flex().gap_1().min_w_0().child(
        h_flex()
            .justify_between()
            .gap_2()
            .child(hint(m, label))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        number(total.clone())
                            .id(id)
                            .role(Role::Label)
                            .aria_label(label)
                            .aria_value(total.clone())
                            .test_support(),
                    )
                    .children(reason.filter(|_| sample.is_some()).map(|reason| {
                        hint(
                            m,
                            if total == "—" {
                                format!("· {reason}")
                            } else {
                                format!("· 일부 측정: {reason}")
                            },
                        )
                    })),
            ),
    );
    let Some(sample) = sample else {
        return row;
    };
    let ranking = rank(sample);
    let Some(leader) = ranking.leaders.first() else {
        let status = match ranking.status {
            LeaderStatus::Ranked => return row,
            LeaderStatus::NoActivity => "앱 활동 없음".into(),
            LeaderStatus::Partial => "앱 · 일부 측정".into(),
            LeaderStatus::Missing(cause) if reason == Some(missing_text(cause)) => return row,
            LeaderStatus::Missing(cause) => format!("앱 · {}", missing(cause)),
        };
        return row.child(hint(m, status));
    };
    let measured = value(leader.value);
    let Owner::App(path) = &leader.app.owner else {
        return row;
    };
    let notice = ranking_notice(sample, &ranking);
    let position = notice.unwrap_or("1위");
    let tooltip = format!(
        "{label} {position} · {} · {measured} · 앱 상세 열기",
        leader.app.name
    );
    let owner = leader.app.owner.clone();
    row.child(
        Button::new(format!("{id}-leader:{}", path.display()))
            .ghost()
            .small()
            .w_full()
            .accessibility_label(tooltip.clone())
            .tooltip(tooltip)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .children(notice.map(|text| hint(m, text).flex_shrink_0()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(leader.app.name.clone()),
                    )
                    .child(number(measured).text_sm().flex_shrink_0()),
            )
            .on_click(move |_, _, cx| {
                let owner = owner.clone();
                cx.defer(move |cx| MonitorSession::open_leader(resource, owner, cx));
            }),
    )
}

pub(crate) const fn metric_name(metric: MenuMetric) -> &'static str {
    match metric {
        MenuMetric::Cpu => "CPU",
        MenuMetric::Memory => "RAM",
        MenuMetric::Power => super::overview::flow_name(PowerPoint::WholeMacConsumption),
    }
}

pub(crate) fn metric_value(
    sample: Option<&DashboardSample>,
    metric: MenuMetric,
) -> (String, Option<&'static str>) {
    let Some(sample) = sample else {
        return ("—".into(), Some(missing_text(Missing::Pending)));
    };
    let (text, reading) = match metric {
        MenuMetric::Cpu | MenuMetric::Memory => {
            let ring = sample.ring(if metric == MenuMetric::Cpu {
                Resource::Cpu
            } else {
                Resource::Ram
            });
            (ring.text(), ring.value())
        }
        MenuMetric::Power => {
            let Some(power) = sample.power() else {
                return ("—".into(), Some(missing_text(Missing::Unavailable)));
            };
            let point = PowerPoint::WholeMacConsumption;
            (power.text(point), power.simultaneous(point).value)
        }
    };
    let reason = match reading {
        Observation::Missing(reason) | Observation::Partial { reason, .. } => Some(reason),
        Observation::Measured(_) if text == "—" => Some(Missing::Unavailable),
        Observation::Measured(_) => None,
    };
    (text, reason.map(missing_text))
}
