//! The shard files an export wrote, so that only those are offered and only
//! those are ever removed on the app's own initiative.
//!
//! The shard folder also holds files waiting to be handed over, and on a
//! computer the reader can open it and put anything there. A file is offered
//! or removed only when the store records that an export wrote it under that
//! name and it still holds exactly those bytes.
//!
//! A shard-named file with no record (one an earlier version exported, or one
//! somebody copied in) is never offered and never removed by an export or by
//! "Delete all of it". The reader sees how many there are and may remove
//! exactly those, after confirming, through [`remove_unrecorded`].

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tsuburu_dialogue::{DialogueError, DialogueStore, Shard};

/// The store setting that holds the record.
const RECORD_KEY: &str = "exported_shards";

/// Where an unreadable record is kept. A later one is added on a line of its
/// own rather than written over an earlier one.
const UNREADABLE_RECORD_KEY: &str = "exported_shards_unreadable";

/// What a file being written is called until it is whole. It starts with a
/// dot, so the shard grammar refuses it and nothing lists or offers it.
const TEMPORARY_PREFIX: &str = ".";
const TEMPORARY_SUFFIX: &str = ".part";

static WRITING: Mutex<()> = Mutex::new(());

/// Held from the store snapshot an export is built from until the record is
/// updated, and from forgetting what was read until the files are removed,
/// so an export that overlaps "Delete all of it" cannot write the deleted
/// text back.
pub struct Exclusive {
    _held: MutexGuard<'static, ()>,
}

/// Waits for every other export, delete or removal to finish.
pub fn exclusive() -> Exclusive {
    // The mutex guards no data, so a panic while it was held left nothing
    // half-changed behind it.
    Exclusive { _held: WRITING.lock().unwrap_or_else(PoisonError::into_inner) }
}

/// One file an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Written {
    name: String,
    sha256: String,
    /// Lets the list be drawn without reading every file.
    bytes: u64,
}

impl Written {
    fn of(name: &str, bytes: &[u8]) -> Self {
        Self {
            name: name.to_string(),
            sha256: crate::corpus::hex_sha256(bytes),
            bytes: bytes.len() as u64,
        }
    }
}

/// Why the shard folder could not be brought in line with the record.
#[derive(Debug, thiserror::Error)]
pub enum ExportedError {
    #[error(transparent)]
    Store(#[from] DialogueError),
    #[error("could not write {name}: {source}")]
    Write { name: String, source: std::io::Error },
    #[error(
        "{name} is already in the shard folder and was not written by tsuburu, so it was left alone"
    )]
    Occupied { name: String },
    #[error("{count} shard files could not be removed and are still there: {first}")]
    Remove { count: usize, first: std::io::Error },
}

/// Writes `files` (name and bytes) into `dir` and removes every file an
/// earlier export wrote that is not among them.
///
/// Each file is written under a temporary name and renamed into place, so a
/// file under a shard name is either whole or absent. A name already taken
/// by anything but a plain file holding the same bytes (a link, a folder, a
/// file of the reader's) stops the export before anything is written.
///
/// # Errors
///
/// [`ExportedError::Occupied`] for a taken name, [`ExportedError::Write`]
/// when a file could not be written, [`ExportedError::Remove`] when an
/// earlier file could not be removed (the new files are written by then),
/// and [`ExportedError::Store`] when the record could not be read or kept.
pub fn replace(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
    files: &[(String, Vec<u8>)],
) -> Result<(), ExportedError> {
    replace_with(store, dir, files, |file, bytes| file.write_all(bytes))
}

