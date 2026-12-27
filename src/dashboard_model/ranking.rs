use super::{ActivityPresentation, AppPresentation, DashboardSample, Resource, current_value};
use mactivity::{apps::Owner, metrics::*};
use std::{cmp::Ordering, sync::Arc};

mod names;
mod order;
pub(super) use names::AppNames;
pub use order::{ProcessSelection, SortMode, WindowState};

/// Session label and full key for navigation; never display the key as text.
#[derive(Debug)]
pub struct AppIdentity {
    pub owner: Owner,
    pub name: String,
    sort_name: Arc<str>,
}

/// A complete positive measurement in its ranking's native unit.
#[derive(Clone, Debug)]
pub struct RankedApp<T> {
    pub app: Arc<AppIdentity>,
    pub value: T,
}

/// A subtotal is only a lower bound, never a leader.
#[derive(Clone, Debug)]
pub struct AppLowerBound<T> {
    pub app: Arc<AppIdentity>,
    pub subtotal: T,
    pub reason: Missing,
}

/// Explains why an app leadership list is empty or populated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaderStatus {
    Ranked,
    NoActivity,
    Partial,
    Missing(Missing),
}

/// Share the top three across readers. The mini window takes just one owned entry.
#[derive(Clone, Debug)]
pub struct Leaders<T>(Arc<[RankedApp<T>]>);

impl<T> std::ops::Deref for Leaders<T> {
    type Target = [RankedApp<T>];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'a, T: Clone> IntoIterator for &'a Leaders<T> {
    type Item = RankedApp<T>;
    type IntoIter = std::iter::Cloned<std::slice::Iter<'a, RankedApp<T>>>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter().cloned()
    }
}

/// Complete top three and separate attribution gaps from one immutable sample.
#[derive(Clone, Debug)]
pub struct AppRanking<T> {
    pub leaders: Leaders<T>,
    pub system: Observation<T>,
    pub unassigned: Observation<T>,
    pub partial: Arc<[AppLowerBound<T>]>,
    /// Counts by reason for known app groups; skipped identities stay in `DashboardSample::skipped`.
    pub missing: Vec<(Missing, usize)>,
    pub status: LeaderStatus,
}

impl DashboardSample {
    /// Complete app leaders ranked by raw percent of the device's CPU capacity.
    pub fn cpu_ranking(&self) -> AppRanking<f64> {
        self.rankings.cpu.clone()
    }

    /// Complete app leaders ranked by raw footprint bytes, even without a device total.
    pub fn ram_ranking(&self) -> AppRanking<u64> {
        self.rankings.ram.clone()
    }
}

pub(super) struct AppRankings {
    pub(super) cpu: AppRanking<f64>,
    pub(super) ram: AppRanking<u64>,
}

impl AppRankings {
    pub(super) fn capture(
        apps: &[AppPresentation],
        reason: Option<Missing>,
        skipped: [usize; 3],
    ) -> Self {
        let apps = reason.map_or(Ok(apps), Err);
        Self {
            cpu: AppRanking::rank(apps, skipped, cpu),
            ram: AppRanking::rank(apps, skipped, footprint),
        }
    }
}

