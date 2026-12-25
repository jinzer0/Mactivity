mod record;

use super::{DiagnosisPreferences, MAX_SUMMARIES, MenuMetric, SpikeSummary, invalid};
use crate::preferences::replace_contents;
use record::{RECORD_FIXED, RECORD_MAX, decode, encode};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

const SETTINGS: &str = "diagnosis-v1";
const SUMMARIES: &str = "spikes-v1";
const SETTINGS_TEMP: &str = ".diagnosis-v1.tmp";
const SUMMARIES_TEMP: &str = ".spikes-v1.tmp";
const SETTINGS_TAG: [u8; 4] = *b"MDP\x01";
const SUMMARIES_TAG: [u8; 4] = *b"MDS\x01";
const HEADER: usize = 8; // Tag/version followed by a little-endian u32 byte length.
const SETTINGS_LEN: usize = 2;
const SUMMARIES_MAX: usize = MAX_SUMMARIES * (2 + RECORD_MAX);

pub(super) struct Disk {
    directory: PathBuf,
    #[cfg(test)]
    pub(super) probe: Option<super::WriteProbe>,
}

pub(super) enum SettingsError {
    Save(io::Error),
    AfterSave(io::Error),
}

impl Disk {
    pub(super) fn new(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
            #[cfg(test)]
            probe: None,
        }
    }

    pub(super) fn load_settings(&self) -> io::Result<DiagnosisPreferences> {
        // A process that died before rename must not leave a private second copy.
        remove(&self.directory.join(SUMMARIES_TEMP))?;
        remove(&self.directory.join(SETTINGS_TEMP))?;
        let path = self.directory.join(SETTINGS);
        let Some((mut file, len)) = open(&path, SETTINGS_TAG, SETTINGS_LEN)? else {
            return Ok(DiagnosisPreferences::default());
        };
        if len != SETTINGS_LEN {
            return Err(invalid("invalid diagnosis preferences length"));
        }
        let [flags, metric] = read_array(&mut file)?;
        if flags & !0b111 != 0 {
            return Err(invalid("unknown diagnosis preference flags"));
        }
        Ok(DiagnosisPreferences {
            show_menu: flags & 0b001 != 0,
            notify: flags & 0b010 != 0,
            record_spikes: flags & 0b100 != 0,
            menu_metric: match metric {
                0 => MenuMetric::Cpu,
                1 => MenuMetric::Memory,
                2 => MenuMetric::Power,
                _ => return Err(invalid("unknown menu metric")),
            },
        })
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
            // If replacement is unavailable, removing stale consent is still
            // safer than leaving it enabled. Do not report the save as success.
            match remove(&self.directory.join(SETTINGS)) {
                Ok(()) => error,
                Err(fallback) => io::Error::new(
                    error.kind(),
                    format!("{error}; could not remove stale diagnosis preferences: {fallback}"),
                ),
            }
        });
        let erased = self.erase();
        off.map_err(SettingsError::Save)?;
        erased.map_err(SettingsError::AfterSave)?;
        if preferences.record_spikes {
            self.save_settings(preferences)
                .map_err(SettingsError::AfterSave)?;
        }
        Ok(())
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

    pub(super) fn load_summaries(&self, now: SystemTime) -> io::Result<Vec<SpikeSummary>> {
        let path = self.directory.join(SUMMARIES);
        let Some((mut file, mut remaining)) = open(&path, SUMMARIES_TAG, SUMMARIES_MAX)? else {
            return Ok(Vec::new());
        };
        let mut records = Vec::new();
        let mut count = 0;
        let mut record = [0; RECORD_MAX];
        while remaining != 0 {
            if remaining < 2 || count == MAX_SUMMARIES {
                return Err(invalid("invalid spike record count or truncated length"));
            }
            let size = usize::from(u16::from_le_bytes(read_array(&mut file)?));
            remaining -= 2;
            if !(RECORD_FIXED..=RECORD_MAX).contains(&size) || size > remaining {
                return Err(invalid("invalid spike record length"));
            }
            read_exact(&mut file, &mut record[..size])?;
            let decoded = decode(&record[..size])?;
            if decoded.retained_at(now) {
                records.push(decoded);
            }
            count += 1;
            remaining -= size;
        }
        if records.len() != count {
            self.save_summaries(&records)?;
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
        remove(&self.directory.join(staging))?;
        replace_contents(&self.directory.join(name), contents, (staging, 0o600))
    }

    pub(super) fn erase(&self) -> io::Result<()> {
        let final_file = remove(&self.directory.join(SUMMARIES));
        final_file.and(remove(&self.directory.join(SUMMARIES_TEMP)))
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

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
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
