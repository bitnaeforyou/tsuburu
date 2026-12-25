//! Where recognised text and the work queue live.
//!
//! One redb file. Text is stored per gallery in a compact binary form
//! behind LZ4, and searched by scanning, the way the message search that inspired it
//! does; there is no inverted index to build or rebuild. The queue is a
//! separate table keyed so that the next job is always the first key.
//!
//! The scan is what has to stay fast. With a Korean corpus imported
//! (108k works, 1.5 GB of text) a query touches everything, so pages are
//! decoded without JSON, decompressed with LZ4 rather than deflate, scored
//! without allocating per candidate, and split across threads.

use redb::{Database, ReadableTable, ReadableTableMetadata, TableDefinition};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::matcher::{Match, Query};
use crate::shard::{Shard, ShardEntry};
use tsuburu_text::codes_into;

/// gallery id -> JobRecord JSON
const JOBS: TableDefinition<i32, &str> = TableDefinition::new("jobs");
/// (inverted priority, added_at, gallery id) -> () ; first key is the next job
const QUEUE: TableDefinition<(u8, u64, i32), ()> = TableDefinition::new("queue");
/// gallery id -> LZ4 of the binary page encoding (see `encode_pages`)
const TEXT: TableDefinition<i32, &[u8]> = TableDefinition::new("text");
/// gallery id -> LZ4 of the match codes alone (see `encode_codes`). A scan
/// reads only this table; text is fetched for the few pages that hit.
const CODES: TableDefinition<i32, &[u8]> = TableDefinition::new("codes");
/// (gallery, page) -> the passage's embedding, for pages this machine read
/// itself. an imported index covers its own corpus and nothing after it; these
/// are scanned beside it so a work you read is findable by meaning too.
const VECTORS: TableDefinition<(i32, u16), &[u8]> = TableDefinition::new("vectors");
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");

/// Meta key set once the read-mark repair has run over this store, to how
/// many works it marked.
///
/// Releases up to 0.6.18 filed a page the reader opened in a work the sweep
/// had queued or failed on as swept, without the read mark, and a hunt the
/// refill retried kept the sweep's priority up to 0.6.21. Nothing in such a
/// record tells it from a real sweep, so every work holding text recognised
/// here before this key was set is taken as the reader's.
///
/// Only works with text are covered. A hunt the refill demoted that held no
/// text at the upgrade stays the sweep's once swept; the share then shows
/// only that the work is in the sweep's own list, which the refill had
/// already put it in. Builds before this one ignore the key, so a store they
/// write to after this one opened it gets unmarked records that this repair
/// does not visit again.
const READ_MARK_REPAIRED: &str = "read_mark_repaired";

/// Meta key set once the reading history has been reconciled with this
/// store, to how many works that changed.
///
/// Up to 0.6.22 reading a work the sweep had stored left no trace in this
/// store, so a work read then stayed in every background-only share. The
/// reading history ([`ReadingHistory`]) still names it; the first open given
/// that history keeps each of its works out once, by the read-indexing mode
/// at that moment, as reading it now would. Set in the same commit, after
/// the [`READ_MARK_REPAIRED`] repair.
const HISTORY_RECONCILED: &str = "history_reconciled";

/// The source a record names for text whose origin no record could say: kept
/// beside a record that would not parse, or with none at all. It may be an
/// import or the reader's, so no share passes it on, the published corpus
/// included. A work the reader read with read indexing off is withheld the
/// same way (see [`DialogueStore::mark_source_unknown`]).
const UNKNOWN_SOURCE: &str = "unknown";

/// 2: LZ4 binary pages. 3: match codes beside the text. 4: codes in their
/// own table. 5: codes cover scripts other than Hangul.
const SCHEMA_VERSION: &str = "5";

/// Whether a schema this file names is older than the one this build knows.
///
/// Compared as numbers, not as text: the versions are counters and will pass
/// nine, and `"10" < "5"` is true of strings. Getting that backwards tells a
/// reader their newer index is an old one and to delete it - which is the
/// data loss the "newer" branch exists to prevent. Anything that is not a
/// number is not one of ours, so it is not older either.
fn older_schema(found: &str) -> bool {
    match (found.parse::<u32>(), SCHEMA_VERSION.parse::<u32>()) {
        (Ok(found), Ok(known)) => found < known,
        _ => false,
    }
}
/// Page cache.
///
/// Small on purpose. A search reads the codes table start to finish, and on
/// a corpus of a hundred thousand works that table is most of a gigabyte -
/// so a cache that was going to hold it never could, and holding a quarter
/// of it only means evicting the quarter that was read first. The pages are
/// already in the operating system's own cache, where they cost nothing to
/// keep and nothing to copy.
///
/// Measured against the real corpus, two alternating passes each: the same
/// five searches ran the same speed at 256 MB and at this, and the process
/// held 332-391 MB against 98-101 MB. redb otherwise sizes this from the
/// machine's memory, which left a gigabyte and a half resident on a large
/// one.
const CACHE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum DialogueError {
    #[error("could not open the dialogue database: {0}")]
    Open(String),
    #[error("dialogue database error: {0}")]
    Database(String),
    #[error("stored record could not be read: {0}")]
    Corrupt(String),
    #[error(
        "this dialogue index was written by a newer tsuburu (schema {found}, expected {expected})"
    )]
    NewerSchema { found: String, expected: String },
    #[error("this dialogue index uses an old layout (schema {found}); delete it and index again")]
    OlderSchema { found: String },
    /// A background-only export asked for while works the reader read could
    /// not be kept out of it: the reading history, or the list of works read
    /// while no mark could be written, could not be read when the store was
    /// opened, or a work read since could not be marked.
    #[error(
        "the reading history could not be read, so a background-only export could hold works \
         you read and is refused; start tsuburu again, or check that the reading history file \
         can be read"
    )]
    HistoryUnread,
}

impl DialogueError {
    /// True when the error is about one stored record, not the database.
    ///
    /// The same handle still serves every other record then. Any other error
    /// may be redb's state after a failed write, in which it refuses every
    /// later write and every read its cache cannot answer until the database
    /// is opened again.
    pub fn is_corrupt_record(&self) -> bool {
        matches!(self, Self::Corrupt(_))
    }
}

impl From<serde_json::Error> for DialogueError {
    fn from(err: serde_json::Error) -> Self {
        DialogueError::Corrupt(err.to_string())
    }
}

/// Higher runs first. Imported history outranks a hunt, which outranks the
/// background sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Background = 0,
    Hunt = 1,
    Imported = 2,
}

impl Priority {
    /// Queue keys sort ascending, so store the inverse.
    fn key(self) -> u8 {
        u8::MAX - self as u8
    }
}

/// What became of a result handed to [`DialogueStore::complete`] or
/// [`DialogueStore::fail`]. Counting a dropped result as stored is the
/// mistake this exists to prevent, so it is not to be ignored.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    Stored,
    /// The work was no longer recorded: it was deleted while it was read,
    /// and storing the result would bring it back.
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Done,
    Failed,
    /// No text and not queued: the record only carries the mark a page the
    /// reader read gave a work nothing was stored for yet (read, or withheld
    /// as [`UNKNOWN_SOURCE`]). Not counted, not listed as stored, never
    /// exported; a later hunt, a queue from history, the sweep's refill or an
    /// import takes it up like a work with no record and keeps the mark.
    Marked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub status: Status,
    pub priority: Priority,
    pub added_at: u64,
    #[serde(default)]
    pub finished_at: Option<u64>,
    #[serde(default)]
    pub pages: u32,
    #[serde(default)]
    pub lines: u32,
    #[serde(default)]
    pub error: Option<String>,
    /// `None` for text this machine recognised, otherwise where it came from.
    #[serde(default)]
    pub source: Option<String>,
    /// True when the text was read off pages the user opened, rather than
    /// swept in the background. A record without it parses as false; the
    /// repair on open (see [`READ_MARK_REPAIRED`]) marks the old ones with
    /// text recognised here.
    #[serde(default)]
    pub from_reading: bool,
}

impl JobRecord {
    /// Whether the work is withheld from every share as [`UNKNOWN_SOURCE`].
    pub fn is_withheld(&self) -> bool {
        self.source.as_deref() == Some(UNKNOWN_SOURCE)
    }

    /// Whether a background-only share may pass the work on: the sweep's own
    /// priority, never read, and not withheld. A work the reader chose (a hunt,
    /// a queue from history) or read says what they read.
    pub fn is_background_only(&self) -> bool {
        self.priority == Priority::Background && !self.from_reading && !self.is_withheld()
    }

    /// Whether an export passes the work on. The one rule every export path
    /// uses: the Settings share (and so what is handed over or downloaded)
    /// and the published corpus.
    ///
    /// A withheld work is in no share. `include_imported` lets text from
    /// somebody else's corpus through, for the published corpus only; and
    /// `background_only` keeps to [`Self::is_background_only`].
    fn is_shared(&self, background_only: bool, include_imported: bool) -> bool {
        if self.is_withheld() || (!include_imported && self.source.is_some()) {
            return false;
        }
        !background_only || self.is_background_only()
    }
}

/// Works the reader opened that are kept out of every share and not listed
/// under "Kept from reading".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct KeptOut {
    /// Records that hold no text and carry the read mark or the withheld
    /// source, queued or failed ones included; "Delete all of it" removes
    /// them.
    pub unlisted: usize,
    /// Withheld records with text the sweep or an import stored; "Delete all
    /// of it" leaves them, so they stay out.
    pub withheld: usize,
}

/// One gallery's stored text, as the cache screen sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stored {
    pub id: i32,
    pub pages: u32,
    pub lines: u32,
    /// Compressed text and match codes together.
    pub bytes: u64,
    pub finished_at: Option<u64>,
    pub from_reading: bool,
    pub imported: bool,
}

impl Stored {
    /// The row for `job`, before its size is looked up.
    fn of(id: i32, job: &JobRecord) -> Self {
        Self {
            id,
            pages: job.pages,
            lines: job.lines,
            bytes: 0,
            finished_at: job.finished_at,
            from_reading: job.from_reading,
            imported: job.source.is_some(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageText {
    pub page: u16,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub pending: usize,
    pub done: usize,
    pub failed: usize,
}

/// A gallery's pages, compressed twice over: text for display and codes
/// for scanning, stored in separate tables.
pub struct Encoded {
    pub text: Vec<u8>,
    pub codes: Vec<u8>,
}

impl Encoded {
    pub fn from_pages(pages: &[PageText]) -> Self {
        Self { text: compress(&encode_pages(pages)), codes: compress(&encode_codes(pages)) }
    }
}

/// What a job ended with; written with its queue removal in one commit.
struct Outcome<'a> {
    status: Status,
    /// `None` keeps the text already stored, and the size and source the
    /// record gave it.
    text: Option<NewText<'a>>,
    error: Option<&'a str>,
    source: Option<&'a str>,
    from_reading: bool,
}

/// Text a write stores, with the size its record gives it.
struct NewText<'a> {
    encoded: &'a Encoded,
    pages: u32,
    lines: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportSummary {
    pub galleries: usize,
    pub added: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub gallery_id: i32,
    pub page: u16,
    pub score: f32,
    pub exact: bool,
    /// The matching line with a little context either side.
    pub snippet: Vec<String>,
    /// Other galleries with the same passage on the same page.
    ///
    /// The same work is uploaded to hitomi more than once, and every copy
    /// matches identically. Showing them all buries the distinct results.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<i32>,
    /// The other pages of this work that say it as well as `page` does.
    ///
    /// A work is one row however often its characters say a thing, and the
    /// row used to give no sign that a word on page two was on page thirty
    /// too - a reader asked whether the rest were simply not found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elsewhere: Vec<u16>,
}

/// How many answers to keep. Asking the same thing twice is common - a reader
/// tries a phrase, opens a work, comes back to the same phrase - and each
/// answer is a couple of dozen short rows.
const REMEMBERED: usize = 64;

/// How much memory the held answers may take between them.
///
/// Counting answers rather than their size was the wrong shape: a hit is
/// about two hundred bytes, so five hundred of them is a tenth of a
/// megabyte, and stopping there had nothing to do with what it cost. A
/// budget lets a common phrase be paged to its end - `괜찮아` matches
/// forty-six thousand works and fits in nine megabytes - while a run of
/// heavy questions still cannot grow without bound.
const BUDGET: usize = 48 * 1024 * 1024;

/// What a phrase matched: how many works said it, how many of those this
/// machine can hand back, and the page asked for.
///
/// `reachable` is usually `total`; it is less only where one answer would
/// take more memory than the budget allows, and then the phrase wants
/// narrowing rather than another page.
#[derive(Debug, Default)]
pub struct Found {
    pub total: usize,
    pub reachable: usize,
    pub hits: Vec<Hit>,
}

/// One job record, or nothing.
///
/// A row that will not parse is one work's bookkeeping, and refusing the
/// whole listing over it took dialogue search down for good: the counts are
/// on every answer, and the shard export that could have rebuilt the index
/// walks the same table.
fn parsed_job(raw: &str) -> Option<JobRecord> {
    match serde_json::from_str(raw) {
        Ok(job) => Some(job),
        Err(err) => {
            tracing::warn!(%err, "skipping a job record that could not be read");
            None
        }
    }
}

/// What a write found where a work's job record should be.
enum FoundJob {
    Missing,
    /// There is a record but it will not parse, so nothing is known about the
    /// work's priority or whether it was read. `source` is the source it still
    /// names, if its JSON holds one.
    Unreadable {
        source: Option<String>,
    },
    Record(JobRecord),
}

impl FoundJob {
    fn record(&self) -> Option<&JobRecord> {
        match self {
            Self::Record(job) => Some(job),
            Self::Missing | Self::Unreadable { .. } => None,
        }
    }

    /// Whether a write over this keeps the work the reader's.
    ///
    /// A record that will not parse may have held the reader's mark or a
    /// priority they gave it (a hunt, a work queued from history), and
    /// nothing proves it did not, so it counts as theirs.
    fn counts_as_read(&self) -> bool {
        match self {
            Self::Missing => false,
            Self::Unreadable { .. } => true,
            Self::Record(job) => job.from_reading,
        }
    }

    /// Text with no record beside it says nothing of where it came from, so
    /// a write over it takes it as an unreadable record: the reader's.
    fn beside_text(self, has_text: bool) -> Self {
        match self {
            Self::Missing if has_text => Self::Unreadable { source: None },
            found => found,
        }
    }

    /// The source a write that keeps the old text gives the record.
    ///
    /// Beside a record that would not parse it is the source that record still
    /// names, and otherwise [`UNKNOWN_SOURCE`]: an import whose mark is lost
    /// must not be shared as this machine's own reading.
    fn kept_source(&self, has_text: bool) -> Option<String> {
        match self {
            Self::Missing => None,
            Self::Unreadable { .. } if !has_text => None,
            Self::Unreadable { source } => {
                Some(source.clone().unwrap_or_else(|| UNKNOWN_SOURCE.to_string()))
            }
            Self::Record(job) => job.source.clone(),
        }
    }

    /// The source a write that brings new text gives the record.
    ///
    /// [`UNKNOWN_SOURCE`] stays whatever the write says: it keeps out of
    /// every share a work the reader read with read indexing off, or an
    /// import whose mark was lost, and the sweep finishing the work must not
    /// bring it back. Any other source is the writer's: a local pass over an
    /// import is this machine's own text, which is how re-indexing knows it
    /// is done.
    fn withheld_source(&self, written: Option<&str>) -> Option<String> {
        let held = match self {
            Self::Missing => None,
            Self::Unreadable { source } => source.as_deref(),
            Self::Record(job) => job.source.as_deref(),
        };
        match held {
            Some(UNKNOWN_SOURCE) => Some(UNKNOWN_SOURCE.to_string()),
            _ => written.map(str::to_string),
        }
    }
}

/// The source a record that will not parse as a [`JobRecord`] still names.
fn salvaged_source(raw: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    value.get("source")?.as_str().map(str::to_string)
}

/// The job record for `id`, as a write that is about to replace it needs it.
///
/// An unreadable record cannot say which queue key it holds, so every key for
/// `id` goes with it and the caller writes a fresh record in its place.
/// Refusing instead failed every write that touched the work, and the sweep
/// took it from the head of the queue again each time.
fn readable_job(
    jobs: &redb::Table<'_, i32, &'static str>,
    queue: &mut redb::Table<'_, (u8, u64, i32), ()>,
    id: i32,
) -> Result<FoundJob, DialogueError> {
    let Some(raw) = jobs.get(id).map_err(db_err)? else { return Ok(FoundJob::Missing) };
    let err = match serde_json::from_str(raw.value()) {
        Ok(job) => return Ok(FoundJob::Record(job)),
        Err(err) => err,
    };
    tracing::warn!(id, %err, "replacing a job record that could not be read");
    let source = salvaged_source(raw.value());
    let mut keys = Vec::new();
    for row in queue.iter().map_err(db_err)? {
        let (key, _) = row.map_err(db_err)?;
        if key.value().2 == id {
            keys.push(key.value());
        }
    }
    for key in keys {
        queue.remove(key).map_err(db_err)?;
    }
    Ok(FoundJob::Unreadable { source })
}

/// Marks as read every work whose record names no source and has text beside
/// it, whatever its status, and returns how many it marked. See
/// [`READ_MARK_REPAIRED`] for what it leaves out.
///
/// A record that will not parse is left alone: every write and every reader
/// of provenance already counts it as read.
fn mark_local_text_as_read(
    jobs: &mut redb::Table<'_, i32, &'static str>,
    texts: &redb::Table<'_, i32, &'static [u8]>,
) -> Result<usize, DialogueError> {
    let mut marked = Vec::new();
    for row in jobs.iter().map_err(db_err)? {
        let (key, value) = row.map_err(db_err)?;
        let id = key.value();
        let Some(mut job) = parsed_job(value.value()) else { continue };
        if job.from_reading || job.source.is_some() {
            continue;
        }
        // A done record always has text; looking it up would load every
        // swept work's whole text inside the boot transaction.
        if job.status != Status::Done && texts.get(id).map_err(db_err)?.is_none() {
            continue;
        }
        job.from_reading = true;
        marked.push((id, serde_json::to_string(&job)?));
    }
    for (id, record) in &marked {
        jobs.insert(*id, record.as_str()).map_err(db_err)?;
    }
    Ok(marked.len())
}

/// Marks the readable record of `id` as read, and says whether it changed.
/// A record that will not parse already counts as read everywhere.
fn mark_as_read(
    jobs: &mut redb::Table<'_, i32, &'static str>,
    id: i32,
) -> Result<bool, DialogueError> {
    let parsed = jobs.get(id).map_err(db_err)?.and_then(|raw| parsed_job(raw.value()));
    let Some(mut job) = parsed else { return Ok(false) };
    if job.from_reading {
        return Ok(false);
    }
    job.from_reading = true;
    jobs.insert(id, serde_json::to_string(&job)?.as_str()).map_err(db_err)?;
    Ok(true)
}

/// The tables one work's data lives in, open in one write transaction, so
/// many works can be removed under a single commit.
struct WorkTables<'tx> {
    jobs: redb::Table<'tx, i32, &'static str>,
    queue: redb::Table<'tx, (u8, u64, i32), ()>,
    texts: redb::Table<'tx, i32, &'static [u8]>,
    codes: redb::Table<'tx, i32, &'static [u8]>,
    vectors: redb::Table<'tx, (i32, u16), &'static [u8]>,
}

impl<'tx> WorkTables<'tx> {
    fn open(tx: &'tx redb::WriteTransaction) -> Result<Self, DialogueError> {
        Ok(Self {
            jobs: tx.open_table(JOBS).map_err(db_err)?,
            queue: tx.open_table(QUEUE).map_err(db_err)?,
            texts: tx.open_table(TEXT).map_err(db_err)?,
            codes: tx.open_table(CODES).map_err(db_err)?,
            vectors: tx.open_table(VECTORS).map_err(db_err)?,
        })
    }

    /// Removes record, text, codes, vectors and every queue key of `id`, and
    /// says whether it had a record.
    fn remove(&mut self, id: i32) -> Result<bool, DialogueError> {
        // A damaged record must not keep its work from being deleted;
        // `readable_job` drops every queue key such a record might hold.
        let previous = readable_job(&self.jobs, &mut self.queue, id)?;
        if let Some(job) = previous.record() {
            self.queue.remove((job.priority.key(), job.added_at, id)).map_err(db_err)?;
        }
        self.texts.remove(id).map_err(db_err)?;
        self.codes.remove(id).map_err(db_err)?;
        self.jobs.remove(id).map_err(db_err)?;
        // Vectors are keyed per page, so they go by range.
        self.vectors.retain_in((id, 0)..=(id, u16::MAX), |_, _| false).map_err(db_err)?;
        Ok(!matches!(previous, FoundJob::Missing))
    }
}

/// The record a work with none is given to carry a mark: see
/// [`Status::Marked`].
struct Marker {
    source: Option<String>,
    from_reading: bool,
}

impl Marker {
    fn record(self, now: u64) -> JobRecord {
        JobRecord {
            status: Status::Marked,
            priority: Priority::Background,
            added_at: now,
            finished_at: None,
            pages: 0,
            lines: 0,
            error: None,
            source: self.source,
            from_reading: self.from_reading,
        }
    }
}

/// What [`DialogueStore::amend_or_mark`] writes for `id`, if anything: the
/// parsed record with `mark` applied when that changed it, or a marker when
/// there is neither a record nor text.
fn amended_record(
    jobs: &impl ReadableTable<i32, &'static str>,
    texts: &impl ReadableTable<i32, &'static [u8]>,
    id: i32,
    mark: ReadingMark,
) -> Result<Option<JobRecord>, DialogueError> {
    if let Some(raw) = jobs.get(id).map_err(db_err)? {
        return Ok(parsed_job(raw.value()).and_then(|mut job| mark.amend(&mut job).then_some(job)));
    }
    if texts.get(id).map_err(db_err)?.is_some() {
        return Ok(None);
    }
    Ok(Some(mark.marker().record(now_millis())))
}

/// Applies `mark` to every work in `works` as reading it would, inside the
/// caller's transaction, and returns how many records it wrote. Nothing is
/// queued.
fn keep_read_works_out(
    jobs: &mut redb::Table<'_, i32, &'static str>,
    texts: &redb::Table<'_, i32, &'static [u8]>,
    works: &[i32],
    mark: ReadingMark,
) -> Result<usize, DialogueError> {
    let mut kept = 0;
    for &id in works {
        let Some(job) = amended_record(&*jobs, texts, id, mark)? else { continue };
        jobs.insert(id, serde_json::to_string(&job)?.as_str()).map_err(db_err)?;
        kept += 1;
    }
    Ok(kept)
}

/// The works reading left in the store, sorted by what "Kept from reading"
/// and "Delete all of it" do with them.
#[derive(Default)]
struct ReadingTraces {
    /// Listed: every work marked as read that holds text, whatever its status
    /// (one queued again still holds the text reading kept), and every work
    /// with text whose record will not parse: nothing says it was not read.
    listed: Vec<(i32, Option<JobRecord>)>,
    /// Not listed, as they hold no text, and deleted with the listed ones: a
    /// read-marked or withheld record with no text (a [`Status::Marked`]
    /// one, or one a later sweep took up and has not recognised or failed).
    unlisted: Vec<i32>,
    /// Withheld records with text: neither listed nor deleted, since the
    /// reader asked for no trace of reading and the text is the sweep's or
    /// an import's.
    withheld: usize,
}

fn reading_traces(
    jobs: &impl ReadableTable<i32, &'static str>,
    texts: &impl ReadableTable<i32, &'static [u8]>,
) -> Result<ReadingTraces, DialogueError> {
    let mut traces = ReadingTraces::default();
    for entry in jobs.iter().map_err(db_err)? {
        let (key, value) = entry.map_err(db_err)?;
        let id = key.value();
        let job = parsed_job(value.value());
        let has_text = || texts.get(id).map_err(db_err).map(|text| text.is_some());
        match job {
            Some(job) if job.status == Status::Marked => traces.unlisted.push(id),
            // A done record always has text; looking it up would load every
            // swept work's whole text.
            Some(job) if job.from_reading && (job.status == Status::Done || has_text()?) => {
                traces.listed.push((id, Some(job)));
            }
            Some(job) if job.from_reading => traces.unlisted.push(id),
            Some(job) if job.is_withheld() && (job.status == Status::Done || has_text()?) => {
                traces.withheld += 1;
            }
            Some(job) if job.is_withheld() => traces.unlisted.push(id),
            Some(_) => {}
            None if has_text()? => traces.listed.push((id, None)),
            None => {}
        }
    }
    Ok(traces)
}

/// What one hit costs to hold: its own fields, and the lines it quotes.
fn weight(hit: &Hit) -> usize {
    size_of::<Hit>()
        + hit.snippet.iter().map(|line| line.len() + size_of::<String>()).sum::<usize>()
        + hit.also.len() * size_of::<i32>()
        + hit.elsewhere.len() * size_of::<u16>()
}

/// One remembered answer, and the question it answers.
struct Answer {
    /// The store's generation when it was taken; any other is stale.
    generation: u64,
    phrase: String,
    /// [`Among::key`] of the works it was asked of.
    among: u64,
    order: HitOrder,
    /// How many matched in all.
    total: usize,
    /// As many of them as the budget had room for.
    hits: Vec<Hit>,
}

impl Answer {
    fn answers(&self, generation: u64, phrase: &str, among: u64, order: HitOrder) -> bool {
        self.generation == generation
            && self.phrase == phrase
            && self.among == among
            && self.order == order
    }
}

/// Which way a dialogue search's hits run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HitOrder {
    /// Exact matches first, then by how well the page matches.
    #[default]
    BestMatch,
    /// Exact matches first, then near ones, each by gallery number from the
    /// smallest. Exact stays first because the near matches are only looked
    /// for when the exact ones run out before the page does: mixing them in
    /// would let a later page reorder the pages before it.
    LowestIdFirst,
}

/// Which works a search may answer with.
///
/// The reader keeps two lists of tags: the ones whose works they never want
/// to see, and the ones they read. Both are a promise about every list, and
/// the dialogue is a list like any other - so the server resolves them into
/// works and the scan skips the rest before it reads them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Among<'a> {
    /// Only these, when the reader has said what they read.
    pub within: Option<&'a std::collections::HashSet<i32>>,
    /// Never these.
    pub hidden: Option<&'a std::collections::HashSet<i32>>,
}

