//! Independent recipients, fenced by the same lock as epoch changes and close.
use super::LiveSession;
use crate::{
    dashboard_model::{
        DashboardSample, Resource, TrendKey,
        history::{HISTORY_SPAN, HistoricalRanking, LoadEvent, SampleKey},
    },
    preferences::diagnosis::{
        DiagnosisPreferences, DiagnosisSnapshot, DiagnosisStore, SpikeMeasurement, SpikeReading,
        SpikeSummary, SpikeValue,
    },
};
use mactivity::{
    apps::Owner,
    metrics::{Observation, Stamp},
};
use std::{io, sync::Arc, time::Instant};

/// Sampled before collecting. A toggle in either direction fences that recipient
/// without interrupting the other, even if the switch immediately flips back.
#[derive(Clone, Copy, Default)]
pub(super) struct Consent {
    recording: u64,
    alerts: u64,
}

pub(crate) struct Alert {
    generation: Arc<()>,
    pub event: LoadEvent,
}

struct SummaryLink {
    summary: SpikeSummary,
    stamp: mactivity::metrics::Stamp,
    key: Option<SampleKey>,
}

#[derive(Default)]
pub(super) struct Events {
    store: Option<DiagnosisStore>,
    preferences: DiagnosisPreferences,
    authorized: bool,
    consent: Consent,
    generation: Arc<()>,
    alerts: Vec<Alert>,
    summary_links: Vec<SummaryLink>,
}

impl Events {
    pub(super) const fn consent(&self) -> Consent {
        self.consent
    }

    pub(super) fn reset(&mut self) {
        self.summary_links.clear();
        self.invalidate_alerts();
    }

    fn invalidate_alerts(&mut self) {
        self.alerts.clear();
        self.generation = Arc::new(());
        self.consent.alerts = self.consent.alerts.wrapping_add(1);
    }

    fn invalidate_recording(&mut self) {
        self.consent.recording = self.consent.recording.wrapping_add(1);
        self.summary_links.clear();
    }

    fn settings(&mut self, preferences: DiagnosisPreferences) {
        if self.preferences.record_spikes != preferences.record_spikes {
            self.invalidate_recording();
        }
        if self.preferences.notify != preferences.notify {
            self.invalidate_alerts();
        }
        self.preferences = preferences;
    }

    fn prune(&mut self, now: Instant) {
        self.alerts.retain(|alert| {
            now.saturating_duration_since(alert.event.sample.stamp().at) <= HISTORY_SPAN
        });
    }

    pub(super) fn observe(&mut self, sample: &DashboardSample, consent: Consent) {
        let stamp = sample.stamp();
        self.prune(stamp.at);
        self.summary_links.retain(|link| {
            link.stamp.epoch == stamp.epoch
                && stamp.at.saturating_duration_since(link.stamp.at) <= HISTORY_SPAN
        });
        if sample.events().is_empty() {
            return;
        }
        if self.authorized && self.preferences.notify && self.consent.alerts == consent.alerts {
            self.alerts
                .extend(sample.events().iter().map(|event| Alert {
                    generation: Arc::clone(&self.generation),
                    event: event.clone(),
                }));
        }
        if self.preferences.record_spikes
            && self.consent.recording == consent.recording
            && let Some(store) = &self.store
            && let Err(error) = record(store, sample, &mut self.summary_links)
        {
            eprintln!("Mactivity 급등 요약을 저장할 수 없습니다: {error}");
        }
    }

    fn store(&self) -> io::Result<&DiagnosisStore> {
        self.store
            .as_ref()
            .ok_or_else(|| io::Error::other("diagnosis store unavailable"))
    }
}

fn record(
    store: &DiagnosisStore,
    publication: &DashboardSample,
    links: &mut Vec<SummaryLink>,
) -> io::Result<()> {
    // Read the actual writer token only at event production, never on UI drain
    // or every 100ms. append also validates the token and the consent UTC.
    let snapshot = store.snapshot()?;
    let Some(token) = snapshot.recording else {
        return Ok(());
    };
    for event in publication.events() {
        let (summary, observed) = summary(publication, event)?;
        if store.append(&token, summary.clone())? {
            // A wall-clock change can repeat a UTC timestamp. Never use a
            // persisted or ambiguous match to relabel a different publication.
            if let Some(existing) = links.iter_mut().find(|link| link.summary == summary) {
                existing.stamp = observed;
                existing.key = None;
            } else {
                let key = (!snapshot.summaries.contains(&summary)).then(|| event.sample.key());
                links.push(SummaryLink {
                    summary,
                    stamp: observed,
                    key,
                });
            }
        }
    }
    Ok(())
}

fn summary(publication: &DashboardSample, event: &LoadEvent) -> io::Result<(SpikeSummary, Stamp)> {
    let sample = &event.sample;
    // Match the keyed history selection, including its fallback for stale readings.
    let timeline = publication.timeline(&TrendKey::Resource(event.resource));
    let observed = timeline
        .points()
        .last()
        .filter(|point| point.key() == sample.key())
        .ok_or_else(|| io::Error::other("missing spike observation"))?
        .at();
    let offset = sample.stamp().at.saturating_duration_since(observed.at);
    let first_at = sample
        .wall_time()
        .checked_sub(offset)
        .ok_or_else(|| io::Error::other("invalid spike observation time"))?;
    let make = |measurement| SpikeReading {
        first_at,
        measurement,
        sustained_seconds: event.duration.as_secs(),
    };
    let summary = match event.resource {
        Resource::Cpu => {
            let Observation::Measured(percent) = sample.cpu_percent() else {
                return Err(io::Error::other("missing sustained CPU measurement"));
            };
            let reading = make(SpikeMeasurement::Measured(SpikeValue::CpuPercent(percent)));
            ranked(reading, sample.cpu_ranking(), SpikeValue::CpuPercent)
        }
        Resource::Ram => {
            let reading = make(match sample.used_bytes() {
                Observation::Measured(n) => SpikeMeasurement::Measured(SpikeValue::RamBytes(n)),
                Observation::Partial { .. } | Observation::Missing(_) => {
                    SpikeMeasurement::RamPressureOnly
                }
            });
            ranked(reading, sample.ram_ranking(), SpikeValue::RamBytes)
        }
        Resource::Gpu => Err(io::Error::other("unsupported load event")),
    }?;
    Ok((summary, observed))
}

