//! The shard files an export wrote, so that only those are ever removed.
//!
//! The shard folder also holds files waiting to be handed over, and on a
//! computer the reader can open it and put anything there. A file is removed
//! only when the store records that an export wrote it under that name and it
//! still holds exactly those bytes and reads as a shard with that name.
//!
//! Versions before the record wrote shards there too, with nothing else
//! writing shard files into the folder. So the first time there is no record
//! at all, every file there that reads as a shard under its own name is taken
//! as theirs; from then on only the record counts.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Mutex;
use tsuburu_dialogue::{DialogueError, DialogueStore, Shard};

/// The store setting that holds the record.
const RECORD_KEY: &str = "exported_shards";

/// Held while an export or a delete reads and writes the record, so neither
/// removes a file the other has just recorded.
static WRITING: Mutex<()> = Mutex::new(());

/// One file an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Written {
    name: String,
    sha256: String,
}

/// Why the shard folder could not be brought in line with the record.
#[derive(Debug, thiserror::Error)]
pub enum ExportedError {
    #[error(transparent)]
    Store(#[from] DialogueError),
    #[error("could not write {name}: {source}")]
    Write { name: String, source: std::io::Error },
    #[error("could not remove {count} shard files exported earlier: {first}")]
    Remove { count: usize, first: std::io::Error },
}

/// Writes `files` (name and bytes) into `dir` and removes every file an
/// earlier export wrote that is not among them.
///
/// The new names are recorded before anything is written, so a file left by
/// a write cut short is still known to be this program's.
pub fn replace(
    store: &DialogueStore,
    dir: &Path,
    files: &[(String, Vec<u8>)],
) -> Result<(), ExportedError> {
    let _held = WRITING.lock().expect("export record lock poisoned");
    let earlier = recorded(store, dir)?;
    let written: Vec<Written> = files
        .iter()
        .map(|(name, bytes)| Written { name: name.clone(), sha256: digest(bytes) })
        .collect();
    let stale: Vec<Written> =
        earlier.into_iter().filter(|old| !written.iter().any(|new| new.name == old.name)).collect();
    record(store, &[written.as_slice(), stale.as_slice()].concat())?;

    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes)
            .map_err(|source| ExportedError::Write { name: name.clone(), source })?;
    }

    let (kept, failure) = remove(dir, stale);
    record(store, &[written, kept].concat())?;
    failure.map_or(Ok(()), Err)
}

/// Removes every file an export wrote into `dir`.
pub fn remove_all(store: &DialogueStore, dir: &Path) -> Result<(), ExportedError> {
    let _held = WRITING.lock().expect("export record lock poisoned");
    let (kept, failure) = remove(dir, recorded(store, dir)?);
    record(store, &kept)?;
    failure.map_or(Ok(()), Err)
}

/// Removes the files in `records` that are still as written. Returns the
/// records of files that are and could not be removed, and the error for
/// them; a file that changed is no longer this program's and leaves the
/// record.
fn remove(dir: &Path, records: Vec<Written>) -> (Vec<Written>, Option<ExportedError>) {
    let mut kept = Vec::new();
    let mut first = None;
    for written in records {
        let path = dir.join(&written.name);
        if !still_as_written(&path, &written) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(name = %written.name, %err, "could not remove an exported shard");
                first.get_or_insert(err);
                kept.push(written);
            }
        }
    }
    let failure = first.map(|first| ExportedError::Remove { count: kept.len(), first });
    (kept, failure)
}

/// Whether `path` is a plain file holding exactly the bytes recorded for it,
/// under a name that a shard holding them is written under.
fn still_as_written(path: &Path, written: &Written) -> bool {
    // A link is not followed: what it points at was never written here.
    let is_file = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file());
    if !is_file || !crate::dialogue::is_shard_name(&written.name) {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else { return false };
    let as_written =
        digest(&bytes) == written.sha256 && Shard::decode_named(&written.name, &bytes).is_ok();
    if !as_written {
        tracing::info!(name = %written.name, "leaving a changed shard file in place");
    }
    as_written
}

/// What the record names, or with no record yet, what earlier versions
/// exported into `dir`.
fn recorded(store: &DialogueStore, dir: &Path) -> Result<Vec<Written>, DialogueError> {
    let Some(json) = store.setting(RECORD_KEY)? else { return Ok(exported_before_the_record(dir)) };
    // A record that will not parse names nothing, so nothing is removed.
    Ok(serde_json::from_str(&json).unwrap_or_else(|err| {
        tracing::warn!(%err, "ignoring an unreadable record of exported shards");
        Vec::new()
    }))
}

/// Every plain file in `dir` that reads as a shard under its own name.
fn exported_before_the_record(dir: &Path) -> Vec<Written> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !crate::dialogue::is_shard_name(&name) {
                return None;
            }
            let bytes = std::fs::read(entry.path()).ok()?;
            Shard::decode_named(&name, &bytes).ok()?;
            Some(Written { name, sha256: digest(&bytes) })
        })
        .collect()
}

fn record(store: &DialogueStore, written: &[Written]) -> Result<(), DialogueError> {
    store.set_setting(RECORD_KEY, &serde_json::to_string(written)?)
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