fn replace_with(
    store: &DialogueStore,
    dir: &Path,
    files: &[(String, Vec<u8>)],
    write: impl Fn(&mut File, &[u8]) -> std::io::Result<()>,
) -> Result<(), ExportedError> {
    for (name, bytes) in files {
        if !free_for(&dir.join(name), bytes) {
            return Err(ExportedError::Occupied { name: name.clone() });
        }
    }
    let earlier = record_for_writing(store)?;
    let written: Vec<Written> =
        files.iter().map(|(name, bytes)| Written::of(name, bytes)).collect();
    let stale: Vec<Written> =
        earlier.into_iter().filter(|old| !written.iter().any(|new| new.name == old.name)).collect();
    // Recorded before anything is written, so a temporary file a crash
    // leaves behind is proven this program's by the record and its name.
    let pending = [written.as_slice(), stale.as_slice()].concat();
    record(store, &pending)?;
    remove_temporaries(dir, &pending);

    for (name, bytes) in files {
        write_whole(dir, name, bytes, &write)
            .map_err(|source| ExportedError::Write { name: name.clone(), source })?;
    }

    let (kept, failure) = remove(dir, stale);
    record(store, &[written, kept].concat())?;
    failure.map_or(Ok(()), Err)
}

/// Removes every file an export wrote into `dir`.
///
/// # Errors
///
/// [`ExportedError::Remove`] names how many recorded files could not be
/// read or removed; they stay recorded, so a later try removes them.
pub fn remove_all(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
) -> Result<(), ExportedError> {
    let earlier = record_for_writing(store)?;
    remove_temporaries(dir, &earlier);
    let (kept, failure) = remove(dir, earlier);
    record(store, &kept)?;
    failure.map_or(Ok(()), Err)
}

/// The recorded files still in `dir` at their recorded length, by name, with
/// that length. Nothing else in the folder is offered.
pub fn offered(store: &DialogueStore, dir: &Path) -> Result<Vec<(String, u64)>, DialogueError> {
    let mut files: Vec<(String, u64)> = record_for_reading(store)?
        .into_iter()
        .filter(|written| crate::dialogue::is_shard_name(&written.name))
        .filter(|written| {
            std::fs::symlink_metadata(dir.join(&written.name))
                .is_ok_and(|meta| meta.file_type().is_file() && meta.len() == written.bytes)
        })
        .map(|written| (written.name, written.bytes))
        .collect();
    files.sort_unstable();
    Ok(files)
}

/// The bytes of the recorded file `name`, if it still holds exactly what the
/// export wrote.
pub fn read_offered(
    store: &DialogueStore,
    dir: &Path,
    name: &str,
) -> Result<Option<Vec<u8>>, DialogueError> {
    let Some(written) = record_for_reading(store)?.into_iter().find(|w| w.name == name) else {
        return Ok(None);
    };
    match check(&dir.join(name), &written) {
        Check::AsWritten(bytes) => Ok(Some(bytes)),
        Check::Gone | Check::Changed | Check::Unreadable(_) => Ok(None),
    }
}

/// Every plain file in `dir` named like a shard that the record does not
/// name, by name. Links and folders are left out.
pub fn unrecorded(store: &DialogueStore, dir: &Path) -> Result<Vec<String>, DialogueError> {
    let recorded = recorded_names(store)?;
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(Vec::new()) };
    let mut names: Vec<String> = entries
        .flatten()
        // `DirEntry::file_type` does not follow a link.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| crate::dialogue::is_shard_name(name) && !recorded.contains(name))
        .collect();
    names.sort_unstable();
    Ok(names)
}

/// Removes those of `confirmed` that are still unrecorded plain files named
/// like shards, and returns how many it removed. A name that no longer
/// qualifies, or was never in the folder, is skipped.
///
/// # Errors
///
/// [`ExportedError::Remove`] names how many could not be removed.
pub fn remove_unrecorded(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
    confirmed: &[String],
) -> Result<usize, ExportedError> {
    let still = unrecorded(store, dir)?;
    let mut removed = 0;
    let mut left = 0;
    let mut first = None;
    for name in confirmed.iter().filter(|name| still.contains(name)) {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(%name, %err, "could not remove an old shard file");
                left += 1;
                first.get_or_insert(err);
            }
        }
    }
    match first {
        Some(first) => Err(ExportedError::Remove { count: left, first }),
        None => Ok(removed),
    }
}

