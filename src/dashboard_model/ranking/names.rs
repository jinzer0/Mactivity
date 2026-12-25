use super::{AppIdentity, Owner};
use crate::dashboard_model::history::HISTORY_SPAN;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

#[cfg(all(test, debug_assertions))]
mod churn;

#[derive(Default)]
struct NameGroup {
    // Slots 1..=count are reserved except for holes left by expired owners.
    count: usize,
    free: BTreeSet<usize>,
}

impl NameGroup {
    fn reserve(&mut self) -> usize {
        self.free.pop_first().unwrap_or_else(|| {
            self.count += 1;
            self.count
        })
    }

    fn release(&mut self, slot: usize) {
        self.free.insert(slot);
        while self.free.remove(&self.count) {
            self.count -= 1;
        }
    }
}

struct Registration {
    app: Arc<AppIdentity>,
    last_seen: Instant,
    slot: Option<usize>,
}

/// Keep only identity metadata here, not historical app or process samples.
#[derive(Default)]
pub(in crate::dashboard_model) struct AppNames {
    identities: BTreeMap<Owner, Registration>,
    groups: BTreeMap<Arc<str>, NameGroup>,
    // One scheduled check per owner. Refreshing a live owner only updates
    // last_seen; move its check forward when the original deadline arrives.
    checks: BTreeMap<Instant, Vec<Arc<AppIdentity>>>,
}

impl AppNames {
    pub(in crate::dashboard_model) fn observe<'a>(
        &mut self,
        now: Instant,
        owners: impl Iterator<Item = &'a Owner>,
    ) {
        self.expire(now);
        let mut newcomers = BTreeMap::<Arc<str>, BTreeSet<&Owner>>::new();
        for owner in owners {
            if let Some(entry) = self.identities.get_mut(owner) {
                entry.last_seen = now;
            } else {
                newcomers
                    .entry(display_name(owner).to_lowercase().into())
                    .or_default()
                    .insert(owner);
            }
        }
        // Number simultaneous arrivals in Owner order, never relabel an
        // already published identity when a later namesake arrives.
        for (sort_name, arrivals) in newcomers {
            let numbered = arrivals.len() > 1
                || matches!(sort_name.as_ref(), "system" | "unassigned")
                || self.groups.contains_key(&sort_name);
            for owner in arrivals {
                let slot = match owner {
                    Owner::App(_) => Some(
                        self.groups
                            .entry(Arc::clone(&sort_name))
                            .or_default()
                            .reserve(),
                    ),
                    Owner::System | Owner::Unassigned => None,
                };
                let base = display_name(owner);
                let name = match slot {
                    Some(number) if numbered => format!("{base} ({number})"),
                    _ => base.to_owned(),
                };
                let app = Arc::new(AppIdentity {
                    owner: owner.clone(),
                    name,
                    sort_name: Arc::clone(&sort_name),
                });
                self.checks.entry(now).or_default().push(Arc::clone(&app));
                self.identities.insert(
                    owner.clone(),
                    Registration {
                        app,
                        last_seen: now,
                        slot,
                    },
                );
            }
        }
    }

    pub(in crate::dashboard_model) fn identity(&self, owner: &Owner) -> Arc<AppIdentity> {
        Arc::clone(&self.identities[owner].app)
    }

    fn expire(&mut self, now: Instant) {
        while let Some(bucket) = self.checks.first_entry()
            && now.saturating_duration_since(*bucket.key()) > HISTORY_SPAN
        {
            for app in bucket.remove() {
                let entry = &self.identities[&app.owner];
                if now.saturating_duration_since(entry.last_seen) <= HISTORY_SPAN {
                    self.checks.entry(entry.last_seen).or_default().push(app);
                    continue;
                }
                if let Some(slot) = entry.slot
                    && let Some(group) = self.groups.get_mut(&app.sort_name)
                {
                    group.release(slot);
                    if group.count == 0 {
                        self.groups.remove(&app.sort_name);
                    }
                }
                self.identities.remove(&app.owner);
            }
        }
    }
}

fn display_name(owner: &Owner) -> &str {
    match owner {
        Owner::App(path) => path
            .file_stem()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("App"),
        Owner::System => "System",
        Owner::Unassigned => "Unassigned",
    }
}