impl Among<'_> {
    pub fn admits(&self, gallery_id: i32) -> bool {
        self.within.is_none_or(|within| within.contains(&gallery_id))
            && !self.hidden.is_some_and(|hidden| hidden.contains(&gallery_id))
    }

    /// Tells one set of works from another, so an answer held for one is not
    /// handed back for the other.
    ///
    /// The sets run to a hundred thousand ids and arrive in no order, so it
    /// is a sum of each id mixed on its own rather than a hash of the whole.
    fn key(&self) -> u64 {
        fn mix(mut x: u64) -> u64 {
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        }
        let of = |set: Option<&std::collections::HashSet<i32>>, salt: u64| match set {
            None => mix(salt),
            Some(set) => set
                .iter()
                .fold(mix(salt ^ set.len() as u64), |sum, &id| sum.wrapping_add(mix(id as u64))),
        };
        of(self.within, 1) ^ of(self.hidden, 2).rotate_left(17)
    }
}

pub struct DialogueStore {
    db: Database,
    path: PathBuf,
    /// Bumped whenever what is stored changes, so anything held from before
    /// can tell it is stale rather than having to be found and cleared.
    generation: AtomicU64,
    /// The gallery ids a search partitions its threads over.
    ///
    /// Collecting them is a walk of the whole table, and on a full corpus
    /// that cost more than the search it was preparing for: over a second,
    /// against four hundred milliseconds of actual matching.
    keys: RwLock<Option<(u64, Arc<Vec<i32>>)>>,
    /// How many works are in each state, as of a generation. Every dialogue
    /// search answer carries this, and working it out reads and parses every
    /// job record - 65 ms against the 7 ms the rest of a held answer costs.
    tallied: RwLock<Option<(u64, Counts)>>,
    /// The last few answers, newest first.
    answers: Mutex<Vec<Answer>>,
    /// Set when this open was given a reading history it could not read and
    /// the history was never reconciled, or could not tell which works are
    /// owed a mark ([`ReadingHistory::unmarked`]), or when a work read since
    /// is owed one ([`Self::owe_mark`]): works the reader read may still pass
    /// as background-only, so such an export is refused.
    history_unread: AtomicBool,
}

/// Opens the database file, creating it readable and writable by its owner
/// alone; an existing file keeps the mode its owner gave it.
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// How a work the reader read is kept out of every background-only share,
/// which depends on whether read indexing is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingMark {
    /// Read indexing on: the work is marked read, as recognising its pages
    /// would have marked it (see [`DialogueStore::mark_read`]).
    Read,
    /// Read indexing off, or no recognition: the reader asked for no trace
    /// of reading, so the work is only withheld, as an unknown source (see
    /// [`DialogueStore::mark_source_unknown`]).
    Withheld,
}

impl ReadingMark {
    /// Applies the mark to a record, and says whether that changed it.
    fn amend(self, job: &mut JobRecord) -> bool {
        match self {
            Self::Read => {
                if job.from_reading {
                    return false;
                }
                job.from_reading = true;
            }
            Self::Withheld => {
                if job.from_reading || job.priority != Priority::Background || job.is_withheld() {
                    return false;
                }
                job.source = Some(UNKNOWN_SOURCE.to_string());
            }
        }
        true
    }

    /// The text-less record that carries the mark for a work with none.
    fn marker(self) -> Marker {
        match self {
            Self::Read => Marker { source: None, from_reading: true },
            Self::Withheld => {
                Marker { source: Some(UNKNOWN_SOURCE.to_string()), from_reading: false }
            }
        }
    }
}

/// What an open did with the [`ReadingHistory`] it was given, logged once
/// its commit is in.
struct Reconciled {
    /// The one-time reconcile: `None` once it has run at an earlier open,
    /// else how many history works it read and changed, or why the history
    /// could not be read.
    first: Option<Result<(usize, usize), String>>,
    /// How many owed works were changed, or why the owed list could not be
    /// read.
    owed: Result<usize, String>,
    mark: ReadingMark,
}

/// The reading history, given to [`DialogueStore::open_with_history`] so
/// works read before this store kept a trace of reading are kept out of the
/// share once (see [`HISTORY_RECONCILED`]).
#[derive(Debug)]
pub struct ReadingHistory {
    /// Every work the history names, or why it could not be read. Then
    /// nothing is reconciled, background-only exports are refused, and the
    /// next open given a history tries again.
    pub works: Result<Vec<i32>, String>,
    /// Works read while no mark could be written (no dialogue index at that
    /// start, or the write failed), or why that list could not be read.
    /// Marked at every open that is given them, the reconcile done or not;
    /// while the list cannot be read, background-only exports are refused.
    pub unmarked: Result<Vec<i32>, String>,
    /// The setting holding the read-indexing switch.
    pub setting: &'static str,
    /// The mark the stored value of `setting` asks for (`None` when unset).
    pub mark: fn(Option<&str>) -> ReadingMark,
}

