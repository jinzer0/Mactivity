use super::{
    DashboardView, ReturnToApp,
    insight::{app_totals, measured_fact},
    overview::resource_card,
    visual::{
        COLLECTION_HEIGHT, Metrics, TraceUnit, fact, heading, hint, horizontal_bar, logical_io,
        measurement_text, megabytes, missing, number, percent, resource_percent, scalar, section,
        trace, with_reason,
    },
};
use crate::dashboard_model::{
    ActivityPresentation, DashboardSample, ProcessSelection, Resource, TrendKey, WindowState,
    current_value,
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
    metrics::{Missing, Observation, ProcessId, Unit},
    system::SensorScope,
};
use std::time::{Duration, Instant};

const APP_TRACE_HEIGHT: Rems = Rems(2.5);
const DETAIL_TINT: Duration = Duration::from_millis(180);
// Give both panes room for names and values after the navigation rail and page insets.
const DETAIL_PANE_BASIS: Rems = Rems(20.);

pub(super) fn app_browsing_supported(resource: Resource, sample: &DashboardSample) -> bool {
    resource != Resource::Gpu
        || sample.apps_reason().is_some()
        || sample.apps().is_empty()
        || sample.apps().iter().any(|app| {
            app.activity().usage().gpu.value != Observation::Missing(mactivity::apps::APP_GPU)
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcessIssue {
    Exited(ProcessId),
    Unavailable,
}

// Button::selected paints the row but does not expose its selection to accessibility.
struct ProcessButton<'a>(&'a mut Button);

impl InteractiveElement for ProcessButton<'_> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for ProcessButton<'_> {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailCue {
    AppHeader,
    ProcessIdentity(ProcessId),
    AppMissing,
    ProcessStatus(ProcessIssue),
}

#[derive(Default)]
pub(super) struct DetailFeedback {
    // One slot: a newer cue replaces the previous one rather than queuing behind it.
    cue: Option<(Resource, DetailCue, Instant)>,
}

impl DetailFeedback {
    pub(super) fn clear_cue(&mut self) {
        self.cue = None;
    }

    fn start(&mut self, resource: Resource, cue: DetailCue, now: Option<Instant>) {
        self.cue = now.map(|now| (resource, cue, now));
    }

    fn at(&self, resource: Resource, time: Option<Instant>) -> Option<(DetailCue, f32)> {
        let (target, cue, start) = self.cue?;
        let elapsed = time?.saturating_duration_since(start);
        if resource != target || elapsed >= DETAIL_TINT {
            return None;
        }
        let remaining = 1. - elapsed.as_secs_f32() / DETAIL_TINT.as_secs_f32();
        Some((cue, 0.14 * remaining * remaining))
    }
}

#[derive(Default)]
struct DetailStatus {
    app_present: bool,
    app_missing: bool,
    process_issue: Option<ProcessIssue>,
}

impl DetailStatus {
    fn read(state: &WindowState, resource: Resource, sample: &DashboardSample) -> Self {
        let app = state.selected_app(resource);
        let app_present = app.is_some_and(|owner| sample.app(owner).is_some());
        Self {
            app_present,
            app_missing: app.is_some() && !app_present && sample.apps_reason().is_none(),
            process_issue: match state.process_selection(resource, sample) {
                ProcessSelection::None | ProcessSelection::Live(_) => None,
                ProcessSelection::Exited(id) => Some(ProcessIssue::Exited(id)),
                ProcessSelection::Unavailable(_) => Some(ProcessIssue::Unavailable),
            },
        }
    }

    fn entry_from(&self, previous: Self) -> Option<DetailCue> {
        // If both change in one sample, the selected process is the more specific cue.
        if let Some(issue) = self.process_issue
            && previous.process_issue != Some(issue)
        {
            return Some(DetailCue::ProcessStatus(issue));
        }
        (self.app_missing && !previous.app_missing).then_some(DetailCue::AppMissing)
    }

    fn supports(&self, cue: DetailCue) -> bool {
        match cue {
            DetailCue::AppHeader => self.app_present,
            DetailCue::ProcessIdentity(_) => self.app_present && self.process_issue.is_none(),
            DetailCue::AppMissing => self.app_missing,
            DetailCue::ProcessStatus(issue) => self.process_issue == Some(issue),
        }
    }
}

impl DashboardView {
    pub(super) fn update_detail_feedback(
        &mut self,
        sample: Option<&DashboardSample>,
        cx: &Context<Self>,
    ) {
        let (Some(resource), Some(sample)) = (self.resource(), sample) else {
            self.detail_feedback.clear_cue();
            return;
        };
        if !self.allows_motion(cx) {
            self.detail_feedback.clear_cue();
            return;
        }
        // Selection is retained by the model. Compare both snapshots with the same
        // selection; a different resource tab already has the current snapshot.
        let previous = self.sample().map_or_else(DetailStatus::default, |last| {
            DetailStatus::read(&self.state, resource, last)
        });
        let next = DetailStatus::read(&self.state, resource, sample);
        if let Some(cue) = next.entry_from(previous) {
            self.detail_feedback
                .start(resource, cue, Some(cx.background_executor().now()));
        } else if self
            .detail_feedback
            .cue
            .is_some_and(|(_, cue, _)| !next.supports(cue))
        {
            self.detail_feedback.clear_cue();
        }
    }

    pub(super) fn detail_app_selected(
        &mut self,
        resource: Resource,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let present = self.state.selected_app(resource).is_some_and(|owner| {
            self.sample()
                .is_some_and(|sample| sample.app(owner).is_some())
        });
        let now = (present && window.is_visible() && self.allows_motion(cx))
            .then(|| cx.background_executor().now());
        self.detail_feedback
            .start(resource, DetailCue::AppHeader, now);
    }

    fn select_detail_process(
        &mut self,
        resource: Resource,
        id: ProcessId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.selected_process(resource) == Some(id) {
            return;
        }
        self.state.select_process(resource, id);
        let live = self.sample().is_some_and(|sample| {
            matches!(
                self.state.process_selection(resource, sample),
                ProcessSelection::Live(_)
            )
        });
        let now = (live && window.is_visible() && self.allows_motion(cx))
            .then(|| cx.background_executor().now());
        self.detail_feedback
            .start(resource, DetailCue::ProcessIdentity(id), now);
        cx.notify();
    }

    pub(super) fn resource_page(
        &self,
        r: Resource,
        sample: Option<&DashboardSample>,
        narrow: bool,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let history = self.history_graph(r, sample, m, cx);
        if self.history.is_open()
            && let Some(history) = history
        {
            return history;
        }
        // The empty live card, cores and app list all assume the first
        // measurement is pending. An interruption still allows history access.
        if let Some(interruption) = self.interruption {
            let reason = match interruption {
                crate::live::Interruption::Delayed(_) => Missing::Stale,
                crate::live::Interruption::Stopped => Missing::Unavailable,
            };
            let id = match r {
                Resource::Cpu => "cpu-device-usage",
                Resource::Gpu => "gpu-device-usage",
                Resource::Ram => "ram-capacity-percent",
            };
            let (label, _, text) = resource_percent(r, Observation::Missing(reason));
            return v_flex()
                .gap_2()
                .child(measured_fact(m, id, label, text))
                .children(history);
        }
        let temperature_off = r == Resource::Cpu
            && !self.advanced
            && sample.is_some_and(|sample| match sample.system() {
                Observation::Measured(native)
                | Observation::Partial {
                    subtotal: native, ..
                } => native.system.sensors.iter().any(|reading| {
                    reading.unit == Unit::Celsius
                        && matches!(
                            reading.scope,
                            SensorScope::Cpu | SensorScope::Core(_) | SensorScope::Group(_)
                        )
                        && reading.value == Observation::Missing(Missing::Disabled)
                }),
                Observation::Missing(_) => false,
            });
        let summary = v_flex()
            .p_2()
            .gap_2()
            .border_1()
            .rounded(m.radius)
            .border_color(m.border)
            .child(resource_card(
                sample,
                r,
                false,
                m.without_trace(history.is_some()),
            ))
            .when(temperature_off, |d| {
                d.child(self.sensor_settings_route(
                    m,
                    "CPU 온도를 측정하려면 추가 측정을 켜세요.",
                    cx,
                ))
            })
            .children(history)
            .when(r == Resource::Cpu, |d| d.child(self.cores(sample, m, cx)));
        let Some(sample) = sample else {
            return v_flex()
                .gap_4()
                .child(summary)
                .child(section(m, "앱별 사용량").child(hint(m, missing(Missing::Pending))));
        };
        if !app_browsing_supported(r, sample) {
            return summary;
        }
        let query = self.search_for(r).read(cx).value();
        let rows = self.state.rows(r, sample, &query);
        let selected = self.state.selected_app(r);
        let app = selected.and_then(|owner| sample.app(owner));
        let motion_time = self
            .allows_motion(cx)
            .then(|| cx.background_executor().now());
        let cue = self.detail_feedback.at(r, motion_time);
        let list_title = if r == Resource::Gpu {
            "앱과 프로세스"
        } else {
            "앱별 사용량"
        };
        let has_skipped_processes = sample.skipped().into_iter().any(|count| count != 0);
        let list = v_flex()
            .flex_1()
            .when(!narrow, |d| d.flex_basis(DETAIL_PANE_BASIS))
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .gap_1()
                    .child(heading(list_title))
                    .when(r != Resource::Gpu, |d| d.child(self.app_sort(r, cx))),
            )
            .child(
                Input::new(self.search_for(r))
                    .id("app-search")
                    .small()
                    .cleanable(true)
                    .accessibility_id("app-search")
                    .aria_label("앱, 프로세스 또는 PID 검색")
                    .prefix(Icon::new(IconName::Search).size_4()),
            )
            .when(has_skipped_processes, |d| {
                const SKIP: &str = "일부 프로세스를 읽지 못했습니다";
                d.child(
                    hint(m, SKIP)
                        .id("app-processes-unreadable")
                        .role(Role::Status)
                        .aria_label(SKIP)
                        .test_support(),
                )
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
                        let is_selected = selected == Some(&owner);
                        let pinned = r != Resource::Gpu && self.state.is_pinned(&owner);
                        let value = activity_metric(activity, r, sample);
                        let name = owner_label(&owner, app.name());
                        let mut label = format!("{name} · {value}");
                        if pinned {
                            label.push_str(" · 맨 위에 고정됨");
                        }
                        let button = Button::new(app_id(&owner))
                            .ghost()
                            .h_auto()
                            .w_full()
                            .px_2()
                            .py_1()
                            .min_w_0()
                            .track_focus(focus)
                            .selected(is_selected)
                            .accessibility_label(label)
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1()
                                    .child(row_heading(m, name, value))
                                    .when(pinned, |d| d.child(hint(m, "맨 위에 고정됨")))
                                    .when(r != Resource::Gpu, |d| {
                                        let value = activity.percent(r);
                                        if !is_selected {
                                            return d.child(horizontal_bar(m, value, m.trace(r)));
                                        }
                                        let fill = scalar(value).map(|v| match motion_time {
                                            Some(now) => self.selected_bar_at(r, v, now),
                                            None => (super::core_motion::fraction(v), false),
                                        });
                                        d.child(selected_bar(m, r, fill))
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.select_row(owner.clone(), true, win, cx)
                            }));
                        Some(button)
                    })),
            );
        let inspector_label = app
            .map_or("프로세스 상세", |a| owner_label(a.owner(), a.name()))
            .to_owned();
        let title = tinted(
            heading(inspector_label.clone()).truncate(),
            m.trace(Resource::Cpu),
            cue.filter(|_| app.is_some()),
            DetailCue::AppHeader,
        );
        let mut process_list = None;
        let mut inspector = v_flex()
            .id("process-inspector")
            .role(Role::Group)
            .aria_label(inspector_label)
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
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .min_w_0()
                    .child(title)
                    .children(
                        app.filter(|app| {
                            r != Resource::Gpu && matches!(app.owner(), Owner::App(_))
                        })
                        .map(|app| self.app_pin(app.owner(), cx)),
                    ),
            );
        if let Some(app) = app {
            let activity = app.activity();
            inspector = inspector.child(app_totals(m, app, sample)).when(
                activity.usage().gpu.value != Observation::Missing(mactivity::apps::APP_GPU)
                    || r != Resource::Gpu,
                |d| {
                    d.child(div().id("app-resource-trend").test_support().child(trace(
                        m,
                        sample.timeline(&TrendKey::App(app.owner().clone(), r)),
                        m.trace(r),
                        APP_TRACE_HEIGHT,
                        match r {
                            Resource::Gpu => TraceUnit::MillisecondsPerSecond,
                            Resource::Cpu | Resource::Ram => TraceUnit::Percent,
                        },
                    )))
                },
            );
            let processes = self.state.processes(r, sample, &query);
            if processes.is_empty() && !query.trim().is_empty() {
                inspector = inspector.child(hint(m, "일치하는 프로세스 없음"));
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
                        let value = activity_metric(process.activity(), r, sample);
                        let selected = self.state.selected_process(r) == Some(id);
                        let row_id = format!("process-{}-{}", id.pid, id.start_unix_micros);
                        let mut button = Button::new(row_id)
                            .ghost()
                            .h_auto()
                            .w_full()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .selected(selected)
                            .accessibility_label(format!("{name} · PID {}", id.pid))
                            .child(row_heading(m, name, value).w_full())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_detail_process(r, id, window, cx);
                            }));
                        if r != Resource::Gpu {
                            ProcessButton(&mut button).aria_selected(selected);
                        }
                        button
                    })),
            );
        } else {
            inspector = if let Some(reason) = sample.apps_reason() {
                inspector.child(hint(m, missing(reason)))
            } else if selected.is_some() {
                const APP_MISSING: &str = "선택한 앱을 찾을 수 없음";
                inspector.child(
                    tinted(hint(m, APP_MISSING), m.caution, cue, DetailCue::AppMissing)
                        .id("selected-app-missing")
                        .role(Role::Label)
                        .aria_label(APP_MISSING)
                        .test_support(),
                )
            } else {
                inspector.child(hint(m, "앱 선택"))
            };
        }
        inspector = inspector
            .children(match self.state.process_selection(r, sample) {
                ProcessSelection::None => None,
                ProcessSelection::Live(p) => {
                    let identity = format!("{} · PID {}", p.name(), p.id().pid);
                    let value = activity_metric(p.activity(), r, sample);
                    let label = format!("{identity} · {value}");
                    Some(process_status(
                        label,
                        section(m, "선택한 프로세스")
                            .child(process_identity(m, r, p.id(), identity, value, cue))
                            .child(logical_io(m, p.activity(), sample.stamp())),
                    ))
                }
                ProcessSelection::Exited(id) => Some(process_status(
                    format!("PID {} · 종료됨", id.pid),
                    tinted(
                        section(m, "선택한 프로세스").child(fact(
                            m,
                            format!("PID {}", id.pid),
                            "종료됨",
                        )),
                        m.caution,
                        cue,
                        DetailCue::ProcessStatus(ProcessIssue::Exited(id)),
                    ),
                )),
                ProcessSelection::Unavailable(reason) => self.state.selected_process(r).map(|id| {
                    let label = format!("PID {} · {}", id.pid, missing(reason));
                    process_status(
                        label.clone(),
                        tinted(
                            section(m, "선택한 프로세스").child(hint(m, label)),
                            m.caution,
                            cue,
                            DetailCue::ProcessStatus(ProcessIssue::Unavailable),
                        ),
                    )
                }),
            })
            .children(process_list);
        v_flex().gap_4().child(summary).child(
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
    }
}

