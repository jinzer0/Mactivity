use super::{
    DashboardView, ReturnToApp,
    overview::{cores, resource_card},
    visual::{
        COLLECTION_HEIGHT, Metrics, TraceUnit, fact, heading, hint, horizontal_bar, logical_io,
        missing, number, section, trace,
    },
};
use crate::dashboard_model::{
    ActivityPresentation, DashboardSample, ProcessSelection, Resource, TrendKey, missing_text,
};
use gpui_kit::component::{
    Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation},
};

const APP_TRACE_HEIGHT: Rems = Rems(2.5);
// Give both panes room for names and values after the navigation rail and page insets.
const DETAIL_PANE_BASIS: Rems = Rems(20.);

impl DashboardView {
    pub(super) fn resource_page(
        &self,
        r: Resource,
        sample: Option<&DashboardSample>,
        narrow: bool,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let summary = v_flex()
            .p_2()
            .gap_2()
            .border_1()
            .rounded(m.radius)
            .border_color(m.border)
            .child(resource_card(sample, r, false, m))
            .when(r == Resource::Cpu, |d| d.child(cores(sample, m)));
        let Some(sample) = sample else {
            return v_flex()
                .gap_4()
                .child(summary)
                .child(section(m, "앱별 사용량").child(hint(m, missing(Missing::Pending))));
        };
        let query = self.search_for(r).read(cx).value();
        let rows = self.state.rows(r, sample, &query);
        let selected = self.state.selected_app(r);
        let app = selected.and_then(|owner| sample.app(owner));
        let [denied, stale, unavailable] = sample.skipped();
        let app_help = match r {
            Resource::Cpu => "기기 전체 CPU 용량 기준 · 행 순서 고정",
            Resource::Gpu => "앱 GPU 실행 시간은 ms/s로 표시합니다. 장치 사용률과 다른 값입니다.",
            Resource::Ram => "물리 메모리 기준 · 사용량은 MB · 행 순서 고정",
        };
        let list = v_flex()
            .flex_1()
            .when(!narrow, |d| d.flex_basis(DETAIL_PANE_BASIS))
            .min_w_0()
            .gap_2()
            .child(heading("앱별 사용량"))
            .child(hint(m, app_help))
            .child(
                Input::new(self.search_for(r))
                    .id("app-search")
                    .small()
                    .cleanable(true)
                    .accessibility_id("app-search")
                    .aria_label("앱, 프로세스 또는 PID 검색")
                    .prefix(Icon::new(IconName::Search).size_4()),
            )
            .when(denied + stale + unavailable > 0, |d| {
                d.child(hint(
                    m,
                    format!("표본 제외 · 권한 {denied} · 오래됨 {stale} · 미측정 {unavailable}"),
                ))
            })
            .when(rows.is_empty(), |d| {
                d.child(hint(
                    m,
                    sample.apps_reason().map_or_else(
                        || {
                            if query.trim().is_empty() {
                                "표시할 앱 없음".into()
                            } else {
                                "검색 결과 없음".into()
                            }
                        },
                        missing,
                    ),
                ))
            })
            .child(
                v_flex()
                    .id("app-rows")
                    .min_h_0()
                    .max_h(COLLECTION_HEIGHT)
                    .overflow_y_scroll()
                    .track_scroll(&self.app_scroll)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        let step = match event.keystroke.key.as_str() {
                            "up" => -1,
                            "down" => 1,
                            _ => return,
                        };
                        let owners = this.visible_owners(cx);
                        let Some(current) = owners.iter().position(|owner| {
                            this.rows
                                .get(owner)
                                .is_some_and(|handle| handle.is_focused(window))
                        }) else {
                            return;
                        };
                        let index = current.saturating_add_signed(step).min(owners.len() - 1);
                        this.select_row(owners[index].clone(), false, window, cx);
                        cx.stop_propagation();
                    }))
                    .children(rows.into_iter().filter_map(|app| {
                        let owner = app.owner().clone();
                        let focus = self.rows.get(&owner)?;
                        let activity = app.activity();
                        let button = Button::new(app_id(&owner))
                            .ghost()
                            .h_auto()
                            .w_full()
                            .px_2()
                            .py_1()
                            .min_w_0()
                            .track_focus(focus)
                            .selected(selected == Some(&owner))
                            .accessibility_label(format!(
                                "{} · {} · 프로세스 {}",
                                app.name(),
                                activity.text(r),
                                app.processes().len()
                            ))
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1()
                                    .child(row_heading(m, app.name(), activity.text(r)))
                                    .child(hint(m, format!("프로세스 {}개", app.processes().len())))
                                    .children(activity_note(activity, r).map(|n| hint(m, n)))
                                    .when(r != Resource::Gpu, |d| {
                                        d.child(horizontal_bar(m, activity.percent(r), m.trace(r)))
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.select_row(owner.clone(), true, win, cx)
                            }));
                        Some(button)
                    })),
            );
        let inspector_label = app.map_or("프로세스 상세", |a| a.name()).to_owned();
        let mut process_list = None;
        let mut inspector = v_flex()
            .id("process-inspector")
            .role(Role::Group)
            .aria_label(inspector_label.clone())
            .test_support()
            .flex_1()
            .when(!narrow, |d| d.flex_basis(DETAIL_PANE_BASIS))
            .min_w_0()
            .gap_2()
            .p_3()
            .rounded(m.radius)
            .border_1()
            .border_color(m.border)
            .focus(move |s| s.border_color(m.focus))
            .track_focus(&self.inspector)
            .key_context("MactivityInspector")
            .on_action(cx.listener(|this, _: &ReturnToApp, win, cx| this.return_to_app(win, cx)))
            .child(heading(inspector_label).truncate());
        if let Some(app) = app {
            let activity = app.activity();
            inspector = inspector
                .child(fact(
                    m,
                    format!("프로세스 {}개 · 앱 합계", app.processes().len()),
                    activity.text(r),
                ))
                .children(activity_note(activity, r).map(|n| hint(m, n)))
                .child(hint(m, owner_note(app.owner())))
                .child(trace(
                    m,
                    sample.timeline(&TrendKey::App(app.owner().clone(), r)),
                    m.trace(r),
                    APP_TRACE_HEIGHT,
                    match r {
                        Resource::Gpu => TraceUnit::MillisecondsPerSecond,
                        Resource::Cpu | Resource::Ram => TraceUnit::Percent,
                    },
                ));
            let processes = self.state.processes(r, sample, &query);
            if processes.is_empty() && !query.trim().is_empty() {
                inspector = inspector.child(hint(m, "이 앱에 검색과 일치하는 프로세스 없음"));
            }
            process_list = Some(
                v_flex()
                    .id("process-rows")
                    .min_h_0()
                    .max_h(COLLECTION_HEIGHT)
                    .overflow_y_scroll()
                    .children(processes.into_iter().map(|process| {
                        let id = process.id();
                        let name = process.name();
                        let activity = process.activity();
                        Button::new(format!("process-{}-{}", id.pid, id.start_unix_micros))
                            .ghost()
                            .h_auto()
                            .w_full()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .selected(self.state.selected_process(r) == Some(id))
                            .accessibility_label(format!("{name} · PID {}", id.pid))
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1()
                                    .child(row_heading(m, name, activity.text(r)))
                                    .child(hint(m, format!("PID {}", id.pid)))
                                    .children(activity_note(activity, r).map(|n| hint(m, n)))
                                    .children(process.path_error().map(|reason| {
                                        hint(m, format!("실행 파일 확인: {}", missing_text(reason)))
                                    })),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.select_process(r, id);
                                cx.notify();
                            }))
                    })),
            );
        } else {
            inspector = inspector.child(hint(
                m,
                if let Some(reason) = sample.apps_reason() {
                    missing(reason)
                } else if selected.is_some() {
                    "선택한 앱이 현재 표본에 없습니다.".into()
                } else {
                    "앱을 선택하면 여기에 프로세스가 표시됩니다.".into()
                },
            ));
        }
        inspector = inspector
            .children(match self.state.process_selection(r, sample) {
                ProcessSelection::None => None,
                ProcessSelection::Live(p) => {
                    let identity = format!("{} · PID {}", p.name(), p.id().pid);
                    let value = p.activity().text(r);
                    let note = activity_note(p.activity(), r);
                    let mut label = format!("{identity} · {value}");
                    if let Some(note) = &note {
                        label.push_str(" · ");
                        label.push_str(note);
                    }
                    Some(process_status(
                        label,
                        section(m, "선택한 프로세스")
                            .child(fact(m, identity, value))
                            .children(note.map(|n| hint(m, n)))
                            .child(logical_io(m, p.activity(), sample.stamp())),
                    ))
                }
                ProcessSelection::Exited(id) => Some(process_status(
                    format!("PID {} · 종료됨", id.pid),
                    section(m, "선택한 프로세스")
                        .child(fact(m, format!("PID {}", id.pid), "종료됨"))
                        .child(hint(m, "같은 PID의 새 프로세스로 선택을 바꾸지 않습니다.")),
                )),
                ProcessSelection::Unavailable(reason) => Some(process_status(
                    format!("선택한 프로세스 · {}", missing(reason)),
                    section(m, "선택한 프로세스").child(hint(m, missing(reason))),
                )),
            })
            .children(process_list);
        v_flex()
            .gap_4()
            .child(summary)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .min_w_0()
                    .gap_4()
                    .when(narrow, |d| d.flex_col().items_stretch())
                    .child(list)
                    .child(inspector),
            )
            .child(hint(
                m,
                "⌘F 검색 · ↑ ↓ 앱 선택 · Return 상세 · Esc 앱 행으로",
            ))
    }
}

