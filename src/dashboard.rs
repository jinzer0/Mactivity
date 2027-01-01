mod app_icons;
mod core_motion;
mod detail;
mod history;
mod insight;
mod leaders;
mod metric_motion;
pub(crate) mod mini;
mod network;
mod overview;
mod power_flow;
mod settings;
mod storage;
#[cfg(all(test, debug_assertions))]
mod visibility_tests;
mod visual;
#[cfg(all(test, debug_assertions))]
pub(crate) mod visual_regression;

use crate::dashboard_model::{ClockError, DashboardSample, Resource, RingBand, Tab, WindowState};
use crate::live::Interruption;
use core_motion::{CoreMotion, fraction};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Collapsible, Disableable, Icon, Selectable, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    h_flex,
    input::{InputEvent, InputState},
    sidebar::{Sidebar, SidebarItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::metrics::{Missing, Observation, PowerPoint};
#[cfg(all(test, debug_assertions))]
use mactivity::sampling::Activity;
use mactivity::{apps::Owner, sampling::SampleInterval};
use metric_motion::{MetricMotion, MetricTransition, RecoveryFade, progress};
pub(crate) use settings::{ConsentChange, ConsentSettings, MenuChange, MenuSettings, ShowSettings};
use settings::{SettingsEvent, SettingsPanel, SettingsPresentation, interval_label};
use std::{
    cell::Cell,
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use visual::{Metrics, hint, title};

gpui_kit::actions!(
    mactivity_dashboard,
    [
        ShowDashboard,
        ShowCpu,
        ShowGpu,
        ShowRam,
        ShowBattery,
        ShowNetwork,
        ShowStorage,
        FindApp,
        ReturnToApp
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DashboardEvent {
    AdvancedSensors(bool),
    IntervalChanged(SampleInterval),
    MenuChanged(MenuChange),
    ConsentChanged(ConsentChange),
    SettingsOpened,
    #[cfg(all(test, debug_assertions))]
    ActivityChanged(Activity),
}

pub(crate) struct DashboardView {
    focus: FocusHandle,
    history: history::History,
    inspector: FocusHandle,
    search: [Entity<InputState>; 3],
    _search_events: [Subscription; 3],
    rows: BTreeMap<Owner, FocusHandle>,
    latest: Option<Arc<Result<DashboardSample, ClockError>>>,
    interruption: Option<Interruption>,
    core_motion: CoreMotion,
    rings: [MetricTransition; 3],
    power_recovery: RecoveryFade,
    selected_bars: [MetricTransition; 3],
    detail_feedback: detail::DetailFeedback,
    route_feedback: network::RouteFeedback,
    window_visible: bool,
    tab_entered_at: Option<Instant>,
    _motion_preferences: Subscription,
    _motion_visibility: Subscription,
    state: WindowState,
    leaders_expanded: bool,
    scroll: ScrollHandle,
    app_scroll: ScrollHandle,
    app_browser_bounds: Rc<Cell<Bounds<Pixels>>>,
    app_inspector_bounds: Rc<Cell<Bounds<Pixels>>>,
    advanced: bool,
    settings: SettingsPanel,
    settings_trigger: FocusHandle,
    interval: SampleInterval,
    save_failed: bool,
    menu: Option<MenuSettings>,
    consent: Option<ConsentSettings>,
    #[cfg(all(test, debug_assertions))]
    activity: Activity,
}

impl EventEmitter<DashboardEvent> for DashboardView {}

impl DashboardView {
    #[cfg(all(test, debug_assertions))]
    pub(crate) fn clear_snapshot(&mut self, cx: &mut Context<Self>) {
        self.clear_live(None, cx);
    }

    pub(crate) fn clear_live(&mut self, reason: Option<Interruption>, cx: &mut Context<Self>) {
        self.interruption = reason;
        self.update_detail_feedback(None, cx);
        self.route_feedback.clear();
        self.latest = match reason {
            Some(Interruption::Delayed(end)) => end.map(|stamp| {
                // The history cursor takes its endpoint from sample(). Keep
                // only that timestamp, never a current app or measurement.
                self.history.observe(stamp);
                Arc::new(
                    crate::dashboard_model::DashboardStream::default()
                        .present(crate::dashboard_model::ProducerFrame::new(stamp)),
                )
            }),
            Some(Interruption::Stopped) | None => {
                self.history.clear();
                None
            }
        };
        self.refresh_history_chart(cx);
        self.core_motion = CoreMotion::default();
        self.rings = Default::default();
        self.power_recovery = RecoveryFade::default();
        self.selected_bars = Default::default();
        cx.notify();
    }

    #[cfg(all(test, debug_assertions))]
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_interval(SampleInterval::default(), window, cx)
    }

    pub(crate) fn with_interval(
        interval: SampleInterval,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let search = Resource::ALL
            .map(|_| cx.new(|cx| InputState::new(window, cx).placeholder("앱, 프로세스 또는 PID")));
        let search_events = Resource::ALL.map(|resource| {
            cx.subscribe_in(
                &search[resource_index(resource)],
                window,
                move |this, _, event, window, cx| {
                    if this.resource() != Some(resource) {
                        return;
                    }
                    match event {
                        InputEvent::Change => {
                            this.app_scroll.set_offset(Point::default());
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            if let Some(owner) = this.visible_owners(cx).into_iter().next() {
                                this.select_row(owner, false, window, cx);
                            }
                        }
                        _ => {}
                    }
                },
            )
        });
        Self {
            focus,
            history: history::History::new(cx),
            inspector: cx.focus_handle().tab_stop(true),
            search,
            _search_events: search_events,
            rows: BTreeMap::new(),
            latest: None,
            interruption: None,
            core_motion: CoreMotion::default(),
            rings: Default::default(),
            power_recovery: RecoveryFade::default(),
            selected_bars: Default::default(),
            detail_feedback: Default::default(),
            route_feedback: Default::default(),
            window_visible: window.is_visible(),
            tab_entered_at: None,
            _motion_preferences: cx.observe_window_activation(window, |this, _, cx| {
                gpui_kit::base::apply_system_reduce_motion(cx);
                if cx.reduce_motion() {
                    this.tab_entered_at = None;
                    this.detail_feedback.clear_cue();
                    this.route_feedback.cancel();
                }
            }),
            _motion_visibility: cx.observe_window_visibility(
                window,
                |this, visibility, window, cx| {
                    this.window_visible = visibility.is_visible();
                    this.tab_entered_at = None;
                    this.detail_feedback.clear_cue();
                    this.route_feedback.cancel();
                    this.history_visibility_changed(cx);
                    if this.window_visible {
                        window.refresh();
                    }
                },
            ),
            state: WindowState::default(),
            leaders_expanded: false,
            scroll: ScrollHandle::new(),
            app_scroll: ScrollHandle::new(),
            app_browser_bounds: Rc::default(),
            app_inspector_bounds: Rc::default(),
            advanced: false,
            settings: SettingsPanel::new(cx),
            settings_trigger: cx.focus_handle(),
            interval,
            save_failed: false,
            menu: None,
            consent: None,
            #[cfg(all(test, debug_assertions))]
            activity: Activity::Foreground,
        }
    }

    pub(crate) fn with_advanced(mut self, enabled: bool) -> Self {
        self.advanced = enabled;
        self
    }

    pub(crate) fn share_browsing_with(&mut self, session: &WindowState) {
        self.state.share_browsing_with(session);
    }

    pub(crate) fn report_menu(&mut self, menu: MenuSettings, cx: &mut Context<Self>) {
        if self.menu != Some(menu) {
            self.menu = Some(menu);
            cx.notify();
        }
    }

    pub(crate) fn report_consent(&mut self, consent: ConsentSettings, cx: &mut Context<Self>) {
        if self.consent != Some(consent) {
            self.consent = Some(consent);
            cx.notify();
        }
    }

    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.is_open() {
            self.tab_entered_at = None;
            self.settings.open(self.interval, window, cx);
            self.detail_feedback.clear_cue();
            self.route_feedback.cancel();
            cx.emit(DashboardEvent::SettingsOpened);
            cx.notify();
        }
    }

    pub(crate) fn open_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.close(&self.focus, window, cx);
        self.history.clear();
        self.switch_to(Tab::Dashboard, window, cx);
        cx.notify();
    }

    pub(crate) fn open_mini_leader(
        &mut self,
        resource: Resource,
        owner: Owner,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.close(&self.focus, window, cx);
        self.navigate_to_owner(resource, owner, window, cx);
    }

    pub(crate) fn update_snapshot(
        &mut self,
        update: Arc<Result<DashboardSample, ClockError>>,
        cx: &mut Context<Self>,
    ) {
        if self
            .latest
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, &update))
        {
            return;
        }
        if let Ok(sample) = update.as_ref() {
            self.history.observe(sample.stamp());
            self.state.apply(sample);
            if sample.apps_reason().is_none() {
                self.rows.retain(|owner, _| {
                    sample.app(owner).is_some()
                        || Resource::ALL
                            .into_iter()
                            .any(|r| self.state.selected_app(r) == Some(owner))
                });
                for app in sample.apps() {
                    self.rows
                        .entry(app.owner().clone())
                        .or_insert_with(|| cx.focus_handle().tab_stop(true));
                }
            }
        }
        let sample = update.as_ref().as_ref().ok();
        let animate = self.window_visible && self.allows_motion(cx);
        // At 10 Hz the samples already animate the meters. Interpolating each
        // change also repaints every chart between consecutive readings.
        let duration = if self.interval.as_millis() > 100 && animate {
            self.interval
                .duration()
                .mul_f32(0.75)
                .min(Duration::from_millis(180))
        } else {
            Duration::ZERO
        };
        let now = cx.background_executor().now();
        self.core_motion.update(sample, now, duration);
        self.update_metric_motion(sample, now, duration);
        if self.window_visible {
            self.update_detail_feedback(sample, cx);
        }
        let animate_route = self.state.tab() == Tab::Network && animate;
        self.route_feedback.update(sample, now, animate_route);
        self.interruption = None;
        self.latest = Some(update);
        // The visibility observer refreshes the window with the latest sample on restore.
        if self.window_visible {
            self.refresh_history_chart(cx);
            cx.notify();
        }
    }

    fn allows_motion(&self, cx: &App) -> bool {
        !cx.reduce_motion() && !self.settings.is_open()
    }

    fn update_metric_motion(
        &mut self,
        sample: Option<&DashboardSample>,
        now: Instant,
        duration: Duration,
    ) {
        if self.sample().map(|last| last.stamp().epoch) != sample.map(|next| next.stamp().epoch) {
            self.rings = Default::default();
            self.power_recovery = RecoveryFade::default();
            self.selected_bars = Default::default();
        }
        let power_measured = sample
            .and_then(DashboardSample::power)
            .is_some_and(|power| {
                matches!(
                    power.simultaneous(PowerPoint::WholeMacConsumption).value,
                    Observation::Measured(value) if value.is_finite()
                )
            });
        self.power_recovery
            .update(power_measured, now, !duration.is_zero());
        for resource in Resource::ALL {
            let index = resource_index(resource);
            let ring = sample
                .map(|sample| sample.ring(resource))
                .filter(|ring| ring.band() != RingBand::Unavailable);
            let bar = sample
                .filter(|sample| sample.apps_reason().is_none())
                .and_then(|sample| sample.app(self.state.selected_app(resource)?))
                .map(|app| app.activity().percent(resource));
            self.rings[index].update(
                ring.map_or(Observation::Missing(Missing::Pending), |ring| ring.value()),
                now,
                duration,
            );
            self.selected_bars[index].update(
                bar.unwrap_or(Observation::Missing(Missing::Pending)),
                now,
                duration,
            );
        }
    }

    fn ring_motion(&self, resource: Resource, now: Instant, cx: &App) -> MetricMotion {
        if self.allows_motion(cx) {
            self.rings[resource_index(resource)].at(now)
        } else {
            MetricMotion::default()
        }
    }

    fn power_recovery(&self, now: Instant, cx: &App) -> Option<f32> {
        self.allows_motion(cx)
            .then(|| self.power_recovery.opacity(now))
            .flatten()
    }

    fn selected_bar_at(&self, resource: Resource, value: f64, now: Instant) -> (f32, bool) {
        let motion = self.selected_bars[resource_index(resource)].at(now);
        let target = fraction(value);
        let displayed = motion.arc.unwrap_or(target);
        (
            displayed,
            motion.moving && (displayed - target).abs() > f32::EPSILON,
        )
    }

    // Retained for the frozen event-deduplication test, never a scheduling input.
    #[cfg(all(test, debug_assertions))]
    pub(crate) fn report_activity(&mut self, activity: Activity, cx: &mut Context<Self>) {
        if self.activity != activity {
            self.activity = activity;
            cx.emit(DashboardEvent::ActivityChanged(activity));
            cx.notify();
        }
    }

    pub(crate) fn report_save(
        &mut self,
        interval: SampleInterval,
        failed: bool,
        cx: &mut Context<Self>,
    ) {
        if interval == self.interval && self.save_failed != failed {
            self.save_failed = failed;
            cx.notify();
        }
    }

    fn settings_event(
        &mut self,
        event: &SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Select(interval) => {
                if *interval == self.interval {
                    return;
                }
                self.interval = *interval;
                self.save_failed = false;
                cx.emit(DashboardEvent::IntervalChanged(*interval));
            }
            SettingsEvent::Dismiss => self.settings.close(&self.focus, window, cx),
            SettingsEvent::AdvancedSensors(enabled) => {
                if self.advanced == *enabled {
                    return;
                }
                self.advanced = *enabled;
                cx.emit(DashboardEvent::AdvancedSensors(*enabled));
            }
            SettingsEvent::Menu(change) => {
                cx.emit(DashboardEvent::MenuChanged(*change));
            }
            SettingsEvent::Consent(change) => cx.emit(DashboardEvent::ConsentChanged(*change)),
        }
        cx.notify();
    }

    pub(crate) fn bind_keys(cx: &mut App) {
        SettingsPanel::bind_keys(cx);
        history::History::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("cmd-,", ShowSettings, Some("MactivityDashboard")),
            KeyBinding::new("cmd-1", ShowDashboard, Some("MactivityDashboard")),
            KeyBinding::new("cmd-2", ShowCpu, Some("MactivityDashboard")),
            KeyBinding::new("cmd-3", ShowGpu, Some("MactivityDashboard")),
            KeyBinding::new("cmd-4", ShowRam, Some("MactivityDashboard")),
            KeyBinding::new("cmd-5", ShowBattery, Some("MactivityDashboard")),
            KeyBinding::new("cmd-6", ShowNetwork, Some("MactivityDashboard")),
            KeyBinding::new("cmd-7", ShowStorage, Some("MactivityDashboard")),
            KeyBinding::new("cmd-f", FindApp, Some("MactivityDashboard")),
            KeyBinding::new("escape", ReturnToApp, Some("MactivityInspector")),
        ]);
    }

    fn sample(&self) -> Option<&DashboardSample> {
        self.latest.as_deref()?.as_ref().ok()
    }

    fn resource(&self) -> Option<Resource> {
        match self.state.tab() {
            Tab::Cpu => Some(Resource::Cpu),
            Tab::Gpu => Some(Resource::Gpu),
            Tab::Ram => Some(Resource::Ram),
            _ => None,
        }
    }

    fn visible_owners(&self, cx: &App) -> Vec<Owner> {
        match (self.resource(), self.sample()) {
            (Some(r), Some(sample)) if detail::app_browsing_supported(r, sample) => self
                .displayed_apps(r, sample, &self.search_for(r).read(cx).value())
                .into_iter()
                .map(|app| app.owner().clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn search_for(&self, resource: Resource) -> &Entity<InputState> {
        &self.search[resource_index(resource)]
    }

    fn sensor_settings_route(
        &self,
        m: Metrics,
        reason: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex().items_start().gap_1().child(hint(m, reason)).child(
            Button::new("open-sensor-settings")
                .ghost()
                .small()
                .label("설정에서 추가 측정 켜기…")
                .disabled(self.settings.is_open())
                .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
        )
    }

    fn switch_to(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.is_open() && tab != self.state.tab() {
            self.history.clear();
            self.state.set_tab(tab);
            self.tab_entered_at =
                (self.allows_motion(cx) && self.window_visible && window.is_visible())
                    .then(|| cx.background_executor().now());
            self.detail_feedback.clear_cue();
            self.route_feedback.cancel();
            self.scroll.set_offset(Point::default());
            self.app_scroll.set_offset(Point::default());
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Open the captured app identity, even if a newer sample no longer contains it.
    pub(crate) fn navigate_to_owner(
        &mut self,
        resource: Resource,
        owner: Owner,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.is_open() {
            return;
        }
        self.switch_to(resource_tab(resource), window, cx);
        self.history.clear();
        let search = self.search_for(resource);
        if self
            .sample()
            .and_then(|sample| sample.app(&owner))
            .is_some_and(|app| !app.matches(&search.read(cx).value()))
        {
            search.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if let Some(index) = self.visible_owners(cx).iter().position(|row| row == &owner) {
            self.app_scroll.scroll_to_item(index);
        }
        self.select_row(owner, true, window, cx);
    }

    fn select_row(
        &mut self,
        owner: Owner,
        inspect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(resource) = self.resource() {
            let changed = self.state.selected_app(resource) != Some(&owner);
            if changed {
                let now = cx.background_executor().now();
                let reading = self
                    .sample()
                    .and_then(|sample| sample.app(&owner))
                    .map_or(Observation::Missing(Missing::Pending), |app| {
                        app.activity().percent(resource)
                    });
                let bar = &mut self.selected_bars[resource_index(resource)];
                *bar = MetricTransition::default();
                bar.update(reading, now, Duration::ZERO);
            }
            self.state.select_app(resource, owner.clone());
            if changed {
                self.detail_app_selected(resource, window, cx);
            }
            if inspect {
                if self
                    .sample()
                    .is_none_or(|sample| detail::app_browsing_supported(resource, sample))
                {
                    self.inspector.focus(window, cx);
                    self.reveal_stacked_detail(&self.app_inspector_bounds, window, cx);
                }
            } else {
                self.focus_row(&owner, window, cx);
            }
            cx.notify();
        }
    }

    fn return_to_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(resource) = self.resource() {
            if let Some(owner) = self.state.selected_app(resource)
                && self.focus_row(owner, window, cx)
            {
                self.reveal_stacked_detail(&self.app_browser_bounds, window, cx);
                cx.notify();
                return;
            }
            self.focus_app_search(resource, window, cx);
        }
        cx.notify();
    }

    fn focus_app_search(&self, resource: Resource, window: &mut Window, cx: &mut Context<Self>) {
        self.search_for(resource)
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.reveal_stacked_detail(&self.app_browser_bounds, window, cx);
    }

    fn focus_row(&self, owner: &Owner, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(index) = self
            .visible_owners(cx)
            .iter()
            .position(|visible| visible == owner)
            && let Some(row) = self.rows.get(owner)
        {
            self.app_scroll.scroll_to_item(index);
            row.focus(window, cx);
            return true;
        }
        false
    }
}

// The sidebar owns rail layout and scrolling. Keep application Buttons inside its
// item so the same navigation IDs and keyboard focus survive route changes.
#[derive(Clone)]
struct DashboardDestinations {
    view: WeakEntity<DashboardView>,
    tab: Tab,
    settings_open: bool,
    metrics: Metrics,
}

impl Collapsible for DashboardDestinations {
    fn is_collapsed(&self) -> bool {
        false
    }

    fn collapsed(self, _: bool) -> Self {
        self
    }
}

impl SidebarItem for DashboardDestinations {
    fn render(self, _: impl Into<ElementId>, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let metrics = self.metrics;
        v_flex()
            .gap_1()
            .children(Tab::ALL.into_iter().map(|target| {
                let selected = !self.settings_open && target == self.tab;
                let view = self.view.clone();
                div()
                    .when(target == Tab::Cpu, |group| {
                        group
                            .mt_2()
                            .pt_2()
                            .border_t_1()
                            .border_color(metrics.border)
                    })
                    .child(
                        rail_button(format!("nav-{}", tab_name(target)), metrics, cx)
                            .disabled(self.settings_open)
                            .selected(selected)
                            .accessibility_label(if selected {
                                format!("{} · 현재 화면", tab_name(target))
                            } else {
                                tab_name(target).to_owned()
                            })
                            .child(rail_label(
                                metrics,
                                tab_icon(target),
                                tab_name(target),
                                selected,
                            ))
                            .on_click(move |event, window, cx| {
                                let focused = matches!(event, ClickEvent::Keyboard(_))
                                    .then(|| window.focused(cx))
                                    .flatten();
                                let _ = view.update(cx, |view, cx| {
                                    view.switch_to(target, window, cx);
                                    if let Some(focus) = focused {
                                        focus.focus(window, cx);
                                    }
                                });
                            }),
                    )
            }))
    }
}

fn rail_button(id: impl Into<ElementId>, metrics: Metrics, cx: &App) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(metrics.rail_text)
                .hover(metrics.surface)
                .active(metrics.rail_text.opacity(0.10)),
        )
        .rounded(metrics.radius)
        .w_full()
        .h_10()
        .px_2()
}

fn rail_label(metrics: Metrics, icon: IconName, text: &'static str, selected: bool) -> Div {
    h_flex()
        .w_full()
        .gap_2()
        .when(selected, |row| row.font_weight(FontWeight::SEMIBOLD))
        .child(
            div()
                .size_6()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).size_4().text_color(if selected {
                    metrics.rail_text
                } else {
                    metrics.muted
                })),
        )
        .child(text)
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.state.tab();
        let metrics = Metrics::new(window, cx).with_motion(window, cx, self);
        let narrow = metrics.stacked(window);
        let live = self.sample().filter(|_| self.interruption.is_none());
        if tab == Tab::Gpu
            && !self.settings.is_open()
            && live.is_some_and(|sample| !detail::app_browsing_supported(Resource::Gpu, sample))
            && (self.inspector.contains_focused(window, cx)
                || self
                    .search_for(Resource::Gpu)
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
                || self.rows.values().any(|row| row.is_focused(window)))
        {
            self.focus.focus(window, cx);
        }
        let page = match (tab, live) {
            (Tab::Dashboard, sample) => self
                .overview(sample, narrow, metrics, cx)
                .into_any_element(),
            (Tab::Battery, _) => {
                overview::battery(self, narrow, metrics, self.allows_motion(cx), cx)
                    .into_any_element()
            }
            (Tab::Network | Tab::Storage, _) if self.interruption.is_some() => {
                Empty.into_any_element()
            }
            (Tab::Network, sample) => {
                let feedback = (window.is_visible() && self.allows_motion(cx))
                    .then(|| self.route_feedback.at(cx.background_executor().now()))
                    .flatten();
                network::page(sample, metrics, feedback).into_any_element()
            }
            (Tab::Storage, sample) => {
                storage::page(sample, metrics, self.allows_motion(cx)).into_any_element()
            }
            (_, sample) => self
                .resource_page(
                    self.resource().expect("three resource tabs"),
                    sample,
                    detail::inspector_stacked(window),
                    metrics,
                    cx,
                )
                .into_any_element(),
        };
        let rail = div()
            .id("dashboard-navigation")
            .role(Role::Navigation)
            .aria_label("화면 이동")
            .flex_shrink_0()
            .min_h_0()
            .child(
                Sidebar::new("dashboard-sidebar")
                    .collapsible(false)
                    .w(visual::RAIL_WIDTH)
                    .bg(metrics.rail)
                    .text_color(metrics.rail_text)
                    .border_color(metrics.border)
                    .header(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .px_2()
                            .py_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size_8()
                                    .flex_shrink_0()
                                    .child(
                                        Icon::new(IconName::Activity)
                                            .size_5()
                                            .text_color(metrics.accent),
                                    ),
                            )
                            .child(div().font_weight(FontWeight::BOLD).child("Mactivity")),
                    )
                    .child(DashboardDestinations {
                        view: cx.entity().downgrade(),
                        tab,
                        settings_open: self.settings.is_open(),
                        metrics,
                    })
                    .footer(
                        div()
                            .w_full()
                            .pt_2()
                            .border_t_1()
                            .border_color(metrics.border)
                            .child(
                                rail_button("open-dashboard-settings", metrics, cx)
                                    .track_focus(&self.settings_trigger)
                                    .tab_stop(!self.settings.is_open())
                                    .selected(self.settings.is_open())
                                    .aria_expanded(self.settings.is_open())
                                    .accessibility_label("설정…")
                                    .tooltip_with_action(
                                        "설정 열기",
                                        &ShowSettings,
                                        Some("MactivityDashboard"),
                                    )
                                    .child(rail_label(
                                        metrics,
                                        IconName::Settings,
                                        "설정…",
                                        self.settings.is_open(),
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if !this.settings.is_open() {
                                            this.settings_trigger.focus(window, cx);
                                            this.open_settings(window, cx);
                                        }
                                    })),
                            ),
                    ),
            );
        let status = if self.settings.is_open() {
            None
        } else {
            match (self.interruption, self.latest.as_deref()) {
                (Some(reason @ Interruption::Stopped), _) => {
                    Some((reason.message(), None, metrics.high))
                }
                (Some(Interruption::Delayed(_)), _) | (None, Some(Err(_))) => Some((
                    Interruption::Delayed(None).message(),
                    Some("새 측정값이 도착하면 표시됩니다."),
                    metrics.caution,
                )),
                (None, None) => Some(("새 측정값을 기다리는 중", None, metrics.muted)),
                (None, Some(Ok(_))) => None,
            }
        };
        let cadence = interval_label(self.interval);
        let settings = self.settings.render(
            SettingsPresentation::new(metrics, self.interval, self.save_failed)
                .with_advanced(self.advanced)
                .with_menu(self.menu)
                .with_consent(self.consent),
            cx.listener(Self::settings_event),
        );
        let header = v_flex()
            .flex_shrink_0()
            .gap_2()
            .px_6()
            .py_3()
            .when(!metrics.compact, |d| d.px_7().pt_5())
            .bg(metrics.background)
            .border_b_1()
            .border_color(metrics.border)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .justify_between()
                    .child(title(if self.settings.is_open() {
                        "설정"
                    } else {
                        tab_name(tab)
                    }))
                    .child(
                        h_flex()
                            .id("sampling-interval")
                            .role(Role::Label)
                            .aria_label("갱신 간격")
                            .aria_value(cadence)
                            .test_support()
                            .gap_2()
                            .py_1()
                            .text_color(metrics.muted)
                            .text_sm()
                            .when(!self.settings.is_open() && live.is_some(), |cadence| {
                                cadence.child(
                                    h_flex()
                                        .id("live-measurements")
                                        .role(Role::Status)
                                        .aria_label("실시간")
                                        .test_support()
                                        .gap_1p5()
                                        .pr_2()
                                        .border_r_1()
                                        .border_color(metrics.border)
                                        .text_color(metrics.text)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(div().size_1p5().rounded_full().bg(metrics.normal))
                                        .child("실시간"),
                                )
                            })
                            .child(format!("{cadence} 간격")),
                    ),
            )
            .when_some(status, |header, (label, detail, color)| {
                header.child(
                    h_flex()
                        .id("sample-status")
                        .role(Role::Status)
                        .aria_label(label)
                        .when_some(detail, |status, detail| status.aria_description(detail))
                        .test_support()
                        .gap_2()
                        .py_1()
                        .child(div().size_1p5().flex_shrink_0().rounded_full().bg(color))
                        .child(hint(
                            metrics,
                            detail.map_or_else(
                                || label.to_owned(),
                                |detail| format!("{label} · {detail}"),
                            ),
                        )),
                )
            });
        let tab_progress = self
            .tab_entered_at
            .filter(|_| self.allows_motion(cx) && window.is_visible())
            .and_then(|start| {
                progress(
                    start,
                    cx.background_executor().now(),
                    Duration::from_millis(180),
                )
            });
        let content = v_flex()
            .gap_2()
            .px_6()
            .pt_3()
            .pb_3()
            .when(!metrics.compact, |d| d.px_7().pt_4().pb_6())
            .child(
                div()
                    .relative()
                    .child(page)
                    .when_some(tab_progress, |body, t| {
                        let remaining = (1. - t).powi(3);
                        body.top(rems(0.375 * remaining))
                            .opacity(1. - 0.20 * remaining)
                            .child(
                                canvas(
                                    |_, window, _| window.request_animation_frame(),
                                    |_, (), _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                    }),
            );
        h_flex()
            .id("dashboard-view")
            .track_focus(&self.focus)
            .key_context("MactivityDashboard")
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.open_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowDashboard, win, cx| {
                this.switch_to(Tab::Dashboard, win, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowCpu, win, cx| this.switch_to(Tab::Cpu, win, cx)))
            .on_action(cx.listener(|this, _: &ShowGpu, win, cx| this.switch_to(Tab::Gpu, win, cx)))
            .on_action(cx.listener(|this, _: &ShowRam, win, cx| this.switch_to(Tab::Ram, win, cx)))
            .on_action(
                cx.listener(|this, _: &ShowBattery, win, cx| this.switch_to(Tab::Battery, win, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowNetwork, win, cx| this.switch_to(Tab::Network, win, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowStorage, win, cx| this.switch_to(Tab::Storage, win, cx)),
            )
            .on_action(cx.listener(|this, _: &FindApp, win, cx| {
                if !this.settings.is_open()
                    && !this.history.is_open()
                    && let Some(resource) = this.resource()
                    && this.interruption.is_none()
                    && this
                        .sample()
                        .is_some_and(|sample| detail::app_browsing_supported(resource, sample))
                {
                    this.focus_app_search(resource, win, cx);
                }
            }))
            .size_full()
            .items_stretch()
            .bg(metrics.background)
            .text_color(metrics.text)
            .child(rail)
            .child(
                v_flex().flex_1().min_w_0().min_h_0().child(header).child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("dashboard-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .child(content),
                        )
                        .children(settings),
                ),
            )
    }
}

fn tab_name(tab: Tab) -> &'static str {
    match tab {
        Tab::Dashboard => "대시보드",
        Tab::Cpu => "CPU",
        Tab::Gpu => "GPU",
        Tab::Ram => "RAM",
        Tab::Battery => "배터리",
        Tab::Network => "네트워크",
        Tab::Storage => "저장 공간",
    }
}

