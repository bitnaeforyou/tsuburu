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
//!
//! A recorded file is withdrawn once a work in it has become the reader's
//! since it was written (read, chosen, withheld or deleted on its own): the
//! record names the works each file holds and which share wrote it, and
//! [`DialogueStore::shares_all`] says whether that share, made now, would
//! still pass every one of them on. A file recorded without them (by 0.6.23)
//! is withdrawn as it is. A withdrawn file is removed as soon as it is
//! found, so the folder a computer's hand-over opens never shows it; its
//! entry goes with it. One that cannot be removed stays recorded as
//! withdrawn, is never offered, and is tried again at every later sweep.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tsuburu_dialogue::{DialogueError, DialogueStore, Shard};

/// The store setting that holds the record.
const RECORD_KEY: &str = "exported_shards";

/// How many withdrawn files were removed since the last export, so Settings
/// can say so. A count only: it names no file and no work.
const REMOVED_KEY: &str = "exported_shards_removed";

/// The names an export is about to write, set down before it creates
/// their temporary files and cleared once it is done. Kept apart from the
/// record, which names a file only once it is in place, so an export that
/// fails or is killed never leaves a name recorded for a file it did not
/// write; this is what proves a temporary file it left behind is its own.
const PENDING_KEY: &str = "exported_shards_pending";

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

/// Which share an export was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Share {
    /// Everything this machine recognised that a share passes on.
    Full,
    /// Only what the background sweep read.
    BackgroundOnly,
}

impl Share {
    pub fn of(background_only: bool) -> Self {
        if background_only { Self::BackgroundOnly } else { Self::Full }
    }

    fn is_background_only(self) -> bool {
        self == Self::BackgroundOnly
    }
}

/// One file an export is about to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFile {
    pub name: String,
    pub bytes: Vec<u8>,
    /// The works it holds.
    pub galleries: Vec<i32>,
}

/// One file an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Written {
    name: String,
    sha256: String,
    /// Lets the list be drawn without reading every file.
    bytes: u64,
    /// `None` in a record 0.6.23 wrote, which kept neither this nor
    /// `galleries`; such a file is withdrawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    share: Option<Share>,
    /// The works the file holds, sorted, so a work that became the reader's
    /// since is found without reading the file. The same ids the file itself
    /// carries; dropped once the file is withdrawn, so the record never
    /// names a work after it was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    galleries: Option<Vec<i32>>,
    /// Set when a work in it was deleted on its own (the store then keeps
    /// nothing that says so, and the sweep may take the work again later,
    /// which must not bring the file back), and when a withdrawn or replaced
    /// file could not be removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    withdrawn: bool,
    /// Set on a file an export that made new files, or "Delete all of it",
    /// could not remove. The count of removed files was cleared then and the
    /// file has the withdrawn line of its own, so removing it later is not
    /// counted: Settings must not ask for an export the new files made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    replaced: bool,
}

impl Written {
    fn of(file: &NewFile, share: Share) -> Self {
        let mut galleries = file.galleries.clone();
        galleries.sort_unstable();
        Self {
            name: file.name.clone(),
            sha256: crate::corpus::hex_sha256(&file.bytes),
            bytes: file.bytes.len() as u64,
            share: Some(share),
            galleries: Some(galleries),
            withdrawn: false,
            replaced: false,
        }
    }

    /// Whether the file may hold `id`: it does, or it does not say.
    fn may_hold(&self, id: i32) -> bool {
        self.galleries.as_ref().is_none_or(|ids| ids.binary_search(&id).is_ok())
    }

    /// Never offered again, and no longer names what it holds. Returns
    /// whether that changed the entry.
    fn withdraw(&mut self) -> bool {
        let changed = !self.withdrawn || self.galleries.is_some();
        self.withdrawn = true;
        self.galleries = None;
        changed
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
        "{name} is already in the shard folder with other content, so nothing was exported; move it away, or remove it with \"Remove old export files\" if it is listed there"
    )]
    Occupied { name: String },
    #[error("{count} shard files could not be removed and are still there: {first}")]
    Remove { count: usize, first: std::io::Error },
}

/// Writes `files` (name and bytes) into `dir` and removes every file an
/// earlier export wrote that is not among them.
///
/// Each file is written under a temporary name and renamed into place, so a
/// file under a shard name is either whole or absent, and its name enters
/// the record only once it is in place. A name already taken by anything
/// but a plain file holding the same bytes (a link, a folder, a file of the
/// reader's) stops the export before anything is written. The earlier files
/// this export replaces are removed even then, and when one of its writes
/// failed.
///
/// # Errors
///
/// [`ExportedError::Occupied`] for a taken name (the earlier files are
/// removed by then; one that could not be is logged and stays recorded),
/// [`ExportedError::Write`]
/// when a file could not be written (the earlier files are removed by then),
/// [`ExportedError::Remove`] when an earlier file could not be removed (the
/// new files are written by then), and [`ExportedError::Store`] when the
/// record could not be read or kept.
pub fn replace(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
    share: Share,
    files: &[NewFile],
) -> Result<(), ExportedError> {
    let ops = FileOps {
        write: |file: &mut File, bytes: &[u8]| file.write_all(bytes),
        remove: |path| std::fs::remove_file(path),
    };
    replace_with(store, dir, share, files, ops)
}

/// How [`replace_with`] writes a file and removes a temporary one it cut
/// short; tests make either fail.
struct FileOps<W> {
    write: W,
    remove: fn(&Path) -> std::io::Result<()>,
}

fn replace_with(
    store: &DialogueStore,
    dir: &Path,
    share: Share,
    files: &[NewFile],
    ops: FileOps<impl Fn(&mut File, &[u8]) -> std::io::Result<()>>,
) -> Result<(), ExportedError> {
    let new_names: HashSet<&str> = files.iter().map(|file| file.name.as_str()).collect();
    if let Some(NewFile { name, .. }) =
        files.iter().find(|file| !free_for(&dir.join(&file.name), &file.bytes))
    {
        // Nothing new is written, but the earlier export this one replaces
        // must not stay offered: it may hold works the reader read since.
        let earlier = record_for_writing(store)?;
        let (stale, current): (Vec<Written>, Vec<Written>) =
            earlier.into_iter().partition(|written| !new_names.contains(written.name.as_str()));
        let removal = remove(dir, stale);
        record(store, &[current, removal.kept].concat())?;
        return Err(ExportedError::Occupied { name: name.clone() });
    }
    let earlier = record_for_writing(store)?;
    let left_pending = pending(store)?;
    // Only names a record or an earlier export's pending set proves: a
    // temporary file under one of this export's new names that neither
    // proves is not this program's, and its `create_new` refuses it.
    remove_temporaries(
        dir,
        earlier
            .iter()
            .map(|written| written.name.as_str())
            .chain(left_pending.iter().map(String::as_str)),
    );
    set_pending(store, files.iter().map(|file| file.name.as_str()))?;

    let mut recorded = earlier;
    let mut cut_short = None;
    // Temporary files this export created and could not remove: still this
    // program's, so they stay pending for a later export to remove.
    let mut stuck = Vec::new();
    for file in files {
        let name = &file.name;
        if let Err(failed) = write_whole(dir, name, &file.bytes, &ops) {
            if failed.temporary_left {
                stuck.push(name.as_str());
            }
            cut_short = Some(ExportedError::Write { name: name.clone(), source: failed.source });
            break;
        }
        // Only now is the file under this name one this program wrote.
        recorded.retain(|written| written.name != *name);
        recorded.push(Written::of(file, share));
        record(store, &recorded)?;
    }

    // Also when a write failed: a full export must not stay offered beside
    // the half of a background-only one that was written.
    let (stale, current): (Vec<Written>, Vec<Written>) =
        recorded.into_iter().partition(|written| !new_names.contains(written.name.as_str()));
    let mut removal = remove(dir, stale);
    if cut_short.is_none() {
        removal.mark_replaced();
    }
    record(store, &[current, removal.kept].concat())?;
    set_pending(store, still_there(dir, &left_pending).chain(stuck))?;
    if cut_short.is_none() {
        // The files Settings said were removed are replaced now, also when an
        // earlier one could not be removed: that one has a line of its own.
        reset_removed_count(store);
    }
    cut_short.or(removal.failure).map_or(Ok(()), Err)
}