fn tinted(target: Div, color: Hsla, cue: Option<(DetailCue, f32)>, kind: DetailCue) -> Div {
    let Some((current, opacity)) = cue else {
        return target;
    };
    if current != kind {
        return target;
    }
    let id = match kind {
        DetailCue::AppHeader => "detail-app-header-cue",
        DetailCue::ProcessIdentity(_) => "detail-process-identity-cue",
        DetailCue::AppMissing => "detail-app-missing-cue",
        DetailCue::ProcessStatus(_) => "detail-process-status-cue",
    };
    target
        .relative()
        .rounded_sm()
        .bg(color.opacity(opacity))
        .child(
            div()
                .id(id)
                .test_support()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(visible_animation_frame()),
        )
}

// Same layout as fact(), but only the name/PID label can carry the selection tint.
fn process_identity(
    m: Metrics,
    resource: Resource,
    id: ProcessId,
    identity: String,
    value: String,
    cue: Option<(DetailCue, f32)>,
) -> Div {
    h_flex()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .gap_x_3()
        .gap_y_1()
        .py_1()
        .border_b_1()
        .border_color(m.border)
        .child(tinted(
            div().text_sm().child(identity),
            m.trace(resource),
            cue,
            DetailCue::ProcessIdentity(id),
        ))
        .child(number(value).text_sm())
}