impl DialogueStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DialogueError> {
        Self::open_file(path.as_ref(), None)
    }

    /// Opens the store as [`Self::open`] does, and the first time it is given
    /// a readable history, keeps every work in it out of every
    /// background-only share by [`ReadingHistory::mark`], in the commit of
    /// the read-mark repair and after it. Nothing is queued or recognised for
    /// it. Logged once when it runs, and when the history could not be read.
    /// Until an open has reconciled, an open given a history it cannot read
    /// refuses background-only exports (see [`DialogueError::HistoryUnread`]).
    /// Every open also marks the works in [`ReadingHistory::unmarked`] the
    /// same way, and refuses those exports while that list cannot be read.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub fn open_with_history(
        path: impl AsRef<Path>,
        history: ReadingHistory,
    ) -> Result<Self, DialogueError> {
        Self::open_file(path.as_ref(), Some(history))
    }

    fn open_file(path: &Path, history: Option<ReadingHistory>) -> Result<Self, DialogueError> {
        let file = open_private(path).map_err(|e| DialogueError::Open(e.to_string()))?;
        let backend = redb::backends::FileBackend::new(file)
            .map_err(|e| DialogueError::Open(e.to_string()))?;
        Self::open_on_with(path.to_path_buf(), backend, history)
    }

    /// Opens the store over `backend` instead of a file of its own, so the
    /// storage underneath can be a fake that fails. `path` is only what
    /// [`Self::path`] reports.
    ///
    /// # Errors
    ///
    /// [`DialogueError::Open`] when redb cannot open `backend`, and the
    /// schema errors of [`Self::open`].
    pub fn open_on(
        path: impl Into<PathBuf>,
        backend: impl redb::StorageBackend,
    ) -> Result<Self, DialogueError> {
        Self::open_on_with(path.into(), backend, None)
    }

    fn open_on_with(
        path: PathBuf,
        backend: impl redb::StorageBackend,
        history: Option<ReadingHistory>,
    ) -> Result<Self, DialogueError> {
        // redb sizes its page cache from the machine's memory, which for a
        // corpus this large means a search leaves a gigabyte resident. The
        // scan reads the codes table straight through, so a cache big enough
        // to hold a working set is all it can use.
        let db = Database::builder()
            .set_cache_size(CACHE_BYTES)
            .create_with_backend(backend)
            .map_err(|e| DialogueError::Open(e.to_string()))?;
        let mut store = Self {
            db,
            path,
            generation: AtomicU64::new(0),
            keys: RwLock::new(None),
            tallied: RwLock::new(None),
            answers: Mutex::new(Vec::new()),
            history_unread: AtomicBool::new(false),
        };
        *store.history_unread.get_mut() = store.init_schema(history)?;
        Ok(store)
    }

    /// Refuses background-only exports for the rest of this open, because a
    /// work the reader read could not be marked and is owed a mark the next
    /// open writes.
    pub fn owe_mark(&self) {
        self.history_unread.store(true, Ordering::SeqCst);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns whether background-only exports must be refused: the history
    /// given could not be read and is still not reconciled, or the works
    /// owed a mark could not be read.
    fn init_schema(&self, history: Option<ReadingHistory>) -> Result<bool, DialogueError> {
        let tx = begin_write(&self.db)?;
        let (repaired, reconciled) = {
            let mut jobs = tx.open_table(JOBS).map_err(db_err)?;
            tx.open_table(QUEUE).map_err(db_err)?;
            let texts = tx.open_table(TEXT).map_err(db_err)?;
            tx.open_table(CODES).map_err(db_err)?;
            tx.open_table(VECTORS).map_err(db_err)?;
            let mut meta = tx.open_table(META).map_err(db_err)?;
            let existing = meta.get("schema").map_err(db_err)?.map(|v| v.value().to_string());
            match existing {
                None => {
                    meta.insert("schema", SCHEMA_VERSION).map_err(db_err)?;
                }
                Some(found) if found == SCHEMA_VERSION => {}
                Some(found) if older_schema(&found) => {
                    return Err(DialogueError::OlderSchema { found });
                }
                Some(found) => {
                    return Err(DialogueError::NewerSchema {
                        found,
                        expected: SCHEMA_VERSION.into(),
                    });
                }
            }
            // In the same commit as its key, so a repair cut short leaves the
            // store as it was and runs again on the next open.
            let repaired = if meta.get(READ_MARK_REPAIRED).map_err(db_err)?.is_none() {
                let marked = mark_local_text_as_read(&mut jobs, &texts)?;
                meta.insert(READ_MARK_REPAIRED, marked.to_string().as_str()).map_err(db_err)?;
                Some(marked)
            } else {
                None
            };
            // After the repair, so text it files as read stays read rather
            // than being withheld as nobody's.
            let reconciled = match history {
                Some(history) => {
                    let setting = meta
                        .get(history.setting)
                        .map_err(db_err)?
                        .map(|value| value.value().to_string());
                    let mark = (history.mark)(setting.as_deref());
                    let first = match history.works {
                        _ if meta.get(HISTORY_RECONCILED).map_err(db_err)?.is_some() => None,
                        Ok(works) => {
                            let kept = keep_read_works_out(&mut jobs, &texts, &works, mark)?;
                            meta.insert(HISTORY_RECONCILED, kept.to_string().as_str())
                                .map_err(db_err)?;
                            Some(Ok((works.len(), kept)))
                        }
                        Err(why) => Some(Err(why)),
                    };
                    let owed = match history.unmarked {
                        Ok(works) => Ok(keep_read_works_out(&mut jobs, &texts, &works, mark)?),
                        Err(why) => Err(why),
                    };
                    Some(Reconciled { first, owed, mark })
                }
                None => None,
            };
            (repaired, reconciled)
        };
        tx.commit().map_err(db_err)?;
        if let Some(marked) = repaired {
            tracing::info!(
                marked,
                "filed text recognised here by an earlier version as the reader's"
            );
        }
        let Some(Reconciled { first, owed, mark }) = reconciled else {
            self.changed();
            return Ok(false);
        };
        let mut history_unread = false;
        match first {
            Some(Ok((read, kept))) => tracing::info!(
                read,
                kept,
                ?mark,
                "kept the works in the reading history out of the background-only share"
            ),
            Some(Err(why)) => {
                history_unread = true;
                tracing::warn!(
                    %why,
                    "could not read the reading history; background-only exports are refused \
                     until a start that can read it keeps works read before this version out"
                );
            }
            None => {}
        }
        match owed {
            Ok(0) => {}
            Ok(kept) => tracing::info!(
                kept,
                ?mark,
                "kept works read while the dialogue index was not open out of the \
                 background-only share"
            ),
            Err(why) => {
                history_unread = true;
                tracing::warn!(
                    %why,
                    "could not tell which works were read while the dialogue index was not open; \
                     background-only exports are refused until a start that can"
                );
            }
        }
        self.changed();
        Ok(history_unread)
    }

    /// Says that what is stored has changed.
    ///
    /// Nothing is cleared here: what was held carries the generation it was
    /// taken at, and finds out for itself.
    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::Release);
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The ids to partition a search over, read once per change.
    ///
    /// Taken from the jobs rather than from the codes, although the codes are
    /// what gets scanned. Every work with codes has a job, so the boundaries
    /// are the same or wider - and a boundary is all these are, since each
    /// worker scans the codes between two of them. Walking the codes instead
    /// dragged the whole of their values through redb's iterator: on a
    /// hundred thousand works that is a gigabyte read to collect a list of
    /// integers, and it measured 7.4 s against 65 ms.
    fn search_keys(&self) -> Result<Arc<Vec<i32>>, DialogueError> {
        let now = self.generation();
        if let Ok(held) = self.keys.read()
            && let Some((at, keys)) = held.as_ref()
            && *at == now
        {
            return Ok(Arc::clone(keys));
        }

        let tx = self.db.begin_read().map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;
        let mut keys = Vec::new();
        for row in jobs.iter().map_err(db_err)? {
            keys.push(row.map_err(db_err)?.0.value());
        }
        let keys = Arc::new(keys);
        if let Ok(mut held) = self.keys.write() {
            *held = Some((now, Arc::clone(&keys)));
        }
        Ok(keys)
    }

    /// The total, and the page of it that is held.
    /// The page of a held answer, if the answer is still good.
    ///
    /// Only the page is copied. Copying the whole answer to hand back twenty
    /// rows cost 7 ms a page on an answer of forty-six thousand hits, and
    /// paging through it is the one thing holding the answer was for.
    fn remembered(
        &self,
        query: &str,
        among: u64,
        order: HitOrder,
        offset: usize,
        limit: usize,
    ) -> Option<Found> {
        let now = self.generation();
        let mut answers = self.answers.lock().ok()?;
        let at = answers.iter().position(|answer| answer.answers(now, query, among, order))?;
        // Asked again, so it is the most recent thing anyone wanted.
        let found = answers.remove(at);
        let page = Found {
            total: found.total,
            reachable: found.hits.len(),
            hits: found.hits.iter().skip(offset).take(limit).cloned().collect(),
        };
        answers.insert(0, found);
        Some(page)
    }

    fn remember(&self, query: &str, among: u64, order: HitOrder, total: usize, hits: Vec<Hit>) {
        let now = self.generation();
        let Ok(mut answers) = self.answers.lock() else { return };
        answers
            .retain(|answer| answer.generation == now && !answer.answers(now, query, among, order));
        let phrase = query.to_string();
        answers.insert(0, Answer { generation: now, phrase, among, order, total, hits });
        answers.truncate(REMEMBERED);

        // Oldest first, until what is left fits. The newest answer is the one
        // being paged through, so it is the last thing to go.
        let mut held = 0usize;
        let mut keep = answers.len();
        for (at, answer) in answers.iter().enumerate() {
            held += answer.hits.iter().map(weight).sum::<usize>();
            if held > BUDGET {
                keep = (at + 1).max(1);
                break;
            }
        }
        answers.truncate(keep);
    }

    // --- shards already taken in ---

    /// The published shards this machine has already merged, by file name.
    ///
    /// A shard's name carries the hash of its bytes, so a name that is
    /// already here names a file whose contents are already here. Coming
    /// back for a corpus that has grown then costs only the part that is
    /// new, rather than the four hundred megabytes already on the disk.
    pub fn taken_shards(&self) -> Result<std::collections::HashSet<String>, DialogueError> {
        let Some(raw) = self.setting("taken_shards")? else { return Ok(Default::default()) };
        Ok(serde_json::from_str(&raw).unwrap_or_default())
    }

    pub fn note_shard(&self, name: &str) -> Result<(), DialogueError> {
        let mut taken = self.taken_shards()?;
        if !taken.insert(name.to_string()) {
            return Ok(());
        }
        let json =
            serde_json::to_string(&taken).map_err(|e| DialogueError::Corrupt(e.to_string()))?;
        self.set_setting("taken_shards", &json)
    }

    // --- settings ---

    pub fn setting(&self, key: &str) -> Result<Option<String>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let meta = tx.open_table(META).map_err(db_err)?;
        Ok(meta.get(key).map_err(db_err)?.map(|v| v.value().to_string()))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), DialogueError> {
        let tx = begin_write(&self.db)?;
        {
            let mut meta = tx.open_table(META).map_err(db_err)?;
            meta.insert(key, value).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(())
    }

    /// Where the corpus directory was last imported from, so the
    /// embeddings can be opened without asking again.
    pub fn artifact_dir(&self) -> Result<Option<PathBuf>, DialogueError> {
        Ok(self.setting("artifact_dir")?.map(PathBuf::from))
    }

    pub fn set_artifact_dir(&self, dir: &Path) -> Result<(), DialogueError> {
        self.set_setting("artifact_dir", &dir.display().to_string())
    }

    /// Where to send a phrase to be embedded, if the user set one up.
    pub fn embedder(&self) -> Result<Option<String>, DialogueError> {
        self.setting("embedder")
    }

    pub fn set_embedder(&self, json: &str) -> Result<(), DialogueError> {
        self.set_setting("embedder", json)
    }

    // --- queue ---

    /// Adds galleries to the queue. Finished ones are not queued again, but
    /// take a higher priority, so a work the reader chose after the sweep
    /// finished it leaves the background-only share; a pending one is
    /// promoted if the new priority is higher. No work is ever demoted: a
    /// failed one is retried at the higher of its old and the new priority.
    /// Returns how many were queued.
    pub fn enqueue(&self, ids: &[i32], priority: Priority) -> Result<usize, DialogueError> {
        self.enqueue_with(ids, priority, false)
    }

    /// `force` re-queues galleries that are already done, so text imported
    /// from elsewhere can be recognised again locally. Their stored text
    /// stays searchable until the new pass replaces it, and they keep a
    /// higher priority they had.
    pub fn enqueue_with(
        &self,
        ids: &[i32],
        priority: Priority,
        force: bool,
    ) -> Result<usize, DialogueError> {
        let now = now_millis();
        let tx = begin_write(&self.db)?;
        let mut added = 0usize;
        {
            let mut jobs = tx.open_table(JOBS).map_err(db_err)?;
            let mut queue = tx.open_table(QUEUE).map_err(db_err)?;
            let texts = tx.open_table(TEXT).map_err(db_err)?;
            for &id in ids {
                let has_text = texts.get(id).map_err(db_err)?.is_some();
                let found = readable_job(&jobs, &mut queue, id)?.beside_text(has_text);
                let priority = match found.record() {
                    Some(job) if job.status == Status::Done && !force => {
                        if priority > job.priority {
                            let chosen = JobRecord { priority, ..job.clone() };
                            jobs.insert(id, serde_json::to_string(&chosen)?.as_str())
                                .map_err(db_err)?;
                        }
                        continue;
                    }
                    Some(job) if job.status == Status::Pending && job.priority >= priority => {
                        continue;
                    }
                    Some(job) => {
                        // A done job holds no queue key, so this removes
                        // nothing for one.
                        queue.remove((job.priority.key(), job.added_at, id)).map_err(db_err)?;
                        // The refill retries failures and re-indexes imports
                        // at the sweep's priority; a hunt or a work queued
                        // from history stays the reader's through either.
                        job.priority.max(priority)
                    }
                    None => priority,
                };
                // The share export and "delete what I read" go by these, and
                // the text stays while the work waits, so it keeps saying
                // where it came from, and how much of it there is, until a
                // new pass replaces it.
                let kept = found.record();
                let record = JobRecord {
                    status: Status::Pending,
                    priority,
                    added_at: now,
                    finished_at: None,
                    pages: kept.map_or(0, |job| job.pages),
                    lines: kept.map_or(0, |job| job.lines),
                    error: None,
                    source: found.kept_source(has_text),
                    from_reading: found.counts_as_read(),
                };
                jobs.insert(id, serde_json::to_string(&record)?.as_str()).map_err(db_err)?;
                queue.insert((priority.key(), now, id), ()).map_err(db_err)?;
                added += 1;
            }
        }
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(added)
    }

    /// The next gallery to work on, without removing it. Marking it done or
    /// failed removes it from the queue.
    pub fn next_pending(&self) -> Result<Option<i32>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let queue = tx.open_table(QUEUE).map_err(db_err)?;
        let first = queue.first().map_err(db_err)?;
        Ok(first.map(|(key, _)| key.value().2))
    }

    pub fn job(&self, id: i32) -> Result<Option<JobRecord>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;
        match jobs.get(id).map_err(db_err)? {
            Some(v) => Ok(Some(serde_json::from_str(v.value())?)),
            None => Ok(None),
        }
    }

    /// Marks the work the reader has a page of open as theirs, and says
    /// whether that changed anything.
    ///
    /// Whatever its status or whoever queued it, so a work the sweep already
    /// finished leaves the background-only share once it is read, also when
    /// every page is stored and nothing is left to recognise. A work with no
    /// record gets a [`Status::Marked`] one carrying the read mark, so a
    /// later sweep of it does not share it; it is not queued for that.
    pub fn mark_read(&self, id: i32) -> Result<bool, DialogueError> {
        self.amend_or_mark(id, ReadingMark::Read)
    }

    /// Takes a work out of every share without marking it read, and says
    /// whether that changed anything.
    ///
    /// For a reader who turned read indexing off and so asked for no trace of
    /// what they read: a read mark would list the work as kept from reading.
    /// Its source becomes [`UNKNOWN_SOURCE`], which no share passes on, the
    /// published corpus included; "Delete all of it" leaves a record of it
    /// with text alone, and every later write keeps it. That replaces a
    /// corpus name too: an import is otherwise in the published corpus, and
    /// re-indexing would write it back as this machine's own text. A record
    /// the reader chose (a higher priority) or read is already out of every
    /// background-only share and is left alone. A work with no record gets a
    /// [`Status::Marked`] one with that source; it is not queued for that.
    pub fn mark_source_unknown(&self, id: i32) -> Result<bool, DialogueError> {
        self.amend_or_mark(id, ReadingMark::Withheld)
    }

    /// Applies `mark` to the parsed record of `id` and keeps it when that
    /// changed something; with no record and no text, writes the
    /// [`Status::Marked`] record that carries `mark`. Read first and written
    /// only then, since the reader's page asks each time it rests on a page.
    ///
    /// A record that will not parse is left alone: every share already leaves
    /// it out. Text with no record beside it is left alone too, for the same
    /// reason; a record there would make it shareable.
    fn amend_or_mark(&self, id: i32, mark: ReadingMark) -> Result<bool, DialogueError> {
        let would_change = {
            let tx = self.db.begin_read().map_err(db_err)?;
            let jobs = tx.open_table(JOBS).map_err(db_err)?;
            let texts = tx.open_table(TEXT).map_err(db_err)?;
            amended_record(&jobs, &texts, id, mark)?.is_some()
        };
        if !would_change {
            return Ok(false);
        }
        let tx = begin_write(&self.db)?;
        let changed = {
            let mut jobs = tx.open_table(JOBS).map_err(db_err)?;
            let texts = tx.open_table(TEXT).map_err(db_err)?;
            match amended_record(&jobs, &texts, id, mark)? {
                Some(job) => {
                    jobs.insert(id, serde_json::to_string(&job)?.as_str()).map_err(db_err)?;
                    true
                }
                None => false,
            }
        };
        if !changed {
            drop(tx);
            return Ok(false);
        }
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(true)
    }

    /// Stores the recognised text and marks the job done in one commit.
    ///
    /// A result for a job that is no longer recorded is dropped: the work was
    /// deleted while it was being read, and storing it would bring it back.
    pub fn complete(&self, id: i32, pages: &[PageText]) -> Result<Recorded, DialogueError> {
        let encoded = Encoded::from_pages(pages);
        let lines: usize = pages.iter().map(|p| p.lines.len()).sum();
        self.finish(
            id,
            Outcome {
                status: Status::Done,
                text: Some(NewText {
                    encoded: &encoded,
                    pages: pages.len() as u32,
                    lines: lines as u32,
                }),
                error: None,
                source: None,
                from_reading: false,
            },
        )
    }

    /// Marks the job failed, keeping any text it already had. Dropped, like
    /// `complete`, when the job is no longer recorded.
    pub fn fail(&self, id: i32, error: &str) -> Result<Recorded, DialogueError> {
        self.finish(
            id,
            Outcome {
                status: Status::Failed,
                text: None,
                error: Some(error),
                source: None,
                from_reading: false,
            },
        )
    }

    fn finish(&self, id: i32, outcome: Outcome<'_>) -> Result<Recorded, DialogueError> {
        let tx = begin_write(&self.db)?;
        {
            let mut jobs = tx.open_table(JOBS).map_err(db_err)?;
            let mut queue = tx.open_table(QUEUE).map_err(db_err)?;
            let mut texts = tx.open_table(TEXT).map_err(db_err)?;
            let mut codes = tx.open_table(CODES).map_err(db_err)?;
            let previous = readable_job(&jobs, &mut queue, id)?;
            if matches!(previous, FoundJob::Missing) {
                tracing::debug!(id, "dropping the result for a work deleted while it was read");
                return Ok(Recorded::Dropped);
            }
            Self::finish_within(
                &mut jobs, &mut queue, &mut texts, &mut codes, id, &previous, outcome,
            )?;
        }
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(Recorded::Stored)
    }

    fn finish_within(
        jobs: &mut redb::Table<'_, i32, &'static str>,
        queue: &mut redb::Table<'_, (u8, u64, i32), ()>,
        texts: &mut redb::Table<'_, i32, &'static [u8]>,
        codes: &mut redb::Table<'_, i32, &'static [u8]>,
        id: i32,
        previous: &FoundJob,
        outcome: Outcome<'_>,
    ) -> Result<(), DialogueError> {
        let Outcome { status, text, error, source, from_reading } = outcome;
        {
            let (priority, added_at) = previous
                .record()
                .map(|j| (j.priority, j.added_at))
                .unwrap_or((Priority::Background, now_millis()));
            queue.remove((priority.key(), added_at, id)).map_err(db_err)?;
            // A work the reader chose or read must never reach the
            // background-only share export, whatever this writes.
            let from_reading = from_reading || previous.counts_as_read();
            // With no new text, what stays is the old text, and the record
            // keeps saying where it came from and how much of it there is.
            let (source, pages, lines) = match &text {
                Some(new) => (previous.withheld_source(source), new.pages, new.lines),
                None => {
                    let has_text = texts.get(id).map_err(db_err)?.is_some();
                    let (pages, lines) =
                        previous.record().map(|j| (j.pages, j.lines)).unwrap_or_default();
                    (previous.kept_source(has_text), pages, lines)
                }
            };

            let record = JobRecord {
                status,
                priority,
                added_at,
                finished_at: Some(now_millis()),
                pages,
                lines,
                error: error.map(str::to_string),
                source,
                from_reading,
            };
            jobs.insert(id, serde_json::to_string(&record)?.as_str()).map_err(db_err)?;
            if let Some(new) = text {
                texts.insert(id, new.encoded.text.as_slice()).map_err(db_err)?;
                codes.insert(id, new.encoded.codes.as_slice()).map_err(db_err)?;
            }
        }
        Ok(())
    }

    pub fn counts(&self) -> Result<Counts, DialogueError> {
        let now = self.generation();
        if let Ok(held) = self.tallied.read()
            && let Some((at, counts)) = held.as_ref()
            && *at == now
        {
            return Ok(counts.clone());
        }
        let counts = self.tally()?;
        if let Ok(mut held) = self.tallied.write() {
            *held = Some((now, counts.clone()));
        }
        Ok(counts)
    }

    fn tally(&self) -> Result<Counts, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;
        let mut counts = Counts::default();
        for row in jobs.iter().map_err(db_err)? {
            let (_, value) = row.map_err(db_err)?;
            let Some(job) = parsed_job(value.value()) else { continue };
            match job.status {
                Status::Pending => counts.pending += 1,
                Status::Done => counts.done += 1,
                Status::Failed => counts.failed += 1,
                Status::Marked => {}
            }
        }
        Ok(counts)
    }

    /// Ids whose text is stored. Lets the caller measure coverage against
    /// an ordering it knows about, such as popularity.
    pub fn done_ids(&self) -> Result<std::collections::HashSet<i32>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let texts = tx.open_table(TEXT).map_err(db_err)?;
        let mut out = std::collections::HashSet::new();
        for row in texts.iter().map_err(db_err)? {
            let (key, _) = row.map_err(db_err)?;
            out.insert(key.value());
        }
        Ok(out)
    }

    /// Ids this machine recognised itself, as opposed to imported text.
    ///
    /// Imported corpora have gaps: their OCR missed bubbles that Vision
    /// reads. The sweep can be told to go over them again, and this is how
    /// it knows which it has already redone.
    pub fn locally_indexed_ids(&self) -> Result<std::collections::HashSet<i32>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;
        let mut out = std::collections::HashSet::new();
        for row in jobs.iter().map_err(db_err)? {
            let (key, value) = row.map_err(db_err)?;
            let Some(job) = parsed_job(value.value()) else { continue };
            // A work kept out as unknown keeps that source through a local
            // pass, so it counts as redone once it is done.
            let local = matches!(job.source.as_deref(), None | Some(UNKNOWN_SOURCE));
            if job.status == Status::Done && local {
                out.insert(key.value());
            }
        }
        Ok(out)
    }

    /// Adds pages that are not stored yet, leaving alone any that are.
    ///
    /// A work being read hands its pages over one at a time, so the record
    /// grows instead of being replaced, and text that came from an import is
    /// not overwritten by a second reading of the same page.
    ///
    /// Read and write are one transaction. They used to be two, and the work
    /// being read is exactly the case where several of these are in flight at
    /// once: two pages of the same work both read the record as it was, both
    /// wrote the whole of it back, and the later commit dropped the other
    /// page's text for good - the image is cached by then, so it is never
    /// recognised again.
    pub fn merge_pages(
        &self,
        id: i32,
        pages: &[PageText],
        from_reading: bool,
    ) -> Result<usize, DialogueError> {
        let tx = begin_write(&self.db)?;
        let (added, marked_read) = {
            let mut jobs = tx.open_table(JOBS).map_err(db_err)?;
            let mut queue = tx.open_table(QUEUE).map_err(db_err)?;
            let mut texts = tx.open_table(TEXT).map_err(db_err)?;
            let mut codes = tx.open_table(CODES).map_err(db_err)?;

            let mut merged = match texts.get(id).map_err(db_err)? {
                Some(v) => decode_pages(&decompress(v.value())?)?,
                None => Vec::new(),
            };
            let known: std::collections::HashSet<u16> = merged.iter().map(|p| p.page).collect();
            let before = merged.len();
            for page in pages {
                if page.lines.is_empty() || known.contains(&page.page) {
                    continue;
                }
                merged.push(page.clone());
            }
            let added = merged.len() - before;
            // A page the reader opened that the sweep had already stored
            // adds nothing, yet the work is theirs all the same.
            let marked_read = added == 0
                && from_reading
                && pages.iter().any(|page| known.contains(&page.page))
                && mark_as_read(&mut jobs, id)?;
            if added > 0 {
                merged.sort_unstable_by_key(|p| p.page);

                let previous = readable_job(&jobs, &mut queue, id)?.beside_text(before > 0);
                let source = previous.kept_source(before > 0);
                // A page the reader opened makes the whole work theirs, even
                // when the sweep or an import had already stored the rest:
                // a share that held the work would show it gaining that one
                // page, and only reading explains that. Text beside a record
                // that would not parse, or beside none, is counted as the
                // reader's by `finish_within` whoever adds the page.
                let encoded = Encoded::from_pages(&merged);
                let lines: usize = merged.iter().map(|p| p.lines.len()).sum();
                Self::finish_within(
                    &mut jobs,
                    &mut queue,
                    &mut texts,
                    &mut codes,
                    id,
                    &previous,
                    Outcome {
                        status: Status::Done,
                        text: Some(NewText {
                            encoded: &encoded,
                            pages: merged.len() as u32,
                            lines: lines as u32,
                        }),
                        error: None,
                        source: source.as_deref(),
                        from_reading,
                    },
                )?;
            }
            (added, marked_read)
        };
        if added == 0 && !marked_read {
            // Nothing to say, and an empty commit would still wake everything
            // that watches this store.
            drop(tx);
            return Ok(0);
        }
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(added)
    }

    /// Remembers the embedding of one passage this machine read.
    pub fn put_vector(&self, id: i32, page: u16, vector: &[f32]) -> Result<(), DialogueError> {
        let mut raw = Vec::with_capacity(vector.len() * 4);
        for value in vector {
            raw.extend_from_slice(&value.to_le_bytes());
        }
        let tx = begin_write(&self.db)?;
        {
            let mut table = tx.open_table(VECTORS).map_err(db_err)?;
            table.insert((id, page), raw.as_slice()).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(())
    }

    pub fn vector(&self, id: i32, page: u16) -> Result<Option<Vec<f32>>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(VECTORS).map_err(db_err)?;
        Ok(table.get((id, page)).map_err(db_err)?.map(|v| decode_vector(v.value())))
    }

    /// Every passage this machine embedded, for scanning beside the index.
    pub fn each_vector(
        &self,
        mut visit: impl FnMut(i32, u16, &[f32]),
    ) -> Result<usize, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let table = tx.open_table(VECTORS).map_err(db_err)?;
        let mut seen = 0;
        for entry in table.iter().map_err(db_err)? {
            let (key, value) = entry.map_err(db_err)?;
            let (id, page) = key.value();
            visit(id, page, &decode_vector(value.value()));
            seen += 1;
        }
        Ok(seen)
    }

    /// How many passages have an embedding here.
    pub fn vector_count(&self) -> Result<u64, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        tx.open_table(VECTORS).map_err(db_err)?.len().map_err(db_err)
    }

    /// Removes everything stored for one gallery.
    pub fn forget(&self, id: i32) -> Result<bool, DialogueError> {
        let tx = begin_write(&self.db)?;
        let existed = WorkTables::open(&tx)?.remove(id)?;
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(existed)
    }

    /// Forgets every work reading left that [`ReadingTraces`] lists or
    /// leaves unlisted, in one commit: withheld records with text stay.
    /// Returns how many of the listed works it forgot: an unlisted one is
    /// not counted.
    ///
    /// After the read-mark repair the list can hold every work swept before
    /// the upgrade; a commit per work made that thousands of durable writes
    /// with the sweep queued behind each one.
    pub fn forget_read(&self) -> Result<usize, DialogueError> {
        let tx = begin_write(&self.db)?;
        let gone = {
            let (read, marked): (Vec<i32>, Vec<i32>) = {
                let jobs = tx.open_table(JOBS).map_err(db_err)?;
                let texts = tx.open_table(TEXT).map_err(db_err)?;
                let traces = reading_traces(&jobs, &texts)?;
                (traces.listed.into_iter().map(|(id, _)| id).collect(), traces.unlisted)
            };
            let mut tables = WorkTables::open(&tx)?;
            let mut gone = 0;
            for id in read {
                if tables.remove(id)? {
                    gone += 1;
                }
            }
            for id in marked {
                tables.remove(id)?;
            }
            gone
        };
        tx.commit().map_err(db_err)?;
        self.changed();
        Ok(gone)
    }

    /// What this machine is keeping, newest first.
    ///
    /// `reading_only` narrows it to what was picked up from pages the user
    /// opened, which is the part worth offering to delete: the rest is either
    /// an import or a sweep the user asked for. It lists every work holding
    /// text that `forget_read` removes, queued or damaged works included; the
    /// rest of what reading left is counted by [`Self::stored_and_kept_out`].
    pub fn stored(&self, reading_only: bool, limit: usize) -> Result<Vec<Stored>, DialogueError> {
        Ok(self.stored_and_kept_out(reading_only, limit)?.0)
    }

    /// As [`Self::stored`], with the works reading kept out of every share
    /// that the list does not show, counted in the same read and the same
    /// walk, so the list and the counts agree.
    pub fn stored_and_kept_out(
        &self,
        reading_only: bool,
        limit: usize,
    ) -> Result<(Vec<Stored>, KeptOut), DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;
        let texts = tx.open_table(TEXT).map_err(db_err)?;
        let codes = tx.open_table(CODES).map_err(db_err)?;
        let traces = reading_traces(&jobs, &texts)?;
        let kept_out = KeptOut { unlisted: traces.unlisted.len(), withheld: traces.withheld };

        let mut out = Vec::new();
        if reading_only {
            // The same works "delete what I read" takes, so the list, its
            // count and its size show all that the delete would remove.
            for (id, job) in traces.listed {
                out.push(match job {
                    Some(job) => Stored::of(id, &job),
                    None => Stored {
                        id,
                        pages: 0,
                        lines: 0,
                        bytes: 0,
                        finished_at: None,
                        from_reading: true,
                        imported: false,
                    },
                });
            }
        } else {
            for entry in jobs.iter().map_err(db_err)? {
                let (key, value) = entry.map_err(db_err)?;
                let Some(job) = parsed_job(value.value()) else { continue };
                if job.status == Status::Done {
                    out.push(Stored::of(key.value(), &job));
                }
            }
        }
        out.sort_unstable_by(|a, b| b.finished_at.cmp(&a.finished_at).then(b.id.cmp(&a.id)));
        out.truncate(limit);

        // How much each one takes is two random lookups in tables the size of
        // the corpus, and the caller asked for a page of them: doing it
        // before the truncation did it a hundred thousand times to answer
        // with twenty rows.
        for row in &mut out {
            row.bytes = (texts.get(row.id).map_err(db_err)?.map(|v| v.value().len()).unwrap_or(0)
                + codes.get(row.id).map_err(db_err)?.map(|v| v.value().len()).unwrap_or(0))
                as u64;
        }
        Ok((out, kept_out))
    }

    pub fn text(&self, id: i32) -> Result<Option<Vec<PageText>>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let texts = tx.open_table(TEXT).map_err(db_err)?;
        match texts.get(id).map_err(db_err)? {
            Some(v) => Ok(Some(decode_pages(&decompress(v.value())?)?)),
            None => Ok(None),
        }
    }

    /// Stores many finished works in a few transactions. Works already
    /// present are skipped. `progress` is called with the running count.
    pub fn import_works<I>(
        &self,
        works: I,
        source: &str,
        batch: usize,
        mut progress: impl FnMut(usize),
    ) -> Result<ImportSummary, DialogueError>
    where
        I: IntoIterator<Item = (i32, Vec<PageText>)>,
    {
        let existing = self.done_ids()?;
        let mut summary = ImportSummary::default();
        let batch = batch.max(1);
        let mut pending: Vec<(i32, Encoded, u32, u32)> = Vec::with_capacity(batch);

        // How many of the batch were skipped because text landed here after
        // `existing` was read: a page the reader opened meanwhile.
        let flush = |pending: &mut Vec<(i32, Encoded, u32, u32)>| -> Result<usize, DialogueError> {
            if pending.is_empty() {
                return Ok(0);
            }
            let tx = begin_write(&self.db)?;
            let mut overtaken = 0;
            {
                let mut jobs = tx.open_table(JOBS).map_err(db_err)?;
                let mut queue = tx.open_table(QUEUE).map_err(db_err)?;
                let mut texts = tx.open_table(TEXT).map_err(db_err)?;
                let mut codes = tx.open_table(CODES).map_err(db_err)?;
                for (id, encoded, pages, lines) in pending.drain(..) {
                    if texts.get(id).map_err(db_err)?.is_some() {
                        overtaken += 1;
                        continue;
                    }
                    let previous = readable_job(&jobs, &mut queue, id)?;
                    Self::finish_within(
                        &mut jobs,
                        &mut queue,
                        &mut texts,
                        &mut codes,
                        id,
                        &previous,
                        Outcome {
                            status: Status::Done,
                            text: Some(NewText { encoded: &encoded, pages, lines }),
                            error: None,
                            source: Some(source),
                            from_reading: false,
                        },
                    )?;
                }
            }
            tx.commit().map_err(db_err)?;
            self.changed();
            Ok(overtaken)
        };
        let settle = |summary: &mut ImportSummary, overtaken: usize| {
            summary.added -= overtaken;
            summary.skipped += overtaken;
        };

        for (id, pages) in works {
            summary.galleries += 1;
            if existing.contains(&id) || pages.is_empty() {
                summary.skipped += 1;
                continue;
            }
            let lines: usize = pages.iter().map(|p| p.lines.len()).sum();
            pending.push((id, Encoded::from_pages(&pages), pages.len() as u32, lines as u32));
            summary.added += 1;
            if pending.len() >= batch {
                settle(&mut summary, flush(&mut pending)?);
                progress(summary.galleries);
            }
        }
        settle(&mut summary, flush(&mut pending)?);
        progress(summary.galleries);
        Ok(summary)
    }

    // --- exchange ---

    /// Packs every stored gallery into shards of `range_size` ids.
    ///
    /// `background_only` leaves out galleries that are here because of the
    /// user (imported history, hunts, pages opened in the reader): those
    /// reveal what the user read, and a shared file must not.
    /// Packs what this machine recognised into shard files.
    ///
    /// Imported text is left out whatever `background_only` says: a shard is
    /// this machine's own reading, not a copy of a corpus someone else
    /// published.
    pub fn export_shards(
        &self,
        range_size: i32,
        background_only: bool,
    ) -> Result<Vec<Shard>, DialogueError> {
        self.export_shards_with(range_size, background_only, false)
    }

    /// As `export_shards`, but `include_imported` also passes on text that
    /// came from somebody else's corpus.
    ///
    /// Off for the Settings tab, which is one reader sharing their own
    /// reading. On for building the corpus this project publishes, which is
    /// that same corpus being put somewhere a reader can reach it without
    /// being handed a directory to find.
    ///
    /// # Errors
    ///
    /// [`DialogueError::HistoryUnread`] for a `background_only` export when
    /// the store was opened with a reading history it could not read, or a
    /// work read since is owed a mark, and the database errors of a read.
    pub fn export_shards_with(
        &self,
        range_size: i32,
        background_only: bool,
        include_imported: bool,
    ) -> Result<Vec<Shard>, DialogueError> {
        if background_only && self.history_unread.load(Ordering::SeqCst) {
            return Err(DialogueError::HistoryUnread);
        }
        let range_size = range_size.max(1);
        let tx = self.db.begin_read().map_err(db_err)?;
        let texts = tx.open_table(TEXT).map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;

        let mut shards: Vec<Shard> = Vec::new();
        for row in texts.iter().map_err(db_err)? {
            let (key, value) = row.map_err(db_err)?;
            let id = key.value();
            // A work whose record is missing or will not parse may be an
            // import or the reader's, so it is left out of every export rather
            // than guessed at; the rest is still exported.
            let Some(raw) = jobs.get(id).map_err(db_err)? else {
                tracing::warn!(id, "leaving text with no job record out of the export");
                continue;
            };
            let Some(job) = parsed_job(raw.value()) else { continue };
            // Text that came from someone else's corpus is not passed on by
            // a reader sharing their own reading: a shard says "this machine
            // read these pages", and forwarding an import would be handing on
            // work that is not theirs to hand on. Reading files a work that
            // never had a job with the sweep's priority, so only the read mark
            // tells the two apart.
            if !job.is_shared(background_only, include_imported) {
                continue;
            }
            let pages = decode_pages(&decompress(value.value())?)?;
            let first_id = (id / range_size) * range_size;
            let shard = match shards.last_mut() {
                Some(last) if last.first_id == first_id => last,
                _ => {
                    shards.push(Shard {
                        first_id,
                        last_id: first_id + range_size - 1,
                        entries: Vec::new(),
                    });
                    shards.last_mut().expect("just pushed")
                }
            };
            shard.entries.push(ShardEntry { gallery_id: id, pages });
        }
        Ok(shards)
    }

    /// Whether the Settings export of this kind, made now, would pass on
    /// every work in `ids`: each still has text and a record
    /// [`JobRecord::is_shared`] lets through, and a background-only export
    /// would not be refused (see [`DialogueError::HistoryUnread`]).
    ///
    /// A file an earlier export wrote holds `ids`. When this is false, one
    /// of them has since become the reader's: read, chosen, withheld or
    /// deleted, or its record no longer parses. Reads only the marks those
    /// paths already write, so it keeps no trace of its own.
    ///
    /// # Errors
    ///
    /// The database errors of a read.
    pub fn shares_all(&self, ids: &[i32], background_only: bool) -> Result<bool, DialogueError> {
        if background_only && self.history_unread.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let tx = self.db.begin_read().map_err(db_err)?;
        let texts = tx.open_table(TEXT).map_err(db_err)?;
        let jobs = tx.open_table(JOBS).map_err(db_err)?;
        for &id in ids {
            if texts.get(id).map_err(db_err)?.is_none() {
                return Ok(false);
            }
            let Some(raw) = jobs.get(id).map_err(db_err)? else { return Ok(false) };
            let Some(job) = parsed_job(raw.value()) else { return Ok(false) };
            if !job.is_shared(background_only, false) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Merges a shard. Galleries already indexed here are left alone.
    ///
    /// Takes the shard by value: on a re-sync nearly every entry is skipped,
    /// and borrowing would mean copying each one's pages before the skip.
    pub fn import_shard(&self, shard: Shard) -> Result<ImportSummary, DialogueError> {
        let works = shard.entries.into_iter().map(|e| (e.gallery_id, e.pages));
        self.import_works(works, "import", 1, |_| {})
    }

    // --- search ---

    /// Scans every stored gallery across all cores. Returns the best page
    /// per gallery, best galleries first, at most `limit`.
    pub fn search(&self, asked: &str, limit: usize) -> Result<Vec<Hit>, DialogueError> {
        Ok(self.search_page(asked, 0, limit, Among::default(), HitOrder::BestMatch)?.hits)
    }

    /// One page of what a phrase matches, and how many it matches in all.
    ///
    /// The scan reads the whole store whatever page is asked for, so paging
    /// is only worth having because the answer is held: the first page pays
    /// for the search and the rest are free until something is indexed.
    ///
    /// Beyond what the budget held there is nothing left to page through,
    /// but the total still says how many there were - a reader who wants
    /// those narrows the phrase rather than pressing on.
    pub fn search_page(
        &self,
        asked: &str,
        offset: usize,
        limit: usize,
        among: Among,
        order: HitOrder,
    ) -> Result<Found, DialogueError> {
        let query = Query::new(asked);
        if query.is_empty() || limit == 0 {
            return Ok(Found::default());
        }
        let among_key = among.key();
        if let Some(page) = self.remembered(asked, among_key, order, offset, limit) {
            return Ok(page);
        }

        // Galleries cluster in recent ids, so ranges are cut by count, not by
        // id span; otherwise most threads finish early and one does the work.
        let keys = self.search_keys()?;
        if keys.is_empty() {
            return Ok(Found::default());
        }
        let threads =
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let per = keys.len().div_ceil(threads);
        let ranges: Vec<(i32, i32)> = keys.chunks(per).map(|c| (c[0], c[c.len() - 1])).collect();

        let scan = |fuzzy: bool| -> Vec<Hit> {
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(ranges.len());
                for &(lo, hi) in &ranges {
                    let query = &query;
                    handles.push(scope.spawn(move || self.scan_range(lo, hi, query, fuzzy, among)));
                }
                let mut all = Vec::new();
                for handle in handles {
                    match handle.join() {
                        Ok(Ok(part)) => all.extend(part),
                        Ok(Err(err)) => tracing::warn!(%err, "a search thread failed"),
                        Err(_) => tracing::warn!("a search thread panicked"),
                    }
                }
                all
            })
        };

        // Exact hits are cheap to find; only pay for the fuzzy sweep when
        // they cannot fill the page.
        let mut hits = scan(false);
        if hits.len() < offset.saturating_add(limit) {
            let exact_ids: std::collections::HashSet<i32> =
                hits.iter().map(|h| h.gallery_id).collect();
            hits.extend(scan(true).into_iter().filter(|h| !exact_ids.contains(&h.gallery_id)));
        }

        // Sorted before copies are folded, so the copy that leads a group is
        // the one this order would have listed first.
        match order {
            HitOrder::BestMatch => hits.sort_by(|a, b| {
                b.exact
                    .cmp(&a.exact)
                    .then(b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
                    .then(b.gallery_id.cmp(&a.gallery_id))
            }),
            HitOrder::LowestIdFirst => {
                hits.sort_by(|a, b| b.exact.cmp(&a.exact).then(a.gallery_id.cmp(&b.gallery_id)))
            }
        }
        let mut hits = collapse_duplicates(hits);
        let total = hits.len();
        // One answer never takes more than the whole budget, however many
        // works said it.
        let mut room = BUDGET;
        let fits = hits
            .iter()
            .take_while(|hit| {
                room = room.saturating_sub(weight(hit));
                room > 0
            })
            .count();
        hits.truncate(fits.max(1).min(total));
        let page = Found {
            total,
            reachable: hits.len(),
            hits: hits.iter().skip(offset).take(limit).cloned().collect(),
        };
        self.remember(asked, among_key, order, total, hits);
        Ok(page)
    }

    fn scan_range(
        &self,
        lo: i32,
        hi: i32,
        query: &Query,
        fuzzy: bool,
        among: Among,
    ) -> Result<Vec<Hit>, DialogueError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let codes = tx.open_table(CODES).map_err(db_err)?;
        let texts = tx.open_table(TEXT).map_err(db_err)?;
        let mut hits = Vec::new();
        let mut raw = Vec::new();

        for row in codes.range(lo..=hi).map_err(db_err)? {
            let (key, value) = row.map_err(db_err)?;
            let gallery_id = key.value();
            // Before the decompression, which is most of what a row costs.
            if !among.admits(gallery_id) {
                continue;
            }
            raw.clear();
            if decompress_into(value.value(), &mut raw).is_err() {
                // Damaged record: skip rather than fail the whole search.
                continue;
            }

            // Every page that says it, not just the first: the row shows the
            // best and says where else. Only a work that matches at all pays
            // for reading past its first match.
            let mut matched: Vec<(u16, Match)> = Vec::new();
            for page in CodeIter::new(&raw) {
                let m = if fuzzy {
                    match query.fuzzy(page.codes) {
                        Some(m) => m,
                        None => continue,
                    }
                } else if query.is_exact(page.codes) {
                    Match { score: 1.0, exact: true }
                } else {
                    continue;
                };
                matched.push((page.page, m));
            }
            // The earliest of the best, as it always was.
            let best =
                matched.iter().fold(None, |best: Option<(u16, Match)>, &(page, m)| match best {
                    Some((_, b)) if m.score <= b.score => best,
                    _ => Some((page, m)),
                });

            // Only now touch the text: a hit is rare, a page is not.
            if let Some((page_no, m)) = best {
                // Said as well as the best one is: an exact row lists the
                // other exact pages, not every page that was near.
                let mut elsewhere: Vec<u16> = matched
                    .iter()
                    .filter(|(page, other)| *page != page_no && other.exact == m.exact)
                    .map(|(page, _)| *page)
                    .collect();
                elsewhere.sort_unstable();
                let lines = texts
                    .get(gallery_id)
                    .map_err(db_err)?
                    .and_then(|v| decompress(v.value()).ok())
                    .and_then(|bytes| {
                        PageIter::new(&bytes)
                            .find(|p| p.page == page_no)
                            .map(|p| p.text.split('\n').map(str::to_string).collect::<Vec<_>>())
                    })
                    .unwrap_or_default();
                hits.push(Hit {
                    gallery_id,
                    page: page_no,
                    score: m.score,
                    exact: m.exact,
                    snippet: snippet(&lines, query),
                    also: Vec::new(),
                    elsewhere,
                });
            }
        }
        Ok(hits)
    }
}

