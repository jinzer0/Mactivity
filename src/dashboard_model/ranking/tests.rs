use super::*;
use crate::{dashboard_model::WindowState, fixtures::DiagnosisFixture};
use mactivity::{sampling::SampleInterval, system::MemoryPressure};
use std::time::{Duration, Instant};

mod browsing;
mod readings;

fn owner(path: &str) -> Owner {
    Owner::App(path.into())
}

fn browser() -> Owner {
    owner("/Fixture/Browser.app")
}

fn editor() -> Owner {
    owner("/Fixture/Editor.app")
}

#[derive(Clone, Copy)]
struct Clock(Instant);

impl Clock {
    fn at(self, ms: u64) -> Stamp {
        Stamp {
            at: self.0 + Duration::from_millis(ms),
            epoch: 0,
        }
    }
}

fn leaders<T: Copy>(ranking: &AppRanking<T>) -> Vec<(Owner, T)> {
    ranking
        .leaders
        .iter()
        .map(|entry| (entry.app.owner.clone(), entry.value))
        .collect()
}

fn rows(window: &WindowState, r: Resource, sample: &DashboardSample, query: &str) -> Vec<Owner> {
    window
        .rows(r, sample, query)
        .into_iter()
        .map(|app| app.owner().clone())
        .collect()
}

#[test]
fn diagnosis_owner_order() {
    let clock = Clock(Instant::now());
    browsing::crossover_ignores_browsing(clock);
    readings::only_valid_complete_positive_apps_lead(clock);
    readings::exact_freshness_and_empty_states(clock);
    browsing::selection_and_order_cache_age_independently(clock);
}

fn config(clock: Clock, end: u64) -> DiagnosisFixture {
    DiagnosisFixture {
        cadence: SampleInterval::from_millis(1_000).unwrap(),
        cpu: (
            Interval::between(clock.at(end - 1_000), clock.at(end)).unwrap(),
            Observation::Measured(90.0),
        ),
        used_bytes: Observation::Measured(6_400_000_000),
        pressure: (
            clock.at(end - 100),
            Observation::Measured(MemoryPressure::Critical),
        ),
        absent_app: None,
    }
}
