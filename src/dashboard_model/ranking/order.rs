use super::{baseline_ready, observe_order};
use crate::dashboard_model::{
    AppPresentation, DashboardSample, ProcessPresentation, Resource, Tab,
};
use mactivity::{
    apps::Owner,
    metrics::{Missing, ProcessId},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::{Duration, Instant},
};

mod processes;
use processes::ProcessOrder;

const APP_ORDER_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// How the CPU or RAM app list is browsed, independent of sample rankings.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortMode {
    #[default]
    Fixed,
    Usage,
    Name,
}

struct OrderedApp {
    owner: Owner,
    absent_since: Option<Instant>,
}

#[derive(Default)]
struct ResourceState {
    order: Vec<OrderedApp>,
    initialized: bool,
    process_order: BTreeMap<Owner, ProcessOrder>,
    selected_app: Option<Owner>,
    selected_process: Option<ProcessId>,
}

#[derive(Default)]
struct BrowsingPreferences {
    sort: [SortMode; 3],
    pins: Vec<Owner>,
}

/// Window navigation and browsing state; samples never change its selection.
#[derive(Default)]
pub struct WindowState {
    tab: Tab,
    resources: [ResourceState; 3],
    browsing: Rc<RefCell<BrowsingPreferences>>,
}

pub enum ProcessSelection<'a> {
    None,
    Live(&'a ProcessPresentation),
    Exited(ProcessId),
    Unavailable(Missing),
}

impl WindowState {
    pub(crate) fn share_browsing_with(&mut self, session: &Self) {
        self.browsing = Rc::clone(&session.browsing);
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
    }

    pub fn sort_mode(&self, resource: Resource) -> SortMode {
        self.browsing.borrow().sort[resource.ix()]
    }

    pub fn set_sort_mode(&mut self, resource: Resource, mode: SortMode) {
        match resource {
            Resource::Cpu | Resource::Ram => self.browsing.borrow_mut().sort[resource.ix()] = mode,
            Resource::Gpu => {}
        }
    }

    /// Pin a verified app in both CPU and RAM lists without changing selection.
    pub fn pin(&mut self, owner: Owner) {
        if matches!(owner, Owner::App(_)) && !self.is_pinned(&owner) {
            self.browsing.borrow_mut().pins.push(owner);
        }
    }

    pub fn unpin(&mut self, owner: &Owner) {
        self.browsing.borrow_mut().pins.retain(|pin| pin != owner);
    }

    pub fn is_pinned(&self, owner: &Owner) -> bool {
        self.browsing.borrow().pins.contains(owner)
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

    /// Maintain fixed order even when the current list uses a different sort.
    pub fn apply(&mut self, sample: &DashboardSample) {
        if sample.apps_reason().is_some() {
            return;
        }
        let now = sample.stamp().at;
        let live: BTreeSet<_> = sample.apps().iter().map(AppPresentation::owner).collect();
        for resource in Resource::ALL {
            let state = &mut self.resources[resource.ix()];
            state.order.retain_mut(|slot| {
                if slot
                    .absent_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= APP_ORDER_LIFETIME)
                {
                    return false;
                }
                if live.contains(&slot.owner) {
                    slot.absent_since = None;
                } else {
                    slot.absent_since.get_or_insert(now);
                }
                true
            });
            state.process_order.retain(|owner, _| live.contains(owner));
            if !state.initialized {
                state.order.clear();
                state.initialized = !sample.apps().is_empty()
                    && sample
                        .apps()
                        .iter()
                        .all(|a| baseline_ready(a.activity(), resource));
            }
            let known: BTreeSet<_> = state.order.iter().map(|slot| &slot.owner).collect();
            let mut newcomers: Vec<_> = sample
                .apps()
                .iter()
                .filter(|a| !known.contains(a.owner()))
                .collect();
            newcomers.sort_unstable_by(|a, b| {
                observe_order(resource, a.activity(), b.activity())
                    .then_with(|| a.owner().cmp(b.owner()))
            });
            state
                .order
                .extend(newcomers.into_iter().map(|a| OrderedApp {
                    owner: a.owner().clone(),
                    absent_since: None,
                }));
            for app in sample.apps() {
                state
                    .process_order
                    .entry(app.owner().clone())
                    .or_default()
                    .apply(app, resource);
            }
        }
    }

    pub fn rows<'a>(
        &self,
        resource: Resource,
        sample: &'a DashboardSample,
        query: &str,
    ) -> Vec<&'a AppPresentation> {
        let mut rows: Vec<_> = match self.sort_mode(resource) {
            SortMode::Fixed => self.resources[resource.ix()]
                .order
                .iter()
                .filter_map(|slot| sample.app(&slot.owner))
                .filter(|app| app.matches(query))
                .collect(),
            SortMode::Usage | SortMode::Name => sample
                .apps()
                .iter()
                .filter(|app| app.matches(query))
                .collect(),
        };
        match self.sort_mode(resource) {
            SortMode::Fixed => {}
            SortMode::Usage => rows.sort_unstable_by(|a, b| {
                observe_order(resource, a.activity(), b.activity())
                    .then_with(|| a.owner().cmp(b.owner()))
            }),
            SortMode::Name => rows.sort_unstable_by(|a, b| {
                a.identity
                    .sort_name
                    .cmp(&b.identity.sort_name)
                    .then_with(|| a.owner().cmp(b.owner()))
            }),
        }
        if resource != Resource::Gpu {
            let mut front = 0;
            for pin in &self.browsing.borrow().pins {
                if let Some(offset) = rows[front..].iter().position(|app| app.owner() == pin) {
                    rows[front..=front + offset].rotate_right(1);
                    front += 1;
                }
            }
        }
        rows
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
        let parent_matches = app.name().to_lowercase().contains(&query);
        order
            .ids()
            .iter()
            .filter_map(|id| app.processes().iter().find(|p| p.id() == *id))
            .filter(|p| parent_matches || p.matches(&query))
            .collect()
    }

    pub fn process_selection<'a>(
        &self,
        resource: Resource,
        sample: &'a DashboardSample,
    ) -> ProcessSelection<'a> {
        let Some(id) = self.selected_process(resource) else {
            return ProcessSelection::None;
        };
        if let Some(reason) = sample.apps_reason() {
            return ProcessSelection::Unavailable(reason);
        }
        if let Some(process) = self
            .selected_app(resource)
            .and_then(|owner| sample.app(owner))
            .and_then(|app| app.processes().iter().find(|p| p.id() == id))
        {
            return ProcessSelection::Live(process);
        }

        // Loss of executable ownership can move the same instance to Unassigned.
        // Never show its metrics under the old owner, or follow a reused PID.
        if let Some(process) = sample
            .apps()
            .iter()
            .flat_map(AppPresentation::processes)
            .find(|p| p.id().pid == id.pid)
        {
            return if process.id() == id {
                ProcessSelection::Unavailable(process.path_error().unwrap_or(Missing::Unavailable))
            } else {
                ProcessSelection::Exited(id)
            };
        }
        if let Some(&(_, reason)) = sample
            .unreadable_pids
            .iter()
            .find(|(pid, _)| *pid == id.pid)
        {
            return ProcessSelection::Unavailable(reason);
        }
        // Only a fully accounted enumeration can prove this PID was absent.
        if sample.unreadable_pids.len() != sample.skipped().iter().sum::<usize>() {
            return ProcessSelection::Unavailable(Missing::Unavailable);
        }
        ProcessSelection::Exited(id)
    }
}
