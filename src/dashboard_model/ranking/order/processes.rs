use super::{AppPresentation, ProcessPresentation, Resource, baseline_ready, observe_order};
use mactivity::metrics::ProcessId;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct ProcessOrder {
    ids: Vec<ProcessId>,
    initialized: bool,
}

impl ProcessOrder {
    pub(super) fn ids(&self) -> &[ProcessId] {
        &self.ids
    }

    pub(super) fn apply(&mut self, app: &AppPresentation, resource: Resource) {
        let live: BTreeSet<_> = app
            .processes()
            .iter()
            .map(ProcessPresentation::id)
            .collect();
        self.ids.retain(|id| live.contains(id));
        if !self.initialized {
            self.ids.clear();
            self.initialized = !app.processes().is_empty()
                && app
                    .processes()
                    .iter()
                    .all(|p| baseline_ready(p.activity(), resource));
        }
        let known: BTreeSet<_> = self.ids.iter().copied().collect();
        let mut newcomers: Vec<_> = app
            .processes()
            .iter()
            .filter(|p| !known.contains(&p.id()))
            .collect();
        newcomers.sort_unstable_by(|a, b| {
            observe_order(resource, a.activity(), b.activity()).then_with(|| a.id().cmp(&b.id()))
        });
        self.ids
            .extend(newcomers.into_iter().map(ProcessPresentation::id));
    }
}
