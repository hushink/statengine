//! File-backed JSON-lines journal.

use core::marker::PhantomData;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, EventEnvelope};

use crate::{Journal, JournalEntry, JournalError};

/// A journal stored as one JSON object per line in a file.
///
/// The file is created lazily on the first append. Sequence numbers are read
/// back from the file on first use, so reopening a journal continues the
/// sequence. The journal assumes a single writer.
pub struct FileJournal<E: Event> {
    path: PathBuf,
    next_sequence: Option<u64>,
    _marker: PhantomData<fn() -> E>,
}

impl<E: Event> FileJournal<E> {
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

impl<E> Journal<E> for FileJournal<E>
where
    E: Event + Serialize + DeserializeOwned,
{
    fn append(&mut self, event: EventEnvelope<E>) -> Result<u64, JournalError> {
        let sequence = match self.next_sequence {
            Some(sequence) => sequence,
            None => {
                let next = read_entries::<E>(&self.path)?
                    .last()
                    .map_or(0, |entry| entry.sequence() + 1);
                self.next_sequence = Some(next);
                next
            }
        };

        let stored = StoredEntry { sequence, event };
        let line = serde_json::to_string(&stored)
            .map_err(|error| JournalError::backend(format!("encode journal entry: {error}")))?;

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

    fn entries(&mut self) -> Result<Vec<JournalEntry<E>>, JournalError> {
        read_entries(&self.path)
    }

    fn clear(&mut self) -> Result<(), JournalError> {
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
struct StoredEntry<E> {
    sequence: u64,
    event: EventEnvelope<E>,
}

fn read_entries<E>(path: &Path) -> Result<Vec<JournalEntry<E>>, JournalError>
where
    E: Event + DeserializeOwned,
{
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error("read journal", path, error)),
    };

    let mut entries = Vec::new();
    for line in content.lines().filter(|line| !line.trim().is_empty()) {
        let stored: StoredEntry<E> = serde_json::from_str(line)
            .map_err(|error| JournalError::backend(format!("decode journal entry: {error}")))?;
        entries.push(JournalEntry::new(stored.sequence, stored.event));
    }
    Ok(entries)
}

fn io_error(action: &str, path: &Path, error: io::Error) -> JournalError {
    JournalError::backend(format!("{action} {}: {error}", path.display()))
}
