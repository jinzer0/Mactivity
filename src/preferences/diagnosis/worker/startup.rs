use super::{
    AlertOptOut, DiagnosisPreferences, Directory, Disk, EXPIRY_RETRY, RecordingOptOut, Recovery,
    State, StoreFailure, StoreStatus,
};
use std::{
    collections::VecDeque,
    io,
    sync::Arc,
    time::{Instant, SystemTime},
};

impl State {
    pub(in crate::preferences::diagnosis) fn load(disk: &Disk, now: SystemTime) -> Self {
        let mut state = Self {
            preferences: DiagnosisPreferences::default(),
            saved: None,
            settings_error: None,
            status: StoreStatus::Ready,
            alert_opt_out: AlertOptOut::Ready,
            recording_opt_out: None,
            generation: Arc::new(()),
            recording: None,
            summaries: Vec::new(),
            pending: VecDeque::new(),
            save_settings: false,
            saving_recording: false,
            erase_required: false,
            recovery: Recovery::None,
            expiry_retry: None,
            refresh: false,
            closed: None,
        };
        if let Err(error) = state.restore(disk, now) {
            state.fail(error);
        }
        state
    }

    fn restore(&mut self, disk: &Disk, now: SystemTime) -> Result<(), StoreFailure> {
        let access_failure = |error| StoreFailure::Access(Arc::new(error));
        let settings = disk.load_settings().map_err(access_failure);
        if let Ok(preferences) = settings {
            self.preferences = preferences;
            self.saved = Some(preferences);
        }
        let pending_off = disk
            .directory()
            .record_opt_out_pending()
            .map_err(access_failure)?;
        if pending_off || self.saved.is_some_and(|saved| !saved.record_spikes) {
            self.preferences.record_spikes = false;
            let cleanup = if pending_off {
                self.recording_opt_out = Some(RecordingOptOut::Marked);
                disk.recover_record_opt_out()
                    .and_then(|()| self.finish_record_opt_out(disk.directory()))
                    .map_err(|error| StoreFailure::Write(Arc::new(error)))
            } else {
                disk.erase()
                    .map_err(|error| StoreFailure::Write(Arc::new(error)))
                    .and(disk.clean_staging().map_err(access_failure))
            };
            if cleanup.is_ok() {
                if let Some(saved) = &mut self.saved {
                    saved.record_spikes = false;
                }
            } else {
                self.erase_required = true;
                self.defer_off_recovery();
            }
            return settings.and(cleanup);
        }
        let expiry = disk
            .reload_summaries(now)
            .inspect_err(|error| {
                // A failed load leaves no deadline in memory. Retry cleanup, not consent.
                self.finish_summary_reload(Err(error));
                if !matches!(self.recovery, Recovery::None) {
                    self.expiry_retry = Some(Instant::now() + EXPIRY_RETRY);
                }
            })
            .map(|summaries| self.summaries = summaries);
        // Track deadlines even without readable consent; report the consent error first.
        settings.and(expiry)?;
        self.resume_recording(now);
        Ok(())
    }

    pub(super) fn defer_off_recovery(&mut self) {
        self.recovery = Recovery::EraseOff { acknowledge: true };
        self.expiry_retry = Some(Instant::now() + EXPIRY_RETRY);
    }

    pub(super) fn finish_off_recovery(
        &mut self,
        result: io::Result<()>,
        current: bool,
        directory: &Directory,
    ) -> bool {
        if result.is_ok()
            && let Some(saved) = &mut self.saved
        {
            saved.record_spikes = false;
        }
        if !current {
            return false;
        }
        let acknowledge = matches!(self.recovery, Recovery::EraseOff { acknowledge: true })
            && self.saved.is_some();
        match result.and_then(|()| self.finish_record_opt_out(directory)) {
            Ok(()) => {
                self.summaries.clear();
                self.erase_required = false;
                self.recovery = Recovery::None;
                self.expiry_retry = None;
                if acknowledge {
                    self.status = StoreStatus::Ready;
                    if self.saved == Some(self.preferences) {
                        self.settings_error = None;
                    }
                }
            }
            Err(error) => {
                self.expiry_retry = Some(Instant::now() + EXPIRY_RETRY);
                if acknowledge {
                    self.fail(StoreFailure::Write(Arc::new(error)));
                }
            }
        }
        self.saved.is_some()
    }

    pub(super) fn finish_summary_reload(&mut self, result: Result<(), &StoreFailure>) {
        self.recovery = match result {
            Ok(())
                if matches!(
                    (&self.recovery, &self.status),
                    (
                        Recovery::AccessFailed,
                        StoreStatus::Failed(StoreFailure::Access(_))
                    ) | (
                        Recovery::Reload,
                        StoreStatus::Failed(StoreFailure::Write(_))
                    )
                ) =>
            {
                Recovery::SummariesRestored
            }
            Ok(()) => Recovery::None,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => Recovery::None,
            Err(StoreFailure::Access(_)) if self.saved.is_some() => Recovery::AccessFailed,
            Err(StoreFailure::Access(_) | StoreFailure::Write(_)) => Recovery::Reload,
        };
    }
}
