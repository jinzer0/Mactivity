use super::{
    DashboardView, ReturnToApp,
    insight::{app_totals, expose_selection, measured_fact},
    overview::{resource_card, resource_detail_trend, temperature},
    visual::{
        COLLECTION_HEIGHT, Metrics, RAIL_WIDTH, TraceUnit, app_mark, app_placeholder, fact,
        heading, hint, horizontal_bar, logical_io, measurement_text, megabytes, missing, number,
        panel, panel_title, percent, resource_percent, scalar, section, trace, with_reason,
    },
};
use crate::dashboard_model::{
    ActivityPresentation, AppPresentation, DashboardSample, ProcessSelection, Resource, TrendKey,
    WindowState, current_value,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable, Icon, Selectable, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    apps::Owner,
    metrics::{Missing, Observation, ProcessId},
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

const APP_TRACE_HEIGHT: Rems = Rems(2.5);
const PROCESS_COLLECTION_HEIGHT: Rems = Rems(15.);
const DETAIL_TINT: Duration = Duration::from_millis(180);
// Give both panes room for names and values after the navigation rail and page insets.
const DETAIL_PANE_BASIS: Rems = Rems(20.);

pub(super) fn inspector_stacked(window: &Window) -> bool {
    // Two pane bases, the navigation rail, gap_4, and two px_7 page insets.
    let side_by_side_width = RAIL_WIDTH.0 + 2. * DETAIL_PANE_BASIS.0 + 1. + 2. * 1.75;
    window.viewport_size().width < window.rem_size() * side_by_side_width
}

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
    pub(super) fn displayed_apps<'a>(
        &self,
        resource: Resource,
        sample: &'a DashboardSample,
        query: &str,
    ) -> Vec<&'a AppPresentation> {
        let mut apps = self.state.rows(resource, sample, query);
        apps.sort_by_key(|app| !matches!(app.owner(), Owner::App(_)));
        apps
    }

    pub(super) fn reveal_stacked_detail(
        &self,
        bounds: &Rc<Cell<Bounds<Pixels>>>,
        window: &Window,
        cx: &App,
    ) {
        let Some(focus) = window.focused(cx).filter(|_| inspector_stacked(window)) else {
            return;
        };
        let bounds = Rc::clone(bounds);
        let scroll = self.scroll.clone();
        // A link can open a different tab. Read the bounds after the page lays out.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, _| {
                if !focus.is_focused(window) || !inspector_stacked(window) {
                    return;
                }
                let viewport = scroll.bounds();
                let target = bounds.get();
                let bottom = target.bottom().min(target.top() + viewport.size.height);
                let delta = if target.top() < viewport.top() {
                    viewport.top() - target.top()
                } else if bottom > viewport.bottom() {
                    viewport.bottom() - bottom
                } else {
                    return;
                };
                let mut offset = scroll.offset();
                offset.y += delta;
                scroll.set_offset(offset);
                window.refresh();
            });
        });
    }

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
        // The live panels assume the first measurement is pending. An
        // interruption still allows history access.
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
                .gap_3()
                .child(panel(m).child(measured_fact(m, id, label, text)))
                .children(history);
        }
        let heat = temperature(sample, r);
        let temperature_off =
            r != Resource::Ram && !self.advanced && heat == Observation::Missing(Missing::Disabled);
        let temperature_status = match (r, heat) {
            (Resource::Ram, _) | (_, Observation::Measured(_) | Observation::Partial { .. }) => {
                None
            }
            (_, Observation::Missing(Missing::Disabled | Missing::Pending)) if self.advanced => {
                Some("온도 측정 중")
            }
            (_, Observation::Missing(Missing::Disabled | Missing::Pending)) => None,
            (_, Observation::Missing(Missing::PermissionDenied)) => {
                Some("온도 센서 접근 권한 없음")
            }
            (_, Observation::Missing(_)) => Some("이 Mac에서 온도 센서를 읽을 수 없음"),
        };
        let (metric_scope, pending) = match r {
            Resource::Cpu => ("전체 CPU 기준", "첫 앱별 CPU 측정을 기다리는 중"),
            Resource::Gpu => ("GPU 실행 시간 (ms/s)", "첫 앱별 GPU 측정을 기다리는 중"),
            Resource::Ram => ("메모리", "첫 앱별 메모리 측정을 기다리는 중"),
        };
        let summary = v_flex()
            .gap_3()
            .child(
                resource_card(sample, r, m)
                    .when(temperature_off, |card| {
                        card.child(
                            Button::new("enable-temperature")
                                .outline()
                                .small()
                                .label("온도·전력 측정 켜기")
                                .disabled(self.settings.is_open())
                                .on_click(cx.listener(|this, _, win, cx| {
                                    this.settings_event(
                                        &super::SettingsEvent::AdvancedSensors(true),
                                        win,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .children(
                        temperature_status
                            .map(|text| browser_status(m, "temperature-status", text)),
                    ),
            )
            .children(
                sample
                    .filter(|_| history.is_none())
                    .map(|sample| resource_detail_trend(sample, r, m)),
            )
            .children(history);
        let Some(sample) = sample else {
            return v_flex()
                .gap_4()
                .child(summary)
                .child(
                    panel(m)
                        .child(panel_title(m, IconName::LayoutGrid, "앱별 사용량"))
                        .child(browser_status(m, "app-browser-status", pending)),
                )
                .when(r == Resource::Cpu, |d| d.child(self.cores(None, m, cx)));
        };
        if !app_browsing_supported(r, sample) {
            return summary.child(
                panel(m)
                    .child(panel_title(m, IconName::LayoutGrid, "앱별 사용량"))
                    .child(browser_status(
                        m,
                        "app-browser-status",
                        "앱·프로세스별 GPU 실행 시간 측정 미지원",
                    )),
            );
        }
        let query = self.search_for(r).read(cx).value();
        let filtering = !query.trim().is_empty();
        let rows = self.displayed_apps(r, sample, &query);
        let first_background = rows.partition_point(|app| matches!(app.owner(), Owner::App(_)));
        let selected = self.state.selected_app(r);
        let app = selected.and_then(|owner| sample.app(owner));
        let filtered_app = app.is_some_and(|app| filtering && !app.matches(&query));
        let list_status = if let Some(reason) = sample.apps_reason() {
            Some(if reason == Missing::Pending {
                pending.into()
            } else {
                format!("앱별 사용량 {}", missing(reason))
            })
        } else if sample.apps().is_empty() {
            Some("이번 측정에서 표시할 앱 없음".into())
        } else if rows.is_empty() {
            Some("검색 결과 없음 · 검색어를 변경하거나 지우세요".into())
        } else {
            None
        };
        let motion_time = self
            .allows_motion(cx)
            .then(|| cx.background_executor().now());
        let cue = self.detail_feedback.at(r, motion_time);
        let has_skipped_processes = sample.skipped().into_iter().any(|count| count != 0);
        let list = panel(m)
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(panel_title(m, IconName::LayoutGrid, "앱별 사용량"))
                    .when(r != Resource::Gpu, |d| d.child(self.app_sort(r, m, cx))),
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
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .pb_1()
                    .border_b_1()
                    .border_color(m.border)
                    .child(hint(m, "앱"))
                    .child(hint(m, metric_scope).text_right()),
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
            .children(list_status.map(|status| browser_status(m, "app-browser-status", status)))
            .child(
                v_flex()
                    .id("app-rows")
                    .gap_0p5()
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
                    .children(rows.into_iter().enumerate().filter_map(|(index, app)| {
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
                        let mut button = row_button(app_id(&owner), m, r, cx)
                            .track_focus(focus)
                            .selected(is_selected)
                            .accessibility_label(label)
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap_2()
                                            .child(if index < 64 || is_selected {
                                                // Keep offscreen rows from churning the shared icon cache.
                                                app_mark(&owner, name, px(18.), m)
                                            } else {
                                                app_placeholder(&owner, name, px(18.), m)
                                            })
                                            .when(pinned, |row| {
                                                row.child(
                                                    Icon::new(IconName::Pin)
                                                        .size_3()
                                                        .flex_shrink_0()
                                                        .text_color(m.muted),
                                                )
                                            })
                                            .child(
                                                row_heading(
                                                    m,
                                                    name,
                                                    None,
                                                    value,
                                                    is_selected.then(|| m.trace(r)),
                                                )
                                                .flex_1(),
                                            ),
                                    )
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
                        expose_selection(&mut button, is_selected);
                        Some(
                            v_flex()
                                .when(index == first_background, |row| {
                                    row.child(
                                        hint(m, "앱 외 프로세스")
                                            .id("background-app-group")
                                            .role(Role::Heading)
                                            .aria_label("앱 외 프로세스")
                                            .test_support()
                                            .px_2()
                                            .pt_2()
                                            .pb_1(),
                                    )
                                })
                                .child(button),
                        )
                    })),
            );
        let inspector_label = app
            .map_or("앱 상세", |a| owner_label(a.owner(), a.name()))
            .to_owned();
        let title = tinted(
            heading(inspector_label.clone()).min_w_0().truncate(),
            m.trace(r),
            cue.filter(|_| app.is_some()),
            DetailCue::AppHeader,
        );
        let mut process_list = None;
        let mut inspector = panel(m)
            .id("process-inspector")
            .role(Role::Group)
            .aria_label(inspector_label)
            .test_support()
            .flex_1()
            .when(!narrow, |d| {
                d.flex_basis(DETAIL_PANE_BASIS).pl_4().border_l_1()
            })
            .when(narrow, |d| d.border_t_1())
            .border_color(m.border)
            .min_w_0()
            .track_focus(&self.inspector)
            .key_context("MactivityInspector")
            .on_action(cx.listener(|this, _: &ReturnToApp, win, cx| this.return_to_app(win, cx)))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .min_w_0()
                    .child(h_flex().flex_1().min_w_0().gap_2().child(title))
                    .children(
                        app.filter(|app| {
                            r != Resource::Gpu && matches!(app.owner(), Owner::App(_))
                        })
                        .map(|app| self.app_pin(app.owner(), cx).flex_shrink_0()),
                    ),
            );
        if let Some(app) = app {
            let activity = app.activity();
            inspector = inspector
                .when(matches!(app.owner(), Owner::Unassigned), |d| {
                    d.child(hint(m, "소속 앱을 확인하지 못한 프로세스의 합계입니다."))
                })
                .when(filtered_app, |d| {
                    d.child(browser_status(
                        m,
                        "app-selection-filtered",
                        "검색 필터 적용 중 · 이전에 선택한 앱 표시",
                    ))
                })
                .child(app_totals(m, r, app, sample))
                .when(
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
            process_list = Some(
                v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(m.border)
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .px_2()
                            .child(heading("소속 프로세스").text_sm())
                            .child(hint(m, format!("{}개", processes.len()))),
                    )
                    .when(processes.is_empty(), |d| {
                        d.child(hint(
                            m,
                            if filtering {
                                "현재 검색어와 일치하는 프로세스 없음"
                            } else {
                                "이번 측정에서 표시할 프로세스 없음"
                            },
                        ))
                    })
                    .child(
                        v_flex()
                            .id("process-rows")
                            .gap_0p5()
                            .min_h_0()
                            .max_h(PROCESS_COLLECTION_HEIGHT)
                            .overflow_y_scroll()
                            .children(processes.into_iter().map(|process| {
                                let id = process.id();
                                let name = process.name();
                                let value = activity_metric(process.activity(), r, sample);
                                let selected = self.state.selected_process(r) == Some(id);
                                let row_id = format!("process-{}-{}", id.pid, id.start_unix_micros);
                                let mut button = row_button(row_id, m, r, cx)
                                    .selected(selected)
                                    .accessibility_label(format!("{name} · PID {}", id.pid))
                                    .child(
                                        row_heading(
                                            m,
                                            name,
                                            Some(id.pid),
                                            value,
                                            selected.then(|| m.trace(r)),
                                        )
                                        .w_full(),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select_detail_process(r, id, window, cx);
                                    }));
                                expose_selection(&mut button, selected);
                                button
                            })),
                    ),
            );
        } else {
            inspector = if let (Some(reason), Some(_)) = (sample.apps_reason(), selected) {
                inspector.child(hint(m, format!("선택한 앱의 측정 {}", missing(reason))))
            } else if selected.is_some() {
                const APP_MISSING: &str = "선택한 앱을 찾을 수 없음";
                inspector.child(
                    tinted(hint(m, APP_MISSING), m.caution, cue, DetailCue::AppMissing)
                        .id("selected-app-missing")
                        .role(Role::Label)
                        .aria_label(APP_MISSING)
                        .test_support(),
                )
            } else if sample.apps().is_empty() {
                inspector.child(hint(m, "앱이 목록에 나타나면 상세를 열 수 있습니다."))
            } else {
                inspector.child(hint(
                    m,
                    "앱을 선택하면 합계와 소속 프로세스를 볼 수 있습니다.",
                ))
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
        let browser = v_flex()
            .flex_1()
            .when(!narrow, |d| d.flex_basis(DETAIL_PANE_BASIS))
            .min_w_0()
            .gap_4()
            .child(list)
            .when(r == Resource::Cpu && !narrow, |d| {
                d.child(self.cores(Some(sample), m, cx))
            });
        v_flex()
            .gap_4()
            .child(summary)
            .child(
                div()
                    .flex()
                    .items_start()
                    .w_full()
                    .min_w_0()
                    .gap_4()
                    .when(narrow, |d| {
                        let browser = Rc::clone(&self.app_browser_bounds);
                        let inspector = Rc::clone(&self.app_inspector_bounds);
                        d.flex_col().items_stretch().on_children_prepainted(
                            move |children, _, _| {
                                if let [browser_bounds, inspector_bounds] = children.as_slice() {
                                    browser.set(*browser_bounds);
                                    inspector.set(*inspector_bounds);
                                }
                            },
                        )
                    })
                    .when(!narrow, |d| d.flex_wrap())
                    .child(browser)
                    .child(inspector),
            )
            .when(r == Resource::Cpu && narrow, |d| {
                d.child(self.cores(Some(sample), m, cx))
            })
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

// The entry cue highlights the changing process identity.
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
        .py_1p5()
        .px_2()
        .rounded_md()
        .bg(m.surface)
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

fn row_button(id: String, m: Metrics, resource: Resource, cx: &App) -> Button {
    let accent = m.trace(resource);
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .hover(accent.opacity(0.08))
                .active(accent.opacity(0.18)),
        )
        .h_auto()
        .w_full()
        .min_w_0()
        .px_2()
        .py_1p5()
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
        Owner::Unassigned => "기타 프로세스",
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

fn browser_status(
    m: Metrics,
    id: &'static str,
    label: impl Into<SharedString>,
) -> impl IntoElement {
    let label = label.into();
    hint(m, label.clone())
        .id(id)
        .role(Role::Status)
        .aria_label(label)
        .test_support()
}

fn row_heading(
    m: Metrics,
    name: &str,
    pid: Option<i32>,
    value: String,
    accent: Option<Hsla>,
) -> Div {
    h_flex()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(m.text)
                .id("app-name")
                .role(Role::Label)
                .aria_label(name.to_owned())
                .test_support()
                .child(name.to_owned()),
        )
        .children(pid.map(|pid| {
            hint(m, format!("PID {pid}"))
                .flex_shrink_0()
                .id("process-row-pid")
                .test_support()
        }))
        .child(
            number(value.clone())
                .flex_shrink_0()
                .text_sm()
                .text_color(accent.unwrap_or(m.text))
                .id("app-metric")
                .role(Role::Label)
                .aria_label(value)
                .test_support(),
        )
}

#[cfg(all(test, debug_assertions))]
#[path = "detail_feedback_tests.rs"]
mod tests;
