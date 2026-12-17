//! Immutable presentation shared by every destination; window state is separate.
// allow: SIZE_OK — the assigned two-file seam keeps its projection and contract tests together.
use mactivity::{
    apps::{AppSnapshot, Owner, Usage},
    metrics::*,
    power::{Flow, PowerSnapshot},
    sampling::{History, SampleInterval},
    system::{NativeSample, TransferScope},
};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc, time::Duration};

pub const TRACE_SPAN: Duration = Duration::from_secs(60);
/// Maximum age at publication, independent of the requested sampling interval.
pub const MAX_SAMPLE_GAP: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Tab {
    #[default]
    Dashboard,
    Cpu,
    Gpu,
    Ram,
    Battery,
    Network,
    Storage,
}
impl Tab {
    pub const ALL: [Self; 7] = [
        Self::Dashboard,
        Self::Cpu,
        Self::Gpu,
        Self::Ram,
        Self::Battery,
        Self::Network,
        Self::Storage,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resource {
    Cpu,
    Gpu,
    Ram,
}
impl Resource {
    pub const ALL: [Self; 3] = [Self::Cpu, Self::Gpu, Self::Ram];
    const fn ix(self) -> usize {
        match self {
            Self::Cpu => 0,
            Self::Gpu => 1,
            Self::Ram => 2,
        }
    }
}

/// Producers move their outputs into one frame after a serial collection sweep.
/// `stamp` is the sweep's publication time, on the worker's monotonic clock/epoch.
pub struct ProducerFrame {
    stamp: Stamp,
    interval: SampleInterval,
    system: Observation<NativeSample>,
    apps: Result<AppSnapshot, Missing>,
    power: Option<PowerSnapshot>,
}
impl ProducerFrame {
    pub fn new(stamp: Stamp) -> Self {
        Self {
            stamp,
            interval: SampleInterval::default(),
            system: Observation::Missing(Missing::Pending),
            apps: Err(Missing::Pending),
            power: None,
        }
    }
    #[must_use]
    pub fn with_interval(mut self, interval: SampleInterval) -> Self {
        self.interval = interval;
        self
    }
    #[must_use]
    pub fn with_system(mut self, system: Observation<NativeSample>) -> Self {
        self.system = system;
        self
    }
    #[must_use]
    pub fn with_apps(mut self, apps: Result<AppSnapshot, Missing>) -> Self {
        self.apps = apps;
        self
    }
    #[must_use]
    pub fn with_power(mut self, power: PowerSnapshot) -> Self {
        self.power = Some(power);
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RingBand {
    Normal,
    Caution,
    High,
    Unavailable,
}
#[derive(Clone, Debug)]
pub struct RingPresentation {
    value: Observation<f64>,
}
impl RingPresentation {
    pub fn value(&self) -> Observation<f64> {
        self.value
    }
    pub fn band(&self) -> RingBand {
        match self.value {
            Observation::Measured(value) if value.is_finite() && (0.0..=100.0).contains(&value) => {
                let displayed = value.round();
                if displayed < 60.0 {
                    RingBand::Normal
                } else if displayed < 85.0 {
                    RingBand::Caution
                } else {
                    RingBand::High
                }
            }
            Observation::Measured(_) | Observation::Partial { .. } | Observation::Missing(_) => {
                RingBand::Unavailable
            }
        }
    }
    pub fn text(&self) -> String {
        match (self.band(), self.value) {
            (
                RingBand::Normal | RingBand::Caution | RingBand::High,
                Observation::Measured(value),
            ) => format!("{:.0}%", value.round()),
            _ => "\u{2014}".into(),
        }
    }
}

pub const fn missing_text(reason: Missing) -> &'static str {
    match reason {
        Missing::Pending => "\u{ce21}\u{c815} \u{b300}\u{ae30} \u{c911}",
        Missing::Unavailable => "\u{ce21}\u{c815}\u{d560} \u{c218} \u{c5c6}\u{c74c}",
        Missing::Unsupported => {
            "\u{c9c0}\u{c6d0}\u{d558}\u{c9c0} \u{c54a}\u{b294} \u{ce21}\u{c815}"
        }
        Missing::PermissionDenied => "\u{ce21}\u{c815} \u{ad8c}\u{d55c} \u{c5c6}\u{c74c}",
        Missing::Disabled => "\u{c13c}\u{c11c} \u{ae30}\u{b2a5} \u{aebc}\u{c9d0}",
        Missing::Stale => "\u{ce21}\u{c815} \u{c2dc}\u{ac01} \u{bd88}\u{c77c}\u{ce58}",
    }
}

fn quantity_text(value: Observation<f64>, unit: &str) -> String {
    match value {
        Observation::Measured(n) | Observation::Partial { subtotal: n, .. } if n.is_finite() => {
            if (n - n.round()).abs() < 0.05 {
                format!("{n:.0}{unit}")
            } else {
                format!("{n:.1}{unit}")
            }
        }
        Observation::Measured(_) | Observation::Partial { .. } | Observation::Missing(_) => {
            "\u{2014}".into()
        }
    }
}

fn window_end(window: Window) -> Stamp {
    match window {
        Window::Point(s) => s,
        Window::Interval(i) => i.end(),
    }
}

fn is_fresh(window: Window, now: Stamp) -> bool {
    let end = window_end(window);
    end.epoch == now.epoch
        && now
            .at
            .checked_duration_since(end.at)
            .is_some_and(|age| age <= MAX_SAMPLE_GAP)
}

pub(crate) fn current_value<T: Copy, S>(reading: &Reading<T, S>, now: Stamp) -> Observation<T> {
    if is_fresh(reading.window, now) {
        reading.value
    } else {
        Observation::Missing(Missing::Stale)
    }
}

/// All native readings remain available with their original source and scope.
pub struct ActivityPresentation<S> {
    usage: Usage<S>,
    physical_bytes: Observation<u64>,
    stamp: Stamp,
}
impl<S> ActivityPresentation<S> {
    pub fn usage(&self) -> &Usage<S> {
        &self.usage
    }
    /// Only CPU capacity and RAM capacity have percentage readings at app scope.
    pub fn percent(&self, resource: Resource) -> Observation<f64> {
        match resource {
            Resource::Cpu => current_value(&self.usage.cpu, self.stamp),
            Resource::Gpu => Observation::Missing(mactivity::apps::APP_GPU),
            Resource::Ram => match mactivity::system::decimal_gigabytes(self.physical_bytes) {
                Observation::Measured(physical) if physical > 0.0 => {
                    mactivity::system::decimal_gigabytes(current_value(
                        &self.usage.footprint,
                        self.stamp,
                    ))
                    .map(|used| 100.0 * used / physical)
                }
                Observation::Measured(_) => Observation::Missing(Missing::Unavailable),
                Observation::Partial { reason, .. } | Observation::Missing(reason) => {
                    Observation::Missing(reason)
                }
            },
        }
    }
    /// Comparison value: CPU/RAM capacity in percent, GPU execution in ms/s.
    pub fn value(&self, resource: Resource) -> Observation<f64> {
        match resource {
            Resource::Gpu => current_value(&self.usage.gpu, self.stamp),
            Resource::Cpu | Resource::Ram => self.percent(resource),
        }
    }
    pub fn text(&self, resource: Resource) -> String {
        match resource {
            Resource::Cpu => quantity_text(self.value(resource), "%"),
            Resource::Gpu => quantity_text(self.value(resource), " ms/s"),
            Resource::Ram => quantity_text(
                mactivity::system::decimal_gigabytes(current_value(
                    &self.usage.footprint,
                    self.stamp,
                ))
                .map(|gb| gb * 1000.0),
                " MB",
            ),
        }
    }
    pub fn note(&self, resource: Resource) -> Option<&'static str> {
        match self.value(resource) {
            Observation::Measured(_) => None,
            Observation::Partial { .. } => Some("\u{c77c}\u{bd80} \u{ce21}\u{c815}"),
            Observation::Missing(reason) => Some(missing_text(reason)),
        }
    }
}

pub struct ProcessPresentation {
    id: ProcessId,
    name: String,
    path_error: Option<Missing>,
    activity: ActivityPresentation<ProcessId>,
}
impl ProcessPresentation {
    pub fn id(&self) -> ProcessId {
        self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn path_error(&self) -> Option<Missing> {
        self.path_error
    }
    pub fn activity(&self) -> &ActivityPresentation<ProcessId> {
        &self.activity
    }
    fn matches(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query) || self.id.pid.to_string().contains(query)
    }
}

pub struct AppPresentation {
    owner: Owner,
    name: String,
    activity: ActivityPresentation<Owner>,
    processes: Vec<ProcessPresentation>,
}
impl AppPresentation {
    pub fn owner(&self) -> &Owner {
        &self.owner
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn activity(&self) -> &ActivityPresentation<Owner> {
        &self.activity
    }
    pub fn processes(&self) -> &[ProcessPresentation] {
        &self.processes
    }
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        self.name.to_lowercase().contains(&query)
            || self.processes.iter().any(|p| p.matches(&query))
    }
}

pub struct PowerPresentation {
    raw: PowerSnapshot,
    aligned: PowerSnapshot,
}
impl PowerPresentation {
    fn new(raw: PowerSnapshot, now: Stamp) -> Self {
        let mut aligned = raw.aligned_to(raw.status.window);
        if !is_fresh(raw.status.window, now) {
            aligned.status.supply = Observation::Missing(Missing::Stale);
            aligned.status.present = Observation::Missing(Missing::Stale);
            aligned.status.charge = Observation::Missing(Missing::Stale);
            aligned.status.percent = Observation::Missing(Missing::Stale);
            for r in [
                &mut aligned.battery,
                &mut aligned.input,
                &mut aligned.consumption,
            ] {
                r.value = Observation::Missing(Missing::Stale);
            }
        }
        Self { raw, aligned }
    }
    pub fn raw(&self) -> &PowerSnapshot {
        &self.raw
    }
    pub fn aligned(&self) -> &PowerSnapshot {
        &self.aligned
    }
    pub fn reading(&self, point: PowerPoint) -> &PowerReading {
        self.raw.reading(point)
    }
    pub fn simultaneous(&self, point: PowerPoint) -> &PowerReading {
        self.aligned.reading(point)
    }
    pub fn flow(&self) -> Flow {
        self.aligned.flow()
    }
    pub fn supply_text(&self) -> &'static str {
        match self.flow() {
            Flow::Unknown => "\u{c804}\u{c6d0} \u{c0c1}\u{d0dc} \u{d655}\u{c778} \u{c911}",
            Flow::BatteryToMac => "\u{bc30}\u{d130}\u{b9ac} \u{c0ac}\u{c6a9}",
            Flow::AdapterToMac | Flow::AdapterToMacAndBattery => {
                "\u{c5b4}\u{b311}\u{d130} \u{c0ac}\u{c6a9}"
            }
            Flow::AdapterAndBatteryToMac => {
                "\u{c5b4}\u{b311}\u{d130} + \u{bc30}\u{d130}\u{b9ac} \u{bcf4}\u{c870}"
            }
            Flow::UpsToMac => "UPS \u{c0ac}\u{c6a9}",
        }
    }
    pub fn text(&self, point: PowerPoint) -> String {
        let value = match self.simultaneous(point).value {
            Observation::Partial { reason, .. } => Observation::Missing(reason),
            value => value,
        };
        quantity_text(value, " W")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrendKey {
    Resource(Resource),
    Power(PowerPoint),
    App(Owner, Resource),
    AppReceived(Owner),
    AppSent(Owner),
    Incoming(TransferScope),
    Outgoing(TransferScope),
}
#[derive(Clone)]
struct TrendDatum {
    key: TrendKey,
    source: Cow<'static, str>,
    window: Window,
    unit: Unit,
    value: Observation<f64>,
}
impl TrendDatum {
    fn reading<S>(key: TrendKey, reading: &Reading<f64, S>, stamp: Stamp) -> Self {
        Self {
            key,
            source: reading.source.clone(),
            unit: reading.unit,
            window: reading.window,
            value: current_value(reading, stamp),
        }
    }
    fn gap(key: TrendKey, stamp: Stamp, reason: Missing) -> Self {
        Self {
            key,
            source: "".into(),
            unit: Unit::Percent,
            window: Window::Point(stamp),
            value: Observation::Missing(reason),
        }
    }
}
struct TrendFrame {
    stamp: Stamp,
    interval: SampleInterval,
    values: Vec<TrendDatum>,
}
pub struct TimelinePoint {
    x: f64,
    value: Observation<f64>,
    connects: bool,
    window: Window,
    source: Cow<'static, str>,
}
impl TimelinePoint {
    pub fn x(&self) -> f64 {
        self.x
    }
    pub fn value(&self) -> Observation<f64> {
        self.value
    }
    pub fn connects(&self) -> bool {
        self.connects
    }
    pub fn window(&self) -> Window {
        self.window
    }
    pub fn source(&self) -> &str {
        &self.source
    }
}
pub struct Timeline {
    points: Vec<TimelinePoint>,
    percent_axis: bool,
}
impl Timeline {
    pub fn points(&self) -> &[TimelinePoint] {
        &self.points
    }
    pub const fn span(&self) -> Duration {
        TRACE_SPAN
    }
    pub fn percent_range(&self) -> Option<(f64, f64)> {
        self.percent_axis.then_some((0.0, 100.0))
    }
}

pub struct DashboardSample {
    stamp: Stamp,
    system: Observation<NativeSample>,
    apps: Vec<AppPresentation>,
    apps_reason: Option<Missing>,
    skipped: [usize; 3],
    power: Option<PowerPresentation>,
    history: Vec<Arc<TrendFrame>>,
}
impl DashboardSample {
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }
    pub fn system(&self) -> Observation<&NativeSample> {
        self.system.as_ref()
    }
    pub fn apps(&self) -> &[AppPresentation] {
        &self.apps
    }
    pub fn apps_reason(&self) -> Option<Missing> {
        self.apps_reason
    }
    /// Denied, stale and unavailable identities, never invented app members.
    pub fn skipped(&self) -> [usize; 3] {
        self.skipped
    }
    pub fn app(&self, owner: &Owner) -> Option<&AppPresentation> {
        self.apps.iter().find(|a| a.owner() == owner)
    }
    pub fn power(&self) -> Option<&PowerPresentation> {
        self.power.as_ref()
    }
    pub fn ring(&self, resource: Resource) -> RingPresentation {
        let value = match &self.system {
            Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => match resource {
                Resource::Cpu => current_value(&n.system.cpu.aggregate, self.stamp),
                Resource::Gpu => current_value(&n.system.gpu, self.stamp),
                Resource::Ram => current_value(&n.system.memory.used_percent, self.stamp),
            },
            Observation::Missing(reason) => Observation::Missing(*reason),
        };
        RingPresentation { value }
    }
    pub fn timeline(&self, key: &TrendKey) -> Timeline {
        let mut points = Vec::new();
        let mut previous: Option<(&TrendDatum, Stamp, Stamp)> = None;
        for frame in &self.history {
            let Some(datum) = frame.values.iter().find(|d| &d.key == key) else {
                // An absent app/interface/device is a real break in that series.
                previous = None;
                continue;
            };
            let at = match datum.value {
                Observation::Measured(_) => window_end(datum.window),
                Observation::Partial { .. } | Observation::Missing(_) => frame.stamp,
            };
            let Some(age) = self
                .stamp
                .at
                .checked_duration_since(at.at)
                .filter(|age| *age <= TRACE_SPAN)
            else {
                previous = None;
                continue;
            };
            let connects = previous.is_some_and(|(old, old_at, old_frame)| {
                // The arriving tick owns this edge, even after later cadence changes.
                let target = frame.interval.duration();
                let budget = target.saturating_add((target / 2).min(Duration::from_millis(250)));
                let within_budget = |start, end| {
                    Interval::between(start, end).is_some_and(|gap| gap.elapsed() <= budget)
                };
                let contiguous = match datum.window {
                    Window::Point(_) => true,
                    Window::Interval(interval) => interval.start() == window_end(old.window),
                };
                within_budget(old_at, at)
                    && within_budget(old_frame, frame.stamp)
                    && contiguous
                    && datum.source == old.source
                    && datum.unit == old.unit
                    && matches!(old.value, Observation::Measured(_))
                    && matches!(datum.value, Observation::Measured(_))
            });
            points.push(TimelinePoint {
                x: 1.0 - age.as_secs_f64() / TRACE_SPAN.as_secs_f64(),
                value: datum.value,
                connects,
                window: datum.window,
                source: datum.source.clone(),
            });
            previous = Some((datum, at, frame.stamp));
        }
        Timeline {
            points,
            percent_axis: matches!(
                key,
                TrendKey::Resource(_) | TrendKey::App(_, Resource::Cpu | Resource::Ram)
            ),
        }
    }
    fn trend_frame(&self, interval: SampleInterval) -> TrendFrame {
        let mut values = Vec::new();
        match &self.system {
            Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => {
                values.push(TrendDatum::reading(
                    TrendKey::Resource(Resource::Cpu),
                    &n.system.cpu.aggregate,
                    self.stamp,
                ));
                values.push(TrendDatum::reading(
                    TrendKey::Resource(Resource::Gpu),
                    &n.system.gpu,
                    self.stamp,
                ));
                values.push(TrendDatum::reading(
                    TrendKey::Resource(Resource::Ram),
                    &n.system.memory.used_percent,
                    self.stamp,
                ));
                for transfer in &n.transfers {
                    values.push(TrendDatum::reading(
                        TrendKey::Incoming(transfer.incoming.scope.clone()),
                        &transfer.incoming,
                        self.stamp,
                    ));
                    values.push(TrendDatum::reading(
                        TrendKey::Outgoing(transfer.outgoing.scope.clone()),
                        &transfer.outgoing,
                        self.stamp,
                    ));
                }
            }
            Observation::Missing(reason) => {
                for resource in Resource::ALL {
                    values.push(TrendDatum::gap(
                        TrendKey::Resource(resource),
                        self.stamp,
                        *reason,
                    ));
                }
            }
        }
        for app in &self.apps {
            let usage = app.activity.usage();
            for resource in Resource::ALL {
                let key = TrendKey::App(app.owner.clone(), resource);
                let reading = match resource {
                    Resource::Cpu => &usage.cpu,
                    Resource::Gpu => &usage.gpu,
                    Resource::Ram => {
                        values.push(TrendDatum {
                            key,
                            source: usage.footprint.source.clone(),
                            window: usage.footprint.window,
                            unit: Unit::Percent,
                            value: app.activity.percent(resource),
                        });
                        continue;
                    }
                };
                values.push(TrendDatum::reading(key, reading, self.stamp));
            }
            for (key, reading) in [
                (TrendKey::AppReceived(app.owner.clone()), &usage.received),
                (TrendKey::AppSent(app.owner.clone()), &usage.sent),
            ] {
                values.push(TrendDatum::reading(key, reading, self.stamp));
            }
        }
        if let Some(power) = &self.power {
            for point in [
                PowerPoint::BatteryFlow,
                PowerPoint::MacInputDc,
                PowerPoint::WholeMacConsumption,
            ] {
                values.push(TrendDatum::reading(
                    TrendKey::Power(point),
                    power.reading(point),
                    self.stamp,
                ));
            }
        }
        TrendFrame {
            stamp: self.stamp,
            interval,
            values,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockError {
    NonAdvancing,
    OldEpoch,
}
impl std::fmt::Display for ClockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ClockError {}

/// One collector-owned projection per session. No timers, GUI, or native calls.
#[derive(Default)]
pub struct DashboardStream {
    last: Option<Stamp>,
    history: History<Arc<TrendFrame>>,
}
impl DashboardStream {
    /// Returns an owned, immutable sample; Worker wraps it in Arc once.
    /// A new epoch clears trends. Duplicate, backward and older-epoch frames fail.
    pub fn present(&mut self, frame: ProducerFrame) -> Result<DashboardSample, ClockError> {
        if let Some(last) = self.last {
            if frame.stamp.epoch < last.epoch {
                return Err(ClockError::OldEpoch);
            }
            if frame.stamp.at <= last.at {
                return Err(ClockError::NonAdvancing);
            }
            if frame.stamp.epoch != last.epoch {
                self.history = History::new();
            }
        }
        let physical_bytes = match &frame.system {
            Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => {
                current_value(&n.system.memory.physical, frame.stamp)
            }
            Observation::Missing(reason) => Observation::Missing(*reason),
        };
        let app_input = frame.apps.and_then(|snapshot| {
            if is_fresh(Window::Point(snapshot.stamp), frame.stamp) {
                Ok(snapshot)
            } else {
                Err(Missing::Stale)
            }
        });
        let (apps, apps_reason, skipped) = match app_input {
            Ok(snapshot) => {
                let apps = snapshot
                    .groups
                    .into_iter()
                    .map(|group| {
                        let name = match &group.owner {
                            Owner::App(path) => path.file_stem().map_or_else(
                                || path.to_string_lossy().into_owned(),
                                |s| s.to_string_lossy().into_owned(),
                            ),
                            Owner::System => "System".into(),
                            Owner::Unassigned => "Unassigned".into(),
                        };
                        AppPresentation {
                            owner: group.owner,
                            name,
                            activity: ActivityPresentation {
                                usage: group.usage,
                                physical_bytes,
                                stamp: frame.stamp,
                            },
                            processes: group
                                .members
                                .into_iter()
                                .map(|process| ProcessPresentation {
                                    id: process.id,
                                    name: process.basename,
                                    path_error: process.path_error,
                                    activity: ActivityPresentation {
                                        usage: process.usage,
                                        physical_bytes,
                                        stamp: frame.stamp,
                                    },
                                })
                                .collect(),
                        }
                    })
                    .collect();
                (
                    apps,
                    None,
                    [
                        snapshot.skipped_denied,
                        snapshot.skipped_stale,
                        snapshot.skipped_unavailable,
                    ],
                )
            }
            Err(reason) => (Vec::new(), Some(reason), [0; 3]),
        };
        let mut sample = DashboardSample {
            stamp: frame.stamp,
            system: frame.system,
            apps,
            apps_reason,
            skipped,
            power: frame
                .power
                .map(|raw| PowerPresentation::new(raw, frame.stamp)),
            history: Vec::new(),
        };
        self.last = Some(frame.stamp);
        self.history
            .push(frame.stamp.at, Arc::new(sample.trend_frame(frame.interval)));
        // Fresh observations cannot postdate publication. Only the visible
        // suffix can contribute points; the stream keeps the full history.
        let retained = self.history.entries(frame.stamp.at);
        let first = retained
            .partition_point(|(at, _)| frame.stamp.at.saturating_duration_since(*at) > TRACE_SPAN);
        sample.history = retained
            .range(first..)
            .map(|(_, entry)| Arc::clone(entry))
            .collect();
        Ok(sample)
    }
}

#[derive(Default)]
struct ProcessOrder {
    ids: Vec<ProcessId>,
    initialized: bool,
}
#[derive(Default)]
struct ResourceState {
    order: Vec<Owner>,
    initialized: bool,
    process_order: BTreeMap<Owner, ProcessOrder>,
    selected_app: Option<Owner>,
    selected_process: Option<ProcessId>,
}
#[derive(Default)]
pub struct WindowState {
    tab: Tab,
    resources: [ResourceState; 3],
}
pub enum ProcessSelection<'a> {
    None,
    Live(&'a ProcessPresentation),
    Exited(ProcessId),
    Unavailable(Missing),
}
impl WindowState {
    pub fn tab(&self) -> Tab {
        self.tab
    }
    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
    }
    pub fn selected_app(&self, resource: Resource) -> Option<&Owner> {
        self.resources[resource.ix()].selected_app.as_ref()
    }
    pub fn selected_process(&self, resource: Resource) -> Option<ProcessId> {
        self.resources[resource.ix()].selected_process
    }
    pub fn select_app(&mut self, resource: Resource, owner: Owner) {
        let state = &mut self.resources[resource.ix()];
        if state.selected_app.as_ref() != Some(&owner) {
            state.selected_app = Some(owner);
            state.selected_process = None;
        }
    }
    pub fn select_process(&mut self, resource: Resource, id: ProcessId) {
        self.resources[resource.ix()].selected_process = Some(id);
    }
    /// Refreshes order only; collection never changes navigation or selection.
    pub fn apply(&mut self, sample: &DashboardSample) {
        if sample.apps_reason.is_some() {
            return;
        }
        for resource in Resource::ALL {
            let state = &mut self.resources[resource.ix()];
            let mut newcomers: Vec<_> = sample
                .apps
                .iter()
                .filter(|a| !state.initialized || !state.order.contains(a.owner()))
                .collect();
            newcomers.sort_by(|a, b| {
                metric_order(a.activity.value(resource), b.activity.value(resource))
                    .then_with(|| a.owner.cmp(&b.owner))
            });
            if !state.initialized {
                state.order.clear();
                state.initialized = !sample.apps.is_empty()
                    && sample
                        .apps
                        .iter()
                        .all(|a| baseline_ready(a.activity.value(resource)));
            }
            state
                .order
                .extend(newcomers.iter().map(|a| a.owner.clone()));
            for app in &sample.apps {
                let order = state.process_order.entry(app.owner.clone()).or_default();
                let mut newcomers: Vec<_> = app
                    .processes
                    .iter()
                    .filter(|p| !order.initialized || !order.ids.contains(&p.id))
                    .collect();
                newcomers.sort_by(|a, b| {
                    metric_order(a.activity.value(resource), b.activity.value(resource))
                        .then_with(|| a.id.cmp(&b.id))
                });
                if !order.initialized {
                    order.ids.clear();
                    order.initialized = !app.processes.is_empty()
                        && app
                            .processes
                            .iter()
                            .all(|p| baseline_ready(p.activity.value(resource)));
                }
                order.ids.extend(newcomers.iter().map(|p| p.id));
            }
        }
    }
    pub fn rows<'a>(
        &self,
        resource: Resource,
        sample: &'a DashboardSample,
        query: &str,
    ) -> Vec<&'a AppPresentation> {
        self.resources[resource.ix()]
            .order
            .iter()
            .filter_map(|owner| sample.app(owner))
            .filter(|app| app.matches(query))
            .collect()
    }
    pub fn processes<'a>(
        &self,
        resource: Resource,
        sample: &'a DashboardSample,
        query: &str,
    ) -> Vec<&'a ProcessPresentation> {
        let state = &self.resources[resource.ix()];
        let Some(owner) = &state.selected_app else {
            return Vec::new();
        };
        let Some(app) = sample.app(owner) else {
            return Vec::new();
        };
        let Some(order) = state.process_order.get(owner) else {
            return Vec::new();
        };
        let query = query.trim().to_lowercase();
        let parent_matches = app.name.to_lowercase().contains(&query);
        order
            .ids
            .iter()
            .filter_map(|id| app.processes.iter().find(|p| p.id == *id))
            .filter(|p| parent_matches || p.matches(&query))
            .collect()
    }
    pub fn process_selection<'a>(
        &self,
        resource: Resource,
        sample: &'a DashboardSample,
    ) -> ProcessSelection<'a> {
        let state = &self.resources[resource.ix()];
        let Some(id) = state.selected_process else {
            return ProcessSelection::None;
        };
        if let Some(reason) = sample.apps_reason {
            return ProcessSelection::Unavailable(reason);
        }
        match state
            .selected_app
            .as_ref()
            .and_then(|owner| sample.app(owner))
            .and_then(|app| app.processes.iter().find(|p| p.id == id))
        {
            Some(process) => ProcessSelection::Live(process),
            None => ProcessSelection::Exited(id),
        }
    }
}

