mod write;

use super::{
    AlertOptOut, DiagnosisPreferences, DiagnosisSnapshot, Disk, MAX_SUMMARIES, RETENTION,
    Recording, SpikeSummary, StoreStatus,
};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};
pub(super) use write::run;
use write::{Action, Settings, Work};

pub(super) struct Mailbox {
    state: Mutex<State>,
    changed: Condvar,
}

impl Mailbox {
    pub(super) const fn new(state: State) -> Self {
        Self {
            state: Mutex::new(state),
            changed: Condvar::new(),
        }
    }

    pub(super) fn lock(&self) -> io::Result<MutexGuard<'_, State>> {
        self.state.lock().map_err(lock_error)
    }

    pub(super) fn wake(&self) {
        self.changed.notify_one();
    }

    pub(super) fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.wake();
    }

    fn next_work(&self, clock: &dyn Fn() -> SystemTime) -> io::Result<Option<Work>> {
        loop {
            let now = clock();
            let mut state = self.lock()?;
            if std::mem::take(&mut state.refresh) {
                state.expiry_retry = None;
                continue;
            }
            if let Some(work) = state.next_work(now) {
                return Ok(Some(work));
            }
            if state.closed {
                return Ok(None);
            }
            match state.expiry_wait(now) {
                Some(delay) => drop(
                    self.changed
                        .wait_timeout(state, delay)
                        .map_err(lock_error)?,
                ),
                None => drop(self.changed.wait(state).map_err(lock_error)?),
            }
        }
    }
}

fn lock_error<T>(_: PoisonError<T>) -> io::Error {
    io::Error::other("diagnosis mailbox poisoned")
}

pub(super) struct State {
    preferences: DiagnosisPreferences,
    status: StoreStatus,
    alert_opt_out: AlertOptOut,
    generation: Arc<()>,
    recording: Option<Recording>,
    summaries: Vec<SpikeSummary>,
    pending: VecDeque<SpikeSummary>,
    save_settings: bool,
    erase_required: bool,
    expiry_retry: Option<Instant>,
    refresh: bool,
    closed: bool,
}

impl State {
    pub(super) fn load(disk: &Disk, now: SystemTime) -> Self {
        let mut state = Self {
            preferences: DiagnosisPreferences::default(),
            status: StoreStatus::Ready,
            alert_opt_out: AlertOptOut::Ready,
            generation: Arc::new(()),
            recording: None,
            summaries: Vec::new(),
            pending: VecDeque::new(),
            save_settings: false,
            erase_required: false,
            expiry_retry: None,
            refresh: false,
            closed: false,
        };
        let loaded = (|| {
            state.preferences = disk.load_settings()?;
            if state.preferences.record_spikes {
                state.summaries = disk.load_summaries(now)?;
                state.resume_recording(now);
            } else {
                disk.erase()?;
            }
            Ok(())
        })();
        if let Err(error) = loaded {
            state.fail(Arc::new(error));
        }
        state
    }

    pub(super) fn snapshot(&self, now: SystemTime) -> DiagnosisSnapshot {
        DiagnosisSnapshot {
            preferences: self.preferences,
            status: self.status.clone(),
            alert_opt_out: self.alert_opt_out.clone(),
            recording: self.recording.clone(),
            summaries: self
                .summaries
                .iter()
                .filter(|summary| !self.erase_required && summary.retained_at(now))
                .cloned()
                .collect(),
        }
    }

    fn disarm_recording(&mut self) {
        self.generation = Arc::new(());
        self.recording = None;
        self.pending.clear();
    }

    fn require_erase(&mut self) {
        self.disarm_recording();
        self.erase_required = true;
        self.expiry_retry = None;
    }

    pub(super) fn set_preferences(&mut self, preferences: DiagnosisPreferences) -> io::Result<()> {
        if preferences.notify && matches!(self.alert_opt_out, AlertOptOut::Failed { .. }) {
            return Err(io::Error::other("first finish saving notification opt-out"));
        }
        if self.preferences.notify != preferences.notify {
            self.alert_opt_out = if preferences.notify {
                AlertOptOut::Ready
            } else {
                AlertOptOut::Saving(Arc::new(()))
            };
        }
        if self.preferences.record_spikes != preferences.record_spikes {
            self.require_erase();
            self.status = StoreStatus::Saving;
        } else if !matches!(self.status, StoreStatus::Failed(_)) {
            self.status = StoreStatus::Saving;
        }
        self.preferences = preferences;
        self.save_settings = true;
        Ok(())
    }

    pub(super) fn retry_alert_opt_out(&mut self) {
        if matches!(self.alert_opt_out, AlertOptOut::Failed { .. }) {
            self.alert_opt_out = AlertOptOut::Saving(Arc::new(()));
            self.save_settings = true;
        }
    }

    pub(super) fn clear(&mut self) {
        self.require_erase();
        self.save_settings = true;
        self.status = StoreStatus::Saving;
    }

    pub(super) const fn refresh(&mut self) {
        self.refresh = true;
    }

    pub(super) fn enqueue(&mut self, token: &Recording, summary: SpikeSummary) -> io::Result<bool> {
        if self.recording.is_none() || !Arc::ptr_eq(&self.generation, &token.generation) {
            return Ok(false);
        }
        if self.pending.len() == MAX_SUMMARIES {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "diagnosis writer queue full",
            ));
        }
        self.pending.push_back(summary);
        Ok(true)
    }

    fn next_work(&mut self, now: SystemTime) -> Option<Work> {
        let action = if std::mem::take(&mut self.save_settings) {
            // An unrelated preference edit can still save while a recording
            // error is shown, but cannot silently retry or reactivate recording.
            let healthy = !matches!(self.status, StoreStatus::Failed(_));
            Action::Settings(Settings {
                preferences: DiagnosisPreferences {
                    record_spikes: self.preferences.record_spikes && healthy,
                    ..self.preferences
                },
                erase: self.erase_required && healthy,
                opt_out: match &self.alert_opt_out {
                    AlertOptOut::Saving(token) => Some(Arc::clone(token)),
                    AlertOptOut::Ready | AlertOptOut::Failed { .. } => None,
                },
            })
        } else {
            let added = self.pending.pop_front();
            if added.is_none() && self.expiry_wait(now) != Some(Duration::ZERO) {
                return None;
            }
            if self.erase_required {
                // An earlier erase may have removed the file before a later
                // step failed. Never rewrite rows the user already deleted.
                Action::EraseExpired
            } else {
                Action::Summaries {
                    current: self.summaries.clone(),
                    added,
                }
            }
        };
        Some(Work {
            generation: Arc::clone(&self.generation),
            action,
        })
    }

    fn expiry_wait(&self, now: SystemTime) -> Option<Duration> {
        let oldest = self.summaries.last()?;
        let delay = if self
            .summaries
            .iter()
            .any(|summary| !summary.retained_at(now))
        {
            Duration::ZERO
        } else {
            oldest
                .reading
                .first_at
                .checked_add(RETENTION)?
                .duration_since(now)
                .unwrap_or_default()
        };
        Some(self.expiry_retry.map_or(delay, |retry| {
            delay.max(retry.saturating_duration_since(Instant::now()))
        }))
    }

    fn resume_recording(&mut self, now: SystemTime) {
        if self.preferences.record_spikes && self.recording.is_none() {
            self.recording = Some(Recording {
                generation: Arc::clone(&self.generation),
                since: now,
            });
        }
    }

    fn fail(&mut self, error: Arc<io::Error>) {
        self.disarm_recording();
        self.status = StoreStatus::Failed(error);
    }
}
