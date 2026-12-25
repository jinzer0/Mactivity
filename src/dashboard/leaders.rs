use super::{
    DashboardView, resource_tab, tab_name,
    visual::{Metrics, hint, missing, number, with_reason},
};
use crate::dashboard_model::{AppRanking, DashboardSample, LeaderStatus, Resource, missing_text};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation},
};

#[cfg(all(test, debug_assertions))]
mod tests;

impl DashboardView {
    pub(super) fn leader_strip(
        &self,
        sample: Option<&DashboardSample>,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let expanded = self.leaders_expanded;
        h_flex()
            .items_start()
            .min_w_0()
            .gap_2()
            .child(
                LeaderLane {
                    resource: Resource::Cpu,
                    ranking: sample.map(DashboardSample::cpu_ranking),
                    render_value: |value| compact_value(value, "%"),
                }
                .render(expanded, m, cx),
            )
            .child(
                LeaderLane {
                    resource: Resource::Ram,
                    ranking: sample.map(DashboardSample::ram_ranking),
                    render_value: |bytes| compact_value(bytes as f64 / 1_000_000., " MB"),
                }
                .render(expanded, m, cx),
            )
            .child(
                Button::new("leader-disclosure")
                    .ghost()
                    .xsmall()
                    .flex_shrink_0()
                    .label(if expanded {
                        "상위 앱 접기"
                    } else {
                        "상위 3개 보기"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.leaders_expanded = !this.leaders_expanded;
                        cx.notify();
                    })),
            )
    }
}

struct LeaderLane<T> {
    resource: Resource,
    ranking: Option<AppRanking<T>>,
    render_value: fn(T) -> String,
}

impl<T: Copy> LeaderLane<T> {
    fn render(self, expanded: bool, m: Metrics, cx: &mut Context<DashboardView>) -> Div {
        let resource = self.resource;
        let name = tab_name(resource_tab(resource));
        let mut lane = v_flex().flex_1().min_w_0().gap_1();
        let status = self
            .ranking
            .as_ref()
            .map_or(LeaderStatus::Missing(Missing::Pending), |ranking| {
                ranking.status
            });
        let reason = match status {
            LeaderStatus::NoActivity => Some("활동 없음".into()),
            LeaderStatus::Partial => Some("일부만 측정됨".into()),
            LeaderStatus::Missing(reason) => Some(missing(reason)),
            LeaderStatus::Ranked => None,
        };
        if let Some(reason) = reason {
            lane = lane.child(hint(m, format!("{name} · {reason}")).px_2().py_1());
        }
        let Some(ranking) = self.ranking else {
            return lane;
        };
        for (index, entry) in ranking
            .leaders
            .iter()
            .take(if expanded { 3 } else { 1 })
            .enumerate()
        {
            let Owner::App(path) = &entry.app.owner else {
                continue;
            };
            let owner = entry.app.owner.clone();
            let app = entry.app.name.clone();
            let value = (self.render_value)(entry.value);
            let rank = format!("{name} {}위", index + 1);
            let label = format!("{rank} · {app} · {value} · 앱 상세 열기");
            lane = lane.child(
                Button::new(format!("leader-{name}:{}", path.display()))
                    .ghost()
                    .xsmall()
                    .w_full()
                    .min_w_0()
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_1()
                            .child(hint(m, rank).flex_shrink_0())
                            .child(div().flex_1().min_w_0().truncate().child(app))
                            .child(number(value).text_xs().flex_shrink_0())
                            .child(
                                Icon::new(IconName::ArrowUpRight)
                                    .size_3()
                                    .text_color(m.muted),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate_to_owner(resource, owner.clone(), window, cx);
                    })),
            );
        }
        if !expanded {
            return lane;
        }
        lane.child(
            v_flex()
                .gap_1()
                .px_2()
                .pt_1()
                .border_t_1()
                .border_color(m.border)
                .children(
                    [
                        ("system", "시스템", ranking.system),
                        ("unassigned", "미귀속", ranking.unassigned),
                    ]
                    .map(|(id, label, value)| {
                        let text = format!("{label} · {}", observed(value, self.render_value));
                        note(m, format!("leader-{id}-{name}"), text)
                    }),
                )
                .children(ranking.partial.iter().take(3).filter_map(|entry| {
                    let Owner::App(path) = &entry.app.owner else {
                        return None;
                    };
                    Some(note(
                        m,
                        format!("leader-partial-{name}:{}", path.display()),
                        format!(
                            "{} · {} 이상 · 일부 측정: {}",
                            entry.app.name,
                            (self.render_value)(entry.subtotal),
                            missing_text(entry.reason),
                        ),
                    ))
                }))
                .when(ranking.partial.len() > 3, |d| {
                    d.child(hint(
                        m,
                        format!("그 외 일부 측정 앱 {}개", ranking.partial.len() - 3),
                    ))
                })
                .children(ranking.missing.into_iter().map(|(reason, count)| {
                    hint(m, format!("{count}개 앱 제외 · {}", missing_text(reason)))
                })),
        )
    }
}

fn compact_value(value: f64, unit: &str) -> String {
    if value > 0. && value < 0.05 {
        format!("<0.1{unit}")
    } else if value.round() == (value * 10.).round() / 10. {
        format!("{value:.0}{unit}")
    } else {
        format!("{value:.1}{unit}")
    }
}

fn observed<T: Copy>(value: Observation<T>, render: fn(T) -> String) -> String {
    let text = match value {
        Observation::Measured(value) => render(value),
        Observation::Partial { subtotal, .. } => format!("{} 이상", render(subtotal)),
        Observation::Missing(reason) => return missing(reason),
    };
    with_reason(value, text)
}

fn note(m: Metrics, id: String, text: String) -> impl IntoElement {
    hint(m, text.clone())
        .id(id)
        .role(Role::Label)
        .aria_label(text)
        .test_support()
}