fn process_status(label: String, body: Div) -> impl IntoElement {
    body.id("selected-process")
        .role(Role::Group)
        .aria_label(label)
        .test_support()
}

fn app_id(owner: &Owner) -> String {
    match owner {
        Owner::App(identity) => format!("app-row:{}", identity.display()),
        Owner::System => "app-row:system".into(),
        Owner::Unassigned => "app-row:unassigned".into(),
    }
}

fn owner_note(owner: &Owner) -> &'static str {
    match owner {
        Owner::App(_) => "확인된 앱 소속 · 본체 및 귀속을 확인한 프로세스",
        Owner::System => "시스템 프로세스",
        Owner::Unassigned => "앱 소속을 확인하지 못한 프로세스",
    }
}

fn activity_note<S>(a: &ActivityPresentation<S>, r: Resource) -> Option<String> {
    let note = a.note(r)?;
    match a.value(r) {
        Observation::Partial { reason, .. } => Some(format!("{note} · {}", missing_text(reason))),
        _ => Some(note.into()),
    }
}

fn row_heading(m: Metrics, name: &str, value: String) -> Div {
    h_flex()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(m.text)
                .id("app-name")
                .role(Role::Label)
                .aria_label(name.to_owned())
                .test_support()
                .child(name.to_owned()),
        )
        .child(
            number(value.clone())
                .flex_shrink_0()
                .id("app-metric")
                .role(Role::Label)
                .aria_label(value)
                .test_support(),
        )
}