fn metric_order(a: Observation<f64>, b: Observation<f64>) -> std::cmp::Ordering {
    let number = |value| match value {
        Observation::Measured(n) | Observation::Partial { subtotal: n, .. } => Some(n),
        Observation::Missing(_) => None,
    };
    match (number(a), number(b)) {
        (Some(a), Some(b)) => b.total_cmp(&a),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

fn baseline_ready(value: Observation<f64>) -> bool {
    !matches!(
        value,
        Observation::Missing(Missing::Pending)
            | Observation::Partial {
                reason: Missing::Pending,
                ..
            }
    )
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    use crate::fixtures::{FixtureKind, FixtureStep, FixtureStream};
    use Observation::{Measured, Missing as Gap, Partial};
    use mactivity::{
        power::{Charge, Supply},
        sampling::SampleInterval,
        system::{SensorScope, TransferScope},
    };
    use std::time::Instant;

    fn stamp(base: Instant, seconds: u64) -> Stamp {
        Stamp {
            at: base + Duration::from_secs(seconds),
            epoch: 0,
        }
    }
    fn browser() -> Owner {
        Owner::App("/Fixture/Browser.app".into())
    }
    fn editor() -> Owner {
        Owner::App("/Fixture/Editor.app".into())
    }
    fn close(value: Observation<f64>, expected: f64) {
        match value {
            Measured(v) => assert!((v - expected).abs() < 0.000_001, "{v} != {expected}"),
            other => panic!("expected measured {expected}, got {other:?}"),
        }
    }

    #[test]
    fn app_cpu_partial_ownership() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let sample = stream.sample(stamp(base, 0)).unwrap();
        assert_eq!(
            sample
                .app(&browser())
                .map(|a| a.activity().percent(Resource::Cpu)),
            Some(Measured(24.0))
        );
        let app = sample.app(&browser()).unwrap();
        assert_eq!(app.processes().len(), 12);
        close(app.processes()[0].activity().percent(Resource::Cpu), 20.0);
        close(app.processes()[1].activity().percent(Resource::Cpu), 4.0);
        close(
            sample
                .app(&Owner::Unassigned)
                .unwrap()
                .activity()
                .percent(Resource::Cpu),
            5.0,
        );
        let mut window = WindowState::default();
        window.apply(&sample);
        window.select_app(Resource::Cpu, browser());
        window.select_process(Resource::Cpu, app.processes()[1].id());
        stream.set_next(FixtureStep::DeniedHelper);
        let denied = stream.sample(stamp(base, 1)).unwrap();
        window.apply(&denied);
        let row = window
            .rows(Resource::Cpu, &denied, "")
            .into_iter()
            .find(|a| a.owner() == &browser())
            .unwrap();
        assert_eq!(
            row.activity().percent(Resource::Cpu),
            Partial {
                subtotal: 20.0,
                reason: Missing::PermissionDenied
            }
        );
        assert_eq!(
            row.activity().note(Resource::Cpu),
            Some("\u{c77c}\u{bd80} \u{ce21}\u{c815}")
        );
        match window.process_selection(Resource::Cpu, &denied) {
            ProcessSelection::Live(child) => {
                assert_eq!(
                    child.activity().percent(Resource::Cpu),
                    Gap(Missing::PermissionDenied)
                );
                assert_eq!(child.activity().text(Resource::Cpu), "\u{2014}");
            }
            _ => panic!("denied helper must retain its verified instance in the inspector"),
        }
        assert_eq!(denied.skipped(), [1, 0, 0]);
    }

    #[test]
    fn power_channels_keep_source_identity() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let sample = stream.sample(stamp(base, 0)).unwrap();
        let power = sample.power().unwrap();
        assert_eq!(power.text(PowerPoint::WholeMacConsumption), "29 W");
        for (point, value, source) in [
            (PowerPoint::AdapterRating, 100.0, "fixture:adapter-rating"),
            (PowerPoint::MacInputDc, 52.0, "fixture:dc-input"),
            (PowerPoint::BatteryFlow, 17.0, "fixture:battery-terminal"),
            (PowerPoint::WholeMacConsumption, 29.0, "fixture:whole-mac"),
        ] {
            let r = power.reading(point);
            close(r.value, value);
            assert_eq!(
                (r.scope, r.unit, r.source.as_ref()),
                (point, Unit::Watts, source)
            );
            assert_eq!(r.window, Window::Point(sample.stamp()));
        }
        assert_eq!(power.flow(), Flow::AdapterToMacAndBattery);
        stream.set_next(FixtureStep::MissingConsumption);
        let missing = stream.sample(stamp(base, 1)).unwrap();
        let power = missing.power().unwrap();
        assert_eq!(
            power.reading(PowerPoint::WholeMacConsumption).value,
            Gap(Missing::Unsupported)
        );
        assert_eq!(power.text(PowerPoint::WholeMacConsumption), "\u{2014}");
        close(power.reading(PowerPoint::MacInputDc).value, 52.0);
        close(power.reading(PowerPoint::BatteryFlow).value, 17.0);
        let trace = missing.timeline(&TrendKey::Power(PowerPoint::WholeMacConsumption));
        assert_eq!(trace.points().len(), 2);
        assert_eq!(trace.points()[1].value(), Gap(Missing::Unsupported));
    }

    #[test]
    fn first_complete_order_then_append_keeps_all_tab_selections() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let first = stream.sample(stamp(base, 0)).unwrap();
        let mut window = WindowState::default();
        window.apply(&first);
        assert_eq!(window.tab(), Tab::Dashboard);
        for resource in Resource::ALL {
            let owners: Vec<_> = window
                .rows(resource, &first, "")
                .iter()
                .map(|a| a.owner().clone())
                .collect();
            let expected = match resource {
                Resource::Cpu => vec![browser(), Owner::Unassigned, editor()],
                Resource::Gpu => vec![browser(), editor(), Owner::Unassigned],
                Resource::Ram => vec![editor(), browser(), Owner::Unassigned],
            };
            assert_eq!(owners, expected);
            window.select_app(
                resource,
                if resource == Resource::Ram {
                    editor()
                } else {
                    browser()
                },
            );
            let app = first.app(window.selected_app(resource).unwrap()).unwrap();
            window.select_process(resource, app.processes()[0].id());
        }
        let before: Vec<_> = Resource::ALL
            .iter()
            .map(|r| {
                (
                    window.selected_app(*r).cloned(),
                    window.selected_process(*r),
                )
            })
            .collect();
        window.set_tab(Tab::Storage);
        stream.set_next(FixtureStep::RankCrossover);
        let next = stream.sample(stamp(base, 1)).unwrap();
        window.apply(&next);
        assert_eq!(window.tab(), Tab::Storage);
        close(
            next.app(&editor())
                .unwrap()
                .activity()
                .percent(Resource::Cpu),
            32.0,
        );
        for (ix, resource) in Resource::ALL.into_iter().enumerate() {
            let old: Vec<_> = window
                .rows(resource, &first, "")
                .iter()
                .map(|a| a.owner())
                .collect();
            let new: Vec<_> = window
                .rows(resource, &next, "")
                .iter()
                .map(|a| a.owner())
                .collect();
            assert_eq!(&new[..old.len()], old);
            assert_eq!(new.last(), Some(&&Owner::App("/Fixture/New.app".into())));
            assert_eq!(
                (
                    window.selected_app(resource).cloned(),
                    window.selected_process(resource)
                ),
                before[ix]
            );
        }
        assert_eq!(WindowState::default().tab(), Tab::Dashboard);
    }

    #[test]
    fn process_search_retains_parent_and_reused_pid_never_replaces_selection() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let first = stream.sample(stamp(base, 0)).unwrap();
        let mut window = WindowState::default();
        window.apply(&first);
        assert_eq!(window.rows(Resource::Cpu, &first, "renderer").len(), 1);
        assert_eq!(
            window.rows(Resource::Cpu, &first, "102")[0].owner(),
            &browser()
        );
        window.select_app(Resource::Cpu, browser());
        let selected = first.app(&browser()).unwrap().processes()[1].id();
        window.select_process(Resource::Cpu, selected);
        stream.set_next(FixtureStep::ExitAndReuse);
        let next = stream.sample(stamp(base, 1)).unwrap();
        window.apply(&next);
        match window.process_selection(Resource::Cpu, &next) {
            ProcessSelection::Exited(id) => assert_eq!(id, selected),
            _ => panic!("same PID with a new start time is a different process"),
        }
        let replacement = next
            .app(&browser())
            .unwrap()
            .processes()
            .iter()
            .find(|p| p.id().pid == selected.pid)
            .unwrap();
        assert_ne!(replacement.id(), selected);
        let processes = window.processes(Resource::Cpu, &next, "");
        assert_eq!(processes.last().map(|p| p.id()), Some(replacement.id()));
    }

    #[test]
    fn rings_use_every_display_threshold_and_missing_for_each_resource() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        for (seconds, (value, band)) in [
            (Some(0), RingBand::Normal),
            (Some(59), RingBand::Normal),
            (Some(60), RingBand::Caution),
            (Some(84), RingBand::Caution),
            (Some(85), RingBand::High),
            (Some(100), RingBand::High),
            (None, RingBand::Unavailable),
        ]
        .into_iter()
        .enumerate()
        {
            stream.set_next(FixtureStep::Rings(value));
            let sample = stream
                .sample(stamp(base, u64::try_from(seconds).unwrap()))
                .unwrap();
            for resource in Resource::ALL {
                assert_eq!(sample.ring(resource).band(), band, "{resource:?} {value:?}");
                let expected = value.map_or("\u{2014}".into(), |n| format!("{n}%"));
                assert_eq!(sample.ring(resource).text(), expected);
            }
        }
    }

    #[test]
    fn inactive_sampling_jitter_connects_but_missing_frames_and_stalls_do_not() {
        let base = Instant::now();
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let mut stream = DashboardStream::default();
        let mut sample_at = |ms, step| {
            let at = Stamp {
                at: base + Duration::from_millis(ms),
                epoch: 0,
            };
            fixture.set_next(step);
            let system = fixture.sample(at).unwrap().system;
            stream
                .present(
                    ProducerFrame::new(at)
                        .with_interval(SampleInterval::from_millis(5_000).unwrap())
                        .with_system(system),
                )
                .unwrap()
        };
        sample_at(0, FixtureStep::Steady);
        let sample = sample_at(5_010, FixtureStep::Steady);
        for resource in Resource::ALL {
            assert!(
                sample
                    .timeline(&TrendKey::Resource(resource))
                    .points()
                    .last()
                    .unwrap()
                    .connects(),
                "{resource:?}: a scheduled five-second sample was treated as missing"
            );
        }
        sample_at(10_020, FixtureStep::Gap);
        let recovered = sample_at(15_030, FixtureStep::Steady);
        assert!(
            !recovered
                .timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .last()
                .unwrap()
                .connects()
        );
        let stalled = sample_at(21_030, FixtureStep::Steady);
        assert!(
            !stalled
                .timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .last()
                .unwrap()
                .connects()
        );
    }

    fn cpu_frame(base: Instant, target: u64, (observed, published): (u64, u64)) -> ProducerFrame {
        let at = |ms| Stamp {
            at: base + Duration::from_millis(ms),
            epoch: 0,
        };
        let mut apps = raw_apps(at(published), [Measured(1.0), Measured(24.0)]);
        apps.groups[0].usage.cpu.window = Window::Point(at(observed));
        ProducerFrame::new(at(published))
            .with_interval(SampleInterval::from_millis(target).unwrap())
            .with_apps(Ok(apps))
    }

    #[test]
    fn timeline_ten_second_jitter_connects_without_rewriting_earlier_segments() {
        let base = Instant::now();
        let mut stream = DashboardStream::default();
        let mut push = |ms, target| stream.present(cpu_frame(base, target, (ms, ms))).unwrap();
        push(0, 1_000);
        push(10_010, 10_000);
        push(10_310, 300);
        push(10_810, 300);
        let sample = push(20_820, 10_000);
        let trace = sample.timeline(&TrendKey::App(browser(), Resource::Cpu));
        assert_eq!(
            trace
                .points()
                .iter()
                .map(TimelinePoint::connects)
                .collect::<Vec<_>>(),
            [false, true, true, false, true]
        );
    }

    #[test]
    fn timeline_jitter_is_capped_at_half_a_tick_or_250_ms() {
        let base = Instant::now();
        for (target, limit) in [
            (100, 150),
            (300, 450),
            (500, 750),
            (5_000, 5_250),
            (10_000, 10_250),
        ] {
            for (elapsed, connects) in [(limit, true), (limit + 1, false)] {
                let mut stream = DashboardStream::default();
                stream.present(cpu_frame(base, target, (0, 0))).unwrap();
                let sample = stream
                    .present(cpu_frame(base, target, (elapsed, elapsed)))
                    .unwrap();
                let trace = sample.timeline(&TrendKey::App(browser(), Resource::Cpu));
                assert_eq!(
                    trace.points()[1].connects(),
                    connects,
                    "{target}/{elapsed} ms"
                );
            }
        }
    }

    #[test]
    fn timeline_observation_and_publication_must_both_progress_within_budget() {
        let base = Instant::now();
        for (second, connects) in [
            ((450, 650), true),
            ((451, 650), false),
            ((450, 651), false),
            ((0, 500), false),
        ] {
            let mut stream = DashboardStream::default();
            stream.present(cpu_frame(base, 300, (0, 200))).unwrap();
            let sample = stream.present(cpu_frame(base, 300, second)).unwrap();
            let trace = sample.timeline(&TrendKey::App(browser(), Resource::Cpu));
            let point = &trace.points()[1];
            close(point.value(), 25.0);
            assert_eq!(point.connects(), connects, "{second:?}");
            let age = Duration::from_millis(second.1).as_secs_f64();
            assert!((trace.points()[0].x() - (1.0 - age / 60.0)).abs() < 1e-9);
        }
    }

    #[test]
    fn timeline_ten_second_target_does_not_extend_source_freshness() {
        let base = Instant::now();
        for (observed, expected) in [(5_000, Measured(25.0)), (4_999, Gap(Missing::Stale))] {
            let sample = DashboardStream::default()
                .present(cpu_frame(base, 10_000, (observed, 10_000)))
                .unwrap();
            let trace = sample.timeline(&TrendKey::App(browser(), Resource::Cpu));
            let point = &trace.points()[0];
            assert_eq!(point.value(), expected);
            assert_eq!(
                point.window(),
                Window::Point(Stamp {
                    at: base + Duration::from_millis(observed),
                    epoch: 0
                })
            );
        }
    }

    #[test]
    fn timeline_breaks_on_partial_unit_change_or_noncontiguous_interval() {
        let base = Instant::now();
        let at = |ms| Stamp {
            at: base + Duration::from_millis(ms),
            epoch: 0,
        };
        let mut stream = DashboardStream::default();
        stream.present(cpu_frame(base, 300, (0, 0))).unwrap();
        let mut push = |ms, start, unit, value| {
            let mut frame = cpu_frame(base, 300, (ms, ms));
            let cpu = &mut frame.apps.as_mut().unwrap().groups[0].usage.cpu;
            cpu.window = Window::Interval(Interval::between(at(start), at(ms)).unwrap());
            cpu.unit = unit;
            cpu.value = value;
            stream.present(frame).unwrap()
        };
        let full = Measured(25.0);
        let partial = Partial {
            subtotal: 24.0,
            reason: Missing::PermissionDenied,
        };
        push(300, 0, Unit::Percent, full);
        push(600, 301, Unit::Percent, full);
        push(900, 600, Unit::Percent, partial);
        push(1_200, 900, Unit::Percent, full);
        let sample = push(1_500, 1_200, Unit::Nanoseconds, full);
        let trace = sample.timeline(&TrendKey::App(browser(), Resource::Cpu));
        assert_eq!(
            trace
                .points()
                .iter()
                .map(TimelinePoint::connects)
                .collect::<Vec<_>>(),
            [false, true, false, false, false, false]
        );
    }

    #[test]
    fn timeline_at_ten_hz_retains_900_seconds_but_projects_only_sixty() {
        let base = Instant::now();
        let mut stream = DashboardStream::default();
        let target = SampleInterval::from_millis(100).unwrap();
        let at = |ms| Stamp {
            at: base + Duration::from_millis(ms),
            epoch: 0,
        };
        for ms in (0..901_000).step_by(100) {
            stream
                .present(ProducerFrame::new(at(ms)).with_interval(target))
                .unwrap();
        }
        let last = stream
            .present(ProducerFrame::new(at(901_000)).with_interval(target))
            .unwrap();
        let retained = stream.history.entries(at(901_000).at);
        assert_eq!(retained.len(), 9_001);
        assert_eq!(retained.front().unwrap().0, at(1_000).at);
        assert_eq!(retained.back().unwrap().0, at(901_000).at);
        let trace = last.timeline(&TrendKey::Resource(Resource::Cpu));
        assert_eq!(trace.span(), Duration::from_millis(60_000));
        assert_eq!(trace.points().len(), 601);
        assert_eq!(trace.points()[0].window(), Window::Point(at(841_000)));
        assert!(trace.points()[0].x().abs() < 1e-9);
        assert!((trace.points()[600].x() - 1.0).abs() < 1e-9);
        assert_eq!(last.history.len(), 601, "a view retained off-screen frames");
    }

    #[test]
    fn time_scale_stays_sixty_seconds_with_gaps_and_no_startup_prefill() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let first = stream.sample(stamp(base, 0)).unwrap();
        let trace = first.timeline(&TrendKey::Resource(Resource::Cpu));
        assert_eq!(trace.points().len(), 1);
        assert_eq!(trace.span(), TRACE_SPAN);
        assert_eq!(trace.percent_range(), Some((0.0, 100.0)));
        assert!((trace.points()[0].x() - 1.0).abs() < 1e-9);
        stream.sample(stamp(base, 1)).unwrap();
        stream.set_next(FixtureStep::Gap);
        stream.sample(stamp(base, 3)).unwrap();
        stream.set_next(FixtureStep::Steady);
        let recovered = stream.sample(stamp(base, 8)).unwrap();
        let trace = recovered.timeline(&TrendKey::Resource(Resource::Cpu));
        assert_eq!(trace.points().len(), 4);
        assert!(trace.points()[1].connects());
        assert!(!trace.points()[2].connects());
        assert!(!trace.points()[3].connects());
        assert!((trace.points()[0].x() - 52.0 / 60.0).abs() < 1e-9);
        let late = stream.sample(stamp(base, 20)).unwrap();
        assert!(
            !late
                .timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .last()
                .unwrap()
                .connects()
        );
        let aged = stream.sample(stamp(base, 70)).unwrap();
        assert_eq!(
            aged.timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .len(),
            2
        );
    }

    #[test]
    fn source_changes_and_power_windows_break_only_the_affected_trace() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        stream.sample(stamp(base, 0)).unwrap();
        stream.set_next(FixtureStep::MismatchedPower);
        let sample = stream.sample(stamp(base, 1)).unwrap();
        let power = sample.power().unwrap();
        assert_eq!(
            power.simultaneous(PowerPoint::BatteryFlow).value,
            Gap(Missing::Stale)
        );
        assert_eq!(power.flow(), Flow::AdapterToMac);
        close(power.reading(PowerPoint::BatteryFlow).value, 17.0);
        assert_ne!(
            power.reading(PowerPoint::BatteryFlow).window,
            power.raw().status.window
        );
        close(
            power.simultaneous(PowerPoint::WholeMacConsumption).value,
            29.0,
        );
        stream.set_next(FixtureStep::ChangedConsumptionSource);
        let changed = stream.sample(stamp(base, 2)).unwrap();
        assert!(
            !changed
                .timeline(&TrendKey::Power(PowerPoint::WholeMacConsumption))
                .points()
                .last()
                .unwrap()
                .connects()
        );
        assert!(
            changed
                .timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .last()
                .unwrap()
                .connects()
        );
    }

    #[test]
    fn core_values_sensor_scopes_and_units_are_preserved_in_shared_sample() {
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        let sample = stream.sample(stamp(Instant::now(), 0)).unwrap();
        assert_eq!(sample.ring(Resource::Cpu).text(), "40%");
        assert_eq!(sample.ring(Resource::Gpu).text(), "25%");
        assert_eq!(sample.ring(Resource::Ram).text(), "50%");
        let native = match sample.system() {
            Measured(n) => n,
            other => panic!("{other:?}"),
        };
        let cores: Vec<_> = native
            .system
            .cpu
            .cores
            .iter()
            .map(|c| (c.busy.scope, c.busy.value))
            .collect();
        assert_eq!(
            cores,
            vec![
                (CoreId(0), Measured(60.0)),
                (CoreId(1), Measured(20.0)),
                (CoreId(2), Measured(50.0)),
                (CoreId(3), Measured(30.0))
            ]
        );
        let clock = native
            .system
            .sensors
            .iter()
            .find(|r| matches!(r.scope, SensorScope::Group(_)))
            .unwrap();
        assert_eq!(
            mactivity::system::sensor_text(clock),
            "\u{adf8}\u{b8f9} 2.4 GHz"
        );
        assert!(
            !native
                .system
                .sensors
                .iter()
                .any(|r| matches!(r.scope, SensorScope::Core(_)))
        );
        assert_eq!(
            sample
                .app(&browser())
                .unwrap()
                .activity()
                .text(Resource::Ram),
            "1000 MB"
        );
        assert_eq!(
            sample
                .app(&browser())
                .unwrap()
                .activity()
                .percent(Resource::Gpu),
            Gap(Missing::Unsupported)
        );
    }

    #[test]
    fn network_storage_and_three_power_trends_share_clock_without_summing_scopes() {
        let base = Instant::now();
        let mut stream = FixtureStream::new(FixtureKind::Cpu40);
        stream.sample(stamp(base, 0)).unwrap();
        let sample = stream.sample(stamp(base, 5)).unwrap();
        let native = match sample.system() {
            Measured(n) => n,
            other => panic!("{other:?}"),
        };
        assert_eq!(native.network.default, Measured("fixture-en0".to_owned()));
        assert_eq!(native.volumes.detail.len(), 2);
        assert_eq!(
            native.volumes.default.as_ref().map(|v| v.capacity_bytes),
            Measured(1_000_000_000_000)
        );
        for (key, expected) in [
            (
                TrendKey::Incoming(TransferScope::Interface("fixture-en0".into())),
                2_000_000.0,
            ),
            (
                TrendKey::Outgoing(TransferScope::Interface("fixture-en0".into())),
                500_000.0,
            ),
            (
                TrendKey::Incoming(TransferScope::PhysicalDevice(7)),
                2_000_000.0,
            ),
            (
                TrendKey::Outgoing(TransferScope::PhysicalDevice(7)),
                1_000_000.0,
            ),
            (TrendKey::Power(PowerPoint::MacInputDc), 52.0),
            (TrendKey::Power(PowerPoint::BatteryFlow), 17.0),
            (TrendKey::Power(PowerPoint::WholeMacConsumption), 29.0),
        ] {
            let trace = sample.timeline(&key);
            assert_eq!(trace.span(), TRACE_SPAN);
            assert_eq!(trace.points().len(), 2);
            close(trace.points()[1].value(), expected);
            assert!((trace.points()[0].x() - 55.0 / 60.0).abs() < 1e-9);
        }
        assert_eq!(sample.stamp(), stamp(base, 5));
    }

    #[test]
    fn missing_power_is_not_zero_and_automatic_transitions_need_no_status_selection() {
        let base = Instant::now();
        let mut missing = FixtureStream::new(FixtureKind::MissingPower);
        let sample = missing.sample(stamp(base, 0)).unwrap();
        let power = sample.power().unwrap();
        assert_eq!(power.text(PowerPoint::MacInputDc), "\u{2014}");
        assert_eq!(power.text(PowerPoint::AdapterRating), "100 W");
        let mut automatic = FixtureStream::new(FixtureKind::PowerTransitions);
        for (seconds, flow, supply, charge) in [
            (
                0,
                Flow::AdapterToMacAndBattery,
                Supply::Adapter,
                Charge::Charging,
            ),
            (1, Flow::BatteryToMac, Supply::Battery, Charge::Discharging),
            (2, Flow::AdapterToMac, Supply::Adapter, Charge::NotCharging),
            (
                3,
                Flow::AdapterAndBatteryToMac,
                Supply::Adapter,
                Charge::Discharging,
            ),
        ] {
            let sample = automatic.sample(stamp(base, seconds)).unwrap();
            let power = sample.power().unwrap();
            assert_eq!(power.flow(), flow);
            assert_eq!(power.aligned().status.supply, Measured(supply));
            assert_eq!(power.aligned().status.charge, Measured(charge));
            if seconds == 2 {
                assert_eq!(
                    power.reading(PowerPoint::BatteryFlow).value,
                    Gap(Missing::Unavailable)
                );
            }
        }
    }

    #[test]
    fn clock_rejects_old_frames_and_epoch_reset_clears_trends_without_window_selection() {
        let base = Instant::now();
        let mut stream = DashboardStream::default();
        stream.present(ProducerFrame::new(stamp(base, 1))).unwrap();
        assert!(matches!(
            stream.present(ProducerFrame::new(stamp(base, 1))),
            Err(ClockError::NonAdvancing)
        ));
        assert!(matches!(
            stream.present(ProducerFrame::new(stamp(base, 0))),
            Err(ClockError::NonAdvancing)
        ));
        let mut next = stamp(base, 2);
        next.epoch = 1;
        let sample = stream.present(ProducerFrame::new(next)).unwrap();
        assert_eq!(
            sample
                .timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .len(),
            1
        );
        assert!(matches!(
            stream.present(ProducerFrame::new(stamp(base, 3))),
            Err(ClockError::OldEpoch)
        ));
    }

    fn raw_usage<S: Clone>(scope: S, at: Stamp, cpu: Observation<f64>) -> Usage<S> {
        let unsupported = |source: &'static str, unit, reason| Reading {
            source: source.into(),
            method: Method::Observed,
            scope: scope.clone(),
            window: Window::Point(at),
            unit,
            value: Gap(reason),
        };
        Usage {
            cpu: Reading {
                source: "counter:cpu".into(),
                method: Method::Derived,
                scope: scope.clone(),
                window: Window::Point(at),
                unit: Unit::Percent,
                value: cpu,
            },
            gpu: unsupported(
                "counter:gpu",
                Unit::MillisecondsPerSecond,
                mactivity::apps::APP_GPU,
            ),
            received: unsupported(
                "counter:received",
                Unit::BytesPerSecond,
                mactivity::apps::APP_NETWORK,
            ),
            sent: unsupported(
                "counter:sent",
                Unit::BytesPerSecond,
                mactivity::apps::APP_NETWORK,
            ),
            footprint: Reading {
                source: "counter:footprint".into(),
                method: Method::Observed,
                scope: scope.clone(),
                window: Window::Point(at),
                unit: Unit::Bytes,
                value: Measured(1_000_000),
            },
            read: Reading {
                source: "counter:read".into(),
                method: Method::Derived,
                scope: scope.clone(),
                window: Window::Point(at),
                unit: Unit::BytesPerSecond,
                value: Measured(0.0),
            },
            written: Reading {
                source: "counter:write".into(),
                method: Method::Derived,
                scope,
                window: Window::Point(at),
                unit: Unit::BytesPerSecond,
                value: Measured(0.0),
            },
        }
    }

    fn raw_apps(at: Stamp, values: [Observation<f64>; 2]) -> AppSnapshot {
        use mactivity::apps::{AppGroup, ProcessRow};
        let ids = [
            ProcessId {
                pid: 10,
                start_unix_micros: 1,
            },
            ProcessId {
                pid: 20,
                start_unix_micros: 1,
            },
        ];
        AppSnapshot {
            stamp: at,
            logical_cpus: Ok(4),
            skipped_denied: 0,
            skipped_stale: 0,
            skipped_unavailable: 0,
            groups: vec![AppGroup {
                owner: browser(),
                usage: raw_usage(browser(), at, Measured(25.0)),
                members: ids
                    .into_iter()
                    .zip(values)
                    .map(|(id, cpu)| ProcessRow {
                        id,
                        basename: format!("process-{}", id.pid),
                        path_error: None,
                        usage: raw_usage(id, at, cpu),
                    })
                    .collect(),
            }],
        }
    }

    #[test]
    fn first_complete_process_order_waits_for_baseline_then_stays_fixed() {
        let base = Instant::now();
        let mut stream = DashboardStream::default();
        let mut state = WindowState::default();
        let first = stream
            .present(
                ProducerFrame::new(stamp(base, 0))
                    .with_apps(Ok(raw_apps(stamp(base, 0), [Gap(Missing::Pending); 2]))),
            )
            .unwrap();
        state.apply(&first);
        state.select_app(Resource::Cpu, browser());
        let complete = stream
            .present(ProducerFrame::new(stamp(base, 1)).with_apps(Ok(raw_apps(
                stamp(base, 1),
                [Measured(1.0), Measured(24.0)],
            ))))
            .unwrap();
        state.apply(&complete);
        assert_eq!(
            state
                .processes(Resource::Cpu, &complete, "")
                .iter()
                .map(|p| p.id().pid)
                .collect::<Vec<_>>(),
            vec![20, 10]
        );
        let crossed = stream
            .present(ProducerFrame::new(stamp(base, 2)).with_apps(Ok(raw_apps(
                stamp(base, 2),
                [Measured(24.0), Measured(1.0)],
            ))))
            .unwrap();
        state.apply(&crossed);
        assert_eq!(
            state
                .processes(Resource::Cpu, &crossed, "")
                .iter()
                .map(|p| p.id().pid)
                .collect::<Vec<_>>(),
            vec![20, 10]
        );
    }

    #[test]
    fn stale_app_snapshot_and_individual_readings_do_not_become_current_values() {
        let base = Instant::now();
        let old = stamp(base, 0);
        let now = stamp(base, 10);
        let mut stream = DashboardStream::default();
        let sample = stream
            .present(
                ProducerFrame::new(now)
                    .with_apps(Ok(raw_apps(old, [Measured(20.0), Measured(4.0)]))),
            )
            .unwrap();
        assert_eq!(sample.apps_reason(), Some(Missing::Stale));
        assert!(sample.apps().is_empty());
        let mut apps = raw_apps(stamp(base, 11), [Measured(20.0), Measured(4.0)]);
        apps.groups[0].usage.cpu.window = Window::Point(old);
        let next = stream
            .present(ProducerFrame::new(stamp(base, 11)).with_apps(Ok(apps)))
            .unwrap();
        assert_eq!(
            next.app(&browser())
                .unwrap()
                .activity()
                .percent(Resource::Cpu),
            Gap(Missing::Stale)
        );
        assert_eq!(
            next.app(&browser()).unwrap().activity().usage().cpu.value,
            Measured(25.0)
        );
    }

    #[test]
    fn projection_retention_advances_by_age_and_keeps_old_samples_immutable() {
        let base = Instant::now();
        let mut stream = DashboardStream::default();
        let first = stream.present(ProducerFrame::new(stamp(base, 0))).unwrap();
        stream
            .present(ProducerFrame::new(stamp(base, 900)))
            .unwrap();
        let last = stream
            .present(ProducerFrame::new(stamp(base, 901)))
            .unwrap();
        assert_eq!(last.history.len(), 2);
        assert_eq!(
            first
                .timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .len(),
            1
        );
        assert_eq!(
            first.timeline(&TrendKey::Resource(Resource::Cpu)).points()[0].x(),
            1.0
        );
        assert_eq!(
            last.timeline(&TrendKey::Resource(Resource::Cpu))
                .points()
                .len(),
            2
        );
    }

    #[test]
    fn ring_rounding_invalid_values_and_observed_zero_keep_their_meaning() {
        for (value, band, text) in [
            (Measured(59.6), RingBand::Caution, "60%"),
            (Measured(84.6), RingBand::High, "85%"),
            (Measured(-1.0), RingBand::Unavailable, "\u{2014}"),
            (Measured(101.0), RingBand::Unavailable, "\u{2014}"),
            (Measured(f64::NAN), RingBand::Unavailable, "\u{2014}"),
            (
                Partial {
                    subtotal: 40.0,
                    reason: Missing::PermissionDenied,
                },
                RingBand::Unavailable,
                "\u{2014}",
            ),
        ] {
            let ring = RingPresentation { value };
            assert_eq!(ring.band(), band);
            assert_eq!(ring.text(), text);
        }
        let at = stamp(Instant::now(), 0);
        let mut fixture = FixtureStream::new(FixtureKind::Cpu40);
        let sample = fixture.sample(at).unwrap();
        let mut power = sample.power().unwrap().raw().clone();
        power.consumption.value = Measured(0.0);
        let mut stream = DashboardStream::default();
        let zero = stream
            .present(ProducerFrame::new(at).with_power(power))
            .unwrap();
        assert_eq!(
            zero.power().unwrap().text(PowerPoint::WholeMacConsumption),
            "0 W"
        );
    }

    #[test]
    fn ring_text_and_band_share_half_percent_rounding() {
        for (value, band, text) in [
            (84.5, RingBand::High, "85%"),
            (59.5, RingBand::Caution, "60%"),
        ] {
            let ring = RingPresentation {
                value: Measured(value),
            };
            assert_eq!(ring.band(), band);
            assert_eq!(ring.text(), text);
        }
    }
}