/// Forgets how many withdrawn files were removed, once nothing is left for
/// Settings to say "export again" about. Only logged when it fails: the
/// count is a hint, and the files are in place either way.
fn reset_removed_count(store: &DialogueStore) {
    if let Err(err) = store.set_setting(REMOVED_KEY, "0") {
        tracing::warn!(%err, "could not reset the count of removed shard files");
    }
}

/// Removes every file an export wrote into `dir`.
///
/// # Errors
///
/// [`ExportedError::Remove`] names how many recorded files could not be
/// read or removed; they stay recorded as withdrawn, so they are never
/// offered and a later try removes them.
pub fn remove_all(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
) -> Result<(), ExportedError> {
    let earlier = record_for_writing(store)?;
    let left_pending = pending(store)?;
    remove_temporaries(
        dir,
        earlier
            .iter()
            .map(|written| written.name.as_str())
            .chain(left_pending.iter().map(String::as_str)),
    );
    set_pending(store, still_there(dir, &left_pending))?;
    let mut removal = remove(dir, earlier);
    removal.mark_replaced();
    record(store, &removal.kept)?;
    removal.failure.map_or(Ok(()), Err)
}

/// Withdraws every recorded file in one write, before "Delete all of it"
/// forgets what was read: a delete that then fails part way leaves no entry
/// offered, and none naming the works it deleted.
///
/// # Errors
///
/// [`DialogueError`] when the record could not be read or kept; then the
/// caller must not delete anything.
pub fn withdraw_all(_held: &Exclusive, store: &DialogueStore) -> Result<(), DialogueError> {
    // One that will not parse names nothing; [`remove_all`] sets it aside and
    // [`forget_set_aside`] then lets it go.
    let Some(Ok(mut recorded)) = parsed_record(store)? else { return Ok(()) };
    let mut changed = false;
    for written in &mut recorded {
        changed |= written.withdraw();
    }
    if changed {
        record(store, &recorded)?;
    }
    Ok(())
}

/// After "Delete all of it": drops the unreadable records set aside, which
/// may name works just deleted, and the count of removed files, since
/// nothing is left to export again about.
///
/// # Errors
///
/// [`DialogueError`] when the set-aside records could not be cleared.
pub fn forget_set_aside(_held: &Exclusive, store: &DialogueStore) -> Result<(), DialogueError> {
    store.set_setting(UNREADABLE_RECORD_KEY, "")?;
    reset_removed_count(store);
    Ok(())
}

/// What [`offered`] finds among the recorded files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offered {
    /// The files still in `dir` at their recorded length that hold nothing
    /// the reader has made theirs since, by name, with that length.
    pub files: Vec<(String, u64)>,
    /// How many withdrawn files were removed since the last export.
    pub removed: u64,
    /// How many withdrawn files are still in `dir` at their length because
    /// they could not be removed. They are not offered.
    pub withdrawn: usize,
}

/// Removes the withdrawn files, then lists the recorded files still in `dir`
/// at their recorded length. Nothing else in the folder is offered.
///
/// # Errors
///
/// The store's read errors: then nothing is offered.
pub fn offered(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
) -> Result<Offered, DialogueError> {
    let swept = sweep(store, dir)?;
    let mut files: Vec<(String, u64)> = swept
        .current
        .into_iter()
        .filter(|written| in_place(dir, written))
        .map(|written| (written.name, written.bytes))
        .collect();
    files.sort_unstable();
    Ok(Offered { files, removed: removed_count(store)?, withdrawn: swept.stuck })
}

/// Removes the withdrawn files, then the bytes of the recorded file `name`,
/// if it still holds exactly what the export wrote and nothing in it has
/// become the reader's since.
///
/// # Errors
///
/// The store's read errors: then nothing is served.
pub fn read_offered(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
    name: &str,
) -> Result<Option<Vec<u8>>, DialogueError> {
    let swept = sweep(store, dir)?;
    let Some(written) = swept.current.into_iter().find(|written| written.name == name) else {
        return Ok(None);
    };
    let Check::AsWritten(bytes) = check(&dir.join(name), &written) else { return Ok(None) };
    // Again: a mark is written without the lock, so one may have landed
    // since the sweep.
    Ok(is_current(store, &written)?.then_some(bytes))
}

/// Removes every recorded file that is withdrawn now.
///
/// Called right after a mark that may withdraw one. [`offered`] and
/// [`read_offered`] do the same first, so a mark this missed is caught there.
///
/// # Errors
///
/// The store's read errors.
pub fn remove_withdrawn(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
) -> Result<(), DialogueError> {
    sweep(store, dir).map(drop)
}

/// What [`sweep`] leaves.
#[derive(Default)]
struct Swept {
    /// The entries still current, whether or not their file is in place.
    current: Vec<Written>,
    /// Withdrawn files still in place, which could not be removed.
    stuck: usize,
}

fn sweep(store: &DialogueStore, dir: &Path) -> Result<Swept, DialogueError> {
    // A record that will not parse names nothing, so nothing is removed on
    // its account, and it is left as it is for the next export to set aside.
    let Some(Ok(recorded)) = parsed_record(store)? else { return Ok(Swept::default()) };
    let mut current = Vec::new();
    let mut withdrawn = Vec::new();
    let mut moved_away = false;
    for written in recorded {
        if !is_current(store, &written)? {
            withdrawn.push(written);
        } else if is_gone(dir, &written) {
            // Removed or replaced by the reader: no longer this program's
            // file, so its entry, and the works it names, go.
            moved_away = true;
        } else {
            current.push(written);
        }
    }
    if withdrawn.is_empty() && !moved_away {
        return Ok(Swept { current, stuck: 0 });
    }
    let removal = remove(dir, withdrawn);
    if removal.changed || moved_away {
        // The files are removed either way, and an entry whose file is gone
        // is dropped by the next sweep; one that could not be removed is not
        // current, so it stays unoffered even if this write is lost.
        if let Err(err) = record(store, &[current.as_slice(), &removal.kept].concat()) {
            tracing::warn!(%err, "could not record which withdrawn shard files were removed");
        }
    }
    if removal.removed > 0 {
        let count = removed_count(store)?.saturating_add(removal.removed as u64);
        if let Err(err) = store.set_setting(REMOVED_KEY, &count.to_string()) {
            tracing::warn!(%err, "could not count the withdrawn shard files removed");
        }
    }
    let stuck = removal.kept.iter().filter(|written| in_place(dir, written)).count();
    Ok(Swept { current, stuck })
}

/// Whether nothing under `written`'s name in `dir` can be the file an
/// export wrote: it is missing, not a plain file, or of another length.
/// Read without the file's bytes; a folder that cannot be read says nothing.
fn is_gone(dir: &Path, written: &Written) -> bool {
    if !is_shard_name(&written.name) {
        return true;
    }
    match std::fs::symlink_metadata(dir.join(&written.name)) {
        Ok(meta) => !meta.file_type().is_file() || meta.len() != written.bytes,
        Err(err) => err.kind() == ErrorKind::NotFound,
    }
}