/// Codes only: repeated `u16 page, u32 len, bytes`.
fn decode_vector(raw: &[u8]) -> Vec<f32> {
    raw.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect()
}

pub fn encode_codes(pages: &[PageText]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut codes = Vec::new();
    for page in pages {
        codes.clear();
        for (i, line) in page.lines.iter().enumerate() {
            if i > 0 {
                codes.push(b' ');
            }
            codes_into(line, &mut codes);
        }
        codes.retain(|&b| b != b' ');
        out.extend_from_slice(&page.page.to_le_bytes());
        out.extend_from_slice(&(codes.len() as u32).to_le_bytes());
        out.extend_from_slice(&codes);
    }
    out
}

struct CodeView<'a> {
    page: u16,
    codes: &'a [u8],
}

struct CodeIter<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> CodeIter<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
}

impl<'a> Iterator for CodeIter<'a> {
    type Item = CodeView<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let b = self.bytes;
        if self.at + 6 > b.len() {
            return None;
        }
        let page = u16::from_le_bytes([b[self.at], b[self.at + 1]]);
        let len = u32::from_le_bytes(b[self.at + 2..self.at + 6].try_into().ok()?) as usize;
        let start = self.at + 6;
        let end = start.checked_add(len)?;
        let codes = b.get(start..end)?;
        self.at = end;
        Some(CodeView { page, codes })
    }
}

/// Binary page encoding: repeated `u16 page, u32 len, bytes` where the bytes
/// are the page's lines joined with newlines. No JSON on any path.
pub fn encode_pages(pages: &[PageText]) -> Vec<u8> {
    let mut out = Vec::new();
    for page in pages {
        let text = page.lines.join("\n");
        out.extend_from_slice(&page.page.to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(text.as_bytes());
    }
    out
}

pub fn decode_pages(bytes: &[u8]) -> Result<Vec<PageText>, DialogueError> {
    let mut pages = Vec::new();
    for page in PageIter::new(bytes) {
        pages.push(PageText {
            page: page.page,
            lines: page.text.split('\n').map(str::to_string).collect(),
        });
    }
    if pages.is_empty() && !bytes.is_empty() {
        return Err(DialogueError::Corrupt("page encoding could not be read".into()));
    }
    Ok(pages)
}

struct PageView<'a> {
    page: u16,
    text: &'a str,
}

/// Walks the binary page encoding without copying the text.
struct PageIter<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> PageIter<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
}

impl<'a> Iterator for PageIter<'a> {
    type Item = PageView<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let b = self.bytes;
        if self.at + 6 > b.len() {
            return None;
        }
        let page = u16::from_le_bytes([b[self.at], b[self.at + 1]]);
        let len = u32::from_le_bytes(b[self.at + 2..self.at + 6].try_into().ok()?) as usize;
        let start = self.at + 6;
        let end = start.checked_add(len)?;
        let text = std::str::from_utf8(b.get(start..end)?).ok()?;
        self.at = end;
        Some(PageView { page, text })
    }
}

/// Folds copies of the same upload into one result.
///
/// The copy that sorts first is the one kept, and the rest are listed under
/// `also`.
fn collapse_duplicates(hits: Vec<Hit>) -> Vec<Hit> {
    let mut out: Vec<Hit> = Vec::with_capacity(hits.len());
    let mut seen: std::collections::HashMap<(u16, Vec<u8>), usize> =
        std::collections::HashMap::new();
    for hit in hits {
        // Match codes, not raw text: copies differ by OCR noise in the
        // punctuation ("왔니 …?" against "왔니 ?").
        let mut key_codes = Vec::new();
        for line in &hit.snippet {
            codes_into(line, &mut key_codes);
        }
        let key = (hit.page, key_codes);
        match seen.get(&key) {
            Some(&index) => out[index].also.push(hit.gallery_id),
            None => {
                seen.insert(key, out.len());
                out.push(hit);
            }
        }
    }
    out
}

/// The line that matches best plus one line either side.
fn snippet(lines: &[String], query: &Query) -> Vec<String> {
    let mut best_index = 0usize;
    let mut best_score = -1.0f32;
    for i in 0..lines.len() {
        // Score each line together with its neighbours so a phrase that
        // straddles two lines is attributed to the right spot.
        let window: String = lines[i.saturating_sub(1)..(i + 2).min(lines.len())].join("");
        let mut window_codes = Vec::new();
        codes_into(&window, &mut window_codes);
        if let Some(m) = query.score(&window_codes)
            && m.score > best_score
        {
            best_score = m.score;
            best_index = i;
        }
    }
    let start = best_index.saturating_sub(1);
    let end = (best_index + 2).min(lines.len());
    lines[start..end].to_vec()
}

fn compress(raw: &[u8]) -> Vec<u8> {
    lz4_flex::compress_prepend_size(raw)
}

fn decompress(encoded: &[u8]) -> Result<Vec<u8>, DialogueError> {
    lz4_flex::decompress_size_prepended(encoded).map_err(|e| DialogueError::Corrupt(e.to_string()))
}

/// Decompresses into a reused buffer; the size prefix is read first.
fn decompress_into(encoded: &[u8], out: &mut Vec<u8>) -> Result<(), DialogueError> {
    if encoded.len() < 4 {
        return Err(DialogueError::Corrupt("record too short".into()));
    }
    let size = u32::from_le_bytes(encoded[0..4].try_into().unwrap()) as usize;
    out.resize(size, 0);
    let written = lz4_flex::decompress_into(&encoded[4..], out)
        .map_err(|e| DialogueError::Corrupt(e.to_string()))?;
    out.truncate(written);
    Ok(())
}

/// Starts a write whose commit leaves enough behind to reopen at once.
///
/// A phone never closes this database: Android ends the process instead,
/// and redb then walks the whole file on the next open to work out what is
/// in use. For a dialogue index of two gigabytes that was minutes before the
/// first screen. Each commit costs a few milliseconds more for it.
fn begin_write(db: &Database) -> Result<redb::WriteTransaction, DialogueError> {
    let mut tx = db.begin_write().map_err(db_err)?;
    tx.set_quick_repair(true);
    Ok(tx)
}

