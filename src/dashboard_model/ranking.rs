use super::{ActivityPresentation, DashboardSample, Resource, current_value};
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

/// Complete top three and separate attribution gaps from one immutable sample.
#[derive(Clone, Debug)]
pub struct AppRanking<T> {
    pub leaders: Vec<RankedApp<T>>,
    pub system: Observation<T>,
    pub unassigned: Observation<T>,
    pub partial: Vec<AppLowerBound<T>>,
    /// Counts by reason for known app groups; skipped identities stay in `DashboardSample::skipped`.
    pub missing: Vec<(Missing, usize)>,
    pub status: LeaderStatus,
}

impl<T> AppRanking<T> {
    fn empty(reason: Missing) -> Self {
        Self {
            leaders: Vec::new(),
            system: Observation::Missing(reason),
            unassigned: Observation::Missing(reason),
            partial: Vec::new(),
            missing: Vec::new(),
            status: LeaderStatus::Missing(reason),
        }
    }
}

impl DashboardSample {
    /// Complete app leaders ranked by raw percent of the device's CPU capacity.
    pub fn cpu_ranking(&self) -> AppRanking<f64> {
        self.rank(cpu, 0.0)
    }

    /// Complete app leaders ranked by raw footprint bytes, even without a device total.
    pub fn ram_ranking(&self) -> AppRanking<u64> {
        self.rank(footprint, 0)
    }

    fn rank<T: Copy + PartialOrd>(
        &self,
        value: impl Fn(&ActivityPresentation<Owner>) -> Observation<T>,
        zero: T,
    ) -> AppRanking<T> {
        let mut ranking = AppRanking::empty(self.apps_reason.unwrap_or(Missing::Unavailable));
        if self.apps_reason.is_some() {
            return ranking;
        }
        for app in &self.apps {
            let observed = value(app.activity());
            match app.owner() {
                Owner::App(_) => match observed {
                    Observation::Measured(value) if value > zero => {
                        let position = ranking.leaders.partition_point(|entry| {
                            descending(entry.value, value)
                                .then_with(|| entry.app.owner.cmp(app.owner()))
                                .is_lt()
                        });
                        if position < 3 {
                            ranking.leaders.truncate(2);
                            ranking.leaders.insert(
                                position,
                                RankedApp {
                                    app: Arc::clone(&app.identity),
                                    value,
                                },
                            );
                        }
                    }
                    Observation::Measured(_) => {}
                    Observation::Partial { subtotal, reason } => {
                        ranking.partial.push(AppLowerBound {
                            app: Arc::clone(&app.identity),
                            subtotal,
                            reason,
                        })
                    }
                    Observation::Missing(reason) => record_missing(&mut ranking.missing, reason),
                },
                Owner::System => ranking.system = observed,
                Owner::Unassigned => ranking.unassigned = observed,
            }
        }
        ranking.partial.sort_unstable_by(|left, right| {
            descending(left.subtotal, right.subtotal)
                .then_with(|| left.app.owner.cmp(&right.app.owner))
        });
        ranking
            .missing
            .sort_unstable_by_key(|&(reason, _)| missing_priority(reason));
        ranking.status = if !ranking.leaders.is_empty() {
            LeaderStatus::Ranked
        } else if !ranking.partial.is_empty() {
            LeaderStatus::Partial
        } else if let Some(&(reason, _)) = ranking.missing.first() {
            LeaderStatus::Missing(reason)
        } else {
            match self.skipped {
                [0, 0, 0] => LeaderStatus::NoActivity,
                [0, 0, _] => LeaderStatus::Missing(Missing::Unavailable),
                [0, _, _] => LeaderStatus::Missing(Missing::Stale),
                [_, _, _] => LeaderStatus::Missing(Missing::PermissionDenied),
            }
        };
        ranking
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