/// Whether `written` is still in `dir` as a plain file of its recorded
/// length, without reading it.
fn in_place(dir: &Path, written: &Written) -> bool {
    is_shard_name(&written.name)
        && std::fs::symlink_metadata(dir.join(&written.name))
            .is_ok_and(|meta| meta.file_type().is_file() && meta.len() == written.bytes)
}

fn removed_count(store: &DialogueStore) -> Result<u64, DialogueError> {
    let Some(raw) = store.setting(REMOVED_KEY)? else { return Ok(0) };
    Ok(raw.parse().unwrap_or_else(|err| {
        tracing::warn!(%err, "the count of removed shard files does not parse; counting from 0");
        0
    }))
}

/// Whether the share that wrote `written`, made now, would still pass on
/// every work in it. A file recorded without its works (by 0.6.23) is not:
/// which works it holds and which share wrote it were not kept.
fn is_current(store: &DialogueStore, written: &Written) -> Result<bool, DialogueError> {
    if written.withdrawn {
        return Ok(false);
    }
    match (written.share, &written.galleries) {
        (Some(share), Some(galleries)) => store.shares_all(galleries, share.is_background_only()),
        _ => Ok(false),
    }
}

/// Withdraws every recorded file that may hold `id`, for good, before the
/// work is deleted on its own: once it is, nothing the store keeps says it
/// was ever the reader's. [`remove_withdrawn`] then removes them.
///
/// # Errors
///
/// [`DialogueError`] when the record could not be read or kept; then the
/// caller must not delete the work.
pub fn withdraw_holding(
    _held: &Exclusive,
    store: &DialogueStore,
    id: i32,
) -> Result<(), DialogueError> {
    // One that will not parse names nothing to withdraw, and is left for the
    // next export to set aside rather than set aside again on every delete.
    let Some(Ok(mut recorded)) = parsed_record(store)? else { return Ok(()) };
    let mut changed = false;
    for written in recorded.iter_mut().filter(|written| !written.withdrawn && written.may_hold(id))
    {
        changed |= written.withdraw();
    }
    if changed {
        record(store, &recorded)?;
    }
    Ok(())
}

/// A plain file named like a shard that no export recorded, as it was when
/// it was counted. The reader confirms removing exactly these; a file that
/// differs in any of the three when the answer comes is left alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldFile {
    pub name: String,
    pub bytes: u64,
    /// When it was last changed, in nanoseconds since 1970 as a decimal
    /// string: a number that size does not survive JSON in a browser.
    pub modified: String,
}

/// Every plain file in `dir` named like a shard that the record does not
/// name. Links, folders and whatever is inside a folder are left out.
pub fn unrecorded(store: &DialogueStore, dir: &Path) -> Result<Vec<OldFile>, DialogueError> {
    let recorded = recorded_names(store)?;
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(Vec::new()) };
    let mut files: Vec<OldFile> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !is_shard_name(&name) || recorded.contains(&name) {
                return None;
            }
            // Not followed: a link is not a file of this folder's.
            let meta = std::fs::symlink_metadata(entry.path()).ok()?;
            meta.file_type().is_file().then(|| OldFile {
                name,
                bytes: meta.len(),
                modified: modified_of(&meta),
            })
        })
        .collect();
    files.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

fn modified_of(meta: &std::fs::Metadata) -> String {
    meta.modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or_else(String::new, |since| since.as_nanos().to_string())
}