fn db_err(err: impl std::fmt::Display) -> DialogueError {
    DialogueError::Database(err.to_string())
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    fn page(n: u16, line: &str) -> PageText {
        PageText { page: n, lines: vec![line.to_string()] }
    }

    #[test]
    fn a_two_digit_schema_is_newer_than_a_one_digit_one() {
        // The whole point: "10" sorts before "5" as text, and telling a
        // reader their 0.5.0 index is old is telling them to delete it.
        assert!(!older_schema("10"));
        assert!(!older_schema("6"));
        assert!(older_schema("1"));
        assert!(older_schema("4"));
        assert!(!older_schema(SCHEMA_VERSION));
        assert!(!older_schema("nonsense"));
    }

    /// Android ends an app by ending its process, so this database is never
    /// closed on a phone. Whatever was last written has to be enough to open
    /// it again without walking the whole file, which for a corpus took
    /// minutes before the first screen appeared.
    #[test]
    fn a_process_that_is_killed_leaves_nothing_to_repair() {
        const KILL_AFTER_WRITING: &str = "TSUBURU_TEST_KILL_AFTER_WRITING";
        if let Some(path) = std::env::var_os(KILL_AFTER_WRITING) {
            let store = DialogueStore::open(&path).unwrap();
            sweep(&store, 7, &[page(0, "죽기 전에 쓴 줄")]).unwrap();
            std::process::exit(0);
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        let this = module_path!().split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("{this}::a_process_that_is_killed_leaves_nothing_to_repair"),
                "--exact",
            ])
            .env(KILL_AFTER_WRITING, &path)
            .status()
            .unwrap();
        assert!(status.success());

        let repaired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let noticed = Arc::clone(&repaired);
        let reopened = Database::builder()
            .set_repair_callback(move |_| noticed.store(true, Ordering::Relaxed))
            .create(&path)
            .unwrap();
        assert!(!repaired.load(Ordering::Relaxed), "reopening walked the whole file");
        drop(reopened);
        assert!(DialogueStore::open(&path).unwrap().text(7).unwrap().is_some());
    }

    /// A work being read hands its pages over one at a time and several
    /// arrive at once, which is how the old read-then-write lost them: both
    /// read the record as it was, both wrote the whole of it back.
    #[test]
    fn pages_arriving_at_the_same_time_all_survive() {
        let (store, _dir) = store();
        let store = std::sync::Arc::new(store);
        let hands: Vec<_> = (0..8u16)
            .map(|n| {
                let store = std::sync::Arc::clone(&store);
                std::thread::spawn(move || {
                    store.merge_pages(7, &[page(n, "줄")], true).unwrap();
                })
            })
            .collect();
        for hand in hands {
            hand.join().unwrap();
        }

        let mut held: Vec<u16> = store.text(7).unwrap().unwrap().iter().map(|p| p.page).collect();
        held.sort_unstable();
        assert_eq!(held, (0..8).collect::<Vec<u16>>());
    }

    #[test]
    fn reading_a_page_adds_it_without_touching_the_rest() {
        let (store, _dir) = store();
        assert_eq!(store.merge_pages(7, &[page(0, "첫 줄")], true).unwrap(), 1);
        assert_eq!(store.merge_pages(7, &[page(2, "셋째 줄")], true).unwrap(), 1);
        // The same page again changes nothing.
        assert_eq!(store.merge_pages(7, &[page(0, "다른 인식")], true).unwrap(), 0);

        let text = store.text(7).unwrap().unwrap();
        assert_eq!(text.iter().map(|p| p.page).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(text[0].lines, ["첫 줄"]);
        assert!(store.job(7).unwrap().unwrap().from_reading);
    }

    /// A share holding the work would show it gaining the one page, and
    /// only reading explains that; so the whole work goes with the reader's.
    #[test]
    fn a_page_read_into_a_swept_work_makes_the_work_the_reader_s() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();
        sweep(&store, 7, &[page(0, "배경 색인")]).unwrap();
        store.merge_pages(7, &[page(1, "읽으면서")], true).unwrap();

        let job = store.job(7).unwrap().unwrap();
        assert!(job.from_reading, "{job:?}");
        assert_eq!(
            (job.priority, job.source.as_deref(), job.pages),
            (Priority::Background, None, 2)
        );
        assert_eq!(shared_ids(&store), [1]);
        assert_eq!(store.forget_read().unwrap(), 1);
        assert!(store.text(7).unwrap().is_none());
        assert!(store.text(1).unwrap().is_some());
    }

    /// Every page the reader opens was stored by the sweep already: nothing
    /// is added, and the work still becomes theirs.
    #[test]
    fn a_stored_page_read_again_makes_a_swept_work_the_reader_s() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();
        sweep(&store, 7, &[page(0, "배경 색인")]).unwrap();

        assert_eq!(store.merge_pages(7, &[page(0, "다시 읽은 쪽")], true).unwrap(), 0);

        assert!(store.job(7).unwrap().unwrap().from_reading);
        assert_eq!(shared_ids(&store), [1]);
        assert_eq!(store.text(7).unwrap().unwrap(), [page(0, "배경 색인")]);
        assert_eq!(store.merge_pages(1, &[page(0, "다시 색인")], false).unwrap(), 0);
        assert!(!store.job(1).unwrap().unwrap().from_reading, "only reading marks a work");
    }

    #[test]
    fn marking_a_work_read_takes_it_out_of_the_background_only_share() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();
        sweep(&store, 7, &[page(0, "배경 색인")]).unwrap();

        assert!(store.mark_read(7).unwrap());

        assert!(store.job(7).unwrap().unwrap().from_reading);
        assert_eq!(shared_ids(&store), [1]);
        assert_eq!(store.text(7).unwrap().unwrap(), [page(0, "배경 색인")]);
        assert!(!store.mark_read(7).unwrap(), "already the reader's");
    }

    #[test]
    fn a_work_taken_out_unmarked_is_in_no_share_and_not_kept_from_reading() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();
        sweep(&store, 7, &[page(0, "배경 색인")]).unwrap();

        assert!(store.mark_source_unknown(7).unwrap());

        let job = store.job(7).unwrap().unwrap();
        assert!(!job.from_reading, "{job:?}");
        assert_eq!(job.source.as_deref(), Some(UNKNOWN_SOURCE));
        assert_eq!(shared_ids(&store), [1]);
        let full = store.export_shards(1000, false).unwrap();
        let full: Vec<i32> =
            full.iter().flat_map(|s| s.entries.iter().map(|e| e.gallery_id)).collect();
        assert_eq!(full, [1], "nor in the full share");
        assert!(store.stored(true, usize::MAX).unwrap().is_empty());
        assert_eq!(store.forget_read().unwrap(), 0);
        assert!(store.text(7).unwrap().is_some(), "deleting what was read kept it");
        assert!(!store.mark_source_unknown(7).unwrap(), "already out");
        store.enqueue(&[5], Priority::Hunt).unwrap();
        assert!(!store.mark_source_unknown(5).unwrap(), "the reader's choice stays theirs");
        assert!(store.mark_read(1).unwrap());
        assert!(!store.mark_source_unknown(1).unwrap(), "a read work stays read");
    }

    /// The published corpus passes on imports, but never a withheld work, a
    /// read one or one the reader chose when it is background-only.
    #[test]
    fn the_published_background_only_corpus_leaves_out_withheld_read_and_chosen_works() {
        let (store, _dir) = store();
        for id in [1, 2, 3] {
            sweep(&store, id, &[page(0, "배경 색인")]).unwrap();
        }
        store.enqueue(&[4], Priority::Hunt).unwrap();
        assert_eq!(store.complete(4, &[page(0, "고른 작품")]).unwrap(), Recorded::Stored);
        store.import_works(vec![(5, pages(&[&["남의 코퍼스"]]))], "corpus", 10, |_| {}).unwrap();

        assert!(store.mark_source_unknown(2).unwrap());
        assert!(store.mark_read(3).unwrap());

        let published = |background_only| -> Vec<i32> {
            let shards = store.export_shards_with(1000, background_only, true).unwrap();
            shards.iter().flat_map(|s| s.entries.iter().map(|e| e.gallery_id)).collect()
        };
        assert_eq!(published(true), [1, 5]);
        assert_eq!(published(false), [1, 3, 4, 5], "a withheld work leaves the full one too");
    }

    /// An import read with read indexing off is withheld like a swept work:
    /// otherwise the published corpus passes it on, and re-indexing writes it
    /// back as this machine's own text.
    #[test]
    fn an_import_read_with_read_indexing_off_is_withheld_through_a_re_index() {
        let (store, _dir) = store();
        store.import_works(vec![(5, pages(&[&["남의 코퍼스"]]))], "corpus", 10, |_| {}).unwrap();

        assert!(store.mark_source_unknown(5).unwrap());

        assert!(store.job(5).unwrap().unwrap().is_withheld());
        assert!(store.locally_indexed_ids().unwrap().contains(&5), "re-indexing passes it by");
        store.enqueue_with(&[5], Priority::Background, true).unwrap();
        assert_eq!(store.complete(5, &[page(0, "다시 읽었다")]).unwrap(), Recorded::Stored);
        let job = store.job(5).unwrap().unwrap();
        assert!(job.is_withheld(), "{job:?}");
        assert!(!job.from_reading, "{job:?}");
        assert!(store.export_shards_with(1000, true, true).unwrap().is_empty());
        assert!(store.export_shards_with(1000, false, true).unwrap().is_empty());
        assert!(shared_ids(&store).is_empty());
        assert!(!store.mark_source_unknown(5).unwrap(), "already withheld");
    }

    /// A work read before anything was stored for it gets a record that
    /// carries only the mark: read with read indexing on, withheld with it
    /// off. It is not queued, counted or listed, and whatever takes it up
    /// later keeps the mark.
    #[test]
    fn a_work_read_with_no_record_gets_a_text_less_marker_that_keeps_its_mark() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();

        assert!(store.mark_read(8).unwrap());
        assert!(store.mark_source_unknown(9).unwrap());

        for (id, read) in [(8, true), (9, false)] {
            let job = store.job(id).unwrap().unwrap();
            assert_eq!(job.status, Status::Marked, "{job:?}");
            assert_eq!(job.from_reading, read, "{job:?}");
            assert_eq!(job.is_withheld(), !read, "{job:?}");
            assert!(store.text(id).unwrap().is_none());
        }
        assert!(!store.mark_read(8).unwrap(), "already marked");
        assert!(!store.mark_source_unknown(9).unwrap(), "already withheld");
        assert_eq!(store.next_pending().unwrap(), None, "reading queues nothing");
        let counts = store.counts().unwrap();
        assert_eq!((counts.pending, counts.done, counts.failed), (0, 1, 0));
        assert!(!store.done_ids().unwrap().contains(&8), "a later sweep may take it up");
        assert!(!store.locally_indexed_ids().unwrap().contains(&8));
        let listed: Vec<i32> = store.stored(false, 10).unwrap().iter().map(|s| s.id).collect();
        assert_eq!(listed, [1]);
        assert!(store.stored(true, 10).unwrap().is_empty());

        store.enqueue(&[8, 9], Priority::Background).unwrap();
        for id in [8, 9] {
            assert_eq!(store.complete(id, &[page(0, "나중에 쓸었다")]).unwrap(), Recorded::Stored);
        }
        assert!(store.job(8).unwrap().unwrap().from_reading);
        assert!(store.job(9).unwrap().unwrap().is_withheld());
        assert_eq!(shared_ids(&store), [1]);
    }

    /// "Delete all of it" takes the markers too, read or withheld: each is a
    /// trace of reading. They are not counted, since they are not listed.
    #[test]
    fn deleting_what_was_read_removes_the_markers_too() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();
        sweep(&store, 2, &[page(0, "배경 색인")]).unwrap();
        assert!(store.mark_source_unknown(2).unwrap());
        assert!(store.mark_read(8).unwrap());
        assert!(store.mark_source_unknown(9).unwrap());

        assert_eq!(store.forget_read().unwrap(), 0);

        assert!(store.job(8).unwrap().is_none());
        assert!(store.job(9).unwrap().is_none());
        assert!(store.job(2).unwrap().unwrap().is_withheld(), "withheld text stays");
        assert!(store.job(1).unwrap().is_some());
    }

    /// Text with no record beside it is already in no share; a marker there
    /// would make it shareable, so none is written.
    #[test]
    fn no_marker_is_written_beside_text_with_no_record() {
        let (store, _dir) = store();
        sweep(&store, 7, &[page(0, "배경 색인")]).unwrap();
        let tx = store.db.begin_write().unwrap();
        tx.open_table(JOBS).unwrap().remove(7).unwrap();
        tx.commit().unwrap();

        assert!(!store.mark_read(7).unwrap());
        assert!(!store.mark_source_unknown(7).unwrap());

        assert!(store.job(7).unwrap().is_none());
        assert!(store.export_shards_with(1000, false, true).unwrap().is_empty());
    }

    /// A work taken out before the sweep finished it stays out: finishing,
    /// failing or importing it only fills in what it lacks.
    #[test]
    fn a_queued_work_taken_out_unmarked_stays_out_whatever_writes_it_next() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경 색인")]).unwrap();
        store.enqueue(&[6, 7, 8], Priority::Background).unwrap();
        for id in [6, 7, 8] {
            assert!(store.mark_source_unknown(id).unwrap(), "{id}");
        }

        assert_eq!(store.complete(6, &[page(0, "나중에 쓸었다")]).unwrap(), Recorded::Stored);
        assert_eq!(store.fail(7, "could not fetch").unwrap(), Recorded::Stored);
        store.import_works(vec![(8, pages(&[&["남의 코퍼스"]]))], "corpus", 10, |_| {}).unwrap();

        for id in [6, 7, 8] {
            let job = store.job(id).unwrap().unwrap();
            assert_eq!(job.source.as_deref(), Some(UNKNOWN_SOURCE), "{job:?}");
            assert!(!job.from_reading, "{job:?}");
        }
        assert_eq!(shared_ids(&store), [1]);
        assert!(store.stored(true, usize::MAX).unwrap().is_empty());
    }

    /// Re-indexing imports goes over what this machine did not recognise
    /// itself. A work the sweep finished and the reader then read with read
    /// indexing off was recognised here, so it is not recognised again on
    /// every refill.
    #[test]
    fn a_swept_work_taken_out_unmarked_counts_as_indexed_here() {
        let (store, _dir) = store();
        sweep(&store, 7, &[page(0, "배경 색인")]).unwrap();
        assert!(store.mark_source_unknown(7).unwrap());

        assert!(store.locally_indexed_ids().unwrap().contains(&7));
    }

    #[test]
    fn a_page_read_into_an_imported_work_makes_the_work_the_reader_s() {
        let (store, _dir) = store();
        store.import_works(vec![(7, pages(&[&["남의 코퍼스"]]))], "corpus", 10, |_| {}).unwrap();
        store.import_works(vec![(8, pages(&[&["남의 코퍼스"]]))], "corpus", 10, |_| {}).unwrap();
        store.merge_pages(7, &[page(1, "읽으면서")], true).unwrap();

        let job = store.job(7).unwrap().unwrap();
        assert!(job.from_reading, "{job:?}");
        assert_eq!(job.source.as_deref(), Some("corpus"), "the import keeps its source");
        let published: Vec<i32> = store
            .export_shards_with(1000, true, true)
            .unwrap()
            .iter()
            .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
            .collect();
        assert_eq!(published, [8], "a read work went into the published corpus");
        assert!(store.export_shards(1000, false).unwrap().is_empty());
    }

    /// A page read into a work the reader hunted or queued from history keeps
    /// what they gave it, and where its text came from.
    #[test]
    fn a_page_read_into_a_chosen_work_keeps_its_priority_and_source() {
        for (priority, imported) in
            [(Priority::Hunt, false), (Priority::Imported, false), (Priority::Imported, true)]
        {
            let (store, _dir) = store();
            store.enqueue(&[7], priority).unwrap();
            if imported {
                store
                    .import_works(vec![(7, vec![page(0, "가져온 줄")])], "corpus", 10, |_| {})
                    .unwrap();
            } else {
                assert_eq!(store.complete(7, &[page(0, "찾은 줄")]).unwrap(), Recorded::Stored);
            }
            store.merge_pages(7, &[page(1, "읽은 쪽")], true).unwrap();

            let job = store.job(7).unwrap().unwrap();
            let want_source = imported.then_some("corpus");
            assert_eq!((job.priority, job.source.as_deref()), (priority, want_source), "{job:?}");
            assert!(job.from_reading, "{job:?}");
            assert!(shared_ids(&store).is_empty(), "{priority:?} would be shared");
        }
    }

    /// The sweep leaves a record behind for works it only queued or failed
    /// on. Neither holds text, so pages read afterwards are the reader's.
    #[test]
    fn reading_a_work_the_sweep_only_queued_or_failed_files_it_as_read() {
        let (store, _dir) = store();
        store.enqueue(&[7, 8], Priority::Background).unwrap();
        sweep_failed(&store, 8, "decode").unwrap();
        store.merge_pages(7, &[page(0, "읽은 것")], true).unwrap();
        store.merge_pages(8, &[page(0, "읽은 것")], true).unwrap();

        let read: Vec<i32> = store.stored(true, 10).unwrap().iter().map(|s| s.id).collect();
        assert!(read.contains(&7) && read.contains(&8), "read: {read:?}");
        let exported: Vec<i32> = store
            .export_shards(1_000_000, true)
            .unwrap()
            .iter()
            .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
            .collect();
        assert!(exported.is_empty(), "background-only export held {exported:?}");
    }

    /// Local text wins over an import, including text that finished
    /// recognition after the import started.
    #[test]
    fn text_recognised_while_an_import_runs_is_not_replaced() {
        let (store, _dir) = store();
        let local = [page(0, "여기서 읽은 것")];
        let works = (1..=2).map(|id| {
            if id == 2 {
                sweep(&store, 2, &local).unwrap();
            }
            (id, pages(&[&["남의 코퍼스"]]))
        });

        let summary = store.import_works(works, "artifact", 10, |_| {}).unwrap();

        assert_eq!(store.text(2).unwrap().unwrap()[0].lines, ["여기서 읽은 것"]);
        assert!(store.job(2).unwrap().unwrap().source.is_none());
        assert_eq!((summary.added, summary.skipped), (1, 1));
    }

    #[test]
    fn a_passage_embedded_here_is_kept_and_scanned() {
        let (store, _dir) = store();
        store.merge_pages(7, &[page(0, "고마워")], true).unwrap();
        store.put_vector(7, 0, &[0.5, 0.5, 0.5, 0.5]).unwrap();
        store.put_vector(8, 2, &[1.0, 0.0, 0.0, 0.0]).unwrap();

        assert_eq!(store.vector(7, 0).unwrap(), Some(vec![0.5, 0.5, 0.5, 0.5]));
        assert_eq!(store.vector(7, 1).unwrap(), None);
        assert_eq!(store.vector_count().unwrap(), 2);

        let mut seen = Vec::new();
        store.each_vector(|id, page, v| seen.push((id, page, v.len()))).unwrap();
        assert_eq!(seen, [(7, 0, 4), (8, 2, 4)]);
    }

    #[test]
    fn forgetting_a_gallery_takes_its_vectors_with_it() {
        let (store, _dir) = store();
        store.merge_pages(7, &[page(0, "고마워")], true).unwrap();
        store.put_vector(7, 0, &[1.0, 0.0]).unwrap();
        store.put_vector(7, 1, &[0.0, 1.0]).unwrap();
        store.put_vector(9, 0, &[1.0, 1.0]).unwrap();

        store.forget(7).unwrap();
        assert_eq!(store.vector(7, 0).unwrap(), None);
        assert_eq!(store.vector(7, 1).unwrap(), None);
        // A different work is untouched.
        assert_eq!(store.vector(9, 0).unwrap(), Some(vec![1.0, 1.0]));
    }

    #[test]
    fn an_imported_corpus_is_never_exported() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "이 기계가 읽은 것")]).unwrap();
        store.import_works(vec![(2, pages(&[&["남의 코퍼스"]]))], "artifact", 10, |_| {}).unwrap();

        for background_only in [true, false] {
            let shards = store.export_shards(1_000_000, background_only).unwrap();
            let ids: Vec<i32> =
                shards.iter().flat_map(|s| s.entries.iter().map(|e| e.gallery_id)).collect();
            assert_eq!(ids, [1], "background_only={background_only}");
        }
    }

    #[test]
    fn forgetting_a_gallery_leaves_nothing_behind() {
        let (store, _dir) = store();
        store.merge_pages(7, &[page(0, "고마워")], true).unwrap();
        assert!(!store.search("고마워", 5).unwrap().is_empty());

        assert!(store.forget(7).unwrap());
        assert_eq!(store.text(7).unwrap(), None);
        assert!(store.job(7).unwrap().is_none());
        assert!(store.search("고마워", 5).unwrap().is_empty());
        // Forgetting what is not there is not an error.
        assert!(!store.forget(7).unwrap());
    }

    #[test]
    fn only_what_reading_produced_is_offered_for_deletion() {
        let (store, _dir) = store();
        sweep(&store, 1, &[page(0, "배경")]).unwrap();
        store.merge_pages(2, &[page(0, "읽은 것")], true).unwrap();
        store.merge_pages(3, &[page(0, "읽은 것")], true).unwrap();

        let all = store.stored(false, 10).unwrap();
        assert_eq!(all.len(), 3);
        let read = store.stored(true, 10).unwrap();
        assert_eq!(read.iter().map(|s| s.id).collect::<Vec<_>>(), [3, 2]);
        assert!(read[0].bytes > 0);

        assert_eq!(store.forget_read().unwrap(), 2);
        assert_eq!(store.stored(false, 10).unwrap().len(), 1);
        assert_eq!(store.stored(false, 10).unwrap()[0].id, 1);
    }

    use super::*;

    fn store() -> (DialogueStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (DialogueStore::open(dir.path().join("d.redb")).unwrap(), dir)
    }

    /// Overwrites the job record of `id` with text that is not a record.
    fn break_job(store: &DialogueStore, id: i32) {
        let tx = store.db.begin_write().unwrap();
        tx.open_table(JOBS).unwrap().insert(id, "{not a record").unwrap();
        tx.commit().unwrap();
    }

    /// Finishes `id` as the sweep would, queueing it first if nothing has:
    /// the sweep only reads queued works, and drops a result whose job is
    /// gone. A job is always there, so the result is always stored.
    fn sweep(store: &DialogueStore, id: i32, pages: &[PageText]) -> Result<(), DialogueError> {
        if store.job(id)?.is_none() {
            store.enqueue(&[id], Priority::Background)?;
        }
        assert_eq!(store.complete(id, pages)?, Recorded::Stored, "{id}");
        Ok(())
    }

    /// As `sweep`, for a work the sweep could not read.
    fn sweep_failed(store: &DialogueStore, id: i32, error: &str) -> Result<(), DialogueError> {
        if store.job(id)?.is_none() {
            store.enqueue(&[id], Priority::Background)?;
        }
        assert_eq!(store.fail(id, error)?, Recorded::Stored, "{id}");
        Ok(())
    }

    fn queued(store: &DialogueStore) -> Vec<i32> {
        let tx = store.db.begin_read().unwrap();
        let queue = tx.open_table(QUEUE).unwrap();
        queue.iter().unwrap().map(|row| row.unwrap().0.value().2).collect()
    }

    /// One work's damaged record is that work's problem. Refusing to record
    /// its result left it at the head of the queue, so the sweep took it up
    /// again for good.
    #[test]
    fn a_gallery_whose_record_is_unreadable_can_still_be_finished() {
        let (store, _dir) = store();
        store.enqueue(&[7, 8], Priority::Background).unwrap();
        break_job(&store, 7);

        assert_eq!(store.fail(7, "no page could be recognised").unwrap(), Recorded::Stored);

        assert_eq!(store.job(7).unwrap().unwrap().status, Status::Failed);
        assert_eq!(queued(&store), [8], "the damaged record's queue key stays");

        break_job(&store, 8);
        assert_eq!(store.complete(8, &[page(0, "다 읽었다")]).unwrap(), Recorded::Stored);
        assert_eq!(store.job(8).unwrap().unwrap().status, Status::Done);
        assert!(queued(&store).is_empty());
    }

    /// A refill lists hundreds of works at once, so one damaged record must
    /// not refuse the whole batch.
    #[test]
    fn queueing_replaces_an_unreadable_record() {
        let (store, _dir) = store();
        store.enqueue(&[7], Priority::Background).unwrap();
        break_job(&store, 7);

        let added = store.enqueue(&[7, 8], Priority::Hunt).unwrap();

        assert_eq!(added, 2);
        assert_eq!(store.job(7).unwrap().unwrap().status, Status::Pending);
        let mut ids = queued(&store);
        ids.sort_unstable();
        assert_eq!(ids, [7, 8], "one key per work, none left over");
    }

    /// A page read into a work whose record is damaged is kept, and the
    /// record is written again around it.
    #[test]
    fn a_read_page_is_kept_beside_an_unreadable_record() {
        let (store, _dir) = store();
        store.enqueue(&[7], Priority::Background).unwrap();
        break_job(&store, 7);

        assert_eq!(store.merge_pages(7, &[page(2, "읽은 쪽")], true).unwrap(), 1);

        assert_eq!(store.text(7).unwrap().unwrap()[0].page, 2);
        assert!(queued(&store).is_empty());
    }

    fn shared_ids(store: &DialogueStore) -> Vec<i32> {
        let shards = store.export_shards(1000, true).unwrap();
        shards.iter().flat_map(|s| s.entries.iter().map(|e| e.gallery_id)).collect()
    }

    /// A work the reader read, whose job record was then damaged.
    fn read_then_broken() -> (DialogueStore, tempfile::TempDir) {
        let (store, dir) = store();
        store.merge_pages(7, &[page(0, "처음 읽은 쪽")], true).unwrap();
        break_job(&store, 7);
        (store, dir)
    }

    /// Nothing proves the text was not read, so the work is kept out of the
    /// share export, and "delete what I read" takes it.
    fn assert_kept_as_read(store: &DialogueStore) {
        let job = store.job(7).unwrap().unwrap();
        assert!(job.from_reading, "{job:?}");
        assert!(shared_ids(store).is_empty(), "a read work would be shared");
        assert_eq!(store.forget_read().unwrap(), 1);
        assert!(store.text(7).unwrap().is_none(), "the read text is still kept");
    }

    #[test]
    fn a_page_read_into_a_work_whose_record_is_unreadable_stays_the_reader_s() {
        let (store, _dir) = read_then_broken();
        assert_eq!(store.merge_pages(7, &[page(1, "다음 쪽")], true).unwrap(), 1);
        assert_kept_as_read(&store);
    }

    #[test]
    fn queueing_over_an_unreadable_record_keeps_its_text_the_reader_s() {
        let (store, _dir) = read_then_broken();
        store.enqueue(&[7], Priority::Background).unwrap();
        assert!(
            store.export_shards(1000, false).unwrap().is_empty(),
            "text of unknown source was shared as this machine's"
        );
        assert_kept_as_read(&store);
    }

    #[test]
    fn requeueing_over_an_unreadable_record_keeps_its_text_the_reader_s() {
        let (store, _dir) = read_then_broken();
        store.enqueue_with(&[7], Priority::Background, true).unwrap();
        assert_kept_as_read(&store);
    }

    #[test]
    fn a_failure_over_an_unreadable_record_keeps_its_text_the_reader_s() {
        let (store, _dir) = read_then_broken();
        assert_eq!(store.fail(7, "no page could be recognised").unwrap(), Recorded::Stored);
        assert_kept_as_read(&store);
    }

    /// The sweep reading every page again does not prove the reader never
    /// opened the work.
    #[test]
    fn a_sweep_finishing_over_an_unreadable_record_keeps_it_the_reader_s() {
        let (store, _dir) = read_then_broken();
        assert_eq!(store.complete(7, &[page(0, "다시 색인")]).unwrap(), Recorded::Stored);
        assert_kept_as_read(&store);
    }

    /// An import skips a work that already has text, so the damaged record
    /// stays; the export leaves it out rather than guess, and deleting still
    /// works.
    #[test]
    fn an_import_over_an_unreadable_record_leaves_it_to_be_deleted_as_read() {
        let (store, _dir) = read_then_broken();
        let shard = Shard {
            first_id: 0,
            last_id: 999,
            entries: vec![ShardEntry { gallery_id: 7, pages: vec![page(0, "가져온 줄")] }],
        };
        assert_eq!(store.import_shard(shard).unwrap().added, 0);
        assert!(shared_ids(&store).is_empty(), "a damaged record was shared");
        assert_eq!(store.forget_read().unwrap(), 1);
        assert!(store.text(7).unwrap().is_none());
    }

    #[test]
    fn an_unreadable_record_left_alone_is_never_shared_and_is_deleted_as_read() {
        let (store, _dir) = read_then_broken();
        assert!(shared_ids(&store).is_empty(), "a damaged record was shared");
        assert_eq!(store.forget_read().unwrap(), 1);
        assert!(store.text(7).unwrap().is_none());
        assert!(store.job(7).unwrap().is_none());
    }

    #[test]
    fn one_work_with_an_unreadable_record_can_be_deleted() {
        let (store, _dir) = read_then_broken();
        assert!(store.forget(7).unwrap());
        assert!(store.text(7).unwrap().is_none());
    }

    /// A read work queued again keeps the text reading kept while it waits,
    /// so it stays the reader's.
    #[test]
    fn requeueing_a_read_work_keeps_it_the_reader_s() {
        let (store, _dir) = store();
        store.merge_pages(7, &[page(0, "읽은 쪽")], true).unwrap();
        store.enqueue_with(&[7], Priority::Background, true).unwrap();
        sweep(&store, 7, &[page(0, "다시 색인")]).unwrap();
        assert_kept_as_read(&store);
    }

    /// A damaged record with no text beside it may still have held a priority
    /// the reader gave it (a hunt, a work queued from history), and that is
    /// provenance as much as reading is.
    #[test]
    fn a_sweep_finishing_over_an_unreadable_record_with_no_text_keeps_it_the_reader_s() {
        for priority in [Priority::Background, Priority::Hunt, Priority::Imported] {
            let (store, _dir) = store();
            store.enqueue(&[7], priority).unwrap();
            break_job(&store, 7);
            assert_eq!(store.complete(7, &[page(0, "배경 색인")]).unwrap(), Recorded::Stored);
            assert!(store.job(7).unwrap().unwrap().from_reading, "{priority:?}");
            assert!(shared_ids(&store).is_empty(), "{priority:?} would be shared");
        }
    }

    #[test]
    fn queueing_over_an_unreadable_record_with_no_text_keeps_it_the_reader_s() {
        for force in [false, true] {
            let (store, _dir) = store();
            store.enqueue(&[7], Priority::Hunt).unwrap();
            break_job(&store, 7);
            store.enqueue_with(&[7], Priority::Background, force).unwrap();
            assert_eq!(store.complete(7, &[page(0, "배경 색인")]).unwrap(), Recorded::Stored);
            assert!(store.job(7).unwrap().unwrap().from_reading, "force={force}");
            assert!(shared_ids(&store).is_empty(), "force={force}");
        }
    }

    #[test]
    fn an_import_over_an_unreadable_record_with_no_text_keeps_it_the_reader_s() {
        let (store, _dir) = store();
        store.enqueue(&[7], Priority::Hunt).unwrap();
        break_job(&store, 7);
        store.import_works(vec![(7, vec![page(0, "가져온 줄")])], "corpus", 10, |_| {}).unwrap();
        assert!(store.job(7).unwrap().unwrap().from_reading);
        let published = store.export_shards_with(1000, true, true).unwrap();
        assert!(published.is_empty(), "a hunted work went into the published corpus");
    }

    /// An import over a work the reader already marked, before it has any
    /// text, keeps it the reader's at its own priority.
    #[test]
    fn an_import_over_a_read_record_with_no_text_keeps_it_the_reader_s() {
        for priority in [Priority::Background, Priority::Hunt] {
            let (store, _dir) = store();
            store.enqueue(&[7], priority).unwrap();
            let mut job = store.job(7).unwrap().unwrap();
            job.from_reading = true;
            let tx = store.db.begin_write().unwrap();
            tx.open_table(JOBS)
                .unwrap()
                .insert(7, serde_json::to_string(&job).unwrap().as_str())
                .unwrap();
            tx.commit().unwrap();

            store
                .import_works(vec![(7, vec![page(0, "가져온 줄")])], "corpus", 10, |_| {})
                .unwrap();
            let job = store.job(7).unwrap().unwrap();
            assert!(job.from_reading, "{priority:?}");
            assert_eq!(job.priority, priority);
            let published = store.export_shards_with(1000, true, true).unwrap();
            assert!(published.is_empty(), "{priority:?} went into the published corpus");
            let listed: Vec<i32> = store.stored(true, 10).unwrap().iter().map(|s| s.id).collect();
            assert_eq!(listed, [7], "{priority:?}");
        }
    }

    /// "Delete all of it" may take a work the sweep is reading at that
    /// moment. Its result must not bring the work back as the sweep's own.
    #[test]
    fn a_result_for_a_work_deleted_while_it_was_read_is_dropped() {
        let (store, _dir) = store();
        store.merge_pages(7, &[page(0, "읽은 쪽")], true).unwrap();
        store.merge_pages(8, &[page(0, "읽은 쪽")], true).unwrap();
        store.enqueue_with(&[7, 8], Priority::Hunt, true).unwrap();
        assert_eq!(store.forget_read().unwrap(), 2);

        assert_eq!(store.complete(7, &[page(0, "다시 색인")]).unwrap(), Recorded::Dropped);
        assert_eq!(store.fail(8, "no page could be recognised").unwrap(), Recorded::Dropped);

        for id in [7, 8] {
            assert!(store.text(id).unwrap().is_none(), "{id} came back");
            assert!(store.job(id).unwrap().is_none(), "{id} came back");
        }
        assert!(store.export_shards(1000, false).unwrap().is_empty());
        assert!(queued(&store).is_empty());
    }

    /// The sweep counts what it stored, so it has to be told when a result
    /// was dropped rather than stored.
    #[test]
    fn a_result_for_a_deleted_work_says_it_was_dropped() {
        let (store, _dir) = store();
        store.enqueue(&[7, 8], Priority::Background).unwrap();
        store.forget(7).unwrap();

        assert_eq!(store.complete(7, &[page(0, "다시 색인")]).unwrap(), Recorded::Dropped);
        assert_eq!(store.fail(7, "no page could be recognised").unwrap(), Recorded::Dropped);
        assert_eq!(store.complete(8, &[page(0, "배경 색인")]).unwrap(), Recorded::Stored);
    }

    /// A hunt or a work queued from history names a work the reader chose,
    /// even when the sweep had already finished it and nothing new is read.
    /// It used to be skipped as done and stayed in the background-only share.
    #[test]
    fn a_work_hunted_after_the_sweep_finished_it_leaves_the_background_only_share() {
        let (store, _dir) = store();
        let lines = [(1, "첫 작품의 대사"), (2, "둘째 작품의 대사"), (3, "셋째 작품의 대사")];
        for (id, line) in lines {
            sweep(&store, id, &pages(&[&[line]])).unwrap();
        }

        assert_eq!(store.enqueue(&[1], Priority::Hunt).unwrap(), 0, "a done work was queued");
        assert_eq!(store.enqueue(&[2], Priority::Imported).unwrap(), 0, "a done work was queued");
        assert_eq!(store.enqueue(&[3], Priority::Background).unwrap(), 0);

        let ids_of = |background_only| -> Vec<i32> {
            store
                .export_shards(1_000, background_only)
                .unwrap()
                .iter()
                .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
                .collect()
        };
        assert_eq!(ids_of(true), [3], "a chosen work stayed in the background-only share");
        assert_eq!(ids_of(false), [1, 2, 3]);
        assert!(queued(&store).is_empty(), "queued again: {:?}", queued(&store));
        let job = store.job(1).unwrap().unwrap();
        assert_eq!((job.status, job.priority), (Status::Done, Priority::Hunt));
        let job = store.job(2).unwrap().unwrap();
        assert_eq!((job.status, job.priority), (Status::Done, Priority::Imported));
        for (id, line) in lines {
            let found = store.search(line, 10).unwrap();
            assert!(found.iter().any(|h| h.gallery_id == id), "{id} is no longer searchable");
        }
    }

    /// The list offers what "Delete all of it" removes, so it has to show
    /// the same works: one queued again, and one whose record is damaged.
    #[test]
    fn the_read_list_shows_every_work_the_delete_would_remove() {
        let (store, _dir) = read_then_broken();
        store.merge_pages(8, &[page(0, "읽은 쪽")], true).unwrap();
        store.enqueue_with(&[8], Priority::Background, true).unwrap();
        sweep(&store, 9, &[page(0, "배경")]).unwrap();

        let mut listed: Vec<i32> = store.stored(true, 10).unwrap().iter().map(|s| s.id).collect();
        listed.sort_unstable();
        assert_eq!(listed, [7, 8]);
        assert!(store.stored(true, 10).unwrap().iter().all(|s| s.bytes > 0));
        assert_eq!(store.forget_read().unwrap(), listed.len());
        assert!(store.stored(true, 10).unwrap().is_empty());
    }

    /// Writes text for `id` with no job record beside it.
    fn orphan_text(store: &DialogueStore, id: i32) {
        let encoded = Encoded::from_pages(&[page(0, "기록 없는 줄")]);
        let tx = store.db.begin_write().unwrap();
        tx.open_table(TEXT).unwrap().insert(id, encoded.text.as_slice()).unwrap();
        tx.open_table(CODES).unwrap().insert(id, encoded.codes.as_slice()).unwrap();
        tx.commit().unwrap();
    }

    /// A work whose provenance cannot be read is left out of every export,
    /// and the rest is still exported.
    #[test]
    fn a_work_of_unknown_provenance_is_left_out_of_the_export() {
        let (store, _dir) = read_then_broken();
        orphan_text(&store, 8);
        sweep(&store, 9, &[page(0, "배경")]).unwrap();
        for background_only in [true, false] {
            let ids: Vec<i32> = store
                .export_shards(1000, background_only)
                .unwrap()
                .iter()
                .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
                .collect();
            assert_eq!(ids, [9], "background_only={background_only}");
        }

        // Text with no record may be the reader's, so a write over it keeps
        // it out of the background-only share.
        orphan_text(&store, 10);
        store.enqueue(&[8], Priority::Background).unwrap();
        assert_eq!(store.merge_pages(10, &[page(1, "다음 쪽")], false).unwrap(), 1);
        for id in [8, 10] {
            let job = store.job(id).unwrap().unwrap();
            assert!(job.from_reading, "{id}");
            assert_eq!(job.source.as_deref(), Some(UNKNOWN_SOURCE), "{id}");
        }
        assert_eq!(shared_ids(&store), [9]);
        let full: Vec<i32> = store
            .export_shards(1000, false)
            .unwrap()
            .iter()
            .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
            .collect();
        assert_eq!(full, [9], "the full share passed on text of unknown origin");
    }

    /// A retry or a second pass is the sweep's doing, not the reader's
    /// change of mind: a work they hunted or queued from history stays
    /// theirs.
    #[test]
    fn a_reader_priority_survives_a_retry_at_a_lower_priority() {
        for priority in [Priority::Hunt, Priority::Imported] {
            let (store, _dir) = store();
            store.enqueue(&[7], priority).unwrap();
            assert_eq!(store.fail(7, "the network went away").unwrap(), Recorded::Stored);
            assert_eq!(store.enqueue(&[7], Priority::Background).unwrap(), 1, "{priority:?}");
            assert_eq!(store.job(7).unwrap().unwrap().priority, priority);
            assert_eq!(queued(&store), [7], "{priority:?}: one key per work");

            assert_eq!(store.complete(7, &[page(0, "배경 색인")]).unwrap(), Recorded::Stored);
            assert_eq!(store.job(7).unwrap().unwrap().priority, priority);
            assert!(shared_ids(&store).is_empty(), "{priority:?} would be shared");
        }
    }

    #[test]
    fn a_reader_priority_survives_a_forced_requeue_at_a_lower_priority() {
        for priority in [Priority::Hunt, Priority::Imported] {
            let (store, _dir) = store();
            store.enqueue(&[7], priority).unwrap();
            store
                .import_works(vec![(7, vec![page(0, "가져온 줄")])], "corpus", 10, |_| {})
                .unwrap();
            store.enqueue(&[8], priority).unwrap();
            assert_eq!(store.complete(8, &[page(0, "찾은 줄")]).unwrap(), Recorded::Stored);

            store.enqueue_with(&[7, 8], Priority::Background, true).unwrap();
            for id in [7, 8] {
                assert_eq!(store.job(id).unwrap().unwrap().priority, priority, "{id}");
            }
            assert_eq!(store.complete(7, &[page(0, "다시 색인")]).unwrap(), Recorded::Stored);
            assert_eq!(store.complete(8, &[page(0, "다시 색인")]).unwrap(), Recorded::Stored);
            for id in [7, 8] {
                assert_eq!(store.job(id).unwrap().unwrap().priority, priority, "{id}");
            }
            assert!(shared_ids(&store).is_empty(), "{priority:?} would be shared");
        }
    }

    /// The text stays while a work waits or after it failed, so its size
    /// does too; "Kept from reading" lists these works.
    #[test]
    fn a_requeue_or_a_failure_keeps_the_size_of_the_text_it_leaves() {
        let (store, _dir) = store();
        store.merge_pages(7, &[page(0, "읽은 쪽"), page(1, "둘째 쪽")], true).unwrap();
        let size = |store: &DialogueStore| {
            let job = store.job(7).unwrap().unwrap();
            (job.pages, job.lines)
        };
        assert_eq!(size(&store), (2, 2));

        store.enqueue_with(&[7], Priority::Background, true).unwrap();
        assert_eq!(size(&store), (2, 2), "while it waits");
        assert_eq!(store.stored(true, 10).unwrap()[0].pages, 2);

        assert_eq!(store.fail(7, "no page could be recognised").unwrap(), Recorded::Stored);
        assert_eq!(size(&store), (2, 2), "after a failure");
        assert!(store.job(7).unwrap().unwrap().from_reading, "a failure cleared the read mark");
        assert!(shared_ids(&store).is_empty(), "a failed read work would be shared");
    }

    /// Imported text stays imported while it waits to be recognised again,
    /// and after a failed attempt left it in place.
    #[test]
    fn imported_text_queued_again_is_never_exported_as_this_machine_s() {
        let (store, _dir) = store();
        store.import_works(vec![(2, pages(&[&["남의 코퍼스"]]))], "artifact", 10, |_| {}).unwrap();
        store.enqueue_with(&[2], Priority::Background, true).unwrap();
        assert_eq!(store.job(2).unwrap().unwrap().source.as_deref(), Some("artifact"));
        assert!(store.export_shards(1000, false).unwrap().is_empty(), "while it waits");

        sweep_failed(&store, 2, "no page could be recognised").unwrap();
        assert_eq!(store.job(2).unwrap().unwrap().source.as_deref(), Some("artifact"));
        assert!(store.export_shards(1000, false).unwrap().is_empty(), "after a failure");

        store.enqueue_with(&[2], Priority::Background, true).unwrap();
        sweep(&store, 2, &pages(&[&["여기서 읽은 것"]])).unwrap();
        assert_eq!(store.job(2).unwrap().unwrap().source, None, "the text is this machine's now");
    }

    /// Overwrites the job record of `id` with JSON that names a source but is
    /// not a record.
    fn damage_job_keeping_its_source(store: &DialogueStore, id: i32, source: &str) {
        let raw = format!(r#"{{"status":"done","priority":7,"source":"{source}"}}"#);
        let tx = store.db.begin_write().unwrap();
        tx.open_table(JOBS).unwrap().insert(id, raw.as_str()).unwrap();
        tx.commit().unwrap();
    }

    /// An imported work whose record was damaged: every write that keeps its
    /// text keeps the source the record still names, and where none can be
    /// read the text is not this machine's to pass on either.
    #[test]
    fn a_write_over_a_damaged_imported_record_never_shares_its_text() {
        type Write = fn(&DialogueStore);
        let writes: [(&str, Write); 4] = [
            ("enqueue", |store| {
                store.enqueue(&[7], Priority::Background).unwrap();
            }),
            ("forced enqueue", |store| {
                store.enqueue_with(&[7], Priority::Background, true).unwrap();
            }),
            ("fail", |store| {
                assert_eq!(store.fail(7, "no page could be recognised").unwrap(), Recorded::Stored);
            }),
            ("merge_pages", |store| {
                store.merge_pages(7, &[page(1, "읽은 쪽")], true).unwrap();
            }),
        ];
        for (name, write) in writes {
            for salvageable in [true, false] {
                let (store, _dir) = store();
                store
                    .import_works(vec![(7, pages(&[&["남의 코퍼스"]]))], "corpus", 10, |_| {})
                    .unwrap();
                if salvageable {
                    damage_job_keeping_its_source(&store, 7, "corpus");
                } else {
                    break_job(&store, 7);
                }
                write(&store);

                let job = store.job(7).unwrap().unwrap();
                let want = if salvageable { "corpus" } else { UNKNOWN_SOURCE };
                assert_eq!(job.source.as_deref(), Some(want), "{name}, salvageable={salvageable}");
                assert!(job.from_reading, "{name}, salvageable={salvageable}");
                for background_only in [true, false] {
                    assert!(
                        store.export_shards(1000, background_only).unwrap().is_empty(),
                        "{name}, salvageable={salvageable}, background_only={background_only}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_a_record_that_will_not_parse_is_one_record_s_fault() {
        assert!(DialogueError::Corrupt("bad json".into()).is_corrupt_record());
        assert!(!DialogueError::Database("previous I/O error".into()).is_corrupt_record());
    }

    fn pages(texts: &[&[&str]]) -> Vec<PageText> {
        texts
            .iter()
            .enumerate()
            .map(|(i, lines)| PageText {
                page: i as u16,
                lines: lines.iter().map(|s| s.to_string()).collect(),
            })
            .collect()
    }

    #[test]
    fn queue_serves_higher_priority_first_then_oldest() {
        let (store, _d) = store();
        store.enqueue(&[10, 11], Priority::Background).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.enqueue(&[20], Priority::Hunt).unwrap();
        store.enqueue(&[30], Priority::Imported).unwrap();

        assert_eq!(store.next_pending().unwrap(), Some(30));
        sweep_failed(&store, 30, "x").unwrap();
        assert_eq!(store.next_pending().unwrap(), Some(20));
        sweep(&store, 20, &pages(&[&["a"]])).unwrap();
        assert_eq!(store.next_pending().unwrap(), Some(10));
        sweep(&store, 10, &pages(&[&["a"]])).unwrap();
        assert_eq!(store.next_pending().unwrap(), Some(11));
        sweep(&store, 11, &pages(&[&["a"]])).unwrap();
        assert_eq!(store.next_pending().unwrap(), None);
    }

    #[test]
    fn enqueue_promotes_but_never_demotes_and_skips_done() {
        let (store, _d) = store();
        store.enqueue(&[1], Priority::Hunt).unwrap();
        assert_eq!(store.enqueue(&[1], Priority::Background).unwrap(), 0);
        assert_eq!(store.job(1).unwrap().unwrap().priority, Priority::Hunt);

        assert_eq!(store.enqueue(&[1], Priority::Imported).unwrap(), 1);
        assert_eq!(store.job(1).unwrap().unwrap().priority, Priority::Imported);

        sweep(&store, 1, &pages(&[&["a"]])).unwrap();
        assert_eq!(store.enqueue(&[1], Priority::Imported).unwrap(), 0, "done stays done");
        assert_eq!(store.next_pending().unwrap(), None);
    }

    #[test]
    fn forcing_requeues_a_done_gallery_but_keeps_its_text() {
        let (store, _d) = store();
        store.enqueue(&[9], Priority::Background).unwrap();
        sweep(&store, 9, &pages(&[&["원래 텍스트"]])).unwrap();

        assert_eq!(store.enqueue(&[9], Priority::Hunt).unwrap(), 0);
        assert_eq!(store.enqueue_with(&[9], Priority::Hunt, true).unwrap(), 1);
        assert_eq!(store.next_pending().unwrap(), Some(9));
        assert_eq!(store.text(9).unwrap().unwrap()[0].lines, vec!["원래 텍스트"]);

        sweep(&store, 9, &pages(&[&["다시 읽은 텍스트"]])).unwrap();
        assert_eq!(store.text(9).unwrap().unwrap()[0].lines, vec!["다시 읽은 텍스트"]);
    }

    #[test]
    fn locally_indexed_excludes_imported_text() {
        let (store, _d) = store();
        store.enqueue(&[1], Priority::Background).unwrap();
        sweep(&store, 1, &pages(&[&["mine"]])).unwrap();
        store.import_works(vec![(2, pages(&[&["theirs"]]))], "artifact", 10, |_| {}).unwrap();
        assert_eq!(store.locally_indexed_ids().unwrap(), [1].into_iter().collect());
        assert_eq!(store.done_ids().unwrap().len(), 2);
    }

    #[test]
    fn a_failed_job_can_be_requeued() {
        let (store, _d) = store();
        store.enqueue(&[5], Priority::Background).unwrap();
        sweep_failed(&store, 5, "network").unwrap();
        assert_eq!(store.job(5).unwrap().unwrap().status, Status::Failed);
        assert_eq!(store.enqueue(&[5], Priority::Background).unwrap(), 1);
        assert_eq!(store.next_pending().unwrap(), Some(5));
    }

    #[test]
    fn text_round_trips_through_compression() {
        let (store, _d) = store();
        let p = pages(&[&["그럼", "자전거라도"], &["낫겠어요"]]);
        store.enqueue(&[7], Priority::Background).unwrap();
        sweep(&store, 7, &p).unwrap();
        assert_eq!(store.text(7).unwrap().unwrap(), p);
        let job = store.job(7).unwrap().unwrap();
        assert_eq!((job.pages, job.lines), (2, 3));
    }

    #[test]
    fn search_finds_exact_and_fuzzy_hits_and_ranks_exact_first() {
        let (store, _d) = store();
        store.enqueue(&[1, 2, 3], Priority::Background).unwrap();
        sweep(&store, 1, &pages(&[&["주말엔 집에서", "푹 쉬어요"]])).unwrap();
        sweep(&store, 2, &pages(&[&["그럼", "자전거라도", "빌리눈 게", "낫겠어요"]])).unwrap();
        sweep(&store, 3, &pages(&[&["정말로?"], &["그럼 자전거라도", "빌리는 게 낫겠어요."]]))
            .unwrap();

        let hits = store.search("자전거라도 빌리는 게 낫겠어요", 10).unwrap();
        assert_eq!(hits.iter().map(|h| h.gallery_id).collect::<Vec<_>>(), vec![3, 2]);
        assert!(hits[0].exact);
        assert_eq!(hits[0].page, 1);
        assert!(!hits[1].exact);
        assert!(hits[0].snippet.iter().any(|l| l.contains("자전거")));
    }

    #[test]
    fn copies_of_the_same_upload_collapse_into_one_result() {
        let (store, _d) = store();
        // hitomi carries the same work under several ids; every copy matches.
        store.enqueue(&[100, 101, 200], Priority::Background).unwrap();
        for id in [100, 101] {
            sweep(&store, id, &pages(&[&["자전거라도", "빌리는 게 낫겠어요"]])).unwrap();
        }
        sweep(&store, 200, &pages(&[&["다른 작품", "자전거라도 빌리는 게 낫겠어요"]])).unwrap();

        let hits = store.search("자전거라도 빌리는 게", 10).unwrap();
        assert_eq!(hits.len(), 2, "two distinct works, not three rows");
        let collapsed = hits.iter().find(|h| h.gallery_id == 101).unwrap();
        assert_eq!(collapsed.also, vec![100], "the older copy is listed, not dropped");
    }

    fn ids_of(found: &Found) -> Vec<i32> {
        found.hits.iter().map(|h| h.gallery_id).collect()
    }

    fn greeted(store: &DialogueStore, ids: &[i32]) {
        // Distinct around the phrase, or they would fold together as copies.
        for &id in ids {
            sweep(store, id, &[page(0, &format!("반갑습니다 {id}번 고객님"))]).unwrap();
        }
    }

    #[test]
    fn lowest_number_first_lists_hits_by_gallery_number() {
        let (store, _d) = store();
        greeted(&store, &[40, 7, 25, 3, 18]);
        let best = store.search_page("반갑습니다", 0, 10, Among::default(), HitOrder::BestMatch);
        let lowest =
            store.search_page("반갑습니다", 0, 10, Among::default(), HitOrder::LowestIdFirst);
        assert_eq!(ids_of(&lowest.unwrap()), vec![3, 7, 18, 25, 40]);
        assert_ne!(ids_of(&best.unwrap()), vec![3, 7, 18, 25, 40], "the default is not this");
    }

    #[test]
    fn lowest_number_first_pages_through_one_order() {
        let (store, _d) = store();
        greeted(&store, &[9, 2, 7, 4, 1, 8, 5]);
        let mut seen = Vec::new();
        for offset in [0, 3, 6] {
            let found = store
                .search_page("반갑습니다", offset, 3, Among::default(), HitOrder::LowestIdFirst)
                .unwrap();
            assert_eq!(found.total, 7);
            seen.extend(ids_of(&found));
        }
        assert_eq!(seen, vec![1, 2, 4, 5, 7, 8, 9]);
    }

    #[test]
    fn lowest_number_first_keeps_exact_matches_ahead_of_near_ones() {
        let (store, _d) = store();
        sweep(&store, 30, &pages(&[&["정말로?"], &["그럼 자전거라도", "빌리는 게 낫겠어요."]]))
            .unwrap();
        sweep(&store, 10, &pages(&[&["자전거라도 빌리는 게 낫겠어요", "빨리"]])).unwrap();
        sweep(&store, 2, &pages(&[&["그럼", "자전거라도", "빌리눈 게", "낫겠어요"]])).unwrap();
        // On another page, so it is not folded into 2 as a copy of it.
        sweep(&store, 20, &pages(&[&["표지"], &["자전거라도", "빌리눈 게", "낫겠어요"]])).unwrap();

        let found = store
            .search_page(
                "자전거라도 빌리는 게 낫겠어요",
                0,
                10,
                Among::default(),
                HitOrder::LowestIdFirst,
            )
            .unwrap();
        let exact: Vec<bool> = found.hits.iter().map(|h| h.exact).collect();
        assert_eq!(ids_of(&found), vec![10, 30, 2, 20]);
        assert_eq!(exact, vec![true, true, false, false]);
    }

    #[test]
    fn lowest_number_first_shows_a_group_of_copies_by_its_smallest_number() {
        let (store, _d) = store();
        for id in [101, 100, 102] {
            sweep(&store, id, &pages(&[&["자전거라도", "빌리는 게 낫겠어요"]])).unwrap();
        }
        let found = store
            .search_page("자전거라도 빌리는 게", 0, 10, Among::default(), HitOrder::LowestIdFirst)
            .unwrap();
        assert_eq!(ids_of(&found), vec![100]);
        assert_eq!(found.hits[0].also, vec![101, 102]);
    }

    #[test]
    fn an_answer_held_in_one_order_is_not_handed_out_for_the_other() {
        let (store, _d) = store();
        greeted(&store, &[1, 2, 3]);
        let best =
            store.search_page("반갑습니다", 0, 10, Among::default(), HitOrder::BestMatch).unwrap();
        let lowest = store
            .search_page("반갑습니다", 0, 10, Among::default(), HitOrder::LowestIdFirst)
            .unwrap();
        assert_eq!(ids_of(&best), vec![3, 2, 1]);
        assert_eq!(ids_of(&lowest), vec![1, 2, 3]);
        let again =
            store.search_page("반갑습니다", 0, 10, Among::default(), HitOrder::BestMatch).unwrap();
        assert_eq!(ids_of(&again), vec![3, 2, 1]);
    }

    #[test]
    fn copies_collapse_through_ocr_noise_in_punctuation() {
        let (store, _d) = store();
        store.enqueue(&[300, 301], Priority::Background).unwrap();
        sweep(&store, 300, &pages(&[&["데리러 왔니 …?", "자전거라도 빌릴까요~?"]])).unwrap();
        sweep(&store, 301, &pages(&[&["데리러 왔니 ?", "자전거라도 빌릴까요~?"]])).unwrap();

        let hits = store.search("자전거라도 빌릴까요", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].also, vec![300]);
    }

    /// A second ask for the same thing is answered from what was kept.
    #[test]
    fn the_same_question_is_not_asked_of_the_disk_twice() {
        let dir = tempfile::tempdir().unwrap();
        let store = DialogueStore::open(dir.path().join("d.redb")).unwrap();
        sweep(&store, 1, &[page(0, "자전거라도 빌리는 게 낫겠어요")]).unwrap();

        let first = store.search("자전거", 5).unwrap();
        assert_eq!(first.len(), 1);
        let again = store.search("자전거", 5).unwrap();
        assert_eq!(again.len(), first.len());
        assert_eq!(again[0].gallery_id, first[0].gallery_id);
        assert_eq!(again[0].snippet, first[0].snippet);
        // Kept by the phrase, not by the page size: a second page of the same
        // question is answered without touching the disk again.
        assert!(
            store
                .remembered("자전거", Among::default().key(), HitOrder::BestMatch, 0, 10)
                .is_some()
        );
        assert!(
            store
                .remembered("킥보드", Among::default().key(), HitOrder::BestMatch, 0, 10)
                .is_none()
        );
    }

    /// A shard taken in once is not fetched again.
    #[test]
    fn what_has_been_taken_in_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        {
            let store = DialogueStore::open(&path).unwrap();
            assert!(store.taken_shards().unwrap().is_empty());
            store.note_shard("dialogue-0-99999-0dfcae8415594e82.tsd").unwrap();
            store.note_shard("dialogue-0-99999-0dfcae8415594e82.tsd").unwrap();
            store.note_shard("dialogue-100000-199999-c8d05fd500443748.tsd").unwrap();
        }
        let store = DialogueStore::open(&path).unwrap();
        let taken = store.taken_shards().unwrap();
        assert_eq!(taken.len(), 2, "the same shard twice is one shard");
        assert!(taken.contains("dialogue-0-99999-0dfcae8415594e82.tsd"));
    }

    /// The count is of everything that matched, not of the page handed back.
    #[test]
    fn a_page_says_how_many_there_were_in_all() {
        let (store, _d) = store();
        // Distinct around the phrase, or they would fold together as copies
        // of one another - which is what a wall of re-uploads deserves, and
        // not what is being counted here.
        for id in 1..=7 {
            sweep(&store, id, &[page(0, &format!("반갑습니다 {id}번 고객님"))]).unwrap();
        }
        let first =
            store.search_page("반갑습니다", 0, 3, Among::default(), HitOrder::BestMatch).unwrap();
        assert_eq!(first.total, 7, "seven works said it");
        assert_eq!(first.reachable, 7, "and all seven can be paged to");
        assert_eq!(first.hits.len(), 3);

        let second =
            store.search_page("반갑습니다", 3, 3, Among::default(), HitOrder::BestMatch).unwrap();
        assert_eq!(second.total, 7);
        assert_eq!(second.hits.len(), 3);
        let seen: std::collections::HashSet<i32> =
            first.hits.iter().chain(second.hits.iter()).map(|h| h.gallery_id).collect();
        assert_eq!(seen.len(), 6, "the second page is not the first one again");

        assert_eq!(
            store
                .search_page("반갑습니다", 6, 3, Among::default(), HitOrder::BestMatch)
                .unwrap()
                .hits
                .len(),
            1
        );
        assert!(
            store
                .search_page("반갑습니다", 99, 3, Among::default(), HitOrder::BestMatch)
                .unwrap()
                .hits
                .is_empty()
        );
    }

    /// The tags a reader reads, and the ones they never want to see, hold for
    /// the dialogue as they do for every other list - and an answer held for
    /// one set of works is not the answer for another.
    #[test]
    fn a_search_keeps_to_the_works_it_was_asked_of() {
        let (store, _dir) = store();
        // Each says it differently: the same passage in several works is
        // folded into one hit, which is not what this is about.
        for (id, said) in
            [(1, "안녕 반장"), (2, "반장 왔어요"), (3, "어서 와 반장"), (4, "반장 미워")]
        {
            sweep(&store, id, &[page(0, said)]).unwrap();
        }
        let read: std::collections::HashSet<i32> = [1, 2, 3].into();
        let hidden: std::collections::HashSet<i32> = [2].into();
        let ids = |found: Found| {
            let mut ids: Vec<i32> = found.hits.iter().map(|h| h.gallery_id).collect();
            ids.sort_unstable();
            (ids, found.total)
        };

        let every =
            store.search_page("반장", 0, 10, Among::default(), HitOrder::BestMatch).unwrap();
        assert_eq!(ids(every), (vec![1, 2, 3, 4], 4));

        let narrowed = Among { within: Some(&read), hidden: Some(&hidden) };
        let kept = store.search_page("반장", 0, 10, narrowed, HitOrder::BestMatch).unwrap();
        assert_eq!(ids(kept), (vec![1, 3], 2));

        let only_hidden = Among { within: None, hidden: Some(&hidden) };
        let left = store.search_page("반장", 0, 10, only_hidden, HitOrder::BestMatch).unwrap();
        assert_eq!(ids(left), (vec![1, 3, 4], 3));
    }

    /// A work is one row however often it says a thing, and the row says
    /// where else it does.
    #[test]
    fn a_phrase_said_on_several_pages_names_the_others() {
        let (store, _dir) = store();
        sweep(
            &store,
            7,
            &[
                page(0, "주말엔 눈이 온다"),
                page(1, "다음에 보자"),
                page(2, "주말 밤에"),
                page(5, "주말에도 수고했어"),
            ],
        )
        .unwrap();
        let hits = store.search("주말", 10).unwrap();
        assert_eq!(hits.len(), 1, "one row for the work");
        assert_eq!(hits[0].page, 0, "the earliest page is the one shown");
        assert_eq!(hits[0].elsewhere, vec![2, 5]);
    }

    /// Storing anything makes what was kept stale, answers and keys alike.
    #[test]
    fn what_was_kept_does_not_survive_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = DialogueStore::open(dir.path().join("d.redb")).unwrap();
        sweep(&store, 1, &[page(0, "자전거라도 빌리는 게 낫겠어요")]).unwrap();
        assert_eq!(store.search("자전거", 5).unwrap().len(), 1);
        assert!(
            store
                .remembered("자전거", Among::default().key(), HitOrder::BestMatch, 0, 10)
                .is_some()
        );
        let keys = store.search_keys().unwrap();
        assert_eq!(keys.len(), 1);

        sweep(&store, 2, &[page(0, "자전거를 빌렸다")]).unwrap();
        assert!(
            store
                .remembered("자전거", Among::default().key(), HitOrder::BestMatch, 0, 10)
                .is_none(),
            "the old answer is stale"
        );
        assert_eq!(store.search_keys().unwrap().len(), 2, "the new work is searchable");
        assert_eq!(store.search("자전거", 5).unwrap().len(), 2);
    }

    #[test]
    fn search_respects_the_limit_and_empty_query() {
        let (store, _d) = store();
        store.enqueue(&[1, 2], Priority::Background).unwrap();
        sweep(&store, 1, &pages(&[&["반갑습니다"]])).unwrap();
        sweep(&store, 2, &pages(&[&["반갑습니다"]])).unwrap();
        assert_eq!(store.search("반갑습니다", 1).unwrap().len(), 1);
        assert!(store.search("", 10).unwrap().is_empty());
    }

    #[test]
    fn counts_and_done_ids() {
        let (store, _d) = store();
        store.enqueue(&[1, 2, 3], Priority::Background).unwrap();
        sweep(&store, 1, &pages(&[&["a"]])).unwrap();
        sweep_failed(&store, 2, "x").unwrap();
        let c = store.counts().unwrap();
        assert_eq!((c.pending, c.done, c.failed), (1, 1, 1));
        assert_eq!(store.done_ids().unwrap(), [1].into_iter().collect());
    }

    #[test]
    fn export_groups_by_id_range_and_import_merges_without_overwriting() {
        let (a, _da) = store();
        a.enqueue(&[5, 150_007, 150_008], Priority::Background).unwrap();
        sweep(&a, 5, &pages(&[&["첫째"]])).unwrap();
        sweep(&a, 150_007, &pages(&[&["둘째"]])).unwrap();
        sweep(&a, 150_008, &pages(&[&["셋째"]])).unwrap();

        let mut shards = a.export_shards(100_000, false).unwrap();
        assert_eq!(shards.len(), 2);
        assert_eq!((shards[0].first_id, shards[0].last_id), (0, 99_999));
        assert_eq!((shards[1].first_id, shards[1].last_id), (100_000, 199_999));
        assert_eq!(shards[1].entries.len(), 2);

        let (b, _db) = store();
        b.enqueue(&[150_007], Priority::Background).unwrap();
        sweep(&b, 150_007, &pages(&[&["내 것"]])).unwrap();
        b.enqueue(&[150_008], Priority::Hunt).unwrap();

        let summary = b.import_shard(shards.swap_remove(1)).unwrap();
        assert_eq!((summary.galleries, summary.added, summary.skipped), (2, 1, 1));
        // Local text wins; the imported one fills the gap and clears its queue entry.
        assert_eq!(b.text(150_007).unwrap().unwrap()[0].lines, vec!["내 것"]);
        assert_eq!(b.text(150_008).unwrap().unwrap()[0].lines, vec!["셋째"]);
        assert_eq!(b.next_pending().unwrap(), None);
        assert_eq!(b.job(150_008).unwrap().unwrap().source.as_deref(), Some("import"));
        assert!(b.search("셋째", 5).unwrap().iter().any(|h| h.gallery_id == 150_008));
    }

    #[test]
    fn background_only_export_keeps_personal_galleries_out() {
        let (store, _d) = store();
        store.enqueue(&[1], Priority::Background).unwrap();
        store.enqueue(&[2], Priority::Imported).unwrap();
        store.enqueue(&[3], Priority::Hunt).unwrap();
        for id in [1, 2, 3] {
            sweep(&store, id, &pages(&[&["x"]])).unwrap();
        }
        let all: usize =
            store.export_shards(1_000, false).unwrap().iter().map(|s| s.entries.len()).sum();
        let public: Vec<i32> = store
            .export_shards(1_000, true)
            .unwrap()
            .iter()
            .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
            .collect();
        assert_eq!(all, 3);
        assert_eq!(public, vec![1]);
    }

    /// Reading files a work with no job behind it, so it takes the sweep's
    /// priority. That priority is not what says it was swept, and a page read
    /// into a swept work makes it the reader's too.
    #[test]
    fn background_only_export_keeps_what_reading_collected_out() {
        let (store, _d) = store();
        sweep(&store, 1, &pages(&[&["배경 색인"]])).unwrap();
        store.merge_pages(2, &[page(0, "읽은 작품")], true).unwrap();
        sweep(&store, 3, &pages(&[&["배경 색인"]])).unwrap();
        store.merge_pages(3, &[page(1, "읽으면서")], true).unwrap();

        let ids_of = |background_only| -> Vec<i32> {
            store
                .export_shards(1_000, background_only)
                .unwrap()
                .iter()
                .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
                .collect()
        };
        assert_eq!(ids_of(false), [1, 2, 3]);
        assert_eq!(ids_of(true), [1], "a swept work with a read page left the share");
    }

    #[test]
    fn page_encoding_round_trips_without_json() {
        let p = pages(&[&["그럼", "자전거라도"], &["낫겠어요"]]);
        let bytes = encode_pages(&p);
        assert_eq!(decode_pages(&bytes).unwrap(), p);
        assert!(decode_pages(&bytes[..3]).is_err());

        let codes = encode_codes(&p);
        let views: Vec<(u16, usize)> =
            CodeIter::new(&codes).map(|c| (c.page, c.codes.len())).collect();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].0, 0);
        assert!(views[0].1 > 0);
    }

    #[test]
    fn bulk_import_batches_and_skips_existing() {
        let (store, _d) = store();
        store.enqueue(&[2], Priority::Background).unwrap();
        sweep(&store, 2, &pages(&[&["already here"]])).unwrap();
        let works = (1..=5).map(|id| (id, pages(&[&["대사"]])));
        let mut calls = 0;
        let summary = store.import_works(works, "artifact", 2, |_| calls += 1).unwrap();
        assert_eq!((summary.galleries, summary.added, summary.skipped), (5, 4, 1));
        assert!(calls >= 2, "progress is reported per batch");
        assert_eq!(store.text(2).unwrap().unwrap()[0].lines, vec!["already here"]);
        assert_eq!(store.job(5).unwrap().unwrap().source.as_deref(), Some("artifact"));
        assert_eq!(store.counts().unwrap().done, 5);
    }

    #[test]
    fn settings_persist() {
        let (store, _d) = store();
        assert_eq!(store.setting("grinder").unwrap(), None);
        store.set_setting("grinder", "{\"enabled\":true}").unwrap();
        assert_eq!(store.setting("grinder").unwrap().as_deref(), Some("{\"enabled\":true}"));
    }

    #[test]
    fn refuses_a_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        {
            let store = DialogueStore::open(&path).unwrap();
            let tx = begin_write(&store.db).unwrap();
            tx.open_table(META).unwrap().insert("schema", "99").unwrap();
            tx.commit().unwrap();
        }
        assert!(matches!(DialogueStore::open(&path), Err(DialogueError::NewerSchema { .. })));
    }

    /// An old layout is refused, not migrated, so no record is guessed into
    /// the new one.
    #[test]
    fn refuses_an_older_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        {
            let store = DialogueStore::open(&path).unwrap();
            let tx = begin_write(&store.db).unwrap();
            tx.open_table(META).unwrap().insert("schema", "4").unwrap();
            tx.commit().unwrap();
        }
        assert!(matches!(DialogueStore::open(&path), Err(DialogueError::OlderSchema { .. })));
    }

    /// A record with no read mark parses as unread; the repair on open is
    /// what files the old ones as the reader's.
    #[test]
    fn a_record_written_before_the_read_mark_is_not_read() {
        let old = r#"{"status":"done","priority":"background","added_at":1}"#;
        let job: JobRecord = serde_json::from_str(old).unwrap();
        assert!(!job.from_reading);
    }

    /// Writes `id` as 0.6.18 left it: a record with no read mark, and its text.
    fn put_as_0_6_18(store: &DialogueStore, id: i32, record: &str, text: Option<&[PageText]>) {
        let tx = store.db.begin_write().unwrap();
        tx.open_table(JOBS).unwrap().insert(id, record).unwrap();
        if let Some(text) = text {
            let encoded = Encoded::from_pages(text);
            tx.open_table(TEXT).unwrap().insert(id, encoded.text.as_slice()).unwrap();
            tx.open_table(CODES).unwrap().insert(id, encoded.codes.as_slice()).unwrap();
        }
        tx.commit().unwrap();
    }

    fn raw_jobs(store: &DialogueStore) -> Vec<(i32, String)> {
        let tx = store.db.begin_read().unwrap();
        let jobs = tx.open_table(JOBS).unwrap();
        jobs.iter()
            .unwrap()
            .map(|row| {
                let (key, value) = row.unwrap();
                (key.value(), value.value().to_string())
            })
            .collect()
    }

    /// Up to 0.6.18 a page read into a work the sweep had queued or failed on
    /// was filed as swept, with no read mark. The first open by this version
    /// takes every work with text recognised here as the reader's, once.
    #[test]
    fn the_first_open_files_text_recognised_by_an_earlier_version_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        {
            let store = DialogueStore::open(&path).unwrap();
            let tx = store.db.begin_write().unwrap();
            tx.open_table(META).unwrap().remove(READ_MARK_REPAIRED).unwrap();
            tx.commit().unwrap();
            let done = r#"{"status":"done","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":null,"source":null}"#;
            put_as_0_6_18(&store, 1, done, Some(&[page(0, "배경 색인")]));
            // 0.6.18 itself wrote the mark's key, always false.
            put_as_0_6_18(
                &store,
                2,
                r#"{"status":"done","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":null,"source":null,"from_reading":false}"#,
                Some(&[page(4, "읽은 쪽")]),
            );
            put_as_0_6_18(
                &store,
                3,
                r#"{"status":"done","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":null,"source":"artifact"}"#,
                Some(&[page(0, "남의 코퍼스")]),
            );
            put_as_0_6_18(
                &store,
                4,
                r#"{"status":"pending","priority":"background","added_at":1,"finished_at":null,"pages":0,"lines":0,"error":null,"source":null}"#,
                None,
            );
            // Queued again with text kept (a forced re-queue of an imported
            // work left no source), and failed with a read page beside it.
            put_as_0_6_18(
                &store,
                6,
                r#"{"status":"pending","priority":"background","added_at":1,"finished_at":null,"pages":1,"lines":1,"error":null,"source":null,"from_reading":false}"#,
                Some(&[page(0, "다시 줄 선 쪽")]),
            );
            put_as_0_6_18(
                &store,
                7,
                r#"{"status":"failed","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":"ocr","source":null,"from_reading":false}"#,
                Some(&[page(2, "실패 옆 쪽")]),
            );
        }

        let open = || DialogueStore::open(&path).unwrap();
        let repaired = |store: &DialogueStore| store.setting(READ_MARK_REPAIRED).unwrap();

        let store = open();
        assert_eq!(repaired(&store).as_deref(), Some("4"), "the repair names its count");
        for (id, read) in [(1, true), (2, true), (3, false), (4, false), (6, true), (7, true)] {
            assert_eq!(store.job(id).unwrap().unwrap().from_reading, read, "{id}");
        }
        assert_eq!(store.job(3).unwrap().unwrap().source.as_deref(), Some("artifact"));
        let before = raw_jobs(&store);
        drop(store);

        let store = open();
        assert_eq!(repaired(&store).as_deref(), Some("4"), "the repair ran again");
        assert_eq!(raw_jobs(&store), before, "the second open changed a record");
        assert!(store.export_shards(1000, true).unwrap().is_empty());
        let published: Vec<i32> = store
            .export_shards_with(1000, true, true)
            .unwrap()
            .iter()
            .flat_map(|s| s.entries.iter().map(|e| e.gallery_id))
            .collect();
        assert_eq!(published, [3], "only the imported text is left to share");

        // What this version sweeps afterwards is the sweep's, and stays so.
        sweep(&store, 5, &[page(0, "새로 색인")]).unwrap();
        drop(store);
        let store = open();
        assert!(!store.job(5).unwrap().unwrap().from_reading);
        assert_eq!(shared_ids(&store), [5]);
    }

    /// The reading history as `open_with_history` takes it, read indexing in
    /// the stored switch decided by `mark` alone.
    fn history_of(works: &[i32], mark: ReadingMark) -> ReadingHistory {
        ReadingHistory {
            works: Ok(works.to_vec()),
            unmarked: Ok(Vec::new()),
            setting: "grinder",
            mark: match mark {
                ReadingMark::Read => |_| ReadingMark::Read,
                ReadingMark::Withheld => |_| ReadingMark::Withheld,
            },
        }
    }

    fn published_background_only(store: &DialogueStore) -> Vec<i32> {
        let shards = store.export_shards_with(1000, true, true).unwrap();
        shards.iter().flat_map(|s| s.entries.iter().map(|e| e.gallery_id)).collect()
    }

    /// Fills `path` as 0.6.22 left it after the reader read works 101 (swept),
    /// 102 (imported), 103 (no record) and 105 (hunted): nothing of that
    /// reading in the dialogue index, and 104 swept and never read.
    fn store_as_0_6_22(path: &Path) {
        let store = DialogueStore::open(path).unwrap();
        sweep(&store, 777_000_101, &[page(0, "배경 색인")]).unwrap();
        store
            .import_works(vec![(777_000_102, vec![page(0, "남의 코퍼스")])], "artifact", 10, |_| {})
            .unwrap();
        sweep(&store, 777_000_104, &[page(0, "아무도 안 읽은 것")]).unwrap();
        store.enqueue(&[777_000_105], Priority::Hunt).unwrap();
        assert_eq!(store.complete(777_000_105, &[page(0, "찾아본 것")]).unwrap(), Recorded::Stored);
        assert!(store.setting(HISTORY_RECONCILED).unwrap().is_none(), "0.6.22 had no such key");
    }

    const READ_IN_0_6_22: [i32; 4] = [777_000_101, 777_000_102, 777_000_103, 777_000_105];

    /// Works read in 0.6.22 or earlier are in the reading history and nowhere
    /// in the index. The first open with the history keeps each out of every
    /// background-only share by the read-indexing mode, once; the second
    /// open changes nothing.
    #[test]
    fn works_read_before_the_upgrade_are_kept_out_once_by_the_read_indexing_mode() {
        for mark in [ReadingMark::Read, ReadingMark::Withheld] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("d.redb");
            store_as_0_6_22(&path);
            let done_before = DialogueStore::open(&path).unwrap().counts().unwrap().done;

            let store =
                DialogueStore::open_with_history(&path, history_of(&READ_IN_0_6_22, mark)).unwrap();

            assert_eq!(shared_ids(&store), [777_000_104], "{mark:?}");
            assert_eq!(published_background_only(&store), [777_000_104], "{mark:?}");
            assert!(queued(&store).is_empty(), "{mark:?}: the reconcile queued a work");
            assert_eq!(store.counts().unwrap().done, done_before, "{mark:?}");
            let job = |id| store.job(id).unwrap().unwrap();
            let unknown = Some(UNKNOWN_SOURCE);
            match mark {
                ReadingMark::Read => {
                    for id in [777_000_101, 777_000_102, 777_000_105] {
                        assert!(job(id).from_reading, "{id}");
                    }
                    assert_eq!(job(777_000_102).source.as_deref(), Some("artifact"));
                    assert_eq!(job(777_000_103).status, Status::Marked);
                    assert!(job(777_000_103).from_reading);
                    let listed: Vec<i32> =
                        store.stored(true, 100).unwrap().iter().map(|s| s.id).collect();
                    let mut listed = listed;
                    listed.sort_unstable();
                    assert_eq!(listed, [777_000_101, 777_000_102, 777_000_105]);
                }
                ReadingMark::Withheld => {
                    for id in [777_000_101, 777_000_102] {
                        assert!(!job(id).from_reading, "{id}");
                        assert_eq!(job(id).source.as_deref(), unknown, "{id}");
                    }
                    assert_eq!(job(777_000_103).status, Status::Marked);
                    assert_eq!(job(777_000_103).source.as_deref(), unknown);
                    assert!(!job(777_000_103).from_reading);
                    // Chosen, so already out of every background-only share.
                    assert_eq!(job(777_000_105).source, None);
                    assert!(store.stored(true, 100).unwrap().is_empty());
                }
            }
            assert!(!job(777_000_104).from_reading);
            // The hunted work is changed only by the read mark.
            let changed = match mark {
                ReadingMark::Read => "4",
                ReadingMark::Withheld => "3",
            };
            assert_eq!(store.setting(HISTORY_RECONCILED).unwrap().as_deref(), Some(changed));
            let after = raw_jobs(&store);
            drop(store);

            // A later start, a later history and the other mode change nothing.
            let other = match mark {
                ReadingMark::Read => ReadingMark::Withheld,
                ReadingMark::Withheld => ReadingMark::Read,
            };
            let store = DialogueStore::open_with_history(
                &path,
                history_of(&[777_000_101, 777_000_104, 777_000_106], other),
            )
            .unwrap();
            assert_eq!(raw_jobs(&store), after, "{mark:?}: the second open changed a record");
            assert_eq!(store.setting(HISTORY_RECONCILED).unwrap().as_deref(), Some(changed));
        }
    }

    /// A store from before the read-mark repair, opened with a reading
    /// history: the repair runs first and the reconcile after it, in that
    /// one open, and neither runs again.
    #[test]
    fn the_read_mark_repair_runs_before_the_reconcile_and_neither_runs_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        {
            let store = DialogueStore::open(&path).unwrap();
            let tx = store.db.begin_write().unwrap();
            tx.open_table(META).unwrap().remove(READ_MARK_REPAIRED).unwrap();
            tx.commit().unwrap();
            // Text recognised here by 0.6.21, filed as swept.
            put_as_0_6_18(
                &store,
                777_000_201,
                r#"{"status":"done","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":null,"source":null,"from_reading":false}"#,
                Some(&[page(0, "읽은 쪽")]),
            );
            put_as_0_6_18(
                &store,
                777_000_202,
                r#"{"status":"done","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":null,"source":"artifact","from_reading":false}"#,
                Some(&[page(0, "남의 코퍼스")]),
            );
            put_as_0_6_18(
                &store,
                777_000_204,
                r#"{"status":"done","priority":"background","added_at":1,"finished_at":2,"pages":1,"lines":1,"error":null,"source":"artifact","from_reading":false}"#,
                Some(&[page(0, "안 읽은 코퍼스")]),
            );
        }
        let history =
            || history_of(&[777_000_201, 777_000_202, 777_000_203], ReadingMark::Withheld);

        let store = DialogueStore::open_with_history(&path, history()).unwrap();

        assert_eq!(store.setting(READ_MARK_REPAIRED).unwrap().as_deref(), Some("1"));
        assert_eq!(store.setting(HISTORY_RECONCILED).unwrap().as_deref(), Some("2"));
        // The repair filed 201 as read first, so the reconcile, which
        // withholds only what nobody marked, left it read; the other way
        // round it would be withheld and unlisted.
        let job = |id| store.job(id).unwrap().unwrap();
        assert!(job(777_000_201).from_reading);
        assert_eq!(job(777_000_201).source, None);
        assert_eq!(job(777_000_202).source.as_deref(), Some(UNKNOWN_SOURCE));
        assert_eq!(job(777_000_203).status, Status::Marked);
        assert_eq!(job(777_000_203).source.as_deref(), Some(UNKNOWN_SOURCE));
        assert_eq!(published_background_only(&store), [777_000_204]);
        let after = raw_jobs(&store);
        drop(store);

        let store = DialogueStore::open_with_history(&path, history()).unwrap();
        assert_eq!(raw_jobs(&store), after, "the second open changed a record");
        assert_eq!(store.setting(READ_MARK_REPAIRED).unwrap().as_deref(), Some("1"));
        assert_eq!(store.setting(HISTORY_RECONCILED).unwrap().as_deref(), Some("2"));
    }

    /// A mark owed in this open refuses background-only exports until the
    /// next open, which writes it; a full export still runs.
    #[test]
    fn an_owed_mark_refuses_background_only_exports_for_the_rest_of_the_open() {
        let (store, _dir) = store();
        store.export_shards(1000, true).unwrap();

        store.owe_mark();

        let refused = store.export_shards(1000, true).unwrap_err();
        assert!(matches!(refused, DialogueError::HistoryUnread), "{refused}");
        store.export_shards(1000, false).unwrap();
    }

    /// A history that could not be read reconciles nothing and leaves the key
    /// unset, so the next start tries again; until then a background-only
    /// export is refused, and a full one still runs.
    #[test]
    fn a_reading_history_that_cannot_be_read_is_reconciled_at_the_next_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        store_as_0_6_22(&path);
        let unreadable = ReadingHistory {
            works: Err("reading history (history.redb): locked".into()),
            ..history_of(&[], ReadingMark::Withheld)
        };

        let store = DialogueStore::open_with_history(&path, unreadable).unwrap();
        assert!(store.setting(HISTORY_RECONCILED).unwrap().is_none());
        let refused = store.export_shards(1000, true).unwrap_err();
        assert!(matches!(refused, DialogueError::HistoryUnread), "{refused}");
        assert!(!store.export_shards(1000, false).unwrap().is_empty());
        drop(store);

        let store = DialogueStore::open_with_history(
            &path,
            history_of(&READ_IN_0_6_22, ReadingMark::Withheld),
        )
        .unwrap();
        assert_eq!(shared_ids(&store), [777_000_104]);
        assert_eq!(store.setting(HISTORY_RECONCILED).unwrap().as_deref(), Some("3"));
    }

    /// Once the reconcile has run and no mark is owed, a history that cannot
    /// be read at a later open refuses nothing: the history is not needed.
    #[test]
    fn an_unreadable_history_after_the_reconcile_refuses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        store_as_0_6_22(&path);
        drop(
            DialogueStore::open_with_history(&path, history_of(&READ_IN_0_6_22, ReadingMark::Read))
                .unwrap(),
        );
        let unreadable = ReadingHistory {
            works: Err("reading history (history.redb): locked".into()),
            ..history_of(&[], ReadingMark::Read)
        };

        let store = DialogueStore::open_with_history(&path, unreadable).unwrap();

        assert_eq!(published_background_only(&store), [777_000_104]);
    }

    /// A work read while no mark could be written (no dialogue index at that
    /// start) is marked at the next open, after the reconcile ran and with
    /// the history itself unreadable: the owed list is all it needs.
    #[test]
    fn a_mark_owed_is_written_at_the_next_open_after_the_reconcile() {
        for mark in [ReadingMark::Read, ReadingMark::Withheld] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("d.redb");
            store_as_0_6_22(&path);
            drop(DialogueStore::open_with_history(&path, history_of(&[], mark)).unwrap());
            let owed = ReadingHistory {
                works: Err("reading history (history.redb): locked".into()),
                unmarked: Ok(vec![777_000_101, 777_000_103]),
                ..history_of(&[], mark)
            };

            let store = DialogueStore::open_with_history(&path, owed).unwrap();

            let mut shared = published_background_only(&store);
            shared.sort_unstable();
            assert_eq!(shared, [777_000_102, 777_000_104], "{mark:?}");
            let job = |id| store.job(id).unwrap().unwrap();
            assert_eq!(job(777_000_101).from_reading, mark == ReadingMark::Read, "{mark:?}");
            assert_eq!(job(777_000_101).is_withheld(), mark == ReadingMark::Withheld);
            assert_eq!(job(777_000_103).status, Status::Marked, "{mark:?}");
            assert!(queued(&store).is_empty(), "{mark:?}: the catch-up queued a work");
        }
    }

    /// Whether a mark is owed cannot be told (the library did not open):
    /// background-only exports are refused as for a pending reconcile, and
    /// a full one still runs.
    #[test]
    fn marks_that_may_be_owed_refuse_background_only_exports() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        store_as_0_6_22(&path);
        drop(
            DialogueStore::open_with_history(&path, history_of(&READ_IN_0_6_22, ReadingMark::Read))
                .unwrap(),
        );
        let unknown = ReadingHistory {
            works: Err("the library could not be opened".into()),
            unmarked: Err("the library could not be opened".into()),
            ..history_of(&[], ReadingMark::Read)
        };

        let store = DialogueStore::open_with_history(&path, unknown).unwrap();

        let refused = store.export_shards(1000, true).unwrap_err();
        assert!(matches!(refused, DialogueError::HistoryUnread), "{refused}");
        assert!(!store.export_shards(1000, false).unwrap().is_empty());
    }

    /// The stored switch decides the mark: the reconcile reads it inside the
    /// open.
    #[test]
    fn the_reconcile_takes_its_mode_from_the_stored_setting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        store_as_0_6_22(&path);
        DialogueStore::open(&path).unwrap().set_setting("grinder", "off").unwrap();
        let history = ReadingHistory {
            works: Ok(vec![777_000_101]),
            unmarked: Ok(Vec::new()),
            setting: "grinder",
            mark: |stored| match stored {
                Some("off") => ReadingMark::Withheld,
                _ => ReadingMark::Read,
            },
        };

        let store = DialogueStore::open_with_history(&path, history).unwrap();

        let job = store.job(777_000_101).unwrap().unwrap();
        assert!(!job.from_reading);
        assert_eq!(job.source.as_deref(), Some(UNKNOWN_SOURCE));
    }

    /// A read-marked work the refill took up but has not recognised yet
    /// holds no text: it is not a card of 0 pages under "Kept from reading",
    /// and "Delete all of it" still removes it.
    #[test]
    fn a_read_work_with_no_text_yet_is_not_listed_but_is_still_deleted() {
        let (store, _dir) = store();
        store.mark_read(777_000_301).unwrap();
        store.enqueue(&[777_000_301], Priority::Background).unwrap();
        assert_eq!(store.job(777_000_301).unwrap().unwrap().status, Status::Pending);
        store.merge_pages(777_000_302, &[page(0, "읽은 쪽")], true).unwrap();

        let listed: Vec<i32> = store.stored(true, 100).unwrap().iter().map(|s| s.id).collect();
        assert_eq!(listed, [777_000_302]);

        store.forget_read().unwrap();
        assert!(store.job(777_000_301).unwrap().is_none(), "the delete left the pending work");
        assert!(store.job(777_000_302).unwrap().is_none());
    }

    /// Times the reconcile over a reading history of 20,000 works: half held
    /// as an imported corpus, half with no record, which get a marker each.
    /// Run it in a release build: `cargo test --release -p tsuburu-dialogue
    /// -- --ignored --nocapture reconciling_a_long_history`.
    #[test]
    #[ignore = "a timing, not a check; run it in a release build"]
    fn reconciling_a_long_history_is_timed() {
        const WORKS: i32 = 20_000;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d.redb");
        let works: Vec<i32> = (0..WORKS).map(|n| 777_000_000 + n).collect();
        {
            let store = DialogueStore::open(&path).unwrap();
            let swept: Vec<(i32, Vec<PageText>)> = works[..WORKS as usize / 2]
                .iter()
                .map(|&id| (id, (0..20).map(|n| page(n, "배경으로 색인한 대사 한 줄")).collect()))
                .collect();
            store.import_works(swept, "artifact", 500, |_| {}).unwrap();
        }
        for mark in [ReadingMark::Read, ReadingMark::Withheld] {
            let copy = dir.path().join(format!("{mark:?}.redb"));
            std::fs::copy(&path, &copy).unwrap();
            let started = std::time::Instant::now();
            let store = DialogueStore::open_with_history(&copy, history_of(&works, mark)).unwrap();
            let elapsed = started.elapsed();
            assert!(store.setting(HISTORY_RECONCILED).unwrap().is_some(), "{mark:?}");
            let markers = works
                .iter()
                .filter(|&&id| {
                    store.job(id).unwrap().is_some_and(|job| job.status == Status::Marked)
                })
                .count();
            assert_eq!(markers, WORKS as usize / 2, "{mark:?}");
            let plain = std::time::Instant::now();
            drop(store);
            let reopened = DialogueStore::open(&copy).unwrap();
            let reopen = plain.elapsed();
            drop(reopened);
            println!(
                "{mark:?}: open with a {WORKS}-work history {elapsed:?} (half with a record, half without); a plain reopen {reopen:?}"
            );
        }
    }
}
