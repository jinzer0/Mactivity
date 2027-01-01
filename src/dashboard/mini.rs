use super::{
    leaders::ranking_notice,
    visual::{Metrics, app_mark, hint, megabytes, missing, number, panel, panel_title, percent},
};
use crate::{
    dashboard_model::{
        AppRanking, DashboardSample, LeaderStatus, Resource, RingBand, missing_text,
    },
    preferences::diagnosis::MenuMetric,
    runtime::MonitorSession,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable, Theme,
    badge::Badge,
    button::{Button, ButtonVariants},
    h_flex,
    progress::Progress,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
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
                cx.observe_window_activation(window, |_, _, cx| {
                    gpui_kit::base::apply_system_reduce_motion(cx);
                })
                .detach();
                cx.observe_window_visibility(window, |_, visibility, _, cx| {
                    if visibility.is_visible() {
                        cx.notify();
                    }
                })
                .detach();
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
        let sample = monitor
            .latest()
            .and_then(|sample| sample.as_ref().as_ref().ok());
        let collection_status = monitor.collection_status();
        let live = collection_status.is_none() && sample.is_some();
        let status = collection_status.unwrap_or(if sample.is_some() {
            "실시간 사용량"
        } else {
            missing_text(Missing::Pending)
        });
        let m = Metrics::new(window, cx);
        let visible = window.is_visible();
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .p_3()
            .gap_2()
            .bg(m.background)
            .text_color(m.text)
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .px_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_shrink_0()
                            .child("Mac 전체"),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .min_w_0()
                            .when(live, |row| {
                                row.child(
                                    Badge::new().dot().color(m.normal).child(div().size_1p5()),
                                )
                            })
                            .child(hint(m, status).min_w_0().truncate())
                            .id("mini-sample-status")
                            .role(Role::Status)
                            .aria_label(status)
                            .test_support(),
                    ),
            )
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .gap_3()
                    .border_t_1()
                    .border_color(m.border)
                    .child(lane(
                        sample,
                        MenuMetric::Cpu,
                        m,
                        visible,
                        DashboardSample::cpu_ranking,
                        percent,
                    ))
                    .child(lane(
                        sample,
                        MenuMetric::Memory,
                        m,
                        visible,
                        DashboardSample::ram_ranking,
                        megabytes,
                    )),
            )
    }
}

fn lane<T: Copy>(
    sample: Option<&DashboardSample>,
    metric: MenuMetric,
    mut m: Metrics,
    visible: bool,
    rank: fn(&DashboardSample) -> AppRanking<T>,
    value: fn(T) -> String,
) -> Div {
    let (resource, icon, id, scope) = match metric {
        MenuMetric::Cpu => (
            Resource::Cpu,
            IconName::Cpu,
            "mini-cpu",
            "Mac 전체 CPU 사용률",
        ),
        MenuMetric::Memory => (
            Resource::Ram,
            IconName::MemoryStick,
            "mini-ram",
            "Mac 전체 RAM 사용률",
        ),
        MenuMetric::Power => unreachable!("the mini window has only CPU and RAM lanes"),
    };
    let label = metric_name(metric);
    m.accent = m.trace(resource);
    let (total, reason) = metric_value(sample, metric);
    let reason_text = sample.and(reason).map(missing_text);
    let reading = number(total.clone())
        .text_3xl()
        .line_height(relative(1.))
        .font_weight(FontWeight::BOLD)
        .when(reason.is_some(), |text| text.text_color(m.muted))
        .id(id)
        .role(Role::Label)
        .aria_label(scope)
        .aria_value(total)
        .test_support();
    let reading = if let Some(reason) = reason_text {
        reading.aria_description(reason)
    } else {
        reading
    };
    let measured = sample.map(|sample| sample.ring(resource)).and_then(|ring| {
        match (ring.band(), ring.value()) {
            (RingBand::Unavailable, _) => None,
            (_, Observation::Measured(value)) => Some(value as f32),
            _ => None,
        }
    });
    let row = panel(m)
        .flex_1()
        .gap_1p5()
        .px_1()
        .when(metric == MenuMetric::Memory, |row| {
            row.pl_3().border_l_1().border_color(m.border)
        })
        .child(panel_title(m, icon, label))
        .child(reading)
        .child(
            h_flex()
                .min_h_3()
                .when_some(measured.filter(|_| visible), |row, value| {
                    row.child(
                        Progress::new((ElementId::from(id), "usage"))
                            .xsmall()
                            .value(value)
                            .color(m.accent)
                            .accessibility_label(scope),
                    )
                })
                .when_some(reason_text, |row, reason| row.child(hint(m, reason))),
        );
    let Some(sample) = sample else {
        return row;
    };
    let ranking = rank(sample);
    let Some(leader) = ranking.leaders.first() else {
        let status = match ranking.status {
            LeaderStatus::Ranked => return row,
            LeaderStatus::NoActivity => "앱 활동 없음".into(),
            LeaderStatus::Partial => "앱 순위 확인 불가 · 일부 측정".into(),
            LeaderStatus::Missing(cause) => format!("앱 사용량 · {}", missing(cause)),
        };
        return row.child(hint(m, status).mt_auto());
    };
    let measured = value(leader.value);
    let Owner::App(path) = &leader.app.owner else {
        return row;
    };
    let position = if ranking_notice(sample, &ranking).is_some() {
        "상위 앱 (일부 측정)"
    } else {
        "앱 1위"
    };
    let tooltip = format!(
        "{label} {position} · {} · {measured} · 앱 상세 열기",
        leader.app.name
    );
    let owner = leader.app.owner.clone();
    row.child(
        v_flex().min_w_0().mt_auto().child(hint(m, position)).child(
            Button::new(format!("{id}-leader:{}", path.display()))
                .ghost()
                .small()
                .w_full()
                .min_w_0()
                .px_1()
                .accessibility_label(tooltip.clone())
                .tooltip(tooltip)
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .child(app_mark(&owner, &leader.app.name, px(16.), m))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(leader.app.name.clone()),
                        )
                        .child(number(measured).text_sm().flex_shrink_0())
                        .child(
                            Icon::new(IconName::ArrowUpRight)
                                .size_3()
                                .flex_shrink_0()
                                .text_color(m.accent),
                        ),
                )
                .on_click(move |_, _, cx| {
                    let owner = owner.clone();
                    cx.defer(move |cx| MonitorSession::open_leader(resource, owner, cx));
                }),
        ),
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
) -> (String, Option<Missing>) {
    let Some(sample) = sample else {
        return ("—".into(), Some(Missing::Pending));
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
                return ("—".into(), Some(Missing::Unavailable));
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
    (text, reason)
}
