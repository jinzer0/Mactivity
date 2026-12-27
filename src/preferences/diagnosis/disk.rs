mod record;

use super::{DiagnosisPreferences, MAX_SUMMARIES, MenuMetric, SpikeSummary, StoreFailure, invalid};
use crate::preferences::replace_contents;
use record::{RECORD_FIXED, RECORD_MAX, decode, encode};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

const SETTINGS: &str = "diagnosis-v1";
const SUMMARIES: &str = "spikes-v1";
const SETTINGS_TEMP: &str = ".diagnosis-v1.tmp";
const SUMMARIES_TEMP: &str = ".spikes-v1.tmp";
const PENDING_OFF: &str = ".diagnosis-v1.pending-off";
const SETTINGS_TAG: [u8; 4] = *b"MDP\x01";
const SUMMARIES_TAG: [u8; 4] = *b"MDS\x01";
const HEADER: usize = 8; // Tag/version followed by a little-endian u32 byte length.
const SETTINGS_LEN: usize = 2;
const SUMMARIES_MAX: usize = MAX_SUMMARIES * (2 + RECORD_MAX);

pub(super) struct Disk {
    directory: Directory,
    #[cfg(test)]
    pub(super) probe: Option<super::WriteProbe>,
}

#[derive(Clone)]
pub(super) struct Directory {
    path: PathBuf,
    root: PathBuf,
}

