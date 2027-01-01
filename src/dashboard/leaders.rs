use super::{
    DashboardView, resource_tab, tab_name,
    visual::{Metrics, app_mark, heading, hint, megabytes, missing, number, observed, percent},
};
use crate::dashboard_model::{AppRanking, DashboardSample, LeaderStatus, Resource};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon, Sizable,
    badge::Badge,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{apps::Owner, metrics::Observation};
use std::f32::consts::PI;

#[cfg(all(test, debug_assertions))]
mod tests;

impl DashboardView {
    pub(super) fn leader_strip(
        &self,
        sample: &DashboardSample,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let expanded = self.leaders_expanded;
        let (cpu, more_cpu) = LeaderLane {
            resource: Resource::Cpu,
            sample,
            ranking: sample.cpu_ranking(),
            unit: "CPU 사용량",
            render_value: percent,
        }
        .render(expanded, m, cx);
        let (ram, more_ram) = LeaderLane {
            resource: Resource::Ram,
            sample,
            ranking: sample.ram_ranking(),
            unit: "메모리 사용량",
            render_value: megabytes,
        }
        .render(expanded, m, cx);
        let skipped: usize = sample.skipped().into_iter().sum();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .gap_1()
                    .child(
                        heading("상위 앱")
                            .text_lg()
                            .id("overview-app-usage")
                            .role(Role::Heading)
                            .aria_label("상위 앱")
                            .test_support(),
                    )
                    .when(more_cpu || more_ram || skipped > 0, |header| {
                        header.child(
                            Button::new("leader-disclosure")
                                .ghost()
                                .small()
                                .flex_shrink_0()
                                .label(if expanded {
                                    "앱별 사용량 접기"
                                } else {
                                    "앱별 사용량 더 보기"
                                })
                                .child(disclosure_icon(expanded))
                                .aria_expanded(expanded)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.leaders_expanded = !this.leaders_expanded;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_start()
                    .min_w_0()
                    .gap_4()
                    .child(cpu)
                    .child(ram),
            )
            .when(expanded && skipped > 0, |body| {
                body.child(note(
                    m,
                    "leader-skipped-processes".into(),
                    format!("측정에서 빠진 프로세스 {skipped}개"),
                ))
            })
    }
}

struct LeaderLane<'a, T> {
    resource: Resource,
    sample: &'a DashboardSample,
    ranking: AppRanking<T>,
    unit: &'static str,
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
    fn render(self, expanded: bool, m: Metrics, cx: &mut Context<DashboardView>) -> (Div, bool) {
        let resource = self.resource;
        let name = tab_name(resource_tab(resource));
        let sample = self.sample;
        let ranking = self.ranking;
        let notice = ranking_notice(sample, &ranking);
        let status = ranking.status;
        let reason = match status {
            LeaderStatus::NoActivity => Some("측정된 사용량 없음".into()),
            LeaderStatus::Partial | LeaderStatus::Ranked => notice.map(str::to_owned),
            LeaderStatus::Missing(reason) => Some(missing(reason)),
        };
        let mut lane = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(resource == Resource::Ram, |lane| {
                lane.pl_4().border_l_1().border_color(m.border)
            })
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(note(m, format!("leader-scope-{name}"), self.unit.into()))
                    .when_some(reason, |row, reason| {
                        let status = note(m, format!("leader-status-{name}"), reason);
                        if notice.is_some() {
                            row.child(
                                Badge::new()
                                    .dot()
                                    .color(m.caution)
                                    .child(div().pr_2().child(status)),
                            )
                        } else {
                            row.child(status)
                        }
                    }),
            );
        for (index, entry) in ranking
            .leaders
            .iter()
            .take(if expanded { 3 } else { 2 })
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
                    .small()
                    .w_full()
                    .px_0()
                    .min_w_0()
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .when(expanded && notice.is_none(), |row| {
                                row.child(hint(m, format!("{}위", index + 1)).flex_shrink_0())
                            })
                            .child(app_mark(&owner, &app, px(22.), m))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(app),
                            )
                            .child(
                                number(value)
                                    .text_lg()
                                    .line_height(relative(1.))
                                    .flex_shrink_0(),
                            )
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
            .map(|(reason, count)| hint(m, format!("앱 {count}개 · {}", missing(reason))));
        let mut notes = synthetic
            .chain(partial)
            .map(IntoElement::into_any_element)
            .chain(missing_apps.map(IntoElement::into_any_element));
        let first = notes.next();
        let has_more = ranking.leaders.len() > 2 || first.is_some();
        if expanded && let Some(first) = first {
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
        (lane, has_more)
    }
}

fn note(m: Metrics, id: String, text: String) -> impl IntoElement {
    hint(m, text.clone())
        .id(id)
        .role(Role::Label)
        .aria_label(text)
        .test_support()
}

fn disclosure_icon(expanded: bool) -> impl IntoElement {
    Icon::new(IconName::ChevronDown).size_3().with_spring(
        "leader-disclosure-chevron",
        SpringAnimation::new(SpringConfig::new(410., 39., 1.))
            .to(AnimationPhase(if expanded { 1. } else { 0. }))
            .with_epsilon(0.01),
        |icon, phase| icon.rotate(gpui_kit::Radians(phase.0 * PI)),
    )
}