fn selected_bar(m: Metrics, r: Resource, fill: Option<(f32, bool)>) -> impl IntoElement {
    div()
        .id("selected-app-bar")
        .test_support()
        .relative()
        .h_1()
        .w_full()
        .rounded_full()
        .bg(m.track)
        .overflow_hidden()
        .children(fill.map(|(width, _)| {
            div()
                .id("selected-app-fill")
                .test_support()
                .w(relative(width))
                .h_full()
                .bg(m.trace(r))
        }))
        .when(matches!(fill, Some((_, true))), |track| {
            track.child(visible_animation_frame())
        })
}

fn visible_animation_frame() -> impl IntoElement {
    canvas(
        |bounds, window, _| {
            if window.is_visible() && window.content_mask().bounds.intersects(&bounds) {
                window.request_animation_frame();
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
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

fn owner_label<'a>(owner: &Owner, name: &'a str) -> &'a str {
    match owner {
        Owner::Unassigned => "기타 (소속 앱 미확인)",
        Owner::App(_) | Owner::System => name,
    }
}

fn activity_metric<S>(
    activity: &ActivityPresentation<S>,
    resource: Resource,
    sample: &DashboardSample,
) -> String {
    match resource {
        Resource::Ram => {
            let value = current_value(&activity.usage().footprint, sample.stamp());
            with_reason(value, measurement_text(value, megabytes))
        }
        Resource::Cpu => {
            let value = activity.value(resource);
            with_reason(value, measurement_text(value, percent))
        }
        Resource::Gpu => with_reason(activity.value(resource), activity.text(resource)),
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

#[cfg(all(test, debug_assertions))]
#[path = "detail_feedback_tests.rs"]
mod tests;
