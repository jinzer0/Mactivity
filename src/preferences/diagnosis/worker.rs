mod startup;
mod write;

use super::{
    AlertOptOut, DiagnosisPreferences, DiagnosisSnapshot, Directory, Disk, MAX_SUMMARIES,
    Recording, SpikeSummary, StoreFailure, StoreStatus,
};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};
pub(super) use write::run;
use write::{Action, Settings, Work};

const EXPIRY_RETRY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
pub(super) enum Close {
    Drain,
    Shutdown,
}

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

    pub(super) fn close(&self, close: Close) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = Some(close);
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
            if state.closed.is_some() {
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordingOptOut {
    Marked,
    Unmarked,
}

enum Recovery {
    None,
    EraseOff { acknowledge: bool },
    Reload,
    AccessFailed,
    ExpiryFailed,
    SummariesRestored,
}

pub(super) struct State {
    preferences: DiagnosisPreferences,
    saved: Option<DiagnosisPreferences>,
    settings_error: Option<Arc<io::Error>>,
    status: StoreStatus,
    alert_opt_out: AlertOptOut,
    recording_opt_out: Option<RecordingOptOut>,
    generation: Arc<()>,
    recording: Option<Recording>,
    summaries: Vec<SpikeSummary>,
    pending: VecDeque<SpikeSummary>,
    save_settings: bool,
    saving_recording: bool,
    erase_required: bool,
    recovery: Recovery,
    expiry_retry: Option<Instant>,
    refresh: bool,
    closed: Option<Close>,
}

impl State {
    pub(super) fn snapshot(&self, now: SystemTime) -> DiagnosisSnapshot {
        let saved = self.saved.unwrap_or_default();
        DiagnosisSnapshot {
            preferences: self.preferences,
            settings_loaded: self.saved.is_some(),
            menu_save_failed: self.settings_error.is_some()
                && (self.preferences.show_menu != saved.show_menu
                    || self.preferences.menu_metric != saved.menu_metric),
            notify_save_failed: self.settings_error.is_some()
                && self.preferences.notify != saved.notify,
            status: self.status.clone(),
            summaries_restored: matches!(self.recovery, Recovery::SummariesRestored)
                && self.preferences.record_spikes
                && self.recording.is_none()
                && !self.erase_required,
            alert_opt_out: self.alert_opt_out.clone(),
            recording_restart_risk: (saved.record_spikes || self.saving_recording)
                && self.recording_opt_out == Some(RecordingOptOut::Unmarked),
            recording_stopped: self.preferences.record_spikes
                && saved.record_spikes
                && self.recording.is_none()
                && !self.erase_required,
            recording: self.recording.clone(),
            summaries: if self.saved.is_some()
                && self.preferences.record_spikes
                && !self.erase_required
            {
                self.summaries
                    .iter()
                    .filter(|summary| summary.retained_at(now))
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            },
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
        match &mut self.recovery {
            Recovery::EraseOff { acknowledge } => {
                *acknowledge = false;
                // The queued settings write can run now without accelerating
                // the already deferred OFF recovery.
                return;
            }
            Recovery::Reload | Recovery::AccessFailed | Recovery::ExpiryFailed => {
                self.recovery = Recovery::None;
            }
            Recovery::None | Recovery::SummariesRestored => {}
        }
        self.expiry_retry = None;
    }

    pub(super) fn set_preferences(
        &mut self,
        preferences: DiagnosisPreferences,
        directory: &Directory,
    ) -> io::Result<()> {
        self.require_loaded_settings()?;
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
            if !preferences.record_spikes {
                // A failed write can leave an earlier marker on the original
                // directory. Keep tracking it so reconsent can remove it.
                self.recording_opt_out = Some(match directory.mark_record_opt_out() {
                    Ok(()) => RecordingOptOut::Marked,
                    Err(_) => self.recording_opt_out.unwrap_or(RecordingOptOut::Unmarked),
                });
            }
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

    fn require_loaded_settings(&self) -> io::Result<()> {
        self.saved
            .map(|_| ())
            .ok_or_else(|| io::Error::other("diagnosis settings were not loaded"))
    }

    pub(super) fn clear(&mut self) -> io::Result<()> {
        self.require_loaded_settings()?;
        self.require_erase();
        self.save_settings = true;
        self.status = StoreStatus::Saving;
        Ok(())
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
            let erase = self.erase_required && healthy;
            let record_spikes = self.preferences.record_spikes
                && (healthy
                    || (!self.erase_required && self.saved.is_some_and(|s| s.record_spikes)));
            self.saving_recording = record_spikes;
            Action::Settings(Settings {
                preferences: DiagnosisPreferences {
                    record_spikes,
                    ..self.preferences
                },
                erase,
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
            if matches!(self.recovery, Recovery::EraseOff { .. }) {
                Action::RecoverOff
            } else if self.erase_required {
                // An earlier erase may have removed the file before a later
                // step failed. Never rewrite rows the user already deleted.
                Action::EraseExpired
            } else if matches!(self.recovery, Recovery::Reload | Recovery::AccessFailed) {
                Action::Reload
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

    fn resume_recording(&mut self, now: SystemTime) {
        if self.preferences.record_spikes
            && self.saved.is_some_and(|saved| saved.record_spikes)
            && !self.erase_required
            && self.recording_opt_out.is_none()
            && self.recording.is_none()
        {
            self.recording = Some(Recording {
                generation: Arc::clone(&self.generation),
                since: now,
            });
        }
    }

    fn fail(&mut self, error: StoreFailure) {
        self.disarm_recording();
        if matches!(
            self.recovery,
            Recovery::ExpiryFailed | Recovery::SummariesRestored
        ) {
            self.recovery = Recovery::None;
        }
        self.status = StoreStatus::Failed(error);
    }

    fn finish_record_opt_out(&mut self, directory: &Directory) -> io::Result<()> {
        if self.recording_opt_out == Some(RecordingOptOut::Marked) {
            directory.finish_record_opt_out()?;
        }
        self.recording_opt_out = None;
        Ok(())
    }
}
