//! File-backed JSON-lines timer journal.

use core::marker::PhantomData;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{JournalError, TimerEntry, TimerJournal, TimerRecord};

/// A timer journal stored as one JSON object per line in a file.
///
/// The file is created lazily on the first append. Sequence numbers are read
/// back from the file on first use, so reopening continues the sequence. The
/// journal assumes a single writer.
pub struct FileTimerJournal<S: 'static> {
    path: PathBuf,
    next_sequence: Option<u64>,
    _marker: PhantomData<fn() -> S>,
}

impl<S: 'static> FileTimerJournal<S> {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            next_sequence: None,
            _marker: PhantomData,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl<S> TimerJournal<S> for FileTimerJournal<S>
where
    S: Serialize + DeserializeOwned + 'static,
{
    fn append_timer(&mut self, record: TimerRecord<S>) -> Result<u64, JournalError> {
        let sequence = match self.next_sequence {
            Some(sequence) => sequence,
            None => {
                let next = read_entries::<S>(&self.path)?
                    .last()
                    .map_or(0, |entry| entry.sequence() + 1);
                self.next_sequence = Some(next);
                next
            }
        };

        let stored = StoredTimer { sequence, record };
        let line = serde_json::to_string(&stored)
            .map_err(|error| JournalError::backend(format!("encode timer record: {error}")))?;

        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|error| io_error("create journal directory", parent, error))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| io_error("open journal", &self.path, error))?;
        writeln!(file, "{line}").map_err(|error| io_error("write journal", &self.path, error))?;

        self.next_sequence = Some(sequence + 1);
        Ok(sequence)
    }

    fn timer_entries(&mut self) -> Result<Vec<TimerEntry<S>>, JournalError> {
        read_entries(&self.path)
    }

    fn clear_timers(&mut self) -> Result<(), JournalError> {
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error("remove journal", &self.path, error)),
        }
        self.next_sequence = Some(0);
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredTimer<S> {
    sequence: u64,
    record: TimerRecord<S>,
}

fn read_entries<S>(path: &Path) -> Result<Vec<TimerEntry<S>>, JournalError>
where
    S: DeserializeOwned,
{
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error("read journal", path, error)),
    };

    let mut entries = Vec::new();
    for line in content.lines().filter(|line| !line.trim().is_empty()) {
        let stored: StoredTimer<S> = serde_json::from_str(line)
            .map_err(|error| JournalError::backend(format!("decode timer record: {error}")))?;
        entries.push(TimerEntry::new(stored.sequence, stored.record));
    }
    Ok(entries)
}

fn io_error(action: &str, path: &Path, error: io::Error) -> JournalError {
    JournalError::backend(format!("{action} {}: {error}", path.display()))
}