/// Whether `bytes` may be written at `path`: nothing is there, or a plain
/// file holding exactly these bytes, which the write leaves as it was.
fn free_for(path: &Path, bytes: &[u8]) -> bool {
    match std::fs::symlink_metadata(path) {
        Err(err) => err.kind() == ErrorKind::NotFound,
        Ok(meta) if meta.file_type().is_file() && meta.len() == bytes.len() as u64 => {
            std::fs::read(path).is_ok_and(|there| there == bytes)
        }
        Ok(_) => false,
    }
}

fn temporary_name(name: &str) -> String {
    format!("{TEMPORARY_PREFIX}{name}{TEMPORARY_SUFFIX}")
}

/// Writes `bytes` to a new temporary file beside `name` and renames it into
/// place. A rename replaces the directory entry and follows no link.
fn write_whole(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    write: impl Fn(&mut File, &[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let temporary = dir.join(temporary_name(name));
    // `create_new` refuses anything already there, a link included.
    let mut file = File::options().write(true).create_new(true).open(&temporary)?;
    let written = write(&mut file, bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&temporary, dir.join(name)));
    if written.is_err() {
        drop(file);
        if let Err(err) = std::fs::remove_file(&temporary) {
            tracing::warn!(%name, %err, "could not remove a shard file that was cut short");
        }
    }
    written
}

/// Removes the temporary file of every name in `records`: an export that
/// stopped half way left it, and the record and the exact name prove it is
/// this program's. Only plain files; anything else stays.
fn remove_temporaries(dir: &Path, records: &[Written]) {
    for written in records {
        let path = dir.join(temporary_name(&written.name));
        let is_file = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file());
        if !is_file {
            continue;
        }
        if let Err(err) = std::fs::remove_file(&path) {
            tracing::warn!(name = %written.name, %err, "could not remove a shard file that was cut short");
        }
    }
}

/// Removes the files in `records` that are still as written. Returns the
/// records of files that could not be read or removed, and the error for
/// them. A file that is gone, is no longer a plain file, or reads fine and
/// holds other bytes leaves the record: it is no longer this program's.
fn remove(dir: &Path, records: Vec<Written>) -> (Vec<Written>, Option<ExportedError>) {
    let mut kept = Vec::new();
    let mut first = None;
    for written in records {
        let path = dir.join(&written.name);
        let failed = match check(&path, &written) {
            Check::Gone | Check::Changed => continue,
            Check::Unreadable(err) => err,
            Check::AsWritten(_) => match std::fs::remove_file(&path) {
                Ok(()) => continue,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => err,
            },
        };
        tracing::warn!(name = %written.name, err = %failed, "could not remove an exported shard");
        first.get_or_insert(failed);
        kept.push(written);
    }
    let failure = first.map(|first| ExportedError::Remove { count: kept.len(), first });
    (kept, failure)
}

/// What became of a recorded file.
enum Check {
    /// It holds exactly the recorded bytes, which are here.
    AsWritten(Vec<u8>),
    /// Missing, a link, a folder, or under a name no shard is written under.
    Gone,
    /// It reads fine and holds other bytes.
    Changed,
    /// It could not be read, so nothing is known about it.
    Unreadable(std::io::Error),
}

fn check(path: &Path, written: &Written) -> Check {
    if !crate::dialogue::is_shard_name(&written.name) {
        return Check::Gone;
    }
    // A link is not followed: what it points at was never written here.
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return Check::Gone,
        Err(err) if err.kind() == ErrorKind::NotFound => return Check::Gone,
        Err(err) => return Check::Unreadable(err),
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Check::Gone,
        Err(err) => return Check::Unreadable(err),
    };
    if crate::corpus::hex_sha256(&bytes) != written.sha256
        || Shard::decode_named(&written.name, &bytes).is_err()
    {
        tracing::info!(name = %written.name, "leaving a changed shard file in place");
        return Check::Changed;
    }
    Check::AsWritten(bytes)
}