/// Removes those of `confirmed` that are still unrecorded plain files named
/// like shards, of the same length and last changed at the same moment as
/// when they were counted, and returns how many it removed. Any other is
/// skipped.
///
/// # Errors
///
/// [`ExportedError::Remove`] names how many could not be removed.
pub fn remove_unrecorded(
    _held: &Exclusive,
    store: &DialogueStore,
    dir: &Path,
    confirmed: &[OldFile],
) -> Result<usize, ExportedError> {
    let still = unrecorded(store, dir)?;
    let mut removed = 0;
    let mut left = 0;
    let mut first = None;
    for file in confirmed.iter().filter(|file| still.contains(file)) {
        match std::fs::remove_file(dir.join(&file.name)) {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(name = %file.name, %err, "could not remove an old shard file");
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

/// Whether `name` is one an export writes: the shard grammar exactly, so
/// nothing that could lead out of the folder, and nothing no export would
/// ever have written.
pub(crate) fn is_shard_name(name: &str) -> bool {
    Shard::parse_file_name(name).is_some()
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

/// Why [`write_whole`] failed, and whether the temporary file it created is
/// still there.
struct WriteFailure {
    source: std::io::Error,
    temporary_left: bool,
}

/// Writes `bytes` to a new temporary file beside `name` and renames it into
/// place. A rename replaces the directory entry and follows no link.
fn write_whole(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    ops: &FileOps<impl Fn(&mut File, &[u8]) -> std::io::Result<()>>,
) -> Result<(), WriteFailure> {
    let temporary = dir.join(temporary_name(name));
    // `create_new` refuses anything already there, a link included.
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|source| WriteFailure { source, temporary_left: false })?;
    let whole = (ops.write)(&mut file, bytes).and_then(|()| file.sync_all());
    // Closed before the rename: Windows refuses to rename a file that is
    // open without delete sharing, and some scanners open it that way.
    drop(file);
    if let Err(source) = whole.and_then(|()| std::fs::rename(&temporary, dir.join(name))) {
        let removed = (ops.remove)(&temporary);
        if let Err(err) = &removed {
            tracing::warn!(%name, %err, "could not remove a shard file that was cut short");
        }
        return Err(WriteFailure { source, temporary_left: removed.is_err() });
    }
    sync_folder(dir);
    Ok(())
}

/// Makes the rename itself durable where the platform lets a folder be
/// synced. A failure is only logged: the file is in place either way, and
/// a rename lost to a power cut leaves the record naming a missing file,
/// which is treated as gone.
fn sync_folder(dir: &Path) {
    #[cfg(unix)]
    if let Err(err) = File::open(dir).and_then(|folder| folder.sync_all()) {
        tracing::warn!(dir = %dir.display(), %err, "could not sync the shard folder");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// The names in `names` whose temporary file is still a plain file in
/// `dir`: one [`remove_temporaries`] could not remove stays pending.
fn still_there<'a>(dir: &'a Path, names: &'a [String]) -> impl Iterator<Item = &'a str> {
    names.iter().map(String::as_str).filter(|name| {
        std::fs::symlink_metadata(dir.join(temporary_name(name)))
            .is_ok_and(|meta| meta.file_type().is_file())
    })
}

/// Removes the temporary file of every name in `names`. Each is a name the
/// record holds, or one an earlier export set down as about to write before
/// it created that file and did not clear, so the exact temporary name under
/// it is this program's own leftover. Only plain files; anything else stays.
fn remove_temporaries<'a>(dir: &Path, names: impl IntoIterator<Item = &'a str>) {
    for name in names {
        let path = dir.join(temporary_name(name));
        let is_file = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file());
        if !is_file {
            continue;
        }
        if let Err(err) = std::fs::remove_file(&path) {
            tracing::warn!(%name, %err, "could not remove a shard file that was cut short");
        }
    }
}

/// What [`remove`] did.
struct Removal {
    /// The records of files that could not be read or removed, withdrawn.
    kept: Vec<Written>,
    /// How many it removed, leaving out those an export or "Delete all of
    /// it" already replaced.
    removed: usize,
    /// Whether any entry was dropped or newly withdrawn, so the record must
    /// be written again.
    changed: bool,
    failure: Option<ExportedError>,
}

/// Removes the files in `records` that are still as written. A file that is
/// gone, is no longer a plain file, or reads fine and holds other bytes
/// leaves the record: it is no longer this program's. One that could not be
/// read or removed stays recorded, withdrawn, so it is never offered again
/// and a later try removes it.
fn remove(dir: &Path, records: Vec<Written>) -> Removal {
    let mut kept = Vec::new();
    let mut removed = 0;
    let mut changed = false;
    let mut first = None;
    for mut written in records {
        let path = dir.join(&written.name);
        let failed = match check(&path, &written) {
            Check::Gone | Check::Changed => {
                changed = true;
                continue;
            }
            Check::Unreadable(err) => err,
            Check::AsWritten(_) => match std::fs::remove_file(&path) {
                Ok(()) => {
                    removed += usize::from(!written.replaced);
                    changed = true;
                    continue;
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    changed = true;
                    continue;
                }
                Err(err) => err,
            },
        };
        tracing::warn!(name = %written.name, err = %failed, "could not remove an exported shard");
        first.get_or_insert(failed);
        changed |= written.withdraw();
        kept.push(written);
    }
    let failure = first.map(|first| ExportedError::Remove { count: kept.len(), first });
    Removal { kept, removed, changed, failure }
}

impl Removal {
    /// The files kept are left over from an export or a delete that clears
    /// the count of removed files.
    fn mark_replaced(&mut self) {
        for written in &mut self.kept {
            written.replaced = true;
        }
    }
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
    if !is_shard_name(&written.name) {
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
                // A write of the new record that failed leaves the same one
                // to be set aside again; once is enough.
                Some(earlier) if format!("\n{earlier}\n").contains(&format!("\n{raw}\n")) => {
                    earlier
                }
                Some(earlier) if !earlier.is_empty() => format!("{earlier}\n{raw}"),
                _ => raw,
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

/// The names an export set down as about to write and did not clear: it
/// failed to finish or was killed. One that does not parse names nothing.
fn pending(store: &DialogueStore) -> Result<Vec<String>, DialogueError> {
    let Some(raw) = store.setting(PENDING_KEY)? else { return Ok(Vec::new()) };
    Ok(serde_json::from_str(&raw).unwrap_or_else(|err| {
        tracing::warn!(%err, "the names an export was writing do not parse; none is cleaned up");
        Vec::new()
    }))
}

fn set_pending<'a>(
    store: &DialogueStore,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), DialogueError> {
    let names: Vec<&str> = names.into_iter().collect();
    store.set_setting(PENDING_KEY, &serde_json::to_string(&names)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsuburu_dialogue::{PageText, Priority};

    /// A store holding works with the given ids, and the shard files a full
    /// export of it writes.
    fn exported(dir: &Path, ids: &[i32]) -> (DialogueStore, Vec<NewFile>) {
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
                NewFile {
                    name: shard.file_name(&encoded),
                    galleries: shard.entries.iter().map(|entry| entry.gallery_id).collect(),
                    bytes: encoded,
                }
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

    fn old_names(store: &DialogueStore, dir: &Path) -> Vec<String> {
        unrecorded(store, dir).unwrap().into_iter().map(|file| file.name).collect()
    }

    /// An entry for a name that is not counted, as a page could send it.
    fn asked_for(name: &str) -> OldFile {
        OldFile { name: name.to_string(), bytes: 0, modified: String::new() }
    }

    /// Writes with `write` and removes as the program does.
    fn writing(
        write: impl Fn(&mut File, &[u8]) -> std::io::Result<()>,
    ) -> FileOps<impl Fn(&mut File, &[u8]) -> std::io::Result<()>> {
        FileOps { write, remove: |path| std::fs::remove_file(path) }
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

        let cut_short = replace_with(
            &store,
            &shards,
            Share::Full,
            &files,
            writing(|file, bytes| {
                file.write_all(&bytes[..bytes.len() / 2])?;
                Err(std::io::Error::other("the disk is full"))
            }),
        );

        assert!(matches!(cut_short, Err(ExportedError::Write { .. })), "{cut_short:?}");
        assert!(names_in(&shards).is_empty(), "left behind: {:?}", names_in(&shards));
        assert!(offered(&exclusive(), &store, &shards).unwrap().files.is_empty());
    }

    /// An export that stopped half way (the app was killed) left a temporary
    /// file; the next export removes it, and only it.
    #[test]
    fn a_temporary_file_a_crash_left_is_removed_and_nothing_like_it() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let name = &files[0].name;
        record(&store, &[Written::of(&files[0], Share::Full)]).unwrap();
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
        std::os::unix::fs::symlink(&outside, shards.join(&files[0].name)).unwrap();

        let refused = replace(&exclusive(), &store, &shards, Share::Full, &files);

        assert!(matches!(refused, Err(ExportedError::Occupied { .. })), "{refused:?}");
        assert_eq!(std::fs::read(&outside).unwrap(), b"the reader's");
        assert!(std::fs::symlink_metadata(shards.join(&files[0].name)).unwrap().is_symlink());
    }

    #[test]
    fn a_file_of_the_reader_s_under_the_name_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        std::fs::write(shards.join(&files[0].name), b"the reader's").unwrap();

        let refused = replace(&exclusive(), &store, &shards, Share::Full, &files);

        assert!(matches!(refused, Err(ExportedError::Occupied { .. })), "{refused:?}");
        assert_eq!(std::fs::read(shards.join(&files[0].name)).unwrap(), b"the reader's");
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
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        let path = shards.join(&files[0].name);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            // Running as root, which reads anything: nothing to test here.
            return;
        }

        let failed = remove_all(&exclusive(), &store, &shards);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert!(failed.unwrap_err().to_string().starts_with("1 shard files"));
        assert_eq!(recorded_names_of(&store), [files[0].name.clone()]);
        assert!(path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_recorded_file_that_cannot_be_removed_stays_recorded_and_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o555)).unwrap();
        if File::create(shards.join("probe")).is_ok() {
            // Running as root, which writes anywhere: nothing to test here.
            std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let failed = remove_all(&exclusive(), &store, &shards);

        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert_eq!(recorded_names_of(&store), [files[0].name.clone()]);
        remove_all(&exclusive(), &store, &shards).unwrap();
        assert!(names_in(&shards).is_empty(), "a later try removes it");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_under_a_recorded_name_is_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        let outside = dir.path().join("outside");
        std::fs::rename(shards.join(&files[0].name), &outside).unwrap();
        std::os::unix::fs::symlink(&outside, shards.join(&files[0].name)).unwrap();

        remove_all(&exclusive(), &store, &shards).unwrap();

        assert!(std::fs::symlink_metadata(shards.join(&files[0].name)).unwrap().is_symlink());
        assert_eq!(std::fs::read(&outside).unwrap(), files[0].bytes);
        assert!(offered(&exclusive(), &store, &shards).unwrap().files.is_empty());
    }

    #[test]
    fn a_folder_under_a_recorded_name_is_not_removed_or_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        record(&store, &[Written::of(&files[0], Share::Full)]).unwrap();
        std::fs::create_dir(shards.join(&files[0].name)).unwrap();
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
        for NewFile { name, bytes, .. } in &files {
            std::fs::write(shards.join(name), bytes).unwrap();
        }
        store.set_setting(RECORD_KEY, "{ not json").unwrap();

        assert!(offered(&exclusive(), &store, &shards).unwrap().files.is_empty());
        remove_all(&exclusive(), &store, &shards).unwrap();

        let names: Vec<String> = files.iter().map(|file| file.name.clone()).collect();
        assert_eq!(names_in(&shards), names);
        assert_eq!(store.setting(UNREADABLE_RECORD_KEY).unwrap().as_deref(), Some("{ not json"));
        assert_eq!(old_names(&store, &shards), names);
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
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        let NewFile { name, bytes, .. } = &files[0];

        assert_eq!(
            offered(&exclusive(), &store, &shards).unwrap().files,
            [(name.clone(), bytes.len() as u64)]
        );
        assert_eq!(
            read_offered(&exclusive(), &store, &shards, name).unwrap().as_ref(),
            Some(bytes)
        );

        let mut same_length = bytes.clone();
        *same_length.last_mut().unwrap() ^= 1;
        std::fs::write(shards.join(name), &same_length).unwrap();
        assert_eq!(
            read_offered(&exclusive(), &store, &shards, name).unwrap(),
            None,
            "the digest is checked"
        );
    }

    #[test]
    fn only_plain_shard_named_files_with_no_record_are_old_and_only_confirmed_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        let old = "dialogue-1-2-0123456789abcdef.tsd".to_string();
        let also_old = "dialogue-3-4-0123456789abcdef.tsd".to_string();
        std::fs::write(shards.join(&old), b"an earlier version's").unwrap();
        std::fs::write(shards.join(&also_old), b"an earlier version's").unwrap();
        std::fs::write(shards.join("notes.txt"), b"mine").unwrap();
        std::fs::write(shards.join("dialogue-1-2-xyz.tsd"), b"not a shard name").unwrap();
        std::fs::create_dir(shards.join("dialogue-5-6-0123456789abcdef.tsd")).unwrap();

        let confirmed = unrecorded(&store, &shards).unwrap();
        assert_eq!(old_names(&store, &shards), [old.clone(), also_old.clone()]);

        let later = "dialogue-9-10-0123456789abcdef.tsd";
        std::fs::write(shards.join(later), b"arrived after the question").unwrap();
        let mut asked = confirmed.clone();
        asked.extend(
            [
                "notes.txt",
                "dialogue-1-2-xyz.tsd",
                "dialogue-5-6-0123456789abcdef.tsd",
                later,
                files[0].name.as_str(),
            ]
            .map(asked_for),
        );
        let removed = remove_unrecorded(&exclusive(), &store, &shards, &asked).unwrap();

        assert_eq!(removed, 2);
        let mut left = vec![
            "dialogue-1-2-xyz.tsd".to_string(),
            "dialogue-5-6-0123456789abcdef.tsd".into(),
            later.into(),
            "notes.txt".into(),
            files[0].name.clone(),
        ];
        left.sort_unstable();
        assert_eq!(names_in(&shards), left);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_named_like_a_shard_is_neither_old_nor_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        std::fs::write(shards.join("notes.txt"), b"mine").unwrap();
        let link = "dialogue-7-8-0123456789abcdef.tsd";
        std::os::unix::fs::symlink(shards.join("notes.txt"), shards.join(link)).unwrap();

        assert!(unrecorded(&store, &shards).unwrap().is_empty());
        let removed = remove_unrecorded(&exclusive(), &store, &shards, &[asked_for(link)]).unwrap();

        assert_eq!(removed, 0);
        assert!(std::fs::symlink_metadata(shards.join(link)).unwrap().is_symlink());
        assert_eq!(std::fs::read(shards.join("notes.txt")).unwrap(), b"mine");
    }

    /// Only a name the shard grammar accepts is one an export could have
    /// written, so only such a file is counted or removed.
    #[test]
    fn old_files_are_counted_and_removed_by_the_shard_grammar_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let near_misses = [
            "dialogue--7-0123456789abcdef.tsd",
            "dialogue-7--0123456789abcdef.tsd",
            "dialogue-010-20-0123456789abcdef.tsd",
            "dialogue-1-2-0123456789ABCDEF.tsd",
            "dialogue-5-3-0123456789abcdef.tsd",
        ];
        for name in near_misses {
            std::fs::write(shards.join(name), b"not a name an export writes").unwrap();
        }
        let real = "dialogue-0-99999-0123456789abcdef.tsd";
        std::fs::write(shards.join(real), b"an earlier version's").unwrap();

        assert_eq!(old_names(&store, &shards), [real]);
        let asked: Vec<OldFile> = near_misses.map(asked_for).into();
        assert_eq!(remove_unrecorded(&exclusive(), &store, &shards, &asked).unwrap(), 0);
        let confirmed = unrecorded(&store, &shards).unwrap();
        assert_eq!(remove_unrecorded(&exclusive(), &store, &shards, &confirmed).unwrap(), 1);

        let mut left: Vec<String> = near_misses.map(String::from).into();
        left.sort_unstable();
        assert_eq!(names_in(&shards), left);
    }

    /// The listing is not recursive and no shard name holds a separator, so
    /// a shard inside a subfolder is neither counted nor removed.
    #[test]
    fn a_shard_in_a_subfolder_is_neither_counted_nor_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        std::fs::create_dir(shards.join("kept")).unwrap();
        let inside = shards.join("kept").join("dialogue-1-2-0123456789abcdef.tsd");
        std::fs::write(&inside, b"the reader's").unwrap();

        assert!(unrecorded(&store, &shards).unwrap().is_empty());
        let asked = [asked_for("kept/dialogue-1-2-0123456789abcdef.tsd")];
        assert_eq!(remove_unrecorded(&exclusive(), &store, &shards, &asked).unwrap(), 0);
        assert!(inside.exists());
    }

    /// What the reader confirmed is the file as it was counted: one changed
    /// in length or in time since the question opened is left alone.
    #[test]
    fn a_confirmed_file_that_changed_after_the_question_is_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let longer = "dialogue-1-2-0123456789abcdef.tsd";
        let touched = "dialogue-3-4-0123456789abcdef.tsd";
        let untouched = "dialogue-5-6-0123456789abcdef.tsd";
        for name in [longer, touched, untouched] {
            std::fs::write(shards.join(name), b"an earlier version's").unwrap();
        }
        let confirmed = unrecorded(&store, &shards).unwrap();

        std::fs::write(shards.join(longer), b"an earlier version's, and more").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        File::options()
            .write(true)
            .open(shards.join(touched))
            .unwrap()
            .set_modified(later)
            .unwrap();
        let removed = remove_unrecorded(&exclusive(), &store, &shards, &confirmed).unwrap();

        assert_eq!(removed, 1);
        assert_eq!(names_in(&shards), [longer, touched]);
    }

    /// A file already under a name, holding the same bytes, is not the
    /// export's until the export's own file is renamed over it. If that write
    /// fails, the file stays unrecorded, so nothing later removes it.
    #[test]
    fn a_failed_write_never_records_a_file_that_was_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[1, 777_000_001]);
        assert_eq!(files.len(), 2, "one file per range");
        let shards = folder(dir.path());
        let first = &files[0].name;
        let NewFile { name: there, bytes, .. } = &files[1];
        std::fs::write(shards.join(there), bytes).unwrap();

        let failed = replace_with(
            &store,
            &shards,
            Share::Full,
            &files,
            writing(|file, contents| {
                if contents == bytes.as_slice() {
                    return Err(std::io::Error::other("the disk is full"));
                }
                file.write_all(contents)
            }),
        );

        assert!(matches!(failed, Err(ExportedError::Write { .. })), "{failed:?}");
        assert_eq!(recorded_names_of(&store), std::slice::from_ref(first), "only what was written");
        remove_all(&exclusive(), &store, &shards).unwrap();
        assert_eq!(names_in(&shards), std::slice::from_ref(there));
        assert_eq!(std::fs::read(shards.join(there)).unwrap(), *bytes);
    }

    /// A failed export still removes what earlier exports wrote and this one
    /// replaces, so a full export never stays offered beside a part of a
    /// background-only one.
    #[test]
    fn a_failed_export_still_removes_the_earlier_files_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let (store, earlier) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &earlier).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let (_, later) = exported(elsewhere.path(), &[777_000_002]);

        let failed = replace_with(
            &store,
            &shards,
            Share::Full,
            &later,
            writing(|_, _| Err(std::io::Error::other("the disk is full"))),
        );

        assert!(matches!(failed, Err(ExportedError::Write { .. })), "{failed:?}");
        assert!(names_in(&shards).is_empty(), "left: {:?}", names_in(&shards));
        assert!(recorded_names_of(&store).is_empty());
    }

    /// An export killed after it set down what it was about to write left a
    /// temporary file whose name never reached the record; the next export
    /// removes it.
    #[test]
    fn a_temporary_file_an_export_killed_part_way_left_is_removed_by_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let gone = "dialogue-1-2-0123456789abcdef.tsd";
        set_pending(&store, [gone, files[0].name.as_str()]).unwrap();
        std::fs::write(shards.join(temporary_name(gone)), b"half").unwrap();
        std::fs::write(shards.join(temporary_name(&files[0].name)), b"half").unwrap();

        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();

        assert_eq!(names_in(&shards), [files[0].name.clone()]);
        assert!(pending(&store).unwrap().is_empty(), "cleared once done");
    }

    /// An export stopped by a taken name writes nothing, yet the earlier
    /// export it would have replaced is not left offered.
    #[test]
    fn an_export_stopped_by_a_taken_name_still_removes_the_earlier_files() {
        let dir = tempfile::tempdir().unwrap();
        let (store, earlier) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &earlier).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let (_, later) = exported(elsewhere.path(), &[777_000_002]);
        std::fs::write(shards.join(&later[0].name), b"the reader's own file").unwrap();

        let stopped = replace(&exclusive(), &store, &shards, Share::Full, &later);

        assert!(matches!(stopped, Err(ExportedError::Occupied { .. })), "{stopped:?}");
        assert_eq!(names_in(&shards), [later[0].name.clone()], "only the reader's file is left");
        assert!(recorded_names_of(&store).is_empty());
    }

    /// A temporary file under a name this export is about to write, which no
    /// record or earlier pending set names, is not this program's: it is left,
    /// and the write under that name fails rather than removing it.
    #[test]
    fn a_temporary_file_nothing_proves_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let stray = shards.join(temporary_name(&files[0].name));
        std::fs::write(&stray, b"somebody else's").unwrap();

        let failed = replace(&exclusive(), &store, &shards, Share::Full, &files);

        assert!(matches!(failed, Err(ExportedError::Write { .. })), "{failed:?}");
        assert_eq!(std::fs::read(&stray).unwrap(), b"somebody else's");
        assert!(recorded_names_of(&store).is_empty());
    }

    /// A write fails and its temporary file cannot be removed (a scanner
    /// holds it on Windows): the name stays pending, so the next export of
    /// the same files removes that leftover and writes them.
    #[test]
    fn a_temporary_file_that_could_not_be_removed_is_removed_by_the_next_export() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[777_000_001]);
        let shards = folder(dir.path());
        let temporary = shards.join(temporary_name(&files[0].name));

        let failed = replace_with(
            &store,
            &shards,
            Share::Full,
            &files,
            FileOps {
                write: |_: &mut File, _: &[u8]| Err(std::io::Error::other("held by a scanner")),
                remove: |_| Err(std::io::Error::other("held by a scanner")),
            },
        );

        assert!(matches!(failed, Err(ExportedError::Write { .. })), "{failed:?}");
        assert!(temporary.is_file(), "the leftover is there");
        assert_eq!(pending(&store).unwrap(), [files[0].name.clone()]);

        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();

        assert_eq!(names_in(&shards), [files[0].name.clone()]);
        assert_eq!(recorded_names_of(&store), [files[0].name.clone()]);
        assert!(pending(&store).unwrap().is_empty());
    }

    #[test]
    fn a_taken_name_is_explained_without_saying_who_wrote_it() {
        let message = ExportedError::Occupied { name: "x.tsd".into() }.to_string();
        assert!(!message.contains("not written by tsuburu"), "{message}");
        assert!(message.contains("Remove old export files"), "{message}");
    }

    const READ: i32 = 777_000_011;
    const SWEPT: i32 = 777_000_012;

    /// How the list sees the folder: the names offered, how many withdrawn
    /// files were removed since the last export, and how many are still
    /// there.
    fn listed(store: &DialogueStore, dir: &Path) -> (Vec<String>, u64, usize) {
        let offered = offered(&exclusive(), store, dir).unwrap();
        let names = offered.files.into_iter().map(|(name, _)| name).collect();
        (names, offered.removed, offered.withdrawn)
    }

    /// The record entry for a file as 0.6.23 wrote it: no share, no works.
    fn as_0_6_23(file: &NewFile) -> Written {
        Written { share: None, galleries: None, ..Written::of(file, Share::Full) }
    }

    fn recorded(store: &DialogueStore) -> Vec<Written> {
        record_for_reading(store).unwrap()
    }

    #[test]
    fn a_file_holding_a_work_read_since_is_removed_from_the_background_only_share_only() {
        for share in [Share::BackgroundOnly, Share::Full] {
            let dir = tempfile::tempdir().unwrap();
            let (store, files) = exported(dir.path(), &[READ, SWEPT]);
            let shards = folder(dir.path());
            replace(&exclusive(), &store, &shards, share, &files).unwrap();
            assert_eq!(listed(&store, &shards), (vec![files[0].name.clone()], 0, 0), "{share:?}");

            assert!(store.mark_read(READ).unwrap());

            let name = &files[0].name;
            if share == Share::Full {
                // A full share passes on what was read: a new one would hold
                // the same works.
                assert_eq!(listed(&store, &shards), (vec![name.clone()], 0, 0));
                assert!(read_offered(&exclusive(), &store, &shards, name).unwrap().is_some());
            } else {
                assert_eq!(read_offered(&exclusive(), &store, &shards, name).unwrap(), None);
                assert!(names_in(&shards).is_empty(), "the withdrawn file is still there");
                assert_eq!(listed(&store, &shards), (Vec::new(), 1, 0));
                assert!(recorded(&store).is_empty(), "its entry stayed");
            }
        }
    }

    #[test]
    fn a_file_holding_a_work_withheld_or_deleted_since_is_removed_from_either_share() {
        for share in [Share::BackgroundOnly, Share::Full] {
            for deleted in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let (store, files) = exported(dir.path(), &[READ, SWEPT]);
                let shards = folder(dir.path());
                replace(&exclusive(), &store, &shards, share, &files).unwrap();

                if deleted {
                    assert!(store.forget(READ).unwrap());
                } else {
                    assert!(store.mark_source_unknown(READ).unwrap());
                }
                remove_withdrawn(&exclusive(), &store, &shards).unwrap();

                assert!(names_in(&shards).is_empty(), "{share:?} {deleted}");
                assert_eq!(listed(&store, &shards), (Vec::new(), 1, 0), "{share:?} {deleted}");
            }
        }
    }

    /// Deleting a work leaves nothing in the store that says it was the
    /// reader's, so the files that may hold it are withdrawn before it goes:
    /// they keep no list of its works from then on, and a file that cannot
    /// be removed is not brought back when the sweep stores the work again.
    #[cfg(unix)]
    #[test]
    fn a_file_withdrawn_for_a_deleted_work_names_no_work_and_never_comes_back() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[READ, SWEPT]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::BackgroundOnly, &files).unwrap();

        withdraw_holding(&exclusive(), &store, READ).unwrap();

        let entry = &recorded(&store)[0];
        assert!(entry.withdrawn && entry.galleries.is_none(), "{entry:?}");
        assert!(!store.setting(RECORD_KEY).unwrap().unwrap().contains(&READ.to_string()));
        assert!(store.forget(READ).unwrap());
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o555)).unwrap();
        if File::create(shards.join("probe")).is_ok() {
            // Running as root, which writes anywhere: nothing to test here.
            std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        store.enqueue(&[READ], Priority::Background).unwrap();
        let line = PageText { page: 0, lines: vec![format!("{READ}")] };
        assert_eq!(store.complete(READ, &[line]).unwrap(), tsuburu_dialogue::Recorded::Stored);
        assert!(store.shares_all(&[READ, SWEPT], true).unwrap(), "the sweep has it again");

        assert_eq!(listed(&store, &shards), (Vec::new(), 0, 1), "stuck, and not offered");
        assert_eq!(read_offered(&exclusive(), &store, &shards, &files[0].name).unwrap(), None);

        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(listed(&store, &shards), (Vec::new(), 1, 0), "removed at the next try");
        assert!(names_in(&shards).is_empty());
    }

    #[test]
    fn deleting_a_work_withdraws_only_the_files_that_hold_it() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[1, 777_000_001]);
        assert_eq!(files.len(), 2, "one file per range");
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::BackgroundOnly, &files).unwrap();

        withdraw_holding(&exclusive(), &store, 1).unwrap();

        assert_eq!(listed(&store, &shards), (vec![files[1].name.clone()], 1, 0));
        assert_eq!(names_in(&shards), [files[1].name.clone()]);
    }

    /// A record entry 0.6.23 wrote says neither which share wrote the file
    /// nor what it holds, so the file is withdrawn and removed once, without
    /// being read for its works; the next export writes new files as usual.
    #[test]
    fn a_file_recorded_by_0_6_23_is_removed_once() {
        for share in [Share::BackgroundOnly, Share::Full] {
            let dir = tempfile::tempdir().unwrap();
            let (store, files) = exported(dir.path(), &[SWEPT]);
            let shards = folder(dir.path());
            replace(&exclusive(), &store, &shards, share, &files).unwrap();
            record(&store, &[as_0_6_23(&files[0])]).unwrap();

            assert_eq!(read_offered(&exclusive(), &store, &shards, &files[0].name).unwrap(), None);
            assert!(names_in(&shards).is_empty(), "{share:?}");
            assert_eq!(listed(&store, &shards), (Vec::new(), 1, 0), "{share:?}");

            replace(&exclusive(), &store, &shards, share, &files).unwrap();
            assert_eq!(listed(&store, &shards), (vec![files[0].name.clone()], 0, 0), "{share:?}");
        }
    }

    /// Every way a withdrawn file may no longer be as written fails closed:
    /// nothing is offered, and only a file still holding exactly what the
    /// export wrote is removed. A missing one, a link, one changed at the
    /// same length and one whose bytes match but do not decode are not this
    /// program's any more and are left where they are, unrecorded; one that
    /// cannot be read stays recorded as withdrawn.
    #[cfg(unix)]
    #[test]
    fn a_withdrawn_file_that_is_not_as_written_is_never_offered_and_never_removed() {
        use std::os::unix::fs::PermissionsExt;
        let undecodable = NewFile {
            name: "dialogue-0-99999-0123456789abcdef.tsd".into(),
            bytes: b"not a shard".to_vec(),
            galleries: Vec::new(),
        };
        for case in ["missing", "link", "same length", "undecodable", "unreadable"] {
            let dir = tempfile::tempdir().unwrap();
            let (store, files) = exported(dir.path(), &[SWEPT]);
            let shards = folder(dir.path());
            let file = if case == "undecodable" { &undecodable } else { &files[0] };
            std::fs::write(shards.join(&file.name), &file.bytes).unwrap();
            record(&store, &[as_0_6_23(file)]).unwrap();
            let path = shards.join(&file.name);
            let outside = dir.path().join("outside");
            match case {
                "missing" => std::fs::remove_file(&path).unwrap(),
                "link" => {
                    std::fs::rename(&path, &outside).unwrap();
                    std::os::unix::fs::symlink(&outside, &path).unwrap();
                }
                "same length" => {
                    let mut changed = file.bytes.clone();
                    *changed.last_mut().unwrap() ^= 1;
                    std::fs::write(&path, changed).unwrap();
                }
                "unreadable" => {
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
                        .unwrap();
                    if std::fs::read(&path).is_ok() {
                        // Running as root, which reads anything.
                        continue;
                    }
                }
                _ => {}
            }
            let there_before = names_in(&shards);

            let (offered, removed, stuck) = listed(&store, &shards);
            let refused = read_offered(&exclusive(), &store, &shards, &file.name).unwrap();

            if case == "unreadable" {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            }
            assert!(offered.is_empty() && refused.is_none(), "{case}: offered");
            assert_eq!(removed, 0, "{case}: counted as removed");
            assert_eq!(names_in(&shards), there_before, "{case}: removed");
            let left = recorded(&store);
            if case == "unreadable" {
                assert_eq!(stuck, 1, "{case}");
                assert!(left[0].withdrawn && left[0].galleries.is_none(), "{case}: {left:?}");
            } else {
                assert_eq!(stuck, 0, "{case}");
                assert!(left.is_empty(), "{case}: still recorded: {left:?}");
            }
            if case == "link" {
                assert_eq!(std::fs::read(&outside).unwrap(), file.bytes, "{case}");
            }
        }
    }

    /// Until the reading history can be read, or while a mark is owed, which
    /// works the reader made theirs is not known: every recorded file is
    /// withdrawn and removed, full ones too.
    #[test]
    fn an_owed_mark_removes_every_recorded_file() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[1, 777_000_001]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files[..1]).unwrap();
        let background = &files[1];
        std::fs::write(shards.join(&background.name), &background.bytes).unwrap();
        let mut entries = recorded(&store);
        entries.push(Written::of(background, Share::BackgroundOnly));
        record(&store, &entries).unwrap();
        assert_eq!(listed(&store, &shards).0.len(), 2);

        store.owe_mark();

        assert_eq!(read_offered(&exclusive(), &store, &shards, &files[0].name).unwrap(), None);
        assert!(names_in(&shards).is_empty(), "left: {:?}", names_in(&shards));
        assert_eq!(listed(&store, &shards), (Vec::new(), 2, 0));
    }

    /// A delete or an export that could not remove a recorded file keeps it
    /// recorded as withdrawn, so a later sweep storing its works again does
    /// not bring it back.
    #[cfg(unix)]
    #[test]
    fn a_recorded_file_that_could_not_be_removed_stays_withdrawn() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[SWEPT]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::BackgroundOnly, &files).unwrap();
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o555)).unwrap();
        if File::create(shards.join("probe")).is_ok() {
            // Running as root, which writes anywhere: nothing to test here.
            std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let failed = remove_all(&exclusive(), &store, &shards);

        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert!(store.shares_all(&[SWEPT], true).unwrap(), "its works would still pass");
        assert_eq!(listed(&store, &shards), (Vec::new(), 0, 1));
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A record that will not parse is set aside once, by the next export,
    /// not again on every single delete.
    #[test]
    fn a_single_delete_leaves_an_unparsable_record_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = exported(dir.path(), &[SWEPT]);
        store.set_setting(RECORD_KEY, "{ not json").unwrap();

        for _ in 0..3 {
            withdraw_holding(&exclusive(), &store, SWEPT).unwrap();
        }

        assert_eq!(store.setting(RECORD_KEY).unwrap().as_deref(), Some("{ not json"));
        assert_eq!(store.setting(UNREADABLE_RECORD_KEY).unwrap(), None);
    }

    /// The count Settings shows is of files removed since the last export.
    #[test]
    fn the_next_export_clears_the_count_of_removed_files() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[READ, SWEPT]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::BackgroundOnly, &files).unwrap();
        assert!(store.mark_read(READ).unwrap());
        assert_eq!(listed(&store, &shards), (Vec::new(), 1, 0));

        let elsewhere = tempfile::tempdir().unwrap();
        let (_, later) = exported(elsewhere.path(), &[SWEPT]);
        replace(&exclusive(), &store, &shards, Share::BackgroundOnly, &later).unwrap();

        assert_eq!(listed(&store, &shards), (vec![later[0].name.clone()], 0, 0));
    }

    /// An export that made its new files says nothing more about removed
    /// ones, also when an earlier file could not be removed: that one has a
    /// line of its own, and the sweep that removes it later does not count
    /// it either.
    #[cfg(unix)]
    #[test]
    fn an_export_that_made_new_files_clears_the_count_even_when_an_old_one_stays() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[SWEPT]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        let earlier = shards.join(&files[0].name);
        std::fs::set_permissions(&earlier, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&earlier).is_ok() {
            // Running as root, which reads anything: nothing to test here.
            return;
        }
        store.set_setting(REMOVED_KEY, "2").unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let (_, later) = exported(elsewhere.path(), &[SWEPT, READ]);
        assert_ne!(later[0].name, files[0].name);

        let failed = replace(&exclusive(), &store, &shards, Share::Full, &later);

        std::fs::set_permissions(&earlier, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert_eq!(removed_count(&store).unwrap(), 0);
        // The new files hold READ too, so it is made this machine's here.
        store.enqueue(&[READ], Priority::Background).unwrap();
        let page = PageText { page: 0, lines: vec![format!("{READ}")] };
        assert_eq!(store.complete(READ, &[page]).unwrap(), tsuburu_dialogue::Recorded::Stored);

        let mut new_names: Vec<String> = later.iter().map(|file| file.name.clone()).collect();
        new_names.sort_unstable();
        assert_eq!(listed(&store, &shards), (new_names.clone(), 0, 0));
        assert_eq!(names_in(&shards), new_names, "the earlier file is still there");
    }

    /// The same for "Delete all of it": the file it could not remove goes at
    /// a later sweep without counting as one to export again for.
    #[cfg(unix)]
    #[test]
    fn a_file_delete_all_left_is_not_counted_when_a_later_sweep_removes_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[SWEPT]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        let earlier = shards.join(&files[0].name);
        std::fs::set_permissions(&earlier, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&earlier).is_ok() {
            // Running as root, which reads anything: nothing to test here.
            return;
        }

        withdraw_all(&exclusive(), &store).unwrap();
        let failed = remove_all(&exclusive(), &store, &shards);
        forget_set_aside(&exclusive(), &store).unwrap();

        std::fs::set_permissions(&earlier, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(failed, Err(ExportedError::Remove { count: 1, .. })), "{failed:?}");
        assert_eq!(listed(&store, &shards), (Vec::new(), 0, 0));
        assert!(names_in(&shards).is_empty(), "left: {:?}", names_in(&shards));
    }

    /// "Delete all of it" withdraws every entry before anything is deleted,
    /// and afterwards keeps neither a set-aside record nor a count.
    #[test]
    fn delete_all_withdraws_every_entry_first_and_then_forgets_what_was_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[READ, SWEPT]);
        let shards = folder(dir.path());
        replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
        store.set_setting(UNREADABLE_RECORD_KEY, "[{\"name\":\"old\"}]").unwrap();
        store.set_setting(REMOVED_KEY, "2").unwrap();

        withdraw_all(&exclusive(), &store).unwrap();

        let entries = recorded(&store);
        assert!(!entries.is_empty());
        assert!(entries.iter().all(|e| e.withdrawn && e.galleries.is_none()), "{entries:?}");
        assert_eq!(listed(&store, &shards).0, Vec::<String>::new());
        forget_set_aside(&exclusive(), &store).unwrap();
        assert_eq!(store.setting(UNREADABLE_RECORD_KEY).unwrap().as_deref(), Some(""));
        assert_eq!(removed_count(&store).unwrap(), 0);
    }

    /// The same unreadable record is set aside once, however often the
    /// write that should replace it fails.
    #[test]
    fn the_same_unreadable_record_is_set_aside_once() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = exported(dir.path(), &[SWEPT]);
        store.set_setting(RECORD_KEY, "{ not json").unwrap();

        for _ in 0..3 {
            assert!(record_for_writing(&store).unwrap().is_empty());
        }
        store.set_setting(RECORD_KEY, "{ other").unwrap();
        record_for_writing(&store).unwrap();

        let kept = store.setting(UNREADABLE_RECORD_KEY).unwrap();
        assert_eq!(kept.as_deref(), Some("{ not json\n{ other"));
    }

    /// A file the reader removed or replaced by hand is no longer this
    /// program's: its entry, and the works it names, go at the next sweep.
    #[test]
    fn an_entry_whose_file_was_removed_by_hand_is_dropped_with_its_works() {
        for replaced in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (store, files) = exported(dir.path(), &[READ, SWEPT]);
            let shards = folder(dir.path());
            replace(&exclusive(), &store, &shards, Share::Full, &files).unwrap();
            let path = shards.join(&files[0].name);
            std::fs::remove_file(&path).unwrap();
            if replaced {
                std::fs::write(&path, b"the reader's own").unwrap();
            }

            remove_withdrawn(&exclusive(), &store, &shards).unwrap();

            assert!(recorded(&store).is_empty(), "replaced={replaced}: {:?}", recorded(&store));
            assert_eq!(listed(&store, &shards), (Vec::new(), 0, 0), "replaced={replaced}");
            assert_eq!(names_in(&shards).len(), usize::from(replaced), "the reader's file went");
        }
    }

    #[test]
    fn the_record_keeps_which_share_wrote_each_file_and_its_works() {
        let dir = tempfile::tempdir().unwrap();
        let (store, files) = exported(dir.path(), &[SWEPT, READ]);
        let shards = folder(dir.path());

        replace(&exclusive(), &store, &shards, Share::BackgroundOnly, &files).unwrap();

        let raw = store.setting(RECORD_KEY).unwrap().unwrap();
        let entry: serde_json::Value =
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()[0].clone();
        assert_eq!(entry["share"], "background_only", "{raw}");
        assert_eq!(entry["galleries"], serde_json::json!([READ, SWEPT]), "{raw}");
        assert!(entry.get("withdrawn").is_none(), "{raw}");
    }
}