fn ranked<T: Copy>(
    reading: SpikeReading,
    ranking: &HistoricalRanking<T>,
    value: fn(T) -> SpikeValue,
) -> io::Result<SpikeSummary> {
    let leaders: Vec<_> = ranking
        .leaders
        .iter()
        .filter_map(|leader| match &leader.app.owner {
            Owner::App(path) => Some((path.as_path(), value(leader.value))),
            Owner::System | Owner::Unassigned => None,
        })
        .collect();
    SpikeSummary::new(reading, &leaders)
}

impl LiveSession {
    pub(crate) fn attach_store(&self, store: DiagnosisStore) -> io::Result<()> {
        let mut state = self.0.mailbox.lock();
        if state.closed || state.events.store.is_some() {
            return Err(io::Error::other("session cannot attach diagnosis writer"));
        }
        let snapshot = store.snapshot()?;
        state.events.settings(snapshot.preferences);
        state.events.store = Some(store);
        Ok(())
    }

    pub(crate) fn finish_store(&self) -> io::Result<()> {
        let store = self.0.mailbox.lock().events.store.take();
        store.map_or(Ok(()), DiagnosisStore::shutdown)
    }

    pub(crate) fn diagnosis(&self) -> io::Result<DiagnosisSnapshot> {
        self.0.mailbox.lock().events.store()?.snapshot()
    }

    pub(crate) fn summary_history_key(
        &self,
        summary: &SpikeSummary,
        now: Instant,
    ) -> Option<SampleKey> {
        self.summary_history_link(summary, now).map(|(key, _)| key)
    }

    pub(crate) fn summary_history_link(
        &self,
        summary: &SpikeSummary,
        now: Instant,
    ) -> Option<(SampleKey, Instant)> {
        let state = self.0.mailbox.lock();
        if state.closed || state.sleeping {
            return None;
        }
        state
            .events
            .summary_links
            .iter()
            .find(|link| {
                link.summary == *summary
                    && link.stamp.epoch == state.epoch
                    && now.saturating_duration_since(link.stamp.at) <= HISTORY_SPAN
            })
            .and_then(|link| link.key.map(|key| (key, link.stamp.at)))
    }

    pub(crate) fn set_diagnosis_preferences(&self, prefs: DiagnosisPreferences) -> io::Result<()> {
        let mut state = self.0.mailbox.lock();
        if state.closed {
            return Err(io::Error::other("monitor closed"));
        }
        state.events.store()?.set_preferences(prefs)?;
        state.events.settings(prefs);
        Ok(())
    }

    pub(crate) fn clear_summaries(&self) -> io::Result<()> {
        let mut state = self.0.mailbox.lock();
        if state.closed {
            return Err(io::Error::other("monitor closed"));
        }
        state.events.store()?.clear()?;
        state.events.invalidate_recording();
        Ok(())
    }

    pub(crate) fn retry_alert_opt_out(&self) -> io::Result<()> {
        let state = self.0.mailbox.lock();
        if state.closed {
            return Err(io::Error::other("monitor closed"));
        }
        state.events.store()?.retry_alert_opt_out()
    }

    pub(crate) fn set_alert_permission(&self, authorized: bool) {
        let mut state = self.0.mailbox.lock();
        if !state.closed && state.events.authorized != authorized {
            state.events.invalidate_alerts();
            state.events.authorized = authorized;
        }
    }

    /// Drain from the app executor, independent of whether a view exists.
    pub(crate) fn take_alerts(&self, now: Instant) -> Vec<Alert> {
        let mut state = self.0.mailbox.lock();
        state.events.prune(now);
        std::mem::take(&mut state.events.alerts)
    }

    /// Recheck after asynchronous authorization and before OS dispatch/cooldown.
    pub(crate) fn accepts_alert(&self, alert: &Alert, now: Instant) -> bool {
        let state = self.0.mailbox.lock();
        let stamp = alert.event.sample.stamp();
        !state.closed
            && !state.sleeping
            && state.epoch == stamp.epoch
            && state.events.preferences.notify
            && state.events.authorized
            && Arc::ptr_eq(&state.events.generation, &alert.generation)
            && now.saturating_duration_since(stamp.at) <= HISTORY_SPAN
    }

    /// Delivered links depend on retained publications, not current consent.
    pub(crate) fn retains_alert_sample(&self, key: SampleKey, now: Instant) -> bool {
        let mut state = self.0.mailbox.lock();
        !state.closed
            && !state.sleeping
            && key.epoch() == state.epoch
            && state
                .history
                .view(Stamp {
                    at: now,
                    epoch: key.epoch(),
                })
                .get(key)
                .is_some()
    }

    pub(super) fn refresh_store(&self) {
        if let Some(store) = &self.0.mailbox.lock().events.store
            && let Err(error) = store.refresh()
        {
            eprintln!("Mactivity 급등 요약을 갱신할 수 없습니다: {error}");
        }
    }
}