fn tab_icon(tab: Tab) -> IconName {
    match tab {
        Tab::Dashboard => IconName::LayoutDashboard,
        Tab::Cpu => IconName::Cpu,
        Tab::Gpu => IconName::Microchip,
        Tab::Ram => IconName::MemoryStick,
        Tab::Battery => IconName::Battery,
        Tab::Network => IconName::Network,
        Tab::Storage => IconName::HardDrive,
    }
}

fn resource_tab(resource: Resource) -> Tab {
    match resource {
        Resource::Cpu => Tab::Cpu,
        Resource::Gpu => Tab::Gpu,
        Resource::Ram => Tab::Ram,
    }
}

fn resource_index(resource: Resource) -> usize {
    match resource {
        Resource::Cpu => 0,
        Resource::Gpu => 1,
        Resource::Ram => 2,
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{DashboardEvent, DashboardView};
    use crate::{
        dashboard_model::{DashboardStream, ProducerFrame},
        fixtures::{FixtureKind, FixtureStep, FixtureStream},
    };
    use gpui_kit::{
        AnyWindowHandle, AppContext, Bounds, Entity, ScrollDelta, TestAppContext, WindowBounds,
        WindowOptions, point, px, size, test::TestWindowExt,
    };
    use mactivity::{
        apps::{AppGroup, AppSnapshot, Owner, ProcessRow, Usage},
        metrics::{Method, Missing, Observation, ProcessId, Reading, Stamp, Unit, Window},
        sampling::Activity,
        system::{
            Interface, InterfaceKind, NativeSample, TransferSample, TransferScope, select_network,
        },
    };
    use std::time::{Duration, Instant};
    use std::{cell::RefCell, rc::Rc, sync::Arc};

    pub(super) fn open(
        cx: &mut TestAppContext,
    ) -> (
        AnyWindowHandle,
        Entity<DashboardView>,
        FixtureStream,
        Instant,
    ) {
        let fixture = FixtureStream::new(FixtureKind::parse("cpu40").unwrap());
        let (window, view) = cx.update(|cx| {
            gpui_kit::init(cx);
            DashboardView::bind_keys(cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1100.), px(720.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| DashboardView::new(window, cx)),
            )
            .unwrap()
        });
        (window, view, fixture, Instant::now())
    }

    pub(super) fn publish(
        cx: &mut TestAppContext,
        view: &Entity<DashboardView>,
        fixture: &mut FixtureStream,
        at: Instant,
    ) {
        let result = Arc::new(fixture.sample(Stamp { at, epoch: 1 }));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
    }

    #[gpui_kit::test]
    fn selected_app_fill_eases_while_the_new_row_value_is_already_visible(cx: &mut TestAppContext) {
        const BROWSER: &str = "app-row:/Fixture/Browser.app";
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        let fill = |cx: &mut TestAppContext, expected_value| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                assert!(
                    window
                        .find(BROWSER)
                        .label()
                        .unwrap()
                        .contains(expected_value)
                );
                window.find("selected-app-fill").bounds().size.width
                    / window.find("selected-app-bar").bounds().size.width
            })
            .unwrap()
        };
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-2", cx);
            window.click(BROWSER, cx);
        })
        .unwrap();
        let before = fill(cx, "24%");
        assert!((before - 0.24).abs() < 0.01);
        fixture.set_next(FixtureStep::RankCrossover);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        assert_eq!(fill(cx, "6%"), before);
        cx.executor().advance_clock(Duration::from_millis(90));
        let middle = fill(cx, "6%");
        assert!((0.07..before).contains(&middle), "{middle}");
        cx.executor().advance_clock(Duration::from_millis(100));
        assert!((fill(cx, "6%") - 0.06).abs() < 0.01);
    }

    fn rank_crossover_at(cx: &mut TestAppContext, width: f32, height: f32) {
        const BROWSER: &str = "app-row:/Fixture/Browser.app";
        const EDITOR: &str = "app-row:/Fixture/Editor.app";
        let (window, view, mut fixture, at) = open(cx);
        cx.simulate_window_resize(window, size(px(width), px(height)));
        let mut gpu_stream = DashboardStream::default();
        let mut publish_gpu = |cx: &mut TestAppContext, at, browser, editor| {
            let stamp = Stamp { at, epoch: 1 };
            let mut apps = mixed_gpu_apps(stamp);
            for (group, value) in apps.groups.iter_mut().zip([browser, editor]) {
                group.usage.gpu.value = Observation::Measured(value);
                group.members[0].usage.gpu.value = Observation::Measured(value);
            }
            let sample = gpu_stream
                .present(ProducerFrame::new(stamp).with_apps(Ok(apps)))
                .expect("ordered GPU fixture stamps");
            cx.update(|cx| {
                view.update(cx, |view, cx| {
                    view.update_snapshot(Arc::new(Ok(sample)), cx)
                })
            });
        };
        let resources = [
            ("cmd-2", "CPU", ["24%", "3%"], ["6%", "32%"]),
            ("cmd-3", "GPU", ["12 ms/s", "2 ms/s"], ["3 ms/s", "20 ms/s"]),
            (
                "cmd-4",
                "RAM",
                ["953.7 MB", "1.9 GB"],
                ["2.8 GB", "762.9 MB"],
            ),
        ];
        for (index, (key, title, steady, crossover)) in resources.into_iter().enumerate() {
            let now = at + Duration::from_secs(2 * index as u64);
            if title == "GPU" {
                publish_gpu(cx, now, 12., 2.);
            } else {
                fixture.set_next(FixtureStep::Steady);
                publish(cx, &view, &mut fixture, now);
            }
            let browser_first = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    assert_eq!(window.viewport_size(), size(px(width), px(height)));
                    window.press(key, cx);
                    assert_eq!(window.find("view-title").label(), Some(title));
                    let browser = window.find(BROWSER);
                    let editor = window.find(EDITOR);
                    assert!(
                        browser.label().unwrap().contains(steady[0]),
                        "{title}: Browser"
                    );
                    assert!(
                        editor.label().unwrap().contains(steady[1]),
                        "{title}: Editor"
                    );
                    let before = browser.bounds().origin.y;
                    let after = editor.bounds().origin.y;
                    assert_ne!(before, after, "{title}: separate list rows");
                    window.click(BROWSER, cx);
                    let inspector = window.find("process-inspector");
                    assert_eq!(inspector.label(), Some("Browser"));
                    assert_eq!(inspector.focused(), Some(true));
                    before < after
                })
                .unwrap();

            let next = now + Duration::from_secs(1);
            if title == "GPU" {
                publish_gpu(cx, next, 3., 20.);
            } else {
                fixture.set_next(FixtureStep::RankCrossover);
                publish(cx, &view, &mut fixture, next);
            }
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let browser = window.find(BROWSER);
                let editor = window.find(EDITOR);
                assert_eq!(
                    browser.bounds().origin.y < editor.bounds().origin.y,
                    browser_first,
                    "{title}: existing rows retain order when values cross"
                );
                assert!(
                    browser.label().unwrap().contains(crossover[0]),
                    "{title}: Browser"
                );
                assert!(
                    editor.label().unwrap().contains(crossover[1]),
                    "{title}: Editor"
                );
                assert_eq!(window.find("process-inspector").label(), Some("Browser"));
                assert_eq!(window.find("process-inspector").focused(), Some(true));
                window.press("cmd-f", cx);
                window.input("Renderer Helper", cx);
                assert!(
                    window.try_find(EDITOR).is_none(),
                    "{title}: process-name filter"
                );
                window.press("cmd-a", cx);
                window.press("backspace", cx);
                assert!(
                    window.find(EDITOR).visible(),
                    "{title}: clear restores Editor"
                );
                assert_eq!(window.find("process-inspector").label(), Some("Browser"));
                window.click(BROWSER, cx);
                window.press("escape", cx);
                assert_eq!(window.find("process-inspector").focused(), Some(false));
                assert_eq!(
                    window.find(BROWSER).focused(),
                    Some(true),
                    "{title}: same owner"
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn wide_resource_views_keep_browser_focused_and_rows_stable_on_crossover(
        cx: &mut TestAppContext,
    ) {
        rank_crossover_at(cx, 1100., 720.);
    }

    #[gpui_kit::test]
    fn narrow_resource_views_keep_browser_focused_and_rows_stable_on_crossover(
        cx: &mut TestAppContext,
    ) {
        rank_crossover_at(cx, 720., 600.);
    }

    #[gpui_kit::test]
    fn dashboard_cards_reflow_and_rings_keep_their_semantics_in_both_themes(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::component::{Theme, ThemeMode};

        let (window, view, mut fixture, at) = open(cx);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            cx.update(|cx| Theme::change(mode, None, cx));
            for (width, height) in [(1100., 720.), (720., 600.)] {
                cx.simulate_window_resize(window, size(px(width), px(height)));
                cx.update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    let [cpu, gpu, ram] = ["overview-CPU", "overview-GPU", "overview-RAM"]
                        .map(|id| window.find(id).bounds());
                    if width == 1100. {
                        assert_eq!(cpu.origin.y, gpu.origin.y);
                        assert_eq!(gpu.origin.y, ram.origin.y);
                        assert!(cpu.right() <= gpu.left() && gpu.right() <= ram.left());
                    } else {
                        assert_eq!(cpu.origin.x, gpu.origin.x);
                        assert_eq!(gpu.origin.x, ram.origin.x);
                        assert!(cpu.bottom() <= gpu.top() && gpu.bottom() <= ram.top());
                    }
                })
                .unwrap();
                let pass = match mode {
                    ThemeMode::Light => 0,
                    ThemeMode::Dark => 2,
                } + u64::from(width == 720.);
                for (index, (value, band)) in [
                    (Some(0), "정상"),
                    (Some(59), "정상"),
                    (Some(60), "주의"),
                    (Some(84), "주의"),
                    (Some(85), "높음"),
                    (Some(100), "높음"),
                    (None, "측정값 없음"),
                ]
                .into_iter()
                .enumerate()
                {
                    fixture.set_next(FixtureStep::Rings(value));
                    publish(
                        cx,
                        &view,
                        &mut fixture,
                        at + Duration::from_secs(pass * 7 + index as u64),
                    );
                    let text = value.map_or("—".into(), |v| format!("{v}%"));
                    cx.update_window(window, |_, window, cx| {
                        window.render_frame(cx);
                        for (id, resource) in [("cpu-ring", "CPU"), ("gpu-ring", "GPU")] {
                            let measured = window.find(id);
                            assert_eq!(
                                measured.label(),
                                Some(format!("{resource} {text} · {band}").as_str())
                            );
                            assert!(measured.bounds().size.width > px(0.));
                        }
                        let ram = window.find("ram-ring");
                        let suffix = if value.is_none() {
                            " · 측정값 없음"
                        } else {
                            ""
                        };
                        assert_eq!(
                            ram.label(),
                            Some(format!("RAM 용량 사용률 {text}{suffix}").as_str())
                        );
                        assert!(ram.bounds().size.width > px(0.));
                    })
                    .unwrap();
                }
            }
        }
    }

    #[gpui_kit::test]
    fn core_strip_keeps_individual_portrait_meters_in_one_row(cx: &mut TestAppContext) {
        use gpui_kit::component::{Theme, ThemeMode};

        let (window, view, _, at) = open(cx);
        let mut fixture = FixtureStream::new(FixtureKind::EighteenCores);
        publish(cx, &view, &mut fixture, at);
        for (mode, width, height) in [
            (ThemeMode::Light, 1100., 1400.),
            (ThemeMode::Light, 720., 1400.),
            (ThemeMode::Light, 1800., 1400.),
            (ThemeMode::Light, 1100., 900.),
            (ThemeMode::Light, 720., 600.),
            (ThemeMode::Dark, 1100., 900.),
            (ThemeMode::Dark, 720., 600.),
        ] {
            cx.update(|cx| Theme::change(mode, None, cx));
            cx.simulate_window_resize(window, size(px(width), px(height)));
            cx.update_window(window, |_, window, cx| {
                for key in ["cmd-1", "cmd-2"] {
                    window.press(key, cx);
                    window.render_frame(cx);
                    let first = window.find("core-meter-0").bounds();
                    let mut right = first.left();
                    for id in 0..18 {
                        let meter = window.find(format!("core-meter-{id}")).bounds();
                        assert_eq!(meter.top(), first.top(), "core {id} wrapped at {width}");
                        assert!(meter.left() >= right && meter.right() <= px(width));
                        assert!(meter.size.height > meter.size.width && meter.size.width > px(0.));
                        right = meter.right();
                    }
                    assert_eq!(window.find("core-meter-0").label(), Some("P1 · 60%"));
                    assert_eq!(window.find("core-meter-17").label(), Some("E6 · 22%"));
                }
            })
            .unwrap();
        }
        for (second, step, expected) in
            [(1, Some(100), "P1 · 100%"), (2, None, "P1 · — · 측정 불가")]
        {
            fixture.set_next(FixtureStep::Rings(step));
            publish(cx, &view, &mut fixture, at + Duration::from_secs(second));
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("core-meter-0").label(), Some(expected));
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn core_fill_retargets_from_its_visible_height_and_honors_reduced_motion(
        cx: &mut TestAppContext,
    ) {
        let (window, view, mut fixture, at) = open(cx);
        let meter = |cx: &mut TestAppContext, expected| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let track = window.find("core-meter-0");
                assert_eq!(track.label(), Some(expected));
                window.try_find("core-fill-0").map(|fill| {
                    assert_eq!(fill.bounds().bottom(), track.bounds().bottom());
                    fill.bounds().size.height / track.bounds().size.height
                })
            })
            .unwrap()
        };
        fixture.set_next(FixtureStep::Rings(Some(60)));
        publish(cx, &view, &mut fixture, at);
        let start = meter(cx, "P1 · 60%").unwrap();
        fixture.set_next(FixtureStep::Rings(Some(20)));
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        assert_eq!(
            meter(cx, "P1 · 20%"),
            Some(start),
            "fill jumped to the new reading"
        );
        cx.executor().advance_clock(Duration::from_millis(70));
        let middle = meter(cx, "P1 · 20%").unwrap();
        assert!(
            (0.2..start).contains(&middle),
            "expected an intermediate height, got {middle}"
        );
        fixture.set_next(FixtureStep::Rings(Some(50)));
        publish(cx, &view, &mut fixture, at + Duration::from_secs(2));
        assert_eq!(meter(cx, "P1 · 50%"), Some(middle), "retarget jumped");
        cx.executor().advance_clock(Duration::from_millis(250));
        assert!((meter(cx, "P1 · 50%").unwrap() - 0.5).abs() < 0.01);
        fixture.set_next(FixtureStep::Rings(None));
        publish(cx, &view, &mut fixture, at + Duration::from_secs(3));
        assert_eq!(meter(cx, "P1 · — · 측정 불가"), None);
        fixture.set_next(FixtureStep::Rings(Some(10)));
        publish(cx, &view, &mut fixture, at + Duration::from_secs(4));
        assert!((meter(cx, "P1 · 10%").unwrap() - 0.1).abs() < 0.02);
        cx.update(|cx| cx.set_reduce_motion(true));
        fixture.set_next(FixtureStep::Rings(Some(60)));
        publish(cx, &view, &mut fixture, at + Duration::from_secs(5));
        assert!((meter(cx, "P1 · 60%").unwrap() - 0.6).abs() < 0.01);

        cx.update(|cx| cx.set_reduce_motion(false));
        cx.update_window(window, |_, window, cx| {
            window.press("cmd-,", cx);
            window.click("interval-100", cx);
            window.press("escape", cx);
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(250));
        fixture.set_next(FixtureStep::Rings(Some(20)));
        publish(cx, &view, &mut fixture, at + Duration::from_millis(5_100));
        let fast = meter(cx, "P1 · 20%").unwrap();
        assert!(
            (fast - 0.2).abs() < 0.01,
            "at 10 Hz the first frame should match the reading, got {fast}"
        );
    }

    #[gpui_kit::test]
    fn dashboard_shows_supply_direction_even_with_motion_disabled(cx: &mut TestAppContext) {
        let (window, view, mut fixture, at) = open(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        publish(cx, &view, &mut fixture, at);
        let direction = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let direction = window.find("power-overview-direction");
                assert!(direction.visible());
                direction.label().unwrap().to_owned()
            })
            .unwrap()
        };
        assert!(direction(cx).contains("어댑터 → Mac · 어댑터 → 배터리"));
        cx.update(|cx| view.update(cx, |view, cx| view.clear_snapshot(cx)));
        assert!(direction(cx).contains("공급 방향 확인 중"));
    }

    #[gpui_kit::test]
    fn reset_clears_old_telemetry_and_retains_the_destination_selection_and_focus(
        cx: &mut TestAppContext,
    ) {
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("overview-CPU", cx);
            window.click("app-row:/Fixture/Browser.app", cx);
            assert_eq!(window.find("process-inspector").focused(), Some(true));
        })
        .unwrap();
        cx.update(|cx| view.update(cx, |view, cx| view.clear_snapshot(cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("view-title").label(), Some("CPU"));
            assert!(window.try_find("sample-status").is_some());
            assert!(window.try_find("app-row:/Fixture/Browser.app").is_none());
        })
        .unwrap();
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("sample-status").is_none());
            assert_eq!(window.find("process-inspector").label(), Some("Browser"));
            assert_eq!(window.find("process-inspector").focused(), Some(true));
            window.press("escape", cx);
            assert_eq!(
                window.find("app-row:/Fixture/Browser.app").focused(),
                Some(true)
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn keyboard_visits_all_destinations_and_preserves_the_sample(cx: &mut TestAppContext) {
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("view-title").label(), Some("대시보드"));
            assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
            for (key, title) in [
                ("cmd-2", "CPU"),
                ("cmd-3", "GPU"),
                ("cmd-4", "RAM"),
                ("cmd-5", "배터리"),
                ("cmd-6", "네트워크"),
                ("cmd-7", "저장 공간"),
                ("cmd-1", "대시보드"),
            ] {
                window.press(key, cx);
                assert_eq!(window.find("view-title").label(), Some(title));
            }
            assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn rail_tab_order_and_settings_preserve_local_focus(cx: &mut TestAppContext) {
        let (window, _, _, _) = open(cx);
        cx.simulate_window_resize(window, size(px(720.), px(600.)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
            assert_eq!(window.find("nav-대시보드").focused(), Some(true));
            window.press("tab", cx);
            assert_eq!(window.find("nav-CPU").focused(), Some(true));
            window.press("enter", cx);
            assert_eq!(window.find("view-title").label(), Some("CPU"));
            assert_eq!(window.find("nav-CPU").label(), Some("CPU · 현재 화면"));
            assert_eq!(window.find("nav-CPU").focused(), Some(true));
            window.press("tab", cx);
            assert_eq!(window.find("nav-GPU").focused(), Some(true));

            let settings = window.find("open-dashboard-settings");
            assert_eq!(settings.label(), Some("설정…"));
            assert!(settings.visible());
            assert!(settings.bounds().bottom() <= window.viewport_size().height);
            window.click("open-dashboard-settings", cx);
            assert_eq!(window.find("view-title").label(), Some("설정"));
            assert!(window.find("interval-settings").visible());
            window.press("escape", cx);
            assert_eq!(window.find("view-title").label(), Some("CPU"));
            assert_eq!(window.find("open-dashboard-settings").focused(), Some(true));
            window.press("enter", cx);
            assert!(window.find("interval-settings").visible());
            window.press("escape", cx);
            window.press("cmd-,", cx);
            assert!(window.find("interval-settings").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn dashboard_entry_settles_and_does_not_replay_after_hiding(cx: &mut TestAppContext) {
        use gpui_kit::WindowVisibility;

        let (window, view, _, _) = open(cx);
        cx.update(|cx| cx.set_reduce_motion(false));
        let entering = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.press("cmd-2", cx);
                window.press("cmd-1", cx);
                window.find("overview-CPU").bounds().top()
            })
            .unwrap();
        cx.executor().advance_clock(Duration::from_millis(200));
        let settled = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("overview-CPU").bounds().top()
            })
            .unwrap();
        assert!(
            entering > settled,
            "entry should move toward its resting position"
        );

        cx.update(|cx| cx.set_reduce_motion(true));
        cx.update_window(window, |_, window, cx| {
            window.press("cmd-2", cx);
            window.press("cmd-1", cx);
            assert_eq!(window.find("overview-CPU").bounds().top(), settled);
        })
        .unwrap();

        cx.update(|cx| cx.set_reduce_motion(false));
        cx.update_window(window, |_, window, cx| window.press("cmd-2", cx))
            .unwrap();
        assert!(cx.update(|cx| view.read(cx).tab_entered_at.is_some()));
        cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
        cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
        assert!(cx.update(|cx| view.read(cx).tab_entered_at.is_none()));
    }

    #[gpui_kit::test]
    fn measurement_status_describes_waiting_delay_and_recovery(cx: &mut TestAppContext) {
        use crate::live::Interruption;

        let (window, view, mut fixture, at) = open(cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("sample-status").label(),
                Some("새 측정값을 기다리는 중")
            );
            assert!(window.try_find("live-measurements").is_none());
        })
        .unwrap();
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("cpu-ring").label().unwrap().contains("40%"));
            assert_eq!(window.find("live-measurements").label(), Some("실시간"));
        })
        .unwrap();
        for (transition, label, detail) in [
            (None, "새 측정값을 기다리는 중", None),
            (
                Some(Interruption::Delayed(None)),
                "갱신 지연",
                Some("새 측정값이 도착하면 표시됩니다."),
            ),
            (
                Some(Interruption::Stopped),
                "수집 중단 · Mactivity를 종료한 뒤 다시 여세요.",
                None,
            ),
        ] {
            cx.update(|cx| view.update(cx, |view, cx| view.clear_live(transition, cx)));
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let status = window.find("sample-status");
                assert_eq!(status.label(), Some(label));
                assert_eq!(status.description(), detail);
                assert!(window.try_find("live-measurements").is_none());
                assert!(status.bounds().bottom() <= window.find("overview-CPU").bounds().top());
                assert!(!window.find("cpu-ring").label().unwrap().contains("40%"));
            })
            .unwrap();
        }
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("sample-status").is_none());
            assert_eq!(window.find("live-measurements").label(), Some("실시간"));
            assert!(window.find("cpu-ring").label().unwrap().contains("42%"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn keyboard_inspects_app_keeps_selection_on_publication_and_returns_focus(
        cx: &mut TestAppContext,
    ) {
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-2", cx);
            window.press("cmd-f", cx);
            window.input("102", cx);
            window.press("enter", cx);
        })
        .unwrap();
        // InputEvent::PressEnter is delivered after the input dispatch update.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("enter", cx);
            assert_eq!(window.find("process-inspector").focused(), Some(true));
            assert!(
                window
                    .find("process-inspector")
                    .label()
                    .unwrap()
                    .contains("Browser")
            );
            assert_eq!(
                window.find("process-102-1").label(),
                Some("Renderer Helper · PID 102")
            );
        })
        .unwrap();
        fixture.set_next(FixtureStep::RankCrossover);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("process-inspector").focused(), Some(true));
            window.press("escape", cx);
            assert_eq!(window.find("process-inspector").focused(), Some(false));
            assert_eq!(
                window.find("app-row:/Fixture/Browser.app").focused(),
                Some(true)
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn wide_dashboard_shows_the_entire_power_diagram_without_scrolling(cx: &mut TestAppContext) {
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let power = window.find("overview-power").bounds();
            assert!(
                power.size.height >= px(120.),
                "flow must contain the visible diagram"
            );
            assert!(
                power.origin.y + power.size.height <= window.viewport_size().height,
                "power flows beyond the viewport: {power:?}"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn search_shortcut_cannot_steal_navigation_while_waiting_for_a_sample(cx: &mut TestAppContext) {
        let (window, _, _, _) = open(cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-2", cx);
            assert_eq!(window.find("view-title").label(), Some("CPU"));
            assert!(window.find("sample-status").visible());
            window.press("cmd-f", cx);
            window.press("cmd-3", cx);
            assert_eq!(window.find("view-title").label(), Some("GPU"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn search_stays_local_to_its_resource_and_sensor_switch_emits_only_on_change(
        cx: &mut TestAppContext,
    ) {
        use mactivity::{power::SensorAccess, system::SensorScope};
        let (window, view, mut fixture, at) = open(cx);
        let stamp = Stamp { at, epoch: 1 };
        let mut native = fixture_native(&mut fixture, stamp);
        for reading in &mut native.system.sensors {
            if matches!(reading.scope, SensorScope::Cpu | SensorScope::Gpu(_)) {
                reading.value = Observation::Missing(Missing::Disabled);
            }
        }
        let base = FixtureStream::new(FixtureKind::Cpu40)
            .sample(stamp)
            .unwrap();
        let mut power = base.power().unwrap().raw().clone();
        power.sensors = SensorAccess::Off;
        power.consumption.value = Observation::Missing(Missing::Unsupported);
        power.input.value = Observation::Missing(Missing::Disabled);
        let native = ProducerFrame::new(stamp)
            .with_system(Observation::Measured(native))
            .with_power(power)
            .with_apps(Ok(mixed_gpu_apps(stamp)));
        let sample = Arc::new(DashboardStream::default().present(native));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        let _subscription =
            cx.update(|cx| cx.subscribe(&view, move |_, event, _| sink.borrow_mut().push(*event)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-2", cx);
            window.press("cmd-f", cx);
            window.input("102", cx);
            assert!(window.try_find("app-row:/Fixture/Editor.app").is_none());
            window.press("cmd-4", cx);
            assert!(window.find("app-row:/Fixture/Editor.app").visible());
            window.press("cmd-2", cx);
            assert!(window.try_find("app-row:/Fixture/Editor.app").is_none());
            assert!(window.try_find("advanced-sensors").is_none());
            assert!(window.find("enable-temperature").visible());
            window.press("cmd-5", cx);
            window.click("open-sensor-settings", cx);
            assert_eq!(window.find("advanced-sensors").checked(), Some(false));
            assert_eq!(
                window.find("advanced-sensors-reset").label(),
                Some("앱을 종료하면 꺼집니다.")
            );
            assert_eq!(
                window.find("advanced-sensors").label(),
                Some("온도·전력 추가 측정")
            );
            for _ in 0..4 {
                window.press("tab", cx);
            }
            assert_eq!(window.find("advanced-sensors").focused(), Some(true));
            window.press("escape", cx);
            assert!(window.try_find("advanced-sensors").is_none());
            window.press("cmd-3", cx);
            window.click("enable-temperature", cx);
            assert!(window.try_find("enable-temperature").is_none());
            assert_eq!(
                window.find("temperature-status").label(),
                Some("온도 측정 중")
            );
            window.press("cmd-2", cx);
            assert!(window.try_find("enable-temperature").is_none());
            assert_eq!(
                window.find("temperature-status").label(),
                Some("온도 측정 중")
            );
            window.press("cmd-,", cx);
            assert_eq!(window.find("advanced-sensors").checked(), Some(true));
            window.press("escape", cx);
        })
        .unwrap();
        let stamp = Stamp {
            at: at + Duration::from_secs(1),
            ..stamp
        };
        let mut native = fixture_native(&mut fixture, stamp);
        for reading in &mut native.system.sensors {
            match reading.scope {
                SensorScope::Cpu => {
                    reading.source = "AppleSMC:CPU thermal zones (max)".into();
                    reading.value = Observation::Measured(72.);
                }
                SensorScope::Gpu(_) => {
                    reading.source = "AppleSMC:GPU thermal zones (max)".into();
                    reading.value = Observation::Measured(61.);
                }
                _ => {}
            }
        }
        let frame = ProducerFrame::new(stamp).with_system(Observation::Measured(native));
        let sample = Arc::new(DashboardStream::default().present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            for (key, value) in [("cmd-2", "72 °C"), ("cmd-3", "61 °C")] {
                window.press(key, cx);
                let temperature = window.find("temperature-reading");
                assert_eq!(temperature.label(), Some("센서 최고 온도"));
                assert_eq!(temperature.value(), Some(value));
                assert!(window.try_find("temperature-status").is_none());
            }
        })
        .unwrap();
        cx.update(|cx| {
            view.update(cx, |view, cx| {
                view.report_activity(Activity::Inactive, cx);
                view.report_activity(Activity::Inactive, cx);
                view.report_activity(Activity::Foreground, cx);
            })
        });
        assert_eq!(
            events
                .borrow()
                .iter()
                .filter(|event| !matches!(event, DashboardEvent::SettingsOpened))
                .copied()
                .collect::<Vec<_>>(),
            &[
                DashboardEvent::AdvancedSensors(true),
                DashboardEvent::ActivityChanged(Activity::Inactive),
                DashboardEvent::ActivityChanged(Activity::Foreground),
            ]
        );
    }

    #[gpui_kit::test]
    fn denied_then_reused_process_keeps_its_old_identity_visible(cx: &mut TestAppContext) {
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("overview-CPU", cx);
            window.click("app-row:/Fixture/Browser.app", cx);
            window.click("process-102-1", cx);
            assert!(
                window
                    .find("selected-process")
                    .label()
                    .unwrap()
                    .contains("4%")
            );
        })
        .unwrap();
        fixture.set_next(FixtureStep::DeniedHelper);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find("selected-process")
                    .label()
                    .unwrap()
                    .contains("권한 없음")
            );
            assert!(
                window
                    .find("app-row:/Fixture/Browser.app")
                    .label()
                    .unwrap()
                    .contains("20%")
            );
        })
        .unwrap();
        fixture.set_next(FixtureStep::ExitAndReuse);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(2));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("selected-process").label(),
                Some("PID 102 · 종료됨")
            );
            assert!(window.find("selected-process").visible());
            assert!(window.try_find("process-102-1").is_none());
            // New identities append below the stable visible rows; reveal the
            // end of the owning page and then its bounded process list.
            let slide = ScrollDelta::Pixels(point(px(0.), px(-1000.)));
            window.scroll("view-title", slide, cx);
            window.scroll("process-101-1", slide, cx);
            assert!(window.find("process-102-2").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn all_three_rings_expose_the_measured_text_and_band(cx: &mut TestAppContext) {
        let (window, view, mut fixture, at) = open(cx);
        for (t, (value, band)) in [
            (Some(0), "정상"),
            (Some(59), "정상"),
            (Some(60), "주의"),
            (Some(84), "주의"),
            (Some(85), "높음"),
            (Some(100), "높음"),
            (None, "측정값 없음"),
        ]
        .into_iter()
        .enumerate()
        {
            fixture.set_next(FixtureStep::Rings(value));
            publish(cx, &view, &mut fixture, at + Duration::from_secs(t as u64));
            let text = value.map_or("—".into(), |value| format!("{value}%"));
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                for (id, name) in [("cpu-ring", "CPU"), ("gpu-ring", "GPU")] {
                    assert_eq!(
                        window.find(id).label(),
                        Some(format!("{name} {text} · {band}").as_str())
                    );
                }
                let suffix = if value.is_none() {
                    " · 측정값 없음"
                } else {
                    ""
                };
                assert_eq!(
                    window.find("ram-ring").label(),
                    Some(format!("RAM 용량 사용률 {text}{suffix}").as_str())
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn power_flow_distinguishes_independent_consumption_missing_and_real_zero(
        cx: &mut TestAppContext,
    ) {
        let (window, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        let label = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find("power-flow").label().unwrap().to_owned()
            })
            .unwrap()
        };
        let charging = label(cx);
        assert!(
            charging.contains("29 W") && charging.contains("52 W") && charging.contains("17 W")
        );
        assert!(charging.contains("어댑터 → 배터리"));
        fixture.set_next(FixtureStep::MissingConsumption);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        let missing = label(cx);
        assert!(
            missing.contains("Mac 소비전력 —")
                && !missing.contains("35 W")
                && !missing.contains("100 W")
        );
        let stamp = Stamp {
            at: at + Duration::from_secs(2),
            epoch: 1,
        };
        let zero_frame = fixture.sample(stamp).unwrap();
        let mut zero_power = zero_frame.power().unwrap().raw().clone();
        zero_power.consumption.value = mactivity::metrics::Observation::Measured(0.);
        let mut stream = crate::dashboard_model::DashboardStream::default();
        let result = Arc::new(
            stream
                .present(crate::dashboard_model::ProducerFrame::new(stamp).with_power(zero_power)),
        );
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
        assert!(label(cx).contains("Mac 소비전력 0 W"));
        let result = Arc::new(
            stream.present(crate::dashboard_model::ProducerFrame::new(Stamp {
                at: at + Duration::from_secs(3),
                epoch: 2,
            })),
        );
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
        assert!(label(cx).contains("전원 —"));
    }

    #[gpui_kit::test]
    fn navigation_overview_cards_open_the_corresponding_resource_and_preserve_selection(
        cx: &mut TestAppContext,
    ) {
        let (window, view, mut fixture, at) = open(cx);
        cx.simulate_window_resize(window, size(px(1100.), px(900.)));
        publish(cx, &view, &mut fixture, at);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            for resource in ["CPU", "GPU", "RAM"] {
                let card = format!("overview-{resource}");
                window.click(card.clone(), cx);
                assert_eq!(window.find("view-title").label(), Some(resource));
                if resource == "GPU" {
                    assert!(window.find("gpu-device-usage").visible());
                    assert!(window.try_find("app-search").is_none());
                    assert!(window.try_find("process-inspector").is_none());
                    window.press("cmd-1", cx);
                    continue;
                }
                window.click("app-row:/Fixture/Browser.app", cx);
                assert_eq!(window.find("process-inspector").focused(), Some(true));
                window.press("cmd-1", cx);
                window.click(card, cx);
                assert_eq!(window.find("process-inspector").label(), Some("Browser"));
                let process = window.within("process-inspector").find("process-101-1");
                assert_eq!(
                    process.label().filter(|_| process.visible()),
                    Some("fixture-process-101 · PID 101")
                );
                window.press("cmd-1", cx);
            }
        })
        .unwrap();

        let stamp = Stamp {
            at: at + Duration::from_secs(1),
            epoch: 1,
        };
        let native = fixture_native(&mut fixture, stamp);
        let frame = ProducerFrame::new(stamp)
            .with_system(Observation::Measured(native))
            .with_apps(Ok(mixed_gpu_apps(stamp)));
        let sample = Arc::new(DashboardStream::default().present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(sample, cx)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("overview-GPU", cx);
            assert_eq!(window.find("view-title").label(), Some("GPU"));
            window.click("app-row:/Fixture/Browser.app", cx);
            assert_eq!(window.find("process-inspector").focused(), Some(true));
            window.click("process-102-1", cx);
            window.press("cmd-1", cx);
            window.click("overview-GPU", cx);
            assert_eq!(window.find("process-inspector").label(), Some("Browser"));
            assert_eq!(
                window.find("selected-process").label(),
                Some("Renderer Helper · PID 102 · 12 ms/s")
            );
            assert!(window.find("app-resource-trend").visible());
        })
        .unwrap();
    }

    fn fixture_reading<T, S>(
        scope: S,
        stamp: Stamp,
        measurement: (Unit, Observation<T>),
    ) -> Reading<T, S> {
        Reading {
            source: "fixture:detail".into(),
            method: Method::Observed,
            unit: measurement.0,
            scope,
            window: Window::Point(stamp),
            value: measurement.1,
        }
    }

    fn fixture_usage<S: Clone>(scope: S, stamp: Stamp, io: [Observation<f64>; 2]) -> Usage<S> {
        Usage {
            cpu: fixture_reading(
                scope.clone(),
                stamp,
                (Unit::Percent, Observation::Measured(24.)),
            ),
            footprint: fixture_reading(
                scope.clone(),
                stamp,
                (Unit::Bytes, Observation::Measured(1_000_000_000)),
            ),
            gpu: fixture_reading(
                scope.clone(),
                stamp,
                (
                    Unit::MillisecondsPerSecond,
                    Observation::Missing(mactivity::apps::APP_GPU),
                ),
            ),
            received: fixture_reading(
                scope.clone(),
                stamp,
                (
                    Unit::BytesPerSecond,
                    Observation::Missing(mactivity::apps::APP_NETWORK),
                ),
            ),
            sent: fixture_reading(
                scope.clone(),
                stamp,
                (
                    Unit::BytesPerSecond,
                    Observation::Missing(mactivity::apps::APP_NETWORK),
                ),
            ),
            read: fixture_reading(scope.clone(), stamp, (Unit::BytesPerSecond, io[0])),
            written: fixture_reading(scope, stamp, (Unit::BytesPerSecond, io[1])),
        }
    }

    fn fixture_app(identity: (&str, i32), stamp: Stamp, io: [Observation<f64>; 2]) -> AppGroup {
        let (path, pid) = identity;
        let owner = Owner::App(path.into());
        let id = ProcessId {
            pid,
            start_unix_micros: 1,
        };
        AppGroup {
            usage: fixture_usage(owner.clone(), stamp, io),
            owner,
            members: vec![ProcessRow {
                id,
                basename: format!("Detail process {pid}"),
                path_error: None,
                usage: fixture_usage(id, stamp, io),
            }],
        }
    }

    fn fixture_apps(stamp: Stamp, groups: Vec<AppGroup>) -> AppSnapshot {
        AppSnapshot {
            stamp,
            logical_cpus: Ok(4),
            groups,
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            unreadable_pids: Vec::new(),
        }
    }

    pub(super) fn mixed_gpu_apps(stamp: Stamp) -> AppSnapshot {
        let idle_io = [Observation::Measured(0.); 2];
        let mut browser = fixture_app(("/Fixture/Browser.app", 102), stamp, idle_io);
        browser.usage.gpu.value = Observation::Measured(12.);
        browser.members[0].basename = "Renderer Helper".into();
        browser.members[0].usage.gpu.value = Observation::Measured(12.);
        let mut zero = fixture_app(("/Fixture/기타.app", 301), stamp, idle_io);
        zero.usage.gpu.value = Observation::Measured(0.);
        zero.members[0].usage.gpu.value = Observation::Measured(0.);
        fixture_apps(
            stamp,
            vec![
                browser,
                fixture_app(("/Fixture/Editor.app", 201), stamp, idle_io),
                zero,
            ],
        )
    }

    #[gpui_kit::test]
    fn mixed_gpu_apps_keep_measured_search_selection_and_trend(cx: &mut TestAppContext) {
        const BROWSER: &str = "app-row:/Fixture/Browser.app";
        const EDITOR: &str = "app-row:/Fixture/Editor.app";
        let (handle, view, mut fixture, at) = open(cx);
        cx.simulate_window_resize(handle, size(px(1100.), px(1100.)));
        let publish_apps = |cx: &mut TestAppContext, second, apps: fn(Stamp) -> AppSnapshot| {
            let stamp = Stamp {
                at: at + Duration::from_secs(second),
                epoch: 1,
            };
            let sample = DashboardStream::default()
                .present(ProducerFrame::new(stamp).with_apps(Ok(apps(stamp))));
            cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(Arc::new(sample), cx)));
        };
        publish_apps(cx, 0, mixed_gpu_apps);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-3", cx);
            let mut metric = |row| window.within(row).find("app-metric");
            assert_eq!(metric(BROWSER).label(), Some("12 ms/s"));
            assert_eq!(metric(EDITOR).label(), Some("— · 미지원"));
            assert_eq!(metric("app-row:/Fixture/기타.app").label(), Some("0 ms/s"));
            assert_eq!(
                window
                    .within("app-row:/Fixture/기타.app")
                    .find("app-name")
                    .label(),
                Some("기타 (1)")
            );
            window.press("cmd-f", cx);
            window.input("102", cx);
            assert!(window.try_find(EDITOR).is_none());
            window.click(BROWSER, cx);
            assert!(window.find("app-resource-trend").visible());
            assert_eq!(window.find("process-inspector").focused(), Some(true));
        })
        .unwrap();
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("gpu-device-usage").value(), Some("25%"));
            assert!(window.try_find("sample-status").is_none());
            assert!(window.try_find("app-search").is_none());
            assert!(window.try_find("process-inspector").is_none());
            window.press("cmd-f", cx);
            window.press("cmd-4", cx);
            assert_eq!(window.find("view-title").label(), Some("RAM"));
        })
        .unwrap();
        publish_apps(cx, 2, |stamp| fixture_apps(stamp, Vec::new()));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-3", cx);
            assert!(window.find("app-search").visible());
            assert!(window.try_find(BROWSER).is_none());
        })
        .unwrap();
        publish_apps(cx, 3, mixed_gpu_apps);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("process-inspector").label(), Some("Browser"));
            assert!(window.find("app-resource-trend").visible());
            assert!(
                window.try_find(EDITOR).is_none(),
                "GPU query should survive"
            );
        })
        .unwrap();
    }

    fn fixture_native(fixture: &mut FixtureStream, stamp: Stamp) -> NativeSample {
        let base = fixture.sample(stamp).unwrap();
        let Observation::Measured(native) = base.system() else {
            panic!("cpu40 must provide native fixture data");
        };
        NativeSample {
            system: native.system.clone(),
            volumes: mactivity::system::select_volumes(&native.volumes.detail),
            network: select_network(&[]),
            transfers: Vec::new(),
            started: stamp,
            finished: stamp,
            sensor_attempts: Vec::new(),
            queries: Vec::new(),
        }
    }

    fn fixture_transfer(
        scope: TransferScope,
        stamp: Stamp,
        io: [Observation<f64>; 2],
    ) -> TransferSample {
        TransferSample {
            incoming: fixture_reading(scope.clone(), stamp, (Unit::BytesPerSecond, io[0])),
            outgoing: fixture_reading(scope, stamp, (Unit::BytesPerSecond, io[1])),
            cumulative: [
                Observation::Measured(20_000_000),
                Observation::Measured(10_000_000),
            ],
        }
    }

    #[gpui_kit::test]
    fn disk_compares_read_and_write_in_aligned_columns_and_preserves_owner_selection(
        cx: &mut TestAppContext,
    ) {
        use Observation::{Measured, Missing as Unmeasured};
        const A: &str = "storage-app:/Fixture/Browser.app";
        const B: &str = "storage-app:/Fixture/Editor.app";
        let (handle, view, mut fixture, at) = open(cx);
        cx.simulate_window_resize(handle, size(px(1100.), px(900.)));
        let mut stream = DashboardStream::default();
        for (second, browser, editor) in [
            (
                0,
                [Measured(4_000_000.), Measured(1_000_000.)],
                [Measured(2_000_000.), Measured(3_000_000.)],
            ),
            (
                1,
                [Measured(2_000_000.), Measured(3_000_000.)],
                [Measured(4_000_000.), Measured(1_000_000.)],
            ),
            (
                2,
                [Unmeasured(Missing::PermissionDenied), Measured(3_000_000.)],
                [Measured(4_000_000.), Measured(1_000_000.)],
            ),
        ] {
            let stamp = Stamp {
                at: at + Duration::from_secs(second),
                epoch: 1,
            };
            let mut native = fixture_native(&mut fixture, stamp);
            native.transfers.push(fixture_transfer(
                TransferScope::PhysicalDevice(7),
                stamp,
                [Measured(5_000_000.), Unmeasured(Missing::Unavailable)],
            ));
            let apps = fixture_apps(
                stamp,
                vec![
                    fixture_app(("/Fixture/Browser.app", 101), stamp, browser),
                    fixture_app(("/Fixture/Editor.app", 201), stamp, editor),
                ],
            );
            let frame = ProducerFrame::new(stamp)
                .with_system(Measured(native))
                .with_apps(Ok(apps));
            let result = Arc::new(stream.present(frame));
            cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                if second == 0 {
                    window.press("cmd-7", cx);
                }
                assert_eq!(window.find("physical-read-7").value(), Some("5.00 MB/s"));
                if second == 0 {
                    window.scroll(
                        "view-title",
                        ScrollDelta::Pixels(point(px(0.), px(-1200.))),
                        cx,
                    );
                }
                let [a_read, a_write, b_read, b_write] =
                    [(A, "read"), (A, "write"), (B, "read"), (B, "write")].map(
                        |(owner, direction)| {
                            window.within(owner).find(format!("logical-{direction}"))
                        },
                    );
                assert_eq!(
                    a_write.value(),
                    Some(if second == 0 {
                        "1.00 MB/s"
                    } else {
                        "3.00 MB/s"
                    })
                );
                assert_eq!(
                    b_write.value(),
                    Some(if second == 0 {
                        "3.00 MB/s"
                    } else {
                        "1.00 MB/s"
                    })
                );
                for (direction, cells) in [
                    ("read", [&a_read, &b_read]),
                    ("write", [&a_write, &b_write]),
                ] {
                    let header = window.find(format!("logical-{direction}-header")).bounds();
                    for cell in cells {
                        assert_eq!(cell.bounds().left(), header.left());
                        assert_eq!(cell.bounds().right(), header.right());
                    }
                }
                if second == 0 {
                    assert_eq!(a_read.value(), Some("4.00 MB/s"));
                    assert_eq!(b_read.value(), Some("2.00 MB/s"));
                    window.click(A, cx);
                } else {
                    assert_eq!(b_read.value(), Some("4.00 MB/s"));
                    if second == 1 {
                        assert_eq!(a_read.value(), Some("2.00 MB/s"));
                    } else {
                        assert_eq!(a_read.value(), Some("— · 권한 없음"));
                    }
                }
                assert_eq!(window.find(A).selected(), Some(true));
                assert_eq!(
                    window.find("storage-process-inspector").label(),
                    Some("Browser")
                );
                let inspector = window.within("storage-process-inspector");
                let browser_process = inspector.find("storage-process-101-1");
                assert_eq!(
                    browser_process.label(),
                    Some("Detail process 101 · PID 101")
                );
                let processes = inspector.find_all_by_role(gpui_kit::Role::ListItem);
                let identities: Vec<_> = processes.iter().map(|process| process.path()).collect();
                assert_eq!(
                    identities,
                    [browser_process.path()],
                    "the Browser Inspector must not show the Editor process"
                );
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn layouts_keep_search_and_inspector_reachable_with_long_owner_names(cx: &mut TestAppContext) {
        use gpui_kit::component::{Theme, ThemeMode};
        const NAME: &str =
            "BrowserWithAVeryLongNameWhichMustNotCrowdOutTheMeasuredCPUNumberEvenAtMinimumWidth";
        let path = format!("/Fixture/{NAME}.app");
        let row = format!("app-row:{path}");
        let (handle, view, _, at) = open(cx);
        let stamp = Stamp { at, epoch: 1 };
        let groups = vec![fixture_app(
            (&path, 101),
            stamp,
            [Observation::Measured(0.); 2],
        )];
        let result = Arc::new(
            DashboardStream::default()
                .present(ProducerFrame::new(stamp).with_apps(Ok(fixture_apps(stamp, groups)))),
        );
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
        for theme in [ThemeMode::Light, ThemeMode::Dark] {
            cx.update(|cx| Theme::change(theme, None, cx));
            for (width, height) in [(1100., 900.), (720., 600.)] {
                cx.simulate_window_resize(handle, size(px(width), px(height)));
                cx.update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    window.press("cmd-2", cx);
                    window.press("cmd-f", cx);
                    let search = window.find("app-search");
                    assert_eq!(search.focused(), Some(true));
                    let inspector = window.find("process-inspector");
                    if width == 1100. {
                        assert!(search.bounds().right() <= inspector.bounds().left());
                    } else {
                        assert!(
                            window.find(row.clone()).bounds().bottom() <= inspector.bounds().top()
                        );
                    }
                    let app = window.within(row.clone());
                    let name = app.find("app-name");
                    let metric = app.find("app-metric");
                    assert_eq!(name.label(), Some(NAME));
                    assert_eq!(metric.label(), Some("24%"));
                    assert!(
                        metric.visible() && name.bounds().right() <= metric.bounds().left(),
                        "at width {width}: name {:?}, metric {:?}, metric visible = {}",
                        name.bounds(),
                        metric.bounds(),
                        metric.visible()
                    );
                    assert!(metric.bounds().right() <= px(width));
                    window.click(row.clone(), cx);
                    assert_eq!(window.find("process-inspector").focused(), Some(true));
                    window.press("escape", cx);
                    assert_eq!(window.find(row.clone()).focused(), Some(true));
                })
                .unwrap();
            }
        }
    }

    #[gpui_kit::test]
    fn details_battery_separates_input_consumption_and_flow_through_transitions(
        cx: &mut TestAppContext,
    ) {
        let (handle, view, _, at) = open(cx);
        let mut fixture = FixtureStream::new(FixtureKind::PowerTransitions);
        for (second, expected) in [
            (0, ["52.0 W", "29.0 W", "17.0 W"]),
            (1, ["— · 측정 불가", "12.0 W", "-12.0 W"]),
            (2, ["— · 측정 불가", "— · 미지원", "— · 측정 불가"]),
        ] {
            publish(cx, &view, &mut fixture, at + Duration::from_secs(second));
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.press("cmd-5", cx);
                for ((channel, label), reading) in [
                    ("battery-dc-input", "어댑터 DC 입력"),
                    ("battery-consumption", "Mac 소비전력"),
                    ("battery-flow", "배터리 충·방전"),
                ]
                .into_iter()
                .zip(expected)
                {
                    let target = window.find(channel);
                    assert_eq!(target.label(), Some(label));
                    assert_eq!(target.value(), Some(reading));
                }
                if second == 1 {
                    assert!(
                        window
                            .find("power-flow")
                            .label()
                            .unwrap()
                            .contains("배터리 → Mac")
                    );
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn details_network_keeps_zero_and_denied_distinct_without_adding_vpn_rates(
        cx: &mut TestAppContext,
    ) {
        use Observation::Measured;
        let (handle, view, mut fixture, at) = open(cx);
        let stamp = Stamp { at, epoch: 1 };
        let mut native = fixture_native(&mut fixture, stamp);
        native.network = select_network(&[
            Interface {
                id: "fixture-en0".into(),
                kind: InterfaceKind::Physical,
                active: true,
                default_route: false,
                underlying: None,
            },
            Interface {
                id: "fixture-utun0".into(),
                kind: InterfaceKind::Tunnel,
                active: true,
                default_route: true,
                underlying: Some("fixture-en0".into()),
            },
        ]);
        for (name, rates) in [
            (
                "fixture-en0",
                [
                    Measured(0.),
                    Observation::Missing(Missing::PermissionDenied),
                ],
            ),
            (
                "fixture-utun0",
                [Measured(9_000_000.), Measured(7_000_000.)],
            ),
        ] {
            native.transfers.push(fixture_transfer(
                TransferScope::Interface(name.into()),
                stamp,
                rates,
            ));
        }
        let result = Arc::new(
            DashboardStream::default()
                .present(ProducerFrame::new(stamp).with_system(Measured(native))),
        );
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-6", cx);
            assert_eq!(
                window.find("network-default-interface").value(),
                Some("fixture-en0")
            );
            for (scope, receive, send) in [
                ("transfer-fixture-en0", "0.00 MB/s", "— · 권한 없음"),
                ("transfer-fixture-utun0", "9.00 MB/s", "7.00 MB/s"),
            ] {
                let interface = window.within(scope);
                for (id, label, expected) in [
                    ("network-receive", "다운로드", receive),
                    ("network-send", "업로드", send),
                ] {
                    let rate = interface.find(id);
                    assert_eq!(rate.label(), Some(label));
                    assert_eq!(rate.value(), Some(expected));
                }
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn changed_network_route_highlights_the_new_name_without_borrowing_its_chart_history(
        cx: &mut TestAppContext,
    ) {
        let (handle, view, mut fixture, at) = open(cx);
        publish(cx, &view, &mut fixture, at);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(1));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-6", cx);
            assert_eq!(
                window.find("network-default-interface").value(),
                Some("fixture-en0")
            );
            assert!(window.try_find("network-route-highlight").is_none());
        })
        .unwrap();

        fixture.set_next(FixtureStep::NetworkRouteChanged);
        publish(cx, &view, &mut fixture, at + Duration::from_secs(2));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let route = window.find("network-default-interface");
            assert_eq!(route.value(), Some("fixture-en1"));
            let marker = window.find("network-route-highlight").bounds();
            assert!(marker.left() >= route.bounds().left());
            assert!(marker.right() <= route.bounds().right());
            assert!(marker.size.width < route.bounds().size.width);
            assert!(window.try_find("transfer-fixture-en0").is_none());
            let channels = window.within("transfer-fixture-en1").find_all("trace");
            assert_eq!(channels.len(), 2);
            assert!(channels.iter().all(|trace| {
                trace
                    .label()
                    .is_some_and(|text| text.contains("· 측정 1회 ·"))
            }));
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(400));
        publish(cx, &view, &mut fixture, at + Duration::from_secs(3));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("network-route-highlight").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn details_storage_shared_volumes_and_physical_io_retain_independent_values(
        cx: &mut TestAppContext,
    ) {
        let (handle, view, mut fixture, at) = open(cx);
        let stamp = Stamp { at, epoch: 1 };
        let mut native = fixture_native(&mut fixture, stamp);
        let mut internal = native.volumes.detail[0].clone();
        internal.id = mactivity::system::VolumeId(3);
        internal.startup_data = false;
        internal.display_name = None;
        native.volumes.detail.push(internal);
        native.transfers.push(fixture_transfer(
            TransferScope::PhysicalDevice(7),
            stamp,
            [
                Observation::Measured(5_000_000.),
                Observation::Missing(Missing::Unsupported),
            ],
        ));
        let frame = ProducerFrame::new(stamp).with_system(Observation::Measured(native));
        let result = Arc::new(DashboardStream::default().present(frame));
        cx.update(|cx| view.update(cx, |view, cx| view.update_snapshot(result, cx)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("cmd-7", cx);
            assert_eq!(window.find_all("storage-volume-capacity").len(), 1);
            assert!(
                window
                    .within("storage-volume-1")
                    .find("storage-volume-capacity")
                    .visible()
            );
            window.click("storage-other-volumes", cx);
            assert_eq!(window.find_all("storage-volume-capacity").len(), 2);
            for id in ["storage-volume-1", "storage-volume-2"] {
                assert_eq!(
                    window.within(id).find("storage-volume-capacity").value(),
                    Some("1 TB 중 600 GB 남음")
                );
            }
            for (id, label, value) in [
                ("physical-read-7", "읽기", "5.00 MB/s"),
                ("physical-write-7", "쓰기", "— · 미지원"),
            ] {
                let reading = window.find(id);
                assert_eq!(reading.label(), Some(label));
                assert_eq!(reading.value(), Some(value));
            }
        })
        .unwrap();
    }
}
