#[cfg(test)]
mod recovery13;

use super::{
    AlertOptOut, Close, DiagnosisPreferences, Directory, Disk, EXPIRY_RETRY, MAX_SUMMARIES,
    Mailbox, Recovery, SpikeSummary, State, StoreFailure, StoreStatus,
};
use crate::preferences::diagnosis::{RETENTION, disk::SettingsError};
use std::{
    io,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub(super) struct Work {
    pub(super) generation: Arc<()>,
    pub(super) action: Action,
}

pub(super) enum Action {
    Settings(Settings),
    EraseExpired,
    RecoverOff,
    Reload,
    Summaries {
        current: Vec<SpikeSummary>,
        added: Option<SpikeSummary>,
    },
}

pub(super) struct Settings {
    pub(super) preferences: DiagnosisPreferences,
    pub(super) erase: bool,
    pub(super) opt_out: Option<Arc<()>>,
}

enum Change {
    Settings(Settings, Result<(), SettingsError>),
    RecoveredOff(io::Result<()>),
    Reload(Result<Vec<SpikeSummary>, StoreFailure>),
    Summaries {
        result: Result<Option<Vec<SpikeSummary>>, StoreFailure>,
        expiry_only: bool,
    },
}

pub(in crate::preferences::diagnosis) fn run(
    mut disk: Disk,
    mailbox: &Mailbox,
    (clock, notify): (&dyn Fn() -> SystemTime, impl Fn()),
) -> io::Result<()> {
    let write_failure = |error| StoreFailure::Write(Arc::new(error));
    while let Some(work) = mailbox.next_work(clock)? {
        let result = match work.action {
            Action::Settings(settings) => {
                let result = disk.apply_settings(settings.preferences, settings.erase);
                Change::Settings(settings, result)
            }
            Action::EraseExpired => Change::Summaries {
                result: disk
                    .erase()
                    .map(|()| Some(Vec::new()))
                    .map_err(write_failure),
                expiry_only: false,
            },
            Action::RecoverOff => Change::RecoveredOff(disk.recover_record_opt_out()),
            Action::Reload => Change::Reload(disk.reload_summaries(clock())),
            Action::Summaries { current, added } => Change::Summaries {
                expiry_only: added.is_none(),
                result: save_summaries(&mut disk, current, (added, clock)).map_err(write_failure),
            },
        };
        let now = clock();
        let publish = mailbox
            .lock()?
            .finish(&work.generation, result, (now, disk.directory()));
        if publish {
            notify();
        }
    }
    let state = mailbox.lock()?;
    let shutdown = matches!(state.closed, Some(Close::Shutdown));
    let recover = shutdown && state.recording_opt_out.is_some();
    let erase_committed_off = shutdown
        && matches!(state.recovery, Recovery::EraseOff { .. })
        && state.saved.is_some_and(|saved| !saved.record_spikes);
    let result = state.shutdown_result();
    drop(state);
    if recover {
        // With submissions closed, a failed in-flight write cannot miss this retry.
        disk.recover_record_opt_out()?;
        disk.directory().finish_record_opt_out()?;
    } else if erase_committed_off {
        // Consent is already saved. Retry only cleanup and keep the shutdown error.
        return result.and(disk.erase().and(disk.clean_staging()));
    }
    result
}

impl State {
    fn shutdown_result(&self) -> io::Result<()> {
        if let Some(error) = &self.settings_error {
            return Err(io::Error::new(error.kind(), Arc::clone(error)));
        }
        match (&self.status, &self.alert_opt_out) {
            (StoreStatus::Failed(error), _) => {
                Err(io::Error::new(error.kind(), Arc::clone(error.error())))
            }
            (_, AlertOptOut::Failed { error, .. }) => {
                Err(io::Error::new(error.kind(), Arc::clone(error)))
            }
            (StoreStatus::Ready, AlertOptOut::Ready) => Ok(()),
            (StoreStatus::Saving, _) | (_, AlertOptOut::Saving(_)) => {
                Err(io::Error::other("diagnosis writer stopped before saving"))
            }
        }
    }

    pub(super) fn expiry_wait(&self, now: SystemTime) -> Option<Duration> {
        let delay = if matches!(
            self.recovery,
            Recovery::EraseOff { .. } | Recovery::AccessFailed | Recovery::Reload
        ) || self
            .summaries
            .iter()
            .any(|summary| !summary.retained_at(now))
        {
            Duration::ZERO
        } else {
            self.summaries
                .last()?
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

    fn finish(
        &mut self,
        generation: &Arc<()>,
        result: Change,
        (now, directory): (SystemTime, &Directory),
    ) -> bool {
        let current = Arc::ptr_eq(&self.generation, generation);
        match result {
            Change::Settings(settings, result) => {
                self.finish_settings(settings, result, (current, now, directory))
            }
            Change::RecoveredOff(result) => self.finish_off_recovery(result, current, directory),
            Change::Reload(result) => {
                if current {
                    self.finish_summary_reload(result.as_ref().map(|_| ()));
                }
                self.finish_summaries(result.map(Some), (current, false))
            }
            Change::Summaries {
                result,
                expiry_only,
            } => self.finish_summaries(result, (current, expiry_only)),
        }
    }

    fn finish_summaries(
        &mut self,
        result: Result<Option<Vec<SpikeSummary>>, StoreFailure>,
        (current, expiry_only): (bool, bool),
    ) -> bool {
        match result {
            Ok(Some(summaries)) => {
                // Record the disk effect even when a new generation hides these rows.
                self.summaries = summaries;
                if current {
                    self.expiry_retry = None;
                    if expiry_only && matches!(self.recovery, Recovery::ExpiryFailed) {
                        // Keep the original failure for shutdown and leave recording stopped.
                        self.recovery = Recovery::SummariesRestored;
                    }
                }
                current && self.saved.is_some()
            }
            Err(error) if current => {
                self.expiry_retry = Some(Instant::now() + EXPIRY_RETRY);
                if self.saved.is_none() {
                    // Retention failures must not replace the startup consent error.
                    return false;
                }
                // A failed cleanup also loses any appends queued during its write.
                let expiry_only = expiry_only && self.pending.is_empty();
                if !expiry_only
                    || !matches!(self.status, StoreStatus::Failed(_))
                    || matches!(self.recovery, Recovery::SummariesRestored)
                {
                    self.fail(error);
                    if expiry_only {
                        self.recovery = Recovery::ExpiryFailed;
                    }
                }
                true
            }
            Ok(None) | Err(_) => false,
        }
    }

    fn finish_settings(
        &mut self,
        settings: Settings,
        result: Result<(), SettingsError>,
        (current, now, directory): (bool, SystemTime, &Directory),
    ) -> bool {
        self.saving_recording = false;
        // Track the actual disk effect even when a later step failed.
        let (saved, mut error) = match result {
            Ok(()) => {
                self.saved = Some(settings.preferences);
                (true, None)
            }
            Err(SettingsError::Save(error)) => (false, Some(Arc::new(error))),
            Err(SettingsError::Removed(error)) => {
                self.saved = Some(DiagnosisPreferences::default());
                (false, Some(Arc::new(error)))
            }
            Err(SettingsError::AfterSave(error)) => {
                self.saved = Some(DiagnosisPreferences {
                    record_spikes: false,
                    ..settings.preferences
                });
                (true, Some(Arc::new(error)))
            }
        };
        self.settings_error = error.as_ref().filter(|_| !saved).cloned();
        let mut alert_changed = false;
        if self.saved.is_some_and(|s| !s.notify)
            && let AlertOptOut::Failed { restart_risk, .. } = &mut self.alert_opt_out
        {
            // An incidental save may fix the disk bit, not acknowledge the failed attempt.
            alert_changed = std::mem::take(restart_risk);
        }
        let opt_out = matches!(
            (&self.alert_opt_out, &settings.opt_out),
            (AlertOptOut::Saving(current), Some(sent)) if Arc::ptr_eq(current, sent)
        );
        if opt_out {
            self.alert_opt_out = match error.as_ref().filter(|_| !saved) {
                Some(error) => AlertOptOut::Failed {
                    error: Arc::clone(error),
                    restart_risk: self.saved.is_none_or(|s| s.notify),
                },
                None => AlertOptOut::Ready,
            };
            alert_changed = true;
        }
        if settings.erase && error.is_none() {
            self.summaries.clear();
            if current {
                // A newer OFF can only acknowledge under this same lock.
                match self.finish_record_opt_out(directory) {
                    Ok(()) => {
                        self.erase_required = false;
                        self.recovery = Recovery::None;
                        self.expiry_retry = None;
                        self.resume_recording(now);
                    }
                    Err(failure) => error = Some(Arc::new(failure)),
                }
            }
        }
        if !current {
            return alert_changed;
        }
        match error {
            Some(_) if !settings.erase => {
                // A settings-only failure does not change summary access or consent.
                if opt_out {
                    self.disarm_recording();
                } else if self.save_settings && self.preferences.record_spikes {
                    // A queued write supersedes this unacknowledged settings change.
                    return alert_changed;
                }
                if !self.save_settings && matches!(self.status, StoreStatus::Saving) {
                    self.status = StoreStatus::Ready;
                }
            }
            Some(error) => {
                if !settings.preferences.record_spikes && self.recording_opt_out.is_some() {
                    self.defer_off_recovery();
                }
                self.fail(StoreFailure::Write(error));
            }
            None if !matches!(self.status, StoreStatus::Failed(_)) => {
                if matches!(self.alert_opt_out, AlertOptOut::Ready) {
                    self.resume_recording(now);
                }
                // A queued menu change delays the saved status, not recording.
                if self.save_settings {
                    return alert_changed;
                }
                self.status = StoreStatus::Ready;
            }
            None => {}
        }
        true
    }
}

fn save_summaries(
    disk: &mut Disk,
    mut current: Vec<SpikeSummary>,
    (added, clock): (Option<SpikeSummary>, &dyn Fn() -> SystemTime),
) -> io::Result<Option<Vec<SpikeSummary>>> {
    #[cfg(test)]
    if added.is_some() {
        disk.pause_write()?;
    }
    let now = clock();
    let previous_len = current.len();
    current.retain(|summary| summary.retained_at(now));
    let added = added.filter(|summary| summary.retained_at(now));
    if current.len() == previous_len && added.is_none() {
        return Ok(None);
    }
    current.extend(added);
    current.sort_by_key(|summary| std::cmp::Reverse(summary.reading.first_at));
    if current.len() > MAX_SUMMARIES {
        return Err(io::Error::other("too many diagnosis events in 24 hours"));
    }
    disk.save_summaries(&current)?;
    Ok(Some(current))
}