fn recorded_names(store: &DialogueStore) -> Result<HashSet<String>, DialogueError> {
    Ok(record_for_reading(store)?.into_iter().map(|written| written.name).collect())
}

/// What the record names. No record, or one that will not parse, names
/// nothing, so nothing it might have named is offered or removed.
fn record_for_reading(store: &DialogueStore) -> Result<Vec<Written>, DialogueError> {
    Ok(match parsed_record(store)? {
        Some(Ok(written)) => written,
        Some(Err(_)) | None => Vec::new(),
    })
}

/// As [`record_for_reading`], but a record that will not parse is first set
/// aside under its own key, since the caller is about to write a new one.
fn record_for_writing(store: &DialogueStore) -> Result<Vec<Written>, DialogueError> {
    match parsed_record(store)? {
        Some(Ok(written)) => Ok(written),
        None => Ok(Vec::new()),
        Some(Err(raw)) => {
            let kept = match store.setting(UNREADABLE_RECORD_KEY)? {
                Some(earlier) => format!("{earlier}\n{raw}"),
                None => raw,
            };
            store.set_setting(UNREADABLE_RECORD_KEY, &kept)?;
            tracing::error!(
                key = UNREADABLE_RECORD_KEY,
                "set aside an unreadable record of exported shards"
            );
            Ok(Vec::new())
        }
    }
}

/// The record, `Some(Err(raw))` for one that will not parse, `None` for none.
fn parsed_record(
    store: &DialogueStore,
) -> Result<Option<Result<Vec<Written>, String>>, DialogueError> {
    let Some(raw) = store.setting(RECORD_KEY)? else { return Ok(None) };
    Ok(Some(serde_json::from_str(&raw).map_err(|err| {
        tracing::error!(%err, "the record of exported shards does not parse; it names nothing");
        raw
    })))
}