impl Directory {
    fn path(&self, name: &str) -> io::Result<PathBuf> {
        let current = fs::metadata(&self.path)?;
        let root = fs::metadata(&self.root)?;
        if (current.dev(), current.ino()) != (root.dev(), root.ino()) {
            return Err(io::Error::other("diagnosis directory replaced"));
        }
        Ok(self.root.join(name))
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.path(name)?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub(super) fn mark_record_opt_out(&self) -> io::Result<()> {
        // Presence is the entire intent. A single metadata operation is enough
        // for process exit; no summary writer, data write or fsync to wait for.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.path(PENDING_OFF)?)
        {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn record_opt_out_pending(&self) -> io::Result<bool> {
        match fs::symlink_metadata(self.path(PENDING_OFF)?) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn finish_record_opt_out(&self) -> io::Result<()> {
        self.remove(PENDING_OFF)
    }
}

pub(super) enum SettingsError {
    Save(io::Error),
    Removed(io::Error),
    AfterSave(io::Error),
}

impl Disk {
    pub(super) fn new(directory: &Path) -> Self {
        Self {
            directory: Directory {
                path: directory.to_owned(),
                root: directory.to_owned(),
            },
            #[cfg(test)]
            probe: None,
        }
    }

    /// Lock the directory itself: every data file can be replaced or removed.
    /// Closing the last handle (including on process death) releases the lock.
    pub(super) fn claim(&mut self) -> io::Result<File> {
        fs::create_dir_all(&self.directory.path)?;
        let directory = File::open(&self.directory.path)?;
        directory.try_lock()?;
        let locked = directory.metadata()?;
        // macOS resolves /.vol by identity. A rename between the check and
        // staging, cleanup or commit cannot redirect I/O to the new owner.
        self.directory.root = PathBuf::from(format!("/.vol/{}/{}", locked.dev(), locked.ino()));
        let root = fs::metadata(&self.directory.root)?;
        if (root.dev(), root.ino()) != (locked.dev(), locked.ino()) {
            return Err(io::Error::other(
                "cannot resolve locked diagnosis directory",
            ));
        }
        Ok(directory)
    }

    pub(super) const fn directory(&self) -> &Directory {
        &self.directory
    }

    pub(super) fn clean_staging(&self) -> io::Result<()> {
        self.directory
            .remove(SUMMARIES_TEMP)
            .and(self.directory.remove(SETTINGS_TEMP))
    }

    pub(super) fn load_settings(&self) -> io::Result<DiagnosisPreferences> {
        Ok(self.load_saved_settings()?.unwrap_or_default())
    }

    fn load_saved_settings(&self) -> io::Result<Option<DiagnosisPreferences>> {
        let path = self.directory.path(SETTINGS)?;
        let Some((mut file, len)) = open(&path, SETTINGS_TAG, SETTINGS_LEN)? else {
            return Ok(None);
        };
        if len != SETTINGS_LEN {
            return Err(invalid("invalid diagnosis preferences length"));
        }
        let [flags, metric] = read_array(&mut file)?;
        if flags & !0b111 != 0 {
            return Err(invalid("unknown diagnosis preference flags"));
        }
        Ok(Some(DiagnosisPreferences {
            show_menu: flags & 0b001 != 0,
            notify: flags & 0b010 != 0,
            record_spikes: flags & 0b100 != 0,
            menu_metric: match metric {
                0 => MenuMetric::Cpu,
                1 => MenuMetric::Memory,
                2 => MenuMetric::Power,
                _ => return Err(invalid("unknown menu metric")),
            },
        }))
    }

    pub(super) fn apply_settings(
        &self,
        preferences: DiagnosisPreferences,
        erase: bool,
    ) -> Result<(), SettingsError> {
        if !erase {
            return self.save_settings(preferences).map_err(SettingsError::Save);
        }
        // Persist a fail-closed choice before erasing. If clear succeeds,
        // restore the prior choice; a failed delete stays opted out on disk.
        let disabled = DiagnosisPreferences {
            record_spikes: false,
            ..preferences
        };
        let off = self.save_settings(disabled).map_err(|error| {
            if matches!(self.load_saved_settings(), Ok(Some(saved)) if !saved.record_spikes) {
                return SettingsError::Save(error);
            }
            // If replacement is unavailable, removing stale consent is still
            // safer than leaving it enabled. Do not report the save as success.
            match self.directory.remove(SETTINGS) {
                Ok(()) => SettingsError::Removed(error),
                Err(fallback) => SettingsError::Save(io::Error::new(
                    error.kind(),
                    format!("{error}; could not remove stale diagnosis preferences: {fallback}"),
                )),
            }
        });
        let erased = self.erase();
        off?;
        erased.map_err(SettingsError::AfterSave)?;
        if preferences.record_spikes {
            self.save_settings(preferences)
                .map_err(SettingsError::AfterSave)?;
        }
        Ok(())
    }

    pub(super) fn recover_record_opt_out(&self) -> io::Result<()> {
        let off = self.load_settings().and_then(|saved| {
            if saved.record_spikes {
                self.save_settings(DiagnosisPreferences {
                    record_spikes: false,
                    ..saved
                })?;
            }
            Ok(())
        });
        // A recovery attempt must not remove unrelated saved preferences.
        off.and(self.erase()).and(self.clean_staging())
    }

    fn save_settings(&self, preferences: DiagnosisPreferences) -> io::Result<()> {
        let flags = u8::from(preferences.show_menu)
            | (u8::from(preferences.notify) << 1)
            | (u8::from(preferences.record_spikes) << 2);
        let metric = match preferences.menu_metric {
            MenuMetric::Cpu => 0,
            MenuMetric::Memory => 1,
            MenuMetric::Power => 2,
        };
        let mut contents = [0; HEADER + SETTINGS_LEN];
        contents[..4].copy_from_slice(&SETTINGS_TAG);
        contents[4..HEADER].copy_from_slice(&2_u32.to_le_bytes());
        contents[HEADER..].copy_from_slice(&[flags, metric]);
        self.replace((SETTINGS, SETTINGS_TEMP), &contents)
    }

    pub(super) fn reload_summaries(
        &self,
        now: SystemTime,
    ) -> Result<Vec<SpikeSummary>, StoreFailure> {
        self.clean_staging()
            .map_err(|error| StoreFailure::Access(Arc::new(error)))?;
        self.load_summaries(now)
    }

    pub(super) fn load_summaries(
        &self,
        now: SystemTime,
    ) -> Result<Vec<SpikeSummary>, StoreFailure> {
        let access_failure = |error| StoreFailure::Access(Arc::new(error));
        let path = self.directory.path(SUMMARIES).map_err(access_failure)?;
        let Some((mut file, mut remaining)) =
            open(&path, SUMMARIES_TAG, SUMMARIES_MAX).map_err(access_failure)?
        else {
            return Ok(Vec::new());
        };
        let mut records = Vec::new();
        let mut count = 0;
        let mut record = [0; RECORD_MAX];
        while remaining != 0 {
            if remaining < 2 || count == MAX_SUMMARIES {
                return Err(access_failure(invalid(
                    "invalid spike record count or truncated length",
                )));
            }
            let size = usize::from(u16::from_le_bytes(
                read_array(&mut file).map_err(access_failure)?,
            ));
            remaining -= 2;
            if !(RECORD_FIXED..=RECORD_MAX).contains(&size) || size > remaining {
                return Err(access_failure(invalid("invalid spike record length")));
            }
            read_exact(&mut file, &mut record[..size]).map_err(access_failure)?;
            let decoded = decode(&record[..size]).map_err(access_failure)?;
            if decoded.retained_at(now) {
                records.push(decoded);
            }
            count += 1;
            remaining -= size;
        }
        if records.len() != count {
            self.save_summaries(&records)
                .map_err(|error| StoreFailure::Write(Arc::new(error)))?;
        }
        records.sort_by_key(|summary| std::cmp::Reverse(summary.reading.first_at));
        Ok(records)
    }

    pub(super) fn save_summaries(&self, records: &[SpikeSummary]) -> io::Result<()> {
        if records.is_empty() {
            return self.erase();
        }
        let mut contents = Vec::from([0; HEADER]);
        for record in records {
            encode(record, &mut contents)?;
        }
        let size = u32::try_from(contents.len() - HEADER).map_err(io::Error::other)?;
        contents[..4].copy_from_slice(&SUMMARIES_TAG);
        contents[4..HEADER].copy_from_slice(&size.to_le_bytes());
        self.replace((SUMMARIES, SUMMARIES_TEMP), &contents)
    }

    fn replace(&self, (name, staging): (&str, &str), contents: &[u8]) -> io::Result<()> {
        self.directory.remove(staging)?;
        replace_contents(&self.directory.path(name)?, contents, (staging, 0o600))
    }

    pub(super) fn erase(&self) -> io::Result<()> {
        let final_file = self.directory.remove(SUMMARIES);
        final_file.and(self.directory.remove(SUMMARIES_TEMP))
    }

    #[cfg(test)]
    pub(super) fn pause_write(&mut self) -> io::Result<()> {
        if let Some(probe) = self.probe.take() {
            probe.entered.send(()).map_err(io::Error::other)?;
            probe.release.recv().map_err(io::Error::other)?;
        }
        Ok(())
    }
}

fn open(path: &Path, tag: [u8; 4], max: usize) -> io::Result<Option<(File, usize)>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || read_array::<4>(&mut file)? != tag {
        return Err(invalid("unsupported diagnosis file version or type"));
    }
    let size =
        usize::try_from(u32::from_le_bytes(read_array(&mut file)?)).map_err(io::Error::other)?;
    if size > max || u64::try_from(HEADER + size) != Ok(metadata.len()) {
        return Err(invalid("invalid diagnosis file length"));
    }
    Ok(Some((file, size)))
}

fn read_array<const N: usize>(file: &mut File) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    read_exact(file, &mut bytes)?;
    Ok(bytes)
}

fn read_exact(file: &mut File, bytes: &mut [u8]) -> io::Result<()> {
    file.read_exact(bytes).map_err(|error| match error.kind() {
        io::ErrorKind::UnexpectedEof => invalid("truncated diagnosis file"),
        _ => error,
    })
}
