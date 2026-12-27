use super::{
    DashboardView, resource_tab, tab_name,
    visual::{Metrics, hint, megabytes, missing, number, observed, percent},
};
use crate::dashboard_model::{AppRanking, DashboardSample, LeaderStatus, Resource};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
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
                    sample,
                    rank: DashboardSample::cpu_ranking,
                    render_value: percent,
                }
                .render(expanded, m, cx),
            )
            .child(
                LeaderLane {
                    resource: Resource::Ram,
                    sample,
                    rank: DashboardSample::ram_ranking,
                    render_value: megabytes,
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
                        "상위 앱 펼치기"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.leaders_expanded = !this.leaders_expanded;
                        cx.notify();
                    })),
            )
    }
}

struct LeaderLane<'a, T> {
    resource: Resource,
    sample: Option<&'a DashboardSample>,
    rank: fn(&DashboardSample) -> AppRanking<T>,
    render_value: fn(T) -> String,
}

// Ranked entries are complete individually, not necessarily comparable to every app.
pub(super) fn ranking_notice<T>(
    sample: &DashboardSample,
    ranking: &AppRanking<T>,
) -> Option<&'static str> {
    (!ranking.partial.is_empty() || !ranking.missing.is_empty() || sample.skipped() != [0; 3])
        .then_some("일부 측정")
}

impl<T: Copy + Default + PartialEq> LeaderLane<'_, T> {
    fn render(self, expanded: bool, m: Metrics, cx: &mut Context<DashboardView>) -> Div {
        let resource = self.resource;
        let name = tab_name(resource_tab(resource));
        let mut lane = v_flex().flex_1().min_w_0().gap_1();
        let ranking = self.sample.map(self.rank);
        let status = ranking
            .as_ref()
            .map_or(LeaderStatus::Missing(Missing::Pending), |ranking| {
                ranking.status
            });
        let reason = match status {
            LeaderStatus::NoActivity => Some("활동 없음".into()),
            LeaderStatus::Partial => Some("일부 측정".into()),
            LeaderStatus::Missing(reason) => Some(missing(reason)),
            LeaderStatus::Ranked => None,
        };
        if let Some(reason) = reason {
            lane = lane.child(hint(m, format!("{name} · {reason}")).px_2().py_1());
        }
        let (Some(sample), Some(ranking)) = (self.sample, ranking) else {
            return lane;
        };
        let notice = ranking_notice(sample, &ranking);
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
            let rank = match notice {
                Some(text) => format!("{name} {text}"),
                None => format!("{name} {}위", index + 1),
            };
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
        let synthetic = [
            ("system", Owner::System, ranking.system),
            ("unassigned", Owner::Unassigned, ranking.unassigned),
        ]
        .into_iter()
        .filter_map(|(id, owner, value)| {
            let app = sample.app(&owner)?;
            if matches!(value, Observation::Measured(value) if value == T::default()) {
                return None;
            }
            let text = format!("{} · {}", app.name(), observed(value, self.render_value));
            Some(note(m, format!("leader-{id}-{name}"), text))
        });
        let partial = ranking.partial.iter().take(3).filter_map(|entry| {
            let Owner::App(path) = &entry.app.owner else {
                return None;
            };
            let value = observed(
                Observation::Partial {
                    subtotal: entry.subtotal,
                    reason: entry.reason,
                },
                self.render_value,
            );
            Some(note(
                m,
                format!("leader-partial-{name}:{}", path.display()),
                format!("{} · {value}", entry.app.name),
            ))
        });
        let missing_apps = ranking
            .missing
            .into_iter()
            .filter(|&(reason, _)| status != LeaderStatus::Missing(reason))
            .map(|(reason, _)| hint(m, format!("앱 · {}", missing(reason))));
        let mut notes = synthetic
            .chain(partial)
            .map(IntoElement::into_any_element)
            .chain(missing_apps.map(IntoElement::into_any_element));
        if let Some(first) = notes.next() {
            lane = lane.child(
                v_flex()
                    .gap_1()
                    .px_2()
                    .pt_1()
                    .border_t_1()
                    .border_color(m.border)
                    .child(first)
                    .children(notes),
            );
        }
        lane
    }
}

fn note(m: Metrics, id: String, text: String) -> impl IntoElement {
    hint(m, text.clone())
        .id(id)
        .role(Role::Label)
        .aria_label(text)
        .test_support()
}