impl<T: Copy + Default + PartialOrd> AppRanking<T> {
    fn rank(
        apps: Result<&[AppPresentation], Missing>,
        skipped: [usize; 3],
        value: impl Fn(&ActivityPresentation<Owner>) -> Observation<T>,
    ) -> Self {
        let mut leaders: Vec<RankedApp<T>> = Vec::new();
        let mut partial = Vec::new();
        let mut missing = Vec::new();
        let mut system = Observation::Missing(apps.err().unwrap_or(Missing::Unavailable));
        let mut unassigned = system;
        for app in apps.unwrap_or_default() {
            let observed = value(app.activity());
            match app.owner() {
                Owner::App(_) => match observed {
                    Observation::Measured(value) if value > T::default() => {
                        let position = leaders.partition_point(|entry| {
                            descending(entry.value, value)
                                .then_with(|| entry.app.owner.cmp(app.owner()))
                                .is_lt()
                        });
                        if position < 3 {
                            leaders.truncate(2);
                            leaders.insert(
                                position,
                                RankedApp {
                                    app: Arc::clone(&app.identity),
                                    value,
                                },
                            );
                        }
                    }
                    Observation::Measured(_) => {}
                    Observation::Partial { subtotal, reason } => partial.push(AppLowerBound {
                        app: Arc::clone(&app.identity),
                        subtotal,
                        reason,
                    }),
                    Observation::Missing(reason) => record_missing(&mut missing, reason),
                },
                Owner::System => system = observed,
                Owner::Unassigned => unassigned = observed,
            }
        }
        partial.sort_unstable_by(|left, right| {
            descending(left.subtotal, right.subtotal)
                .then_with(|| left.app.owner.cmp(&right.app.owner))
        });
        missing.sort_unstable_by_key(|&(reason, _)| missing_priority(reason));
        let status = if let Err(reason) = apps {
            LeaderStatus::Missing(reason)
        } else if !leaders.is_empty() {
            LeaderStatus::Ranked
        } else if !partial.is_empty() {
            LeaderStatus::Partial
        } else if let Some(&(reason, _)) = missing.first() {
            LeaderStatus::Missing(reason)
        } else {
            match skipped {
                [0, 0, 0] => LeaderStatus::NoActivity,
                [0, 0, _] => LeaderStatus::Missing(Missing::Unavailable),
                [0, _, _] => LeaderStatus::Missing(Missing::Stale),
                [_, _, _] => LeaderStatus::Missing(Missing::PermissionDenied),
            }
        };
        Self {
            leaders: Leaders(leaders.into()),
            system,
            unassigned,
            partial: partial.into(),
            missing,
            status,
        }
    }
}

fn record_missing(counts: &mut Vec<(Missing, usize)>, reason: Missing) {
    if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| *existing == reason) {
        *count += 1;
    } else {
        counts.push((reason, 1));
    }
}

const fn missing_priority(reason: Missing) -> u8 {
    match reason {
        Missing::PermissionDenied => 0,
        Missing::Stale => 1,
        Missing::Unavailable => 2,
        Missing::Pending => 3,
        Missing::Disabled => 4,
        Missing::Unsupported => 5,
    }
}

fn cpu<S>(activity: &ActivityPresentation<S>) -> Observation<f64> {
    let reading = &activity.usage.cpu;
    match current_value(reading, activity.stamp) {
        Observation::Measured(value)
        | Observation::Partial {
            subtotal: value, ..
        } if reading.unit != Unit::Percent || !(0.0..=100.0).contains(&value) => {
            Observation::Missing(Missing::Unavailable)
        }
        value => value,
    }
}

fn footprint<S>(activity: &ActivityPresentation<S>) -> Observation<u64> {
    let reading = &activity.usage.footprint;
    match current_value(reading, activity.stamp) {
        Observation::Measured(_) | Observation::Partial { .. } if reading.unit != Unit::Bytes => {
            Observation::Missing(Missing::Unavailable)
        }
        value => value,
    }
}

fn observe_order<S>(
    resource: Resource,
    left: &ActivityPresentation<S>,
    right: &ActivityPresentation<S>,
) -> Ordering {
    match resource {
        Resource::Cpu => metric_order(cpu(left), cpu(right)),
        Resource::Ram => metric_order(footprint(left), footprint(right)),
        Resource::Gpu => metric_order(left.value(resource), right.value(resource)),
    }
}

fn descending<T: PartialOrd>(a: T, b: T) -> Ordering {
    b.partial_cmp(&a).unwrap_or(Ordering::Equal)
}

fn metric_order<T: Copy + PartialOrd>(left: Observation<T>, right: Observation<T>) -> Ordering {
    let observed = |value| match value {
        Observation::Measured(n) => Some((n, true)),
        Observation::Partial { subtotal, .. } => Some((subtotal, false)),
        Observation::Missing(_) => None,
    };
    match (observed(left), observed(right)) {
        (Some((a, a_complete)), Some((b, b_complete))) => {
            descending(a, b).then_with(|| b_complete.cmp(&a_complete))
        }
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

fn baseline_ready<S>(activity: &ActivityPresentation<S>, resource: Resource) -> bool {
    fn pending<T>(value: Observation<T>) -> bool {
        matches!(
            value,
            Observation::Missing(Missing::Pending)
                | Observation::Partial {
                    reason: Missing::Pending,
                    ..
                }
        )
    }
    !match resource {
        Resource::Cpu => pending(cpu(activity)),
        Resource::Ram => pending(footprint(activity)),
        Resource::Gpu => pending(activity.value(resource)),
    }
}

#[cfg(all(test, debug_assertions))]
mod tests;
