use super::{
    AlertOptOut, DiagnosisPreferences, Disk, MAX_SUMMARIES, Mailbox, SpikeSummary, State,
    StoreStatus,
};
use crate::preferences::diagnosis::disk::SettingsError;
use std::{
    io,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const EXPIRY_RETRY: Duration = Duration::from_secs(60);

pub(super) struct Work {
    pub(super) generation: Arc<()>,
    pub(super) action: Action,
}

pub(super) enum Action {
    Settings(Settings),
    EraseExpired,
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
    Summaries(io::Result<Option<Vec<SpikeSummary>>>),
}

pub(in crate::preferences::diagnosis) fn run(
    mut disk: Disk,
    mailbox: &Mailbox,
    (clock, notify): (&dyn Fn() -> SystemTime, impl Fn()),
) -> io::Result<()> {
    while let Some(work) = mailbox.next_work(clock)? {
        let result = match work.action {
            Action::Settings(settings) => {
                let result = disk.apply_settings(settings.preferences, settings.erase);
                Change::Settings(settings, result)
            }
            Action::EraseExpired => Change::Summaries(disk.erase().map(|()| Some(Vec::new()))),
            Action::Summaries { current, added } => {
                Change::Summaries(save_summaries(&mut disk, current, (added, clock)))
            }
        };
        let now = clock();
        let publish = mailbox.lock()?.finish(&work.generation, result, now);
        if publish {
            notify();
        }
    }
    let state = mailbox.lock()?;
    match (&state.status, &state.alert_opt_out) {
        (StoreStatus::Failed(error), _) | (_, AlertOptOut::Failed { error, .. }) => {
            Err(io::Error::new(error.kind(), Arc::clone(error)))
        }
        (StoreStatus::Ready, AlertOptOut::Ready) => Ok(()),
        (StoreStatus::Saving, _) | (_, AlertOptOut::Saving(_)) => {
            Err(io::Error::other("diagnosis writer stopped before saving"))
        }
    }
}

impl State {
    fn finish(&mut self, generation: &Arc<()>, result: Change, now: SystemTime) -> bool {
        let current = Arc::ptr_eq(&self.generation, generation);
        match result {
            Change::Settings(settings, result) => {
                self.finish_settings(settings, result, (current, now))
            }
            Change::Summaries(Ok(Some(summaries))) => {
                // Record the disk effect even when a new generation hides these rows.
                self.summaries = summaries;
                self.expiry_retry = None;
                current
            }
            Change::Summaries(Err(error)) if current => {
                self.expiry_retry = Some(Instant::now() + EXPIRY_RETRY);
                self.fail(Arc::new(error));
                true
            }
            Change::Summaries(Ok(None) | Err(_)) => false,
        }
    }

    fn finish_settings(
        &mut self,
        settings: Settings,
        result: Result<(), SettingsError>,
        (current, now): (bool, SystemTime),
    ) -> bool {
        let (saved, error) = match result {
            Ok(()) => (true, None),
            Err(SettingsError::Save(error)) => (false, Some(Arc::new(error))),
            Err(SettingsError::AfterSave(error)) => (true, Some(Arc::new(error))),
        };
        let mut alert_changed = false;
        if saved
            && !settings.preferences.notify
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
                    restart_risk: true,
                },
                None => AlertOptOut::Ready,
            };
            alert_changed = true;
        }
        if settings.erase && error.is_none() {
            self.summaries.clear();
            self.expiry_retry = None;
            if current {
                self.erase_required = false;
                self.resume_recording(now);
            }
        }
        if !current {
            return alert_changed;
        }
        match error {
            Some(_) if !saved && settings.opt_out.is_some() && !settings.erase => {
                self.disarm_recording();
                if !self.save_settings && matches!(self.status, StoreStatus::Saving) {
                    self.status = StoreStatus::Ready;
                }
            }
            Some(error) => self.fail(error),
            None if self.save_settings => return alert_changed,
            None if !matches!(self.status, StoreStatus::Failed(_)) => {
                if matches!(self.alert_opt_out, AlertOptOut::Ready) {
                    self.resume_recording(now);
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