fn record(store: &DialogueStore, written: &[Written]) -> Result<(), DialogueError> {
    store.set_setting(RECORD_KEY, &serde_json::to_string(written)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsuburu_dialogue::{PageText, Priority};

    /// A store holding works with the given ids, and the shard files a full
    /// export of it writes.
    fn exported(dir: &Path, ids: &[i32]) -> (DialogueStore, Vec<(String, Vec<u8>)>) {
        let store = DialogueStore::open(dir.join("dialogue.redb")).unwrap();
        for &id in ids {
            store.enqueue(&[id], Priority::Background).unwrap();
            assert_eq!(
                store.complete(id, &[PageText { page: 0, lines: vec![format!("{id}")] }]).unwrap(),
                tsuburu_dialogue::Recorded::Stored
            );
        }
        let files = store
            .export_shards(tsuburu_dialogue::SHARD_RANGE, false)
            .unwrap()
            .iter()
            .map(|shard| {
                let encoded = shard.encode().unwrap();
                (shard.file_name(&encoded), encoded)
            })
            .collect();
        (store, files)
    }

    fn folder(dir: &Path) -> std::path::PathBuf {
        let shards = dir.join("shards");
        std::fs::create_dir_all(&shards).unwrap();
        shards
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        names
    }

    fn recorded_names_of(store: &DialogueStore) -> Vec<String> {
        let mut names: Vec<String> = recorded_names(store).unwrap().into_iter().collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_write_cut_short_leaves_nothing_under_a_shard_name() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());

        let cut_short = replace_with(&store, &shards, &files, |file, bytes| {
            file.write_all(&bytes[..bytes.len() / 2])?;
            Err(std::io::Error::other("the disk is full"))
        });

        assert!(matches!(cut_short, Err(ExportedError::Write { .. })), "{cut_short:?}");
        assert!(names_in(&shards).is_empty(), "left behind: {:?}", names_in(&shards));
        assert!(offered(&store, &shards).unwrap().is_empty());
    }

    /// An export that stopped half way (the app was killed) left a temporary
    /// file; the next export removes it, and only it.
    #[test]
    fn a_temporary_file_a_crash_left_is_removed_and_nothing_like_it() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let name = &files[0].0;
        record(&store, &[Written::of(name, &files[0].1)]).unwrap();
        std::fs::write(shards.join(temporary_name(name)), b"half").unwrap();
        let unrecorded_temporary = temporary_name("dialogue-1-2-0123456789abcdef.tsd");
        let undotted = format!("{name}.part");
        std::fs::write(shards.join(&unrecorded_temporary), b"not ours").unwrap();
        std::fs::write(shards.join(&undotted), b"not ours").unwrap();

        remove_all(&exclusive(), &store, &shards).unwrap();

        let mut left = vec![unrecorded_temporary, undotted];
        left.sort_unstable();
        assert_eq!(names_in(&shards), left);
    }

    #[cfg(unix)]
    #[test]
    fn writing_never_follows_a_link_at_the_target_name() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let outside = dir.path().join("outside");
        std::fs::write(&outside, b"the reader's").unwrap();
        std::os::unix::fs::symlink(&outside, shards.join(&files[0].0)).unwrap();

        let refused = replace(&exclusive(), &store, &shards, &files);

        assert!(matches!(refused, Err(ExportedError::Occupied { .. })), "{refused:?}");
        assert_eq!(std::fs::read(&outside).unwrap(), b"the reader's");
        assert!(std::fs::symlink_metadata(shards.join(&files[0].0)).unwrap().is_symlink());
    }

    #[test]
    fn a_file_of_the_reader_s_under_the_name_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        std::fs::write(shards.join(&files[0].0), b"the reader's").unwrap();

        let refused = replace(&exclusive(), &store, &shards, &files);

        assert!(matches!(refused, Err(ExportedError::Occupied { .. })), "{refused:?}");
        assert_eq!(std::fs::read(shards.join(&files[0].0)).unwrap(), b"the reader's");
        assert!(recorded_names_of(&store).is_empty());
    }

    /// A file that cannot be read may still hold what the export wrote, so it
    /// stays recorded and the delete says it is still there.
    #[cfg(unix)]
    #[test]
    fn a_recorded_file_that_cannot_be_read_stays_recorded_and_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, &files).unwrap();
        let path = shards.join(&files[0].0);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            // Running as root, which reads anything: nothing to test here.
            return;
        }

        let failed = remove_all(&exclusive(), &store, &shards);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert!(failed.unwrap_err().to_string().starts_with("1 shard files"));
        assert_eq!(recorded_names_of(&store), [files[0].0.clone()]);
        assert!(path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_recorded_file_that_cannot_be_removed_stays_recorded_and_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, &files).unwrap();
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o555)).unwrap();
        if File::create(shards.join("probe")).is_ok() {
            // Running as root, which writes anywhere: nothing to test here.
            std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let failed = remove_all(&exclusive(), &store, &shards);

        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert_eq!(recorded_names_of(&store), [files[0].0.clone()]);
        remove_all(&exclusive(), &store, &shards).unwrap();
        assert!(names_in(&shards).is_empty(), "a later try removes it");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_under_a_recorded_name_is_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, &files).unwrap();
        let outside = dir.path().join("outside");
        std::fs::rename(shards.join(&files[0].0), &outside).unwrap();
        std::os::unix::fs::symlink(&outside, shards.join(&files[0].0)).unwrap();

        remove_all(&exclusive(), &store, &shards).unwrap();

        assert!(std::fs::symlink_metadata(shards.join(&files[0].0)).unwrap().is_symlink());
        assert_eq!(std::fs::read(&outside).unwrap(), files[0].1);
        assert!(offered(&store, &shards).unwrap().is_empty());
    }

    #[test]
    fn a_folder_under_a_recorded_name_is_not_removed_or_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        record(&store, &[Written::of(&files[0].0, &files[0].1)]).unwrap();
        std::fs::create_dir(shards.join(&files[0].0)).unwrap();
        std::fs::create_dir(shards.join("dialogue-1-2-0123456789abcdef.tsd")).unwrap();

        remove_all(&exclusive(), &store, &shards).unwrap();

        assert_eq!(names_in(&shards).len(), 2);
        assert!(unrecorded(&store, &shards).unwrap().is_empty());
    }

    /// A record that will not parse names nothing, so nothing is removed on
    /// its account, and it is kept aside rather than lost.
    #[test]
    fn an_unparsable_record_removes_nothing_and_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        for (name, bytes) in &files {
            std::fs::write(shards.join(name), bytes).unwrap();
        }
        store.set_setting(RECORD_KEY, "{ not json").unwrap();

        assert!(offered(&store, &shards).unwrap().is_empty());
        remove_all(&exclusive(), &store, &shards).unwrap();

        let names: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(names_in(&shards), names);
        assert_eq!(store.setting(UNREADABLE_RECORD_KEY).unwrap().as_deref(), Some("{ not json"));
        assert_eq!(unrecorded(&store, &shards).unwrap(), names);
    }

    #[test]
    fn the_lock_is_taken_again_after_a_panic_while_it_was_held() {
        let panicked = std::thread::spawn(|| {
            let _held = exclusive();
            panic!("a panic while the lock is held");
        })
        .join();
        assert!(panicked.is_err());

        drop(exclusive());
    }

    #[test]
    fn what_is_offered_is_what_was_recorded_at_its_length() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, &files).unwrap();
        let (name, bytes) = &files[0];

        assert_eq!(offered(&store, &shards).unwrap(), [(name.clone(), bytes.len() as u64)]);
        assert_eq!(read_offered(&store, &shards, name).unwrap().as_ref(), Some(bytes));

        let mut same_length = bytes.clone();
        *same_length.last_mut().unwrap() ^= 1;
        std::fs::write(shards.join(name), &same_length).unwrap();
        assert_eq!(read_offered(&store, &shards, name).unwrap(), None, "the digest is checked");
    }

    #[cfg(unix)]
    #[test]
    fn only_plain_shard_named_files_with_no_record_are_old_and_only_confirmed_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, &files).unwrap();
        let old = "dialogue-1-2-0123456789abcdef.tsd".to_string();
        let also_old = "dialogue-3-4-0123456789abcdef.tsd".to_string();
        std::fs::write(shards.join(&old), b"an earlier version's").unwrap();
        std::fs::write(shards.join(&also_old), b"an earlier version's").unwrap();
        std::fs::write(shards.join("notes.txt"), b"mine").unwrap();
        std::fs::write(shards.join("dialogue-1-2-xyz.tsd"), b"not a shard name").unwrap();
        std::fs::create_dir(shards.join("dialogue-5-6-0123456789abcdef.tsd")).unwrap();
        std::os::unix::fs::symlink(
            shards.join("notes.txt"),
            shards.join("dialogue-7-8-0123456789abcdef.tsd"),
        )
        .unwrap();

        let confirmed = unrecorded(&store, &shards).unwrap();
        assert_eq!(confirmed, [old.clone(), also_old.clone()]);

        let later = "dialogue-9-10-0123456789abcdef.tsd";
        std::fs::write(shards.join(later), b"arrived after the question").unwrap();
        let mut asked = confirmed.clone();
        asked.extend(
            ["notes.txt", "dialogue-1-2-xyz.tsd", "dialogue-5-6-0123456789abcdef.tsd"]
                .map(String::from),
        );
        asked.push("dialogue-7-8-0123456789abcdef.tsd".into());
        asked.push(files[0].0.clone());
        let removed = remove_unrecorded(&exclusive(), &store, &shards, &asked).unwrap();

        assert_eq!(removed, 2);
        let mut left = vec![
            "dialogue-1-2-xyz.tsd".to_string(),
            "dialogue-5-6-0123456789abcdef.tsd".into(),
            "dialogue-7-8-0123456789abcdef.tsd".into(),
            later.into(),
            "notes.txt".into(),
            files[0].0.clone(),
        ];
        left.sort_unstable();
        assert_eq!(names_in(&shards), left);
    }
}
