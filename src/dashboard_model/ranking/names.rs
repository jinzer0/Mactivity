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
    label_key: Arc<str>,
    last_seen: Instant,
    slot: Option<usize>,
}

/// Keep only identity metadata here, not historical app or process samples.
#[derive(Default)]
pub(in crate::dashboard_model) struct AppNames {
    identities: BTreeMap<Owner, Registration>,
    groups: BTreeMap<Arc<str>, NameGroup>,
    labels: BTreeSet<Arc<str>>,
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
                || matches!(sort_name.as_ref(), "시스템" | "기타")
                || self.groups.contains_key(&sort_name)
                || self.labels.contains(&sort_name);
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
                let (name, label_key) = match slot.filter(|_| numbered) {
                    Some(number) => self.reserve_numbered_label(base, number),
                    None => {
                        self.labels.insert(Arc::clone(&sort_name));
                        (base.to_owned(), Arc::clone(&sort_name))
                    }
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
                        label_key,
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

    fn reserve_numbered_label(&mut self, base: &str, slot: usize) -> (String, Arc<str>) {
        let stem = format!("{base} ({slot})");
        let key: Arc<str> = stem.to_lowercase().into();
        if self.labels.insert(Arc::clone(&key)) {
            return (stem, key);
        }

        // A bundle can have a literal name such as "Twin (1)".
        let mut number = 2;
        loop {
            let name = format!("{stem} ({number})");
            let key: Arc<str> = name.to_lowercase().into();
            if self.labels.insert(Arc::clone(&key)) {
                return (name, key);
            }
            number += 1;
        }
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
                self.labels.remove(&entry.label_key);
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
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("App"),
        Owner::System => "시스템",
        Owner::Unassigned => "기타",
    }
}

#[test]
fn numbered_labels_distinguish_literal_names_and_release_expired_labels() {
    let start = Instant::now();
    let existing = Owner::App("/Existing/Twin (1).app".into());
    let first = Owner::App("/One/Twin.app".into());
    let second = Owner::App("/Two/Twin.app".into());
    let later = Owner::App("/Later/Twin (2).app".into());
    let mut names = AppNames::default();

    names.observe(start, [&existing].into_iter());
    names.observe(start, [&second, &first].into_iter());
    names.observe(start, [&later].into_iter());

    let labels: BTreeSet<_> = [&existing, &first, &second, &later]
        .into_iter()
        .map(|owner| names.identity(owner).name.to_lowercase())
        .collect();
    assert_eq!(labels.len(), 4);
    assert_eq!(names.identity(&existing).name, "Twin (1)");
    assert_eq!(names.identity(&second).name, "Twin (2)");

    let after_history = start + HISTORY_SPAN + std::time::Duration::from_secs(1);
    names.observe(after_history, [&later].into_iter());
    assert_eq!(names.identity(&later).name, "Twin (2)");
}

#[test]
fn visible_app_names_ignore_surrounding_whitespace() {
    let mut names = AppNames::default();
    let regular = Owner::App("/One/Twin.app".into());
    let padded = Owner::App("/Two/ Twin .app".into());
    names.observe(Instant::now(), [&regular, &padded].into_iter());

    assert_eq!(names.identity(&regular).name, "Twin (1)");
    assert_eq!(names.identity(&padded).name, "Twin (2)");
}
