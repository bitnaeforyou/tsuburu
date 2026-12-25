//! 로컬 라이브러리 — 즐겨찾기, 읽음 기록, 이어보기.
//!
//! redb 파일에 담는다. 순수 Rust라 C 의존성이 없고, 단일 바이너리 배포와
//! 크로스컴파일이 조건 없이 성립한다.
//!
//! The reading history has a file of its own, [`HISTORY_FILE`], beside the
//! library: a phone's system backup and device transfer work file by file,
//! and this way they can leave out the reading history. The cards and words
//! learned from hitomi have one too, [`CACHE_FILE`], for the same reason:
//! they can be asked for again, and the cards say what was seen in lists.
//!
//! 즐겨찾기와 기록은 **카드 요약을 함께 저장한다.** 목록을 그리려고 갤러리
//! 메타데이터를 다시 받으면 한 건에 최대 230 KB가 오간다. 요약을 들고 있으면
//! 목록이 즉시 뜨고 오프라인에서도 보인다.

use redb::{Database, ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FAVORITES: TableDefinition<i32, &str> = TableDefinition::new("favorites");
const HISTORY: TableDefinition<i32, &str> = TableDefinition::new("history");
/// Artist name (lower case) -> when it was followed.
const ARTISTS: TableDefinition<&str, u64> = TableDefinition::new("artists");
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
/// The `META` key of the works read while their mark could not be written in
/// the dialogue index (a JSON list of ids), until an open of it writes them.
const READING_MARKS_OWED: &str = "reading_marks_owed";
/// The `META` key of the update panel's "check on start" switch.
const CHECK_UPDATES_AT_START: &str = "check_updates_at_start";
/// Gallery id -> the card the server built for it, and when.
const CARDS: TableDefinition<i32, &str> = TableDefinition::new("cards");
/// What hitomi carries a word under, learned by asking once.
const WORDS: TableDefinition<&str, &str> = TableDefinition::new("words");
/// Gallery id -> the shelf the reader put it on.
///
/// A property of the work, not of the row that stars it: the same shelf has
/// to show on the downloads screen, and a work can be filed without being
/// starred at all.
const FOLDERS: TableDefinition<i32, &str> = TableDefinition::new("folders");
/// What the page keeps between visits about what was looked for: recent
/// searches, the result lists it can put back and where each screen was
/// left. Three fixed rows of JSON text, in [`HISTORY_FILE`], because they
/// are reading history too.
const TRACES: TableDefinition<&str, &str> = TableDefinition::new("traces");
const SEARCHES_ROW: &str = "searches";
const RESULTS_ROW: &str = "results";
const SCROLL_ROW: &str = "scroll";

/// How many recent searches are kept, newest first.
pub const RECENT_SEARCHES_KEPT: usize = 12;
/// Longest search kept, in bytes. A typed query with many tags is a few
/// hundred; anything longer is not something a person typed.
pub const MAX_SEARCH_BYTES: usize = 1024;
/// How many result lists the page keeps; it holds the same bound itself.
pub const KEPT_RESULTS: usize = 6;
/// Largest kept result list, in bytes. Six lists of a few thousand ids are
/// tens of kilobytes.
pub const MAX_KEPT_RESULTS_BYTES: usize = 1024 * 1024;
/// How many screens' scroll places are kept; the oldest written goes first.
pub const SCROLL_PLACES_KEPT: usize = 200;
/// Longest screen key a scroll place is kept under, in bytes.
pub const MAX_SCROLL_KEY_BYTES: usize = 1024;

const SCHEMA_VERSION: &str = "1";
/// The schema of [`HISTORY_FILE`], checked apart from the library's.
const HISTORY_SCHEMA_VERSION: &str = "1";
/// The schema of [`CACHE_FILE`], checked apart from the library's.
const CACHE_SCHEMA_VERSION: &str = "1";

const LIBRARY_FILE: &str = "library.redb";

/// The file the reading history is kept in, beside the library file.
pub const HISTORY_FILE: &str = "history.redb";

/// The folder beside the library an unreadable [`HISTORY_FILE`] is moved
/// into rather than deleted. It holds reading history too, so it is left out
/// of the system backup with the file.
pub const HISTORY_SET_ASIDE_DIR: &str = "history-set-aside";

/// The file the cards drawn for works and the words asked about are kept
/// in, beside the library. Everything in it can be asked of hitomi again,
/// and the cards say which works were seen in lists, so it is left out of
/// the system backup.
pub const CACHE_FILE: &str = "cache.redb";

/// The folder beside the library an unreadable [`CACHE_FILE`] is moved into
/// rather than deleted, left out of the system backup with the file.
pub const CACHE_SET_ASIDE_DIR: &str = "cache-set-aside";

/// Added to the library's file name for the copy a rebuild writes.
const REBUILD_SUFFIX: &str = ".rebuild";

/// The dialogue index, beside the library. Rebuilt from pages or from a
/// published corpus, and it can reach gigabytes.
pub const DIALOGUE_FILE: &str = "dialogue.redb";

/// The keyword index, beside the library. Rebuilt from the metadata.
pub const KEYWORDS_FILE: &str = "keywords.redb";

/// The metadata snapshot, beside the library. Fetched or imported again.
pub const META_SNAPSHOT_FILE: &str = "meta.redb";

/// The folder the embedding model is kept in, beside the library. Several
/// gigabytes, fetched again when it is switched on.
pub const MODEL_DIR: &str = "model";

/// The folder exported dialogue files are written to when the platform
/// gives no cache directory to stage them in.
pub const SHARDS_DIR: &str = "shards";

/// The downloads database, named by `tsuburu-downloads`; a test in the
/// server crate checks the two agree.
const DOWNLOADS_FILE: &str = "downloads.redb";

/// The downloaded pages, beside the downloads database.
const DOWNLOAD_IMAGES_DIR: &str = "images";

/// Where Android's WebView keeps session storage, under the app's data
/// directory. It holds the last search, which is not a setting; Local
/// Storage beside it holds the settings and goes to the backup.
const WEBVIEW_SESSION_STORAGE_DIR: &str = "app_webview/Default/Session Storage";

/// Paths in the data directory a phone's own system backup and device
/// transfer leave out. What goes is the library: favorites, followed
/// artists, folders and settings. What stays out is reading history, the
/// cards and words learned from hitomi, whatever can be fetched or rebuilt
/// again, and the WebView's session storage.
///
/// Android's cloud backup skips an app whose data passes 25 MB, favorites
/// included, so the large stores have to stay out for the small ones to go.
///
/// The Android rules in `mobile/src-tauri/gen/android` list the same paths,
/// and the iOS shell marks those that exist there; a marked folder leaves
/// out what is inside it.
pub const KEPT_OUT_OF_SYSTEM_BACKUP: &[&str] = &[
    HISTORY_FILE,
    HISTORY_SET_ASIDE_DIR,
    CACHE_FILE,
    CACHE_SET_ASIDE_DIR,
    DIALOGUE_FILE,
    KEYWORDS_FILE,
    META_SNAPSHOT_FILE,
    MODEL_DIR,
    SHARDS_DIR,
    DOWNLOADS_FILE,
    DOWNLOAD_IMAGES_DIR,
    WEBVIEW_SESSION_STORAGE_DIR,
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("could not open {0}")]
    Open(String),
    /// Another copy of the program holds this file (the library,
    /// [`HISTORY_FILE`] or [`CACHE_FILE`]); each file can be open in one
    /// place at a time.
    #[error("{0} is already open in another copy of tsuburu")]
    AlreadyOpen(String),
    #[error("library database error: {0}")]
    Database(String),
    #[error("stored record could not be read: {0}")]
    Corrupt(#[from] serde_json::Error),
    /// The reading history in [`HISTORY_FILE`] failed or could not be
    /// opened at all; the rest of the library is unaffected.
    #[error("reading history ({file}): {0}", file = HISTORY_FILE)]
    History(String),
    /// The cards and words in [`CACHE_FILE`] failed or could not be opened
    /// at all; the rest of the library is unaffected.
    #[error("card and word cache ({file}): {0}", file = CACHE_FILE)]
    Cache(String),
    #[error("no suitable data directory for this platform")]
    NoDataDir,
    #[error(
        "{file} was written by a newer version of tsuburu (schema {found}, expected {expected})"
    )]
    NewerSchema { file: String, found: String, expected: String },
}

/// 갤러리 목록 한 줄을 그리는 데 필요한 최소 정보.
///
/// 서버의 카드 응답과 같은 모양이라 프론트가 목록 종류를 구분하지 않아도 된다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub id: i32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub pages: usize,
    /// 썸네일 해시. URL이 아니라 해시를 저장한다. 이미지 경로 규칙이 바뀌어도
    /// 저장된 기록이 죽지 않는다.
    #[serde(default)]
    pub thumbnail_hash: Option<String>,
    /// Whether the cover is wider than it is tall.
    ///
    /// Which of hitomi's two thumbnail sizes to ask for, kept as the fact it
    /// is decided from rather than as the path it decides - for the same
    /// reason the hash is kept rather than the URL. Absent on rows written
    /// before this existed, which reads as upright, which is what almost
    /// every work is.
    #[serde(default)]
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    #[serde(flatten)]
    pub summary: Summary,
    pub added_at: u64,
    /// Which shelf the reader put it on, if any. One folder per work: a work
    /// that is in two places is in neither as far as finding it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    #[serde(flatten)]
    pub summary: Summary,
    pub last_seen_at: u64,
    /// 0부터 센다.
    pub last_page: usize,
}

/// What the page keeps about what was looked for, as [`Store::traces`]
/// returns it and [`Store::take_in_traces`] takes it in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Traces {
    /// Newest first.
    pub searches: Vec<String>,
    /// The page's kept result lists as the JSON text it sent, not read
    /// here: what a row means is the page's to decide. `None` when none.
    pub results: Option<String>,
    /// Screen key and scroll offset, oldest written first.
    pub scroll: Vec<(String, u32)>,
}

pub struct Store {
    db: Database,
    /// [`HISTORY_FILE`], holding the `history` and `traces` tables and its
    /// own schema note, or why it could not be used when the store was
    /// opened.
    history: Result<Database, String>,
    /// [`CACHE_FILE`], holding the `cards` and `words` tables and its own
    /// schema note, or why it could not be used when the store was opened.
    cache: Result<Database, String>,
    path: PathBuf,
}

/// The per-user directory every tsuburu database lives in.
pub fn data_dir() -> Result<PathBuf, StoreError> {
    // A phone has no home directory to keep things under: the operating
    // system hands the app a place of its own, and the app says where that
    // is. Nothing else sets this, so a desktop is unaffected.
    if let Some(given) = std::env::var_os("TSUBURU_DATA_DIR") {
        let dir = PathBuf::from(given);
        make_private_dir(&dir).map_err(|e| StoreError::Open(format!("the data directory: {e}")))?;
        return Ok(dir);
    }
    let dirs =
        directories::ProjectDirs::from("la", "tsuburu", "tsuburu").ok_or(StoreError::NoDataDir)?;
    let dir = dirs.data_dir().to_path_buf();
    make_private_dir(&dir).map_err(|e| StoreError::Open(format!("the data directory: {e}")))?;
    Ok(dir)
}

/// Creates `dir` readable by its owner alone, and closes an existing one to
/// other accounts.
///
/// It holds the reading history. On Linux the default place is under a home
/// directory that many distributions leave traversable, so the umask's 0755
/// let every account on the machine read it. Only the "other" bits of an
/// existing directory are removed: group access is something an owner may
/// have set on purpose.
///
/// Creating it is required; closing an existing one is best-effort, because
/// a directory on a shared mount or a filesystem without Unix modes works
/// as it did and refusing it would turn off every store.
#[cfg(unix)]
fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    make_private_dir_with(dir, |dir, permissions| std::fs::set_permissions(dir, permissions))
}

/// [`make_private_dir`] with the chmod call passed in, so a test can make it
/// fail without touching a directory it does not own.
#[cfg(unix)]
fn make_private_dir_with(
    dir: &Path,
    set_permissions: impl FnOnce(&Path, std::fs::Permissions) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mode = std::fs::metadata(dir)?.permissions().mode();
    if mode & 0o007 != 0
        && let Err(error) = set_permissions(dir, std::fs::Permissions::from_mode(mode & !0o007))
    {
        tracing::warn!(%error, "could not close the data directory to other accounts");
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Opens a database file, creating it readable and writable by its owner
/// alone. The mode applies only on creation, so an existing file keeps
/// whatever its owner gave it.
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// The name a database file is reported under.
fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into())
}

/// A handle `path` can be flushed to disk through. Windows flushes only
/// through a handle opened for writing; a read-only one fails there.
fn open_for_sync(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().write(true).open(path)
}

/// Makes the entries of `dir` durable, so a file created or renamed in it is
/// still there after a power cut. Only Unix needs, and allows, this.
#[cfg(unix)]
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

/// The bytes redb starts every finished file with (redb 2.6
/// `tree_store/page_store/header.rs` `MAGICNUMBER`). It writes them last
/// when it creates a file, so a file without them was never finished.
const REDB_MAGIC: [u8; 9] = [b'r', b'e', b'd', b'b', 0x1A, 0x0A, 0xA9, 0x0D, 0x0A];

/// Whether `path` is a non-empty file that does not start with
/// [`REDB_MAGIC`]: a creation cut short, which cannot hold a committed row.
///
/// A finished file whose first bytes were damaged later is judged the same
/// way and set aside too. It is moved, not rewritten or deleted, so it is
/// kept byte for byte in the file's set-aside folder.
fn never_finished(path: &Path) -> bool {
    use std::io::Read;

    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut start = Vec::with_capacity(REDB_MAGIC.len());
    if file.take(REDB_MAGIC.len() as u64).read_to_end(&mut start).is_err() {
        return false;
    }
    !start.is_empty() && start != REDB_MAGIC
}

fn create_or_open(path: &Path) -> Result<Database, redb::DatabaseError> {
    let file = open_private(path).map_err(|e| redb::DatabaseError::Storage(e.into()))?;
    Database::builder().create_file(file)
}

fn open_database(path: &Path) -> Result<Database, StoreError> {
    create_or_open(path).map_err(|error| match error {
        redb::DatabaseError::DatabaseAlreadyOpen => StoreError::AlreadyOpen(file_label(path)),
        error => StoreError::Open(format!("{}: {error}", file_label(path))),
    })
}

/// Whether redb refused a file for its contents rather than for access to
/// it. A file whose creation was cut off before redb wrote its magic number
/// is refused like this on every later open.
fn is_unreadable(error: &redb::DatabaseError) -> bool {
    match error {
        redb::DatabaseError::Storage(redb::StorageError::Corrupted(_)) => true,
        redb::DatabaseError::Storage(redb::StorageError::Io(io)) => {
            io.kind() == std::io::ErrorKind::InvalidData
        }
        _ => false,
    }
}

/// 테이블을 만들고 스키마 버전을 확인한다.
///
/// 더 새로운 버전이 쓴 파일을 만나면 열지 않는다. 모르는 형식을 덮어써서
/// 사용자의 즐겨찾기를 날리는 것보다 열지 못하는 편이 낫다.
///
/// The `history`, `cards` and `words` tables are not made here: a library
/// made by this version never has them, and one that does is from before
/// [`HISTORY_FILE`] or [`CACHE_FILE`].
fn init_library_schema(db: &Database) -> Result<(), StoreError> {
    let tx = begin_write(db)?;
    tx.open_table(FAVORITES).map_err(db_err)?;
    tx.open_table(ARTISTS).map_err(db_err)?;
    check_schema(&tx, LIBRARY_FILE, SCHEMA_VERSION)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

/// The history file carries a schema note of its own, so a later version
/// that changes it is refused here without the library being refused too.
fn init_history_schema(db: &Database) -> Result<(), StoreError> {
    let tx = begin_write(db)?;
    tx.open_table(HISTORY).map_err(db_err)?;
    tx.open_table(TRACES).map_err(db_err)?;
    check_schema(&tx, HISTORY_FILE, HISTORY_SCHEMA_VERSION)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

/// The cache file carries a schema note of its own, like the history file.
fn init_cache_schema(db: &Database) -> Result<(), StoreError> {
    let tx = begin_write(db)?;
    tx.open_table(CARDS).map_err(db_err)?;
    tx.open_table(WORDS).map_err(db_err)?;
    check_schema(&tx, CACHE_FILE, CACHE_SCHEMA_VERSION)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

fn check_schema(tx: &redb::WriteTransaction, file: &str, expected: &str) -> Result<(), StoreError> {
    let mut meta = tx.open_table(META).map_err(db_err)?;
    let existing = meta.get("schema").map_err(db_err)?.map(|v| v.value().to_string());
    match existing {
        None => {
            meta.insert("schema", expected).map_err(db_err)?;
            Ok(())
        }
        Some(found) if found == expected => Ok(()),
        Some(found) => {
            Err(StoreError::NewerSchema { file: file.into(), found, expected: expected.into() })
        }
    }
}

/// Points in [`Store::open`] a test can make fail, standing in for a full
/// disk or the process ending there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Before the old rows are copied into [`HISTORY_FILE`].
    Merge,
    /// Before the old cards and words are copied into [`CACHE_FILE`].
    CacheMerge,
    /// After the rebuilt library is written and read back, before it
    /// replaces the old one.
    Swap,
    /// Not a failure: a row of the rebuilt copy is changed after it is
    /// written, as a bad disk might, before it is read back.
    #[cfg(test)]
    CopyDiffers,
    /// After a batch of a move has read back, before the next one.
    #[cfg(test)]
    NextBatch,
}

#[cfg(test)]
thread_local! {
    static FAIL_AT: std::cell::Cell<Option<Step>> = const { std::cell::Cell::new(None) };
    /// How many times a rebuild has started writing a copy.
    static COPIES_STARTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn checkpoint(step: Step) -> Result<(), String> {
    #[cfg(test)]
    if FAIL_AT.get() == Some(step) {
        return Err(format!("stopped at {step:?} for a test"));
    }
    #[cfg(not(test))]
    let _ = step;
    Ok(())
}

/// A row as stored: key bytes and value bytes.
type Row = (Vec<u8>, Vec<u8>);

/// A file split off the library, and the library tables moved into it.
struct SplitFile {
    name: &'static str,
    /// Where an unreadable copy of the file is moved, beside the library.
    set_aside_dir: &'static str,
    tables: &'static [Moved],
    init: fn(&Database) -> Result<(), StoreError>,
    when_unreadable: WhenUnreadable,
    merge_step: Step,
}

/// A library table moved into a split-off file.
struct Moved {
    table: &'static dyn LibraryTable,
    /// Whether the library's row (first) replaces the one the file already
    /// holds under the same key (second).
    old_wins: fn(&[u8], &[u8]) -> bool,
}

/// What to do with a split-off file redb refuses for its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhenUnreadable {
    /// Set it aside only when that cannot lose a row; otherwise it may be
    /// the only copy, so it is left as it is and stays unavailable.
    SetAsideIfNothingIsLost,
    /// Always set it aside and start afresh: everything in it can be asked
    /// for again.
    SetAside,
}

const HISTORY_SPLIT: SplitFile = SplitFile {
    name: HISTORY_FILE,
    set_aside_dir: HISTORY_SET_ASIDE_DIR,
    tables: &[Moved { table: &HISTORY, old_wins: seen_later }],
    init: init_history_schema,
    when_unreadable: WhenUnreadable::SetAsideIfNothingIsLost,
    merge_step: Step::Merge,
};

const CACHE_SPLIT: SplitFile = SplitFile {
    name: CACHE_FILE,
    set_aside_dir: CACHE_SET_ASIDE_DIR,
    tables: &[
        Moved { table: &CARDS, old_wins: keep_held },
        Moved { table: &WORDS, old_wins: keep_held },
    ],
    init: init_cache_schema,
    when_unreadable: WhenUnreadable::SetAside,
    merge_step: Step::CacheMerge,
};

/// Every file split off the library.
const SPLIT_FILES: &[SplitFile] = &[HISTORY_SPLIT, CACHE_SPLIT];

/// What [`settle`] came to for one split-off file.
struct Settled {
    /// The file, or why it cannot be used this time.
    file: Result<Database, String>,
    /// The library tables whose rows are now all in the file, so a rebuild
    /// may leave them out.
    moved: Vec<&'static str>,
}

/// Opens a split-off file and moves into it the rows the library still
/// holds in that file's tables from before the split.
///
/// Only another copy of the program holding the file keeps the library from
/// opening; it is reported like a library held by one. A file that cannot
/// be opened, copied or read back for any other reason is logged once and
/// left unavailable, and the library keeps its old tables, so the next open
/// tries again.
fn settle(library: &Database, path: &Path, split: &SplitFile) -> Result<Settled, StoreError> {
    let unavailable = |reason: String| Settled { file: Err(reason), moved: Vec::new() };
    let present = match old_tables(library, split) {
        Ok(present) => present,
        Err(error) => {
            tracing::warn!(%error, file = split.name, "could not read which tables the library still holds for this file; it is unavailable");
            return Ok(unavailable(error.to_string()));
        }
    };
    let file = match open_split(path, split, !present.is_empty())? {
        Ok(file) => file,
        Err(reason) => {
            tracing::warn!(%reason, file = split.name, "could not open this file; it is unavailable");
            return Ok(unavailable(reason));
        }
    };
    if present.is_empty() {
        return Ok(Settled { file: Ok(file), moved: Vec::new() });
    }
    match move_rows(file, library, path, split, &present) {
        Ok((file, rows)) => {
            tracing::info!(rows, file = split.name, "moved rows off the library");
            let moved = present.iter().map(|moved| moved.table.table_name()).collect();
            Ok(Settled { file: Ok(file), moved })
        }
        Err(reason) => {
            tracing::warn!(%reason, file = split.name, "could not move rows off the library; this file is unavailable");
            Ok(unavailable(reason))
        }
    }
}

/// Which of `split`'s tables the library still holds; an empty answer
/// means nothing to move.
///
/// Whether to move is decided by the table being there: 0.6.19 recreates the
/// history table when it opens a library and the others when it writes, so
/// after going back to it and forward again, what it wrote is moved as
/// well.
fn old_tables(library: &Database, split: &SplitFile) -> Result<Vec<&'static Moved>, StoreError> {
    let tx = library.begin_read().map_err(db_err)?;
    let names: Vec<String> =
        tx.list_tables().map_err(db_err)?.map(|t| t.name().to_string()).collect();
    Ok(split
        .tables
        .iter()
        .filter(|moved| names.iter().any(|name| name == moved.table.table_name()))
        .collect())
}

/// Opens a split-off file, setting an unreadable one aside first when
/// `split` allows it.
///
/// For the history that is when no row can be lost, in two cases. A file
/// redb never finished creating holds no committed row at all. And while
/// the library still holds the old table, the move fills the fresh file
/// with every row the library has; anything only the unreadable file held
/// stays in it, in the set-aside folder. Otherwise the file may be the only
/// copy of the history, so it is left exactly as it is. The cache file is
/// always set aside, as everything in it can be asked for again.
///
/// # Errors
///
/// [`StoreError::AlreadyOpen`] when another copy of the program holds the
/// file.
/// Any other failure is the inner `Err`: the file is unavailable this time.
fn open_split(
    path: &Path,
    split: &SplitFile,
    old_tables_present: bool,
) -> Result<Result<Database, String>, StoreError> {
    let existed = path.try_exists().unwrap_or(true);
    let may_set_aside = || match split.when_unreadable {
        WhenUnreadable::SetAside => true,
        WhenUnreadable::SetAsideIfNothingIsLost => old_tables_present || never_finished(path),
    };
    let (db, created) = match create_or_open(path) {
        Ok(db) => (db, !existed),
        Err(redb::DatabaseError::DatabaseAlreadyOpen) => {
            return Err(StoreError::AlreadyOpen(split.name.into()));
        }
        Err(error) if is_unreadable(&error) && may_set_aside() => {
            let aside = match set_aside(path, split.set_aside_dir) {
                Ok(aside) => aside,
                Err(e) => {
                    return Ok(Err(format!("could not be read ({error}) or set aside ({e})")));
                }
            };
            tracing::warn!(%error, aside = %aside.display(), file = split.name, "set an unreadable file aside");
            if split.when_unreadable == WhenUnreadable::SetAside {
                remove_older_copies(&aside);
            }
            match create_or_open(path) {
                Ok(db) => (db, true),
                Err(error) => return Ok(Err(error.to_string())),
            }
        }
        Err(error) => return Ok(Err(error.to_string())),
    };
    if created
        && let Some(dir) = path.parent()
        && let Err(error) = sync_dir(dir)
    {
        tracing::warn!(%error, file = split.name, "created this file but could not sync its directory");
    }
    Ok((split.init)(&db).map(|()| db).map_err(|e| e.to_string()))
}

/// Removes every copy set aside before `kept` in its folder. For a file
/// whose contents can all be asked for again, so a file damaged on every
/// launch does not leave one copy per launch.
fn remove_older_copies(kept: &Path) {
    let (Some(dir), Some(name)) = (kept.parent(), kept.file_name()) else { return };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, "could not list a set-aside folder to tidy it");
            return;
        }
    };
    for entry in entries {
        let removed = entry.and_then(|entry| {
            if entry.file_name() == name { Ok(()) } else { std::fs::remove_file(entry.path()) }
        });
        if let Err(error) = removed {
            tracing::warn!(%error, "could not remove an older set-aside copy");
        }
    }
}

/// Moves `path` into the folder `dir_name` beside it as
/// `<name>.broken-<unix seconds>`, never over a file that is already there.
fn set_aside(path: &Path, dir_name: &str) -> std::io::Result<PathBuf> {
    let dir = path.with_file_name(dir_name);
    make_private_dir(&dir)?;
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let base = format!("{}.broken-{seconds}", file_label(path));
    let mut aside = dir.join(&base);
    let mut n = 1;
    while aside.try_exists()? {
        aside = dir.join(format!("{base}-{n}"));
        n += 1;
    }
    std::fs::rename(path, &aside)?;
    let synced = sync_dir(&dir).and_then(|()| path.parent().map_or(Ok(()), sync_dir));
    if let Err(error) = synced {
        tracing::warn!(%error, file = %file_label(path), "set a file aside but could not sync its directory");
    }
    Ok(aside)
}

/// How many rows of a moved table go into its file per transaction. A
/// batch is held twice in memory, as read and as kept, so this bounds the
/// move at a few MB however large the table has grown: 0.6.19 never pruned
/// its cards.
const MOVE_BATCH_ROWS: usize = 2_000;

/// Copies the library's rows in `present` into the split-off file in
/// batches. After each batch is committed the file is closed, opened again
/// and the batch read back against what was meant to be in it. Answers the
/// file and how many rows were copied.
///
/// The library is not changed here: its tables are dropped only by the
/// rebuild, after every batch has read back. A move cut off part way leaves
/// the library whole, and copying the same rows again changes nothing.
fn move_rows(
    mut file: Database,
    library: &Database,
    path: &Path,
    split: &SplitFile,
    present: &[&'static Moved],
) -> Result<(Database, usize), String> {
    let fail = |error: StoreError| error.to_string();
    checkpoint(split.merge_step)?;
    let mut copied = 0;
    for &moved in present {
        let mut after: Option<Vec<u8>> = None;
        loop {
            let rows = rows_after(library, moved, after.as_deref()).map_err(fail)?;
            let Some((last, _)) = rows.last() else { break };
            #[cfg(test)]
            if copied > 0 {
                checkpoint(Step::NextBatch)?;
            }
            after = Some(last.clone());
            let more = rows.len() == MOVE_BATCH_ROWS;
            copied += rows.len();
            let kept = merge_rows(&file, &[(moved, rows)]).map_err(fail)?;
            drop(file);
            file = open_database(path).map_err(fail)?;
            if !holds_all(&file, &kept).map_err(fail)? {
                return Err(format!("the rows copied into {} did not read back", split.name));
            }
            if !more {
                break;
            }
        }
    }
    Ok((file, copied))
}

/// The next [`MOVE_BATCH_ROWS`] rows of the library's `moved` table after
/// the key `after`, as stored.
fn rows_after(
    library: &Database,
    moved: &Moved,
    after: Option<&[u8]>,
) -> Result<Vec<Row>, StoreError> {
    let tx = library.begin_read().map_err(db_err)?;
    Ok(moved.table.rows_after(&tx, after, MOVE_BATCH_ROWS)?.unwrap_or_default())
}

/// Writes `old` into the file in one transaction and returns, for each
/// table and key, the row the file holds afterwards.
fn merge_rows(
    file: &Database,
    old: &[(&'static Moved, Vec<Row>)],
) -> Result<Vec<(&'static Moved, Vec<Row>)>, StoreError> {
    let tx = begin_write(file)?;
    let mut kept = Vec::with_capacity(old.len());
    for (moved, rows) in old {
        kept.push((*moved, moved.table.merge(&tx, rows, moved.old_wins)?));
    }
    tx.commit().map_err(db_err)?;
    Ok(kept)
}

/// Whether the file holds every row in `kept` exactly.
fn holds_all(file: &Database, kept: &[(&'static Moved, Vec<Row>)]) -> Result<bool, StoreError> {
    let tx = file.begin_read().map_err(db_err)?;
    for (moved, rows) in kept {
        if !moved.table.holds(&tx, rows)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether history row `a` was seen strictly later than row `b`.
///
/// A work in both files keeps whichever reading was seen last, and the
/// file's row on a tie or when the library's row cannot be read: after an
/// interrupted move the two are the same row, and the file is where every
/// reading since the move went.
fn seen_later(a: &[u8], b: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Seen {
        last_seen_at: u64,
    }
    let seen = |row: &[u8]| serde_json::from_slice::<Seen>(row).ok().map(|s| s.last_seen_at);
    match (seen(a), seen(b)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

/// A card or word the cache file already holds stays: after an interrupted
/// move the two rows are the same, and otherwise both are answers hitomi
/// gave for the same thing. After going back to 0.6.19 and forward again
/// the library's row may be the newer one; keeping the file's does no harm,
/// as the server judges a card by its own `at` and asks again for a stale
/// one.
fn keep_held(_old: &[u8], _held: &[u8]) -> bool {
    false
}

/// A table of the library, copied as stored when the library is rebuilt or
/// a table is moved into a split-off file.
trait LibraryTable {
    fn table_name(&self) -> &str;
    fn copy(
        &self,
        from: &redb::ReadTransaction,
        to: &redb::WriteTransaction,
    ) -> Result<(), StoreError>;
    fn same_in(
        &self,
        a: &redb::ReadTransaction,
        b: &redb::ReadTransaction,
    ) -> Result<bool, StoreError>;
    /// Up to `limit` rows as stored, in key order, of those whose key comes
    /// after `after` (from the first when `None`), or `None` when `tx` has
    /// no such table.
    fn rows_after(
        &self,
        tx: &redb::ReadTransaction,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Option<Vec<Row>>, StoreError>;
    /// Writes `old` into the table in `tx`, keeping a row already there
    /// unless `old_wins`, and returns for each key the row held afterwards.
    fn merge(
        &self,
        tx: &redb::WriteTransaction,
        old: &[Row],
        old_wins: fn(&[u8], &[u8]) -> bool,
    ) -> Result<Vec<Row>, StoreError>;
    /// Whether the table in `tx` holds every row in `kept` exactly.
    fn holds(&self, tx: &redb::ReadTransaction, kept: &[Row]) -> Result<bool, StoreError>;
}

impl<K: redb::Key + 'static, V: redb::Value + 'static> LibraryTable
    for TableDefinition<'static, K, V>
{
    fn table_name(&self) -> &str {
        TableHandle::name(self)
    }

    fn copy(
        &self,
        from: &redb::ReadTransaction,
        to: &redb::WriteTransaction,
    ) -> Result<(), StoreError> {
        let source = match from.open_table(*self) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(()),
            Err(error) => return Err(db_err(error)),
        };
        let mut target = to.open_table(*self).map_err(db_err)?;
        for row in source.iter().map_err(db_err)? {
            let (key, value) = row.map_err(db_err)?;
            target.insert(key.value(), value.value()).map_err(db_err)?;
        }
        Ok(())
    }

    fn same_in(
        &self,
        a: &redb::ReadTransaction,
        b: &redb::ReadTransaction,
    ) -> Result<bool, StoreError> {
        let open = |tx: &redb::ReadTransaction| match tx.open_table(*self) {
            Ok(table) => Ok(Some(table)),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(error) => Err(db_err(error)),
        };
        let (left, right) = match (open(a)?, open(b)?) {
            (None, None) => return Ok(true),
            (Some(left), Some(right)) => (left, right),
            _ => return Ok(false),
        };
        if left.len().map_err(db_err)? != right.len().map_err(db_err)? {
            return Ok(false);
        }
        for (l, r) in left.iter().map_err(db_err)?.zip(right.iter().map_err(db_err)?) {
            let ((lk, lv), (rk, rv)) = (l.map_err(db_err)?, r.map_err(db_err)?);
            if K::as_bytes(&lk.value()).as_ref() != K::as_bytes(&rk.value()).as_ref()
                || V::as_bytes(&lv.value()).as_ref() != V::as_bytes(&rv.value()).as_ref()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn rows_after(
        &self,
        tx: &redb::ReadTransaction,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Option<Vec<Row>>, StoreError> {
        use std::ops::Bound;

        let table = match tx.open_table(*self) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(error) => return Err(db_err(error)),
        };
        let range = match after {
            Some(key) => table.range((Bound::Excluded(K::from_bytes(key)), Bound::Unbounded)),
            None => table.iter(),
        }
        .map_err(db_err)?;
        let mut rows = Vec::with_capacity(limit);
        for row in range.take(limit) {
            let (key, value) = row.map_err(db_err)?;
            rows.push((
                K::as_bytes(&key.value()).as_ref().to_vec(),
                V::as_bytes(&value.value()).as_ref().to_vec(),
            ));
        }
        Ok(Some(rows))
    }

    fn merge(
        &self,
        tx: &redb::WriteTransaction,
        old: &[Row],
        old_wins: fn(&[u8], &[u8]) -> bool,
    ) -> Result<Vec<Row>, StoreError> {
        let mut table = tx.open_table(*self).map_err(db_err)?;
        let mut kept = Vec::with_capacity(old.len());
        for (key, row) in old {
            let held = table
                .get(K::from_bytes(key))
                .map_err(db_err)?
                .map(|v| V::as_bytes(&v.value()).as_ref().to_vec());
            let chosen = match held {
                Some(held) if !old_wins(row, &held) => held,
                _ => {
                    table.insert(K::from_bytes(key), V::from_bytes(row)).map_err(db_err)?;
                    row.clone()
                }
            };
            kept.push((key.clone(), chosen));
        }
        Ok(kept)
    }

    fn holds(&self, tx: &redb::ReadTransaction, kept: &[Row]) -> Result<bool, StoreError> {
        let table = tx.open_table(*self).map_err(db_err)?;
        for (key, row) in kept {
            match table.get(K::from_bytes(key)).map_err(db_err)? {
                Some(held) if V::as_bytes(&held.value()).as_ref() == row.as_slice() => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
}

/// Every table a library made by this version holds. A table a library
/// holds that is neither here nor moved into a split-off file makes a
/// rebuild refuse rather than drop it, so a new table must be added.
const LIBRARY_TABLES: &[&dyn LibraryTable] = &[&FAVORITES, &ARTISTS, &META, &FOLDERS];

/// The tables a library may still hold from before the split-off files.
fn moved_off() -> impl Iterator<Item = &'static dyn LibraryTable> {
    SPLIT_FILES.iter().flat_map(|split| split.tables.iter().map(|moved| moved.table))
}

/// Replaces the library with a copy holding every table but those named in
/// `dropped`, and hands back the library to use.
///
/// Deleting a table in redb only marks its pages free: the rows stay in the
/// file, and so in the phone's system backup. A copy written from scratch
/// holds none of them. It is written beside the library, read back, and only
/// then renamed over it, so the library file is a complete one at every
/// moment. If anything before the rename fails, the old library is used and
/// the next open tries again; the moved rows are already in their own files
/// either way.
fn rebuild_without(
    library: Database,
    path: &Path,
    dropped: &[&str],
) -> Result<Database, StoreError> {
    let spare = path.with_file_name(format!("{}{REBUILD_SUFFIX}", file_label(path)));
    let carried: Vec<&dyn LibraryTable> = LIBRARY_TABLES
        .iter()
        .copied()
        .chain(moved_off())
        .filter(|table| !dropped.contains(&table.table_name()))
        .collect();
    if let Err(error) =
        only_known_tables(&library).and_then(|()| write_spare(&library, path, &spare, &carried))
    {
        tracing::warn!(%error, "could not rebuild the library without the moved tables; trying again next time");
        if let Err(error) = remove_if_present(&spare) {
            tracing::warn!(%error, "could not remove the unfinished library copy");
        }
        return Ok(library);
    }
    drop(library);
    match checkpoint(Step::Swap)
        .and_then(|()| std::fs::rename(&spare, path).map_err(|e| e.to_string()))
    {
        Err(error) => {
            tracing::warn!(%error, "could not put the rebuilt library in place; trying again next time");
        }
        Ok(()) => {
            if let Some(dir) = path.parent()
                && let Err(error) = sync_dir(dir)
            {
                tracing::warn!(%error, "put the rebuilt library in place but could not sync its directory");
            }
        }
    }
    reopen_library(path)
}

/// How long [`reopen_library`] waits for another copy to let go of the
/// library. A second copy started in the moment the library was closed for
/// the swap takes it, finds [`HISTORY_FILE`] held and exits within a few
/// milliseconds; a second is far more than that.
const REOPEN_PATIENCE: Duration = Duration::from_secs(1);

/// The pause between two tries of [`reopen_library`].
const REOPEN_PAUSE: Duration = Duration::from_millis(50);

/// Opens the library again after the swap, waiting up to
/// [`REOPEN_PATIENCE`] while another copy holds it, so that copy is the one
/// that exits as already running and this one keeps going.
fn reopen_library(path: &Path) -> Result<Database, StoreError> {
    let deadline = Instant::now() + REOPEN_PATIENCE;
    loop {
        match open_database(path) {
            Err(StoreError::AlreadyOpen(_)) if Instant::now() < deadline => {
                std::thread::sleep(REOPEN_PAUSE);
            }
            result => return result,
        }
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Refuses, before anything is copied, a library holding a table a rebuild
/// would not know what to do with.
fn only_known_tables(library: &Database) -> Result<(), StoreError> {
    let tx = library.begin_read().map_err(db_err)?;
    let known: Vec<&str> =
        LIBRARY_TABLES.iter().copied().chain(moved_off()).map(|t| t.table_name()).collect();
    for table in tx.list_tables().map_err(db_err)? {
        let name = table.name();
        if !known.contains(&name) {
            return Err(db_err(format!("the library holds a table it does not know: {name}")));
        }
    }
    if tx.list_multimap_tables().map_err(db_err)?.next().is_some() {
        return Err(db_err("the library holds a multimap table it does not know"));
    }
    Ok(())
}

/// Writes a copy of `library`'s `tables` to `spare`, checks it holds the
/// same rows, gives it the library's mode and syncs it.
fn write_spare(
    library: &Database,
    path: &Path,
    spare: &Path,
    tables: &[&dyn LibraryTable],
) -> Result<(), StoreError> {
    #[cfg(test)]
    COPIES_STARTED.set(COPIES_STARTED.get() + 1);
    let spare_err = |e: std::io::Error| StoreError::Open(format!("{}: {e}", file_label(spare)));
    remove_if_present(spare).map_err(spare_err)?;
    let from = library.begin_read().map_err(db_err)?;
    {
        let target = open_database(spare)?;
        let to = begin_write(&target)?;
        for table in tables {
            table.copy(&from, &to)?;
        }
        to.commit().map_err(db_err)?;
        #[cfg(test)]
        alter_copy_for_test(&target)?;
    }
    let target = open_database(spare)?;
    let copy = target.begin_read().map_err(db_err)?;
    for table in tables {
        if !table.same_in(&from, &copy)? {
            return Err(db_err(format!("the copy of {} did not read back", table.table_name())));
        }
    }
    drop(copy);
    drop(target);
    if let Ok(permissions) = std::fs::metadata(path).map(|m| m.permissions()) {
        // The library keeps whatever mode its owner gave it.
        std::fs::set_permissions(spare, permissions).map_err(spare_err)?;
    }
    open_for_sync(spare).and_then(|f| f.sync_all()).map_err(spare_err)?;
    Ok(())
}

/// Changes one favorite in a freshly written copy when a test asks for a
/// copy that does not read back.
#[cfg(test)]
fn alter_copy_for_test(copy: &Database) -> Result<(), StoreError> {
    if FAIL_AT.get() != Some(Step::CopyDiffers) {
        return Ok(());
    }
    let tx = begin_write(copy)?;
    {
        let mut favorites = tx.open_table(FAVORITES).map_err(db_err)?;
        let first = favorites.first().map_err(db_err)?.map(|(id, _)| id.value());
        if let Some(id) = first {
            favorites.insert(id, "altered").map_err(db_err)?;
        }
    }
    tx.commit().map_err(db_err)
}

/// Which file a table lives in, so an error names the right one.
#[derive(Debug, Clone, Copy)]
enum File {
    Library,
    History,
    Cache,
}

impl File {
    fn attribute<T>(self, result: Result<T, StoreError>) -> Result<T, StoreError> {
        match (self, result) {
            (File::History, Err(StoreError::Database(reason))) => Err(StoreError::History(reason)),
            (File::Cache, Err(StoreError::Database(reason))) => Err(StoreError::Cache(reason)),
            (_, result) => result,
        }
    }

    fn run<T>(self, body: impl FnOnce() -> Result<T, StoreError>) -> Result<T, StoreError> {
        self.attribute(body())
    }
}

impl Store {
    /// OS 표준 애플리케이션 데이터 디렉터리에 연다.
    pub fn open_default() -> Result<Self, StoreError> {
        Self::open(data_dir()?.join(LIBRARY_FILE))
    }

    /// Opens the library at `path`, the reading history in [`HISTORY_FILE`]
    /// and the cards and words in [`CACHE_FILE`] beside it, creating any
    /// that is missing. One library per directory: the other files are
    /// named, not derived from `path`.
    ///
    /// Rows a library from before the split still holds are moved into
    /// their files, and the library is then rebuilt once without them.
    ///
    /// The library opens whenever its own file is fine. If the history or
    /// the cache cannot be opened or moved, their calls return
    /// [`StoreError::History`] or [`StoreError::Cache`] until the next
    /// open, which tries again.
    ///
    /// # Errors
    ///
    /// [`StoreError::AlreadyOpen`] if another copy of the program holds the
    /// library, [`HISTORY_FILE`] or [`CACHE_FILE`], [`StoreError::Open`] if
    /// `path` names one of those two files or the library file cannot be
    /// opened, [`StoreError::NewerSchema`] if a newer version wrote it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(split) = SPLIT_FILES
            .iter()
            .find(|split| path.file_name() == Some(std::ffi::OsStr::new(split.name)))
        {
            return Err(StoreError::Open(format!(
                "{} is kept beside a library and cannot be opened as one",
                split.name
            )));
        }
        let db = open_database(&path)?;
        init_library_schema(&db)?;
        let history = settle(&db, &path.with_file_name(HISTORY_FILE), &HISTORY_SPLIT)?;
        let cache = settle(&db, &path.with_file_name(CACHE_FILE), &CACHE_SPLIT)?;
        let dropped: Vec<&str> = history.moved.iter().chain(&cache.moved).copied().collect();
        let db = if dropped.is_empty() { db } else { rebuild_without(db, &path, &dropped)? };
        let store = Self { db, history: history.file, cache: cache.file, path };
        store.move_folders_off_the_favorites()?;
        Ok(store)
    }

    /// Carries shelves written by the version that kept them on the starred
    /// row over to the table that holds them now.
    ///
    /// A shelf is a property of the work: the downloads screen shows the same
    /// ones, and un-starring something should not empty the shelf it was on.
    /// Runs once and leaves a note saying so.
    fn move_folders_off_the_favorites(&self) -> Result<(), StoreError> {
        {
            let tx = self.db.begin_read().map_err(db_err)?;
            let meta = tx.open_table(META).map_err(db_err)?;
            if meta.get("folders_moved").map_err(db_err)?.is_some() {
                return Ok(());
            }
        }
        let stale: Vec<Favorite> = self.list(FAVORITES)?;
        let tx = begin_write(&self.db)?;
        {
            let mut folders = tx.open_table(FOLDERS).map_err(db_err)?;
            for favorite in &stale {
                if let Some(name) = favorite.folder.as_deref()
                    && folders.get(favorite.summary.id).map_err(db_err)?.is_none()
                {
                    folders.insert(favorite.summary.id, name).map_err(db_err)?;
                }
            }
            let mut meta = tx.open_table(META).map_err(db_err)?;
            meta.insert("folders_moved", "1").map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    // --- 즐겨찾기 ---

    pub fn add_favorite(&self, summary: Summary) -> Result<Favorite, StoreError> {
        // 이미 있으면 추가 시각을 유지한다. 다시 누른다고 목록 맨 위로 튀어
        // 오르면 사용자가 정리해둔 순서가 흐트러진다.
        let existing = self.favorite(summary.id)?;
        let added_at = match &existing {
            Some(existing) => existing.added_at,
            None => now_millis(),
        };
        let favorite = Favorite { summary, added_at, folder: existing.and_then(|e| e.folder) };
        self.put(FAVORITES, favorite.summary.id, &favorite)?;
        Ok(favorite)
    }

    pub fn remove_favorite(&self, id: i32) -> Result<bool, StoreError> {
        self.delete(FAVORITES, id)
    }

    pub fn favorite(&self, id: i32) -> Result<Option<Favorite>, StoreError> {
        self.get(FAVORITES, id)
    }

    /// 최근에 추가한 것부터.
    pub fn favorites(&self) -> Result<Vec<Favorite>, StoreError> {
        let mut all: Vec<Favorite> = self.list(FAVORITES)?;
        let shelves = self.folder_map()?;
        for favorite in &mut all {
            favorite.folder = shelves.get(&favorite.summary.id).cloned();
        }
        all.sort_unstable_by_key(|f| std::cmp::Reverse(f.added_at));
        Ok(all)
    }

    /// Moves one onto a shelf, or off every shelf with `None`.
    ///
    /// Renaming or emptying a folder is this, done to each work in it: there
    /// is no folder apart from the works that name one, so none is left
    /// behind empty.
    pub fn set_folder(&self, id: i32, folder: Option<&str>) -> Result<Option<String>, StoreError> {
        let folder = folder.and_then(tidy_shelf);
        let folder = folder.as_deref();
        let tx = begin_write(&self.db)?;
        {
            let mut meta = tx.open_table(META).map_err(db_err)?;
            let mut t = tx.open_table(FOLDERS).map_err(db_err)?;
            match folder {
                Some(name) => {
                    // Filing something on a shelf nobody made makes the
                    // shelf, in the same commit: two of these at once used to
                    // read the same list of shelves and write it back over
                    // each other, losing one.
                    declare_within(&mut meta, |names| {
                        if names.iter().any(|held| held == name) {
                            return false;
                        }
                        names.push(name.to_string());
                        true
                    })?;
                    t.insert(id, name).map_err(db_err)?;
                }
                None => {
                    t.remove(id).map_err(db_err)?;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(folder.map(str::to_string))
    }

    pub fn folder(&self, id: i32) -> Result<Option<String>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(FOLDERS) else { return Ok(None) };
        Ok(t.get(id).map_err(db_err)?.map(|v| v.value().to_string()))
    }

    /// Every filed work, for a screen that is about to draw a list of them.
    pub fn folder_map(&self) -> Result<std::collections::HashMap<i32, String>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(FOLDERS) else { return Ok(Default::default()) };
        let mut out = std::collections::HashMap::new();
        for row in t.iter().map_err(db_err)? {
            let (id, name) = row.map_err(db_err)?;
            out.insert(id.value(), name.value().to_string());
        }
        Ok(out)
    }

    /// The shelves there are, and how much is on each.
    ///
    /// A shelf exists because the reader made one, not because something is
    /// on it: emptying it leaves it there to put the next thing on.
    pub fn folders(&self) -> Result<Vec<(String, usize)>, StoreError> {
        let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
        let filed: Vec<String> = self.folder_map()?.into_values().collect();
        // A shelf inside another one implies the one it is inside, even where
        // that was never made on its own: filing something on `읽을 것/단편`
        // has to leave `읽을 것` somewhere to be found.
        for name in self.declared_folders()?.into_iter().chain(filed.iter().cloned()) {
            for upto in ancestry(&name) {
                counts.entry(upto).or_default();
            }
        }
        // A shelf counts what is on it and what is on the shelves inside it,
        // which is what the row saying `읽을 것 12` has to mean for the list it
        // then shows.
        for name in &filed {
            for upto in ancestry(name) {
                *counts.entry(upto).or_default() += 1;
            }
        }
        Ok(counts.into_iter().collect())
    }

    fn declared_folders(&self) -> Result<Vec<String>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(META) else { return Ok(Vec::new()) };
        read_declared(&t)
    }

    /// Makes an empty shelf, so a reader can set up where things go before
    /// deciding what goes there.
    pub fn add_folder(&self, name: &str) -> Result<bool, StoreError> {
        let Some(name) = tidy_shelf(name) else { return Ok(false) };
        let name = name.as_str();
        let tx = begin_write(&self.db)?;
        let made = {
            let mut meta = tx.open_table(META).map_err(db_err)?;
            declare_within(&mut meta, |names| {
                if names.iter().any(|held| held == name) {
                    return false;
                }
                names.push(name.to_string());
                true
            })?
        };
        tx.commit().map_err(db_err)?;
        Ok(made)
    }

    /// Takes a shelf away, and everything off it. The works stay.
    ///
    /// One commit: the list and the works that name the shelf have to change
    /// together, or a failure halfway leaves a shelf that is gone from the
    /// list and still named by its works - which brings it back.
    pub fn remove_folder(&self, name: &str) -> Result<(), StoreError> {
        let tx = begin_write(&self.db)?;
        {
            let mut meta = tx.open_table(META).map_err(db_err)?;
            declare_within(&mut meta, |names| {
                names.retain(|held| !within(held, name));
                true
            })?;
            let mut folders = tx.open_table(FOLDERS).map_err(db_err)?;
            for id in on_shelf(&folders, name)? {
                folders.remove(id).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Calls a shelf something else, taking everything on it along.
    pub fn rename_folder(&self, from: &str, to: &str) -> Result<bool, StoreError> {
        let Some(to) = tidy_shelf(to).filter(|to| to != from) else { return Ok(false) };
        // Renaming a shelf renames the ones inside it, which keep their own
        // names: `읽을 것/단편` follows `읽을 것` to `나중에/단편`.
        let renamed = |held: &str| match held.strip_prefix(from) {
            Some("") => Some(to.clone()),
            Some(rest) if rest.starts_with('/') => Some(format!("{to}{rest}")),
            _ => None,
        };
        let tx = begin_write(&self.db)?;
        {
            let mut meta = tx.open_table(META).map_err(db_err)?;
            declare_within(&mut meta, |names| {
                let mut moved: Vec<String> =
                    names.iter().filter_map(|held| renamed(held)).collect();
                names.retain(|held| !within(held, from) && !moved.contains(held));
                names.append(&mut moved);
                true
            })?;
            let mut folders = tx.open_table(FOLDERS).map_err(db_err)?;
            let mut moves = Vec::new();
            for id in on_shelf(&folders, from)? {
                let was = folders.get(id).map_err(db_err)?.map(|on| on.value().to_string());
                if let Some(now) = was.as_deref().and_then(renamed) {
                    moves.push((id, now));
                }
            }
            for (id, now) in moves {
                folders.insert(id, now.as_str()).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(true)
    }

    // --- 작가 팔로우 ---

    /// Names are stored lower case: hitomi's own spelling varies by upload.
    pub fn follow_artist(&self, name: &str) -> Result<bool, StoreError> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(false);
        }
        let tx = begin_write(&self.db)?;
        {
            let mut artists = tx.open_table(ARTISTS).map_err(db_err)?;
            if artists.get(key.as_str()).map_err(db_err)?.is_none() {
                artists.insert(key.as_str(), now_millis()).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(true)
    }

    pub fn unfollow_artist(&self, name: &str) -> Result<bool, StoreError> {
        let key = name.trim().to_lowercase();
        let tx = begin_write(&self.db)?;
        let existed;
        {
            let mut artists = tx.open_table(ARTISTS).map_err(db_err)?;
            existed = artists.remove(key.as_str()).map_err(db_err)?.is_some();
        }
        tx.commit().map_err(db_err)?;
        Ok(existed)
    }

    pub fn follows_artist(&self, name: &str) -> Result<bool, StoreError> {
        let key = name.trim().to_lowercase();
        let tx = self.db.begin_read().map_err(db_err)?;
        let artists = tx.open_table(ARTISTS).map_err(db_err)?;
        Ok(artists.get(key.as_str()).map_err(db_err)?.is_some())
    }

    /// Most recently followed first.
    pub fn followed_artists(&self) -> Result<Vec<String>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let artists = tx.open_table(ARTISTS).map_err(db_err)?;
        let mut all = Vec::new();
        for row in artists.iter().map_err(db_err)? {
            let (key, value) = row.map_err(db_err)?;
            all.push((value.value(), key.value().to_string()));
        }
        all.sort_unstable_by_key(|(at, _)| std::cmp::Reverse(*at));
        Ok(all.into_iter().map(|(_, name)| name).collect())
    }

    // --- 읽음 기록 ---

    /// 진행 상황을 기록한다. 같은 갤러리를 다시 열면 갱신된다.
    pub fn record_progress(
        &self,
        summary: Summary,
        last_page: usize,
    ) -> Result<HistoryEntry, StoreError> {
        let entry = HistoryEntry { summary, last_seen_at: now_millis(), last_page };
        self.put(HISTORY, entry.summary.id, &entry)?;
        Ok(entry)
    }

    pub fn history_entry(&self, id: i32) -> Result<Option<HistoryEntry>, StoreError> {
        self.get(HISTORY, id)
    }

    /// Every work the reading history names, in no particular order, a row
    /// that does not parse included: it still says the work was read.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when the history file is unavailable.
    pub fn history_ids(&self) -> Result<Vec<i32>, StoreError> {
        let (db, file) = self.database_for(HISTORY)?;
        file.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let table = tx.open_table(HISTORY).map_err(db_err)?;
            let mut ids = Vec::new();
            for row in table.iter().map_err(db_err)? {
                ids.push(row.map_err(db_err)?.0.value());
            }
            Ok(ids)
        })
    }

    /// Notes that `id` was read while its mark could not be written in the
    /// dialogue index, so the next open of the index writes it.
    ///
    /// # Errors
    ///
    /// When the library cannot be written.
    pub fn owe_reading_mark(&self, id: i32) -> Result<(), StoreError> {
        if self.reading_marks_owed()?.contains(&id) {
            return Ok(());
        }
        self.change_marks_owed(|owed| {
            if !owed.contains(&id) {
                owed.push(id);
            }
        })
    }

    /// The works [`Self::owe_reading_mark`] noted and no open has settled.
    ///
    /// # Errors
    ///
    /// When the library cannot be read, its meta table included: only a
    /// library without one owes nothing, so a caller can refuse instead.
    pub fn reading_marks_owed(&self) -> Result<Vec<i32>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let meta = match tx.open_table(META) {
            Ok(meta) => meta,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(err) => return Err(db_err(err)),
        };
        read_marks_owed(&meta)
    }

    /// Forgets the owed marks of `ids`, once an open has written them.
    ///
    /// # Errors
    ///
    /// When the library cannot be written.
    pub fn settle_reading_marks(&self, ids: &[i32]) -> Result<(), StoreError> {
        self.change_marks_owed(|owed| owed.retain(|id| !ids.contains(id)))
    }

    fn change_marks_owed(&self, change: impl FnOnce(&mut Vec<i32>)) -> Result<(), StoreError> {
        let tx = begin_write(&self.db)?;
        {
            let mut meta = tx.open_table(META).map_err(db_err)?;
            let mut owed = read_marks_owed(&meta)?;
            change(&mut owed);
            if owed.is_empty() {
                meta.remove(READING_MARKS_OWED).map_err(db_err)?;
            } else {
                let json = serde_json::to_string(&owed)?;
                meta.insert(READING_MARKS_OWED, json.as_str()).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// 최근에 본 것부터.
    pub fn history(&self) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut all: Vec<HistoryEntry> = self.list(HISTORY)?;
        all.sort_unstable_by_key(|h| std::cmp::Reverse(h.last_seen_at));
        Ok(all)
    }

    /// Empties the reading history, in the library's old table as well
    /// while one is left, so the next open has nothing to bring back, and
    /// removes the files set aside in [`HISTORY_SET_ASIDE_DIR`]. A file that
    /// cannot be removed is logged and does not fail the clear.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when the history file is unavailable, after
    /// the old table has been emptied all the same: the file may still hold
    /// rows, so the history is not reported cleared.
    pub fn clear_history(&self) -> Result<(), StoreError> {
        self.empty_old_table(HISTORY)?;
        self.remove_set_aside(HISTORY_SET_ASIDE_DIR);
        let history = self.history_database()?;
        File::History.attribute(empty_history_in(history))
    }

    /// Empties a table the library still holds from before the split-off
    /// files, if it has it.
    ///
    /// The table is emptied, not deleted: while it is there the next open
    /// rebuilds the library, which is what takes the old rows out of the
    /// file.
    fn empty_old_table(
        &self,
        table: TableDefinition<'static, i32, &'static str>,
    ) -> Result<(), StoreError> {
        let tx = begin_write(&self.db)?;
        let present = tx.list_tables().map_err(db_err)?.any(|t| t.name() == table.name());
        if !present {
            tx.abort().map_err(db_err)?;
            return Ok(());
        }
        tx.open_table(table).map_err(db_err)?.retain(|_, _| false).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Removes what [`set_aside`] moved into the folder `dir_name` beside
    /// the library, as far as it can.
    fn remove_set_aside(&self, dir_name: &str) {
        let dir = self.path.with_file_name(dir_name);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                tracing::warn!(%error, dir = dir_name, "could not list a set-aside folder to clear it");
                return;
            }
        };
        for entry in entries {
            if let Err(error) = entry.and_then(|entry| std::fs::remove_file(entry.path())) {
                tracing::warn!(%error, dir = dir_name, "could not remove a set-aside file");
            }
        }
    }

    /// The history file, or why it is unavailable since the store opened.
    fn history_database(&self) -> Result<&Database, StoreError> {
        self.history
            .as_ref()
            .map_err(|reason| StoreError::History(format!("unavailable: {reason}")))
    }

    /// The cache file, or why it is unavailable since the store opened.
    fn cache_database(&self) -> Result<&Database, StoreError> {
        self.cache.as_ref().map_err(|reason| StoreError::Cache(format!("unavailable: {reason}")))
    }

    // --- reading traces ---

    /// Recent searches, kept result lists and scroll places.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when [`HISTORY_FILE`] is unavailable or fails.
    pub fn traces(&self) -> Result<Traces, StoreError> {
        let db = self.history_database()?;
        File::History.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let table = tx.open_table(TRACES).map_err(db_err)?;
            Ok(Traces {
                searches: list_row(&table, SEARCHES_ROW)?,
                results: text_row(&table, RESULTS_ROW)?,
                scroll: list_row(&table, SCROLL_ROW)?,
            })
        })
    }

    /// Puts `query`, trimmed, first in the recent searches, once, and hands
    /// back the list. An empty query changes nothing.
    ///
    /// Read and written in one transaction, so two windows searching at
    /// once both end up in the list.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when [`HISTORY_FILE`] is unavailable or fails.
    pub fn remember_search(&self, query: &str) -> Result<Vec<String>, StoreError> {
        let asked = query.trim();
        self.write_traces(|table| {
            let mut searches: Vec<String> = list_row(table, SEARCHES_ROW)?;
            if asked.is_empty() {
                return Ok(searches);
            }
            searches.retain(|row| row != asked);
            searches.insert(0, asked.to_string());
            searches.truncate(RECENT_SEARCHES_KEPT);
            put_row(table, SEARCHES_ROW, &searches)?;
            Ok(searches)
        })
    }

    /// Takes `query` out of the recent searches, or all of them when
    /// `None`, and hands back what is left.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when [`HISTORY_FILE`] is unavailable or fails.
    pub fn forget_searches(&self, query: Option<&str>) -> Result<Vec<String>, StoreError> {
        self.write_traces(|table| {
            let mut searches: Vec<String> = list_row(table, SEARCHES_ROW)?;
            match query {
                Some(query) => searches.retain(|row| row != query),
                None => searches.clear(),
            }
            put_row(table, SEARCHES_ROW, &searches)?;
            Ok(searches)
        })
    }

    /// Replaces the kept result lists with `rows`, the page's JSON text.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when [`HISTORY_FILE`] is unavailable or fails.
    pub fn keep_results(&self, rows: &str) -> Result<(), StoreError> {
        self.write_traces(|table| {
            table.insert(RESULTS_ROW, rows).map_err(db_err)?;
            Ok(())
        })
    }

    /// Records where the screen `key` was left. The place written longest
    /// ago goes once more than [`SCROLL_PLACES_KEPT`] are kept.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when [`HISTORY_FILE`] is unavailable or fails.
    pub fn mark_scroll(&self, key: &str, y: u32) -> Result<(), StoreError> {
        self.write_traces(|table| {
            let mut places: Vec<(String, u32)> = list_row(table, SCROLL_ROW)?;
            places.retain(|(stored, _)| stored != key);
            places.push((key.to_string(), y));
            let over = places.len().saturating_sub(SCROLL_PLACES_KEPT);
            places.drain(..over);
            put_row(table, SCROLL_ROW, &places)
        })
    }

    /// Adds traces kept somewhere else, such as the page's own storage
    /// from before this table or a backup, to the stored ones, in one
    /// transaction, and hands back the result.
    ///
    /// What is stored wins: incoming searches go after the stored ones and
    /// only if not already there, incoming scroll places only for screens
    /// with none, incoming results only when none are kept. Taking the same
    /// traces in twice is the same as once, so an interrupted move can
    /// simply be run again.
    ///
    /// # Errors
    ///
    /// [`StoreError::History`] when [`HISTORY_FILE`] is unavailable or fails.
    pub fn take_in_traces(&self, incoming: &Traces) -> Result<Traces, StoreError> {
        self.write_traces(|table| {
            let mut searches: Vec<String> = list_row(table, SEARCHES_ROW)?;
            for query in &incoming.searches {
                let asked = query.trim();
                if !asked.is_empty() && !searches.iter().any(|row| row == asked) {
                    searches.push(asked.to_string());
                }
            }
            searches.truncate(RECENT_SEARCHES_KEPT);
            put_row(table, SEARCHES_ROW, &searches)?;

            let mut scroll: Vec<(String, u32)> = list_row(table, SCROLL_ROW)?;
            let fresh: Vec<(String, u32)> = incoming
                .scroll
                .iter()
                .filter(|(key, _)| !scroll.iter().any(|(stored, _)| stored == key))
                .cloned()
                .collect();
            // Taken-in places are older than any stored one, so they go
            // first and are the first to be dropped.
            scroll.splice(0..0, fresh);
            let over = scroll.len().saturating_sub(SCROLL_PLACES_KEPT);
            scroll.drain(..over);
            put_row(table, SCROLL_ROW, &scroll)?;

            let results = match text_row(table, RESULTS_ROW)? {
                Some(stored) => Some(stored),
                None => match &incoming.results {
                    Some(rows) => {
                        table.insert(RESULTS_ROW, rows.as_str()).map_err(db_err)?;
                        Some(rows.clone())
                    }
                    None => None,
                },
            };
            Ok(Traces { searches, results, scroll })
        })
    }

    /// Runs `body` on the traces table in one write transaction of the
    /// history file.
    fn write_traces<T>(
        &self,
        body: impl FnOnce(&mut redb::Table<'_, &'static str, &'static str>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let db = self.history_database()?;
        File::History.run(|| {
            let tx = begin_write(db)?;
            let out = {
                let mut table = tx.open_table(TRACES).map_err(db_err)?;
                body(&mut table)?
            };
            tx.commit().map_err(db_err)?;
            Ok(out)
        })
    }

    // --- hidden tags ---

    /// Tags the reader never wants to see, whatever they asked for.
    ///
    /// hitomi's own screens have no such thing, so a reader who does not want
    /// one kind of work had to read past it every time. Kept here rather than
    /// in the address because it is a standing answer, not one search.
    pub fn hidden_tags(&self) -> Result<Vec<String>, StoreError> {
        self.tags("hidden_tags")
    }

    pub fn set_hidden_tags(&self, tags: &[String]) -> Result<Vec<String>, StoreError> {
        self.set_tags("hidden_tags", tags)
    }

    /// Tags the first screen keeps to, any one of them being enough.
    ///
    /// What a reader with a standing taste opens the program to, instead of
    /// every work hitomi has. Only browsing is narrowed by it: a search is the
    /// reader asking for something in particular.
    pub fn home_tags(&self) -> Result<Vec<String>, StoreError> {
        self.tags("home_tags")
    }

    pub fn set_home_tags(&self, tags: &[String]) -> Result<Vec<String>, StoreError> {
        self.set_tags("home_tags", tags)
    }

    fn tags(&self, key: &str) -> Result<Vec<String>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(META) else { return Ok(Vec::new()) };
        match t.get(key).map_err(db_err)? {
            Some(v) => Ok(serde_json::from_str(v.value())?),
            None => Ok(Vec::new()),
        }
    }

    fn set_tags(&self, key: &str, tags: &[String]) -> Result<Vec<String>, StoreError> {
        // Lower case and deduplicated, because that is how they are looked up
        // and a list with `Yaoi` and `yaoi` in it hides one thing twice.
        let mut cleaned: Vec<String> = Vec::new();
        for tag in tags {
            let tag = tag.trim().to_lowercase();
            if !tag.is_empty() && !cleaned.contains(&tag) {
                cleaned.push(tag);
            }
        }
        let json = serde_json::to_string(&cleaned)?;
        let tx = begin_write(&self.db)?;
        {
            let mut t = tx.open_table(META).map_err(db_err)?;
            t.insert(key, json.as_str()).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(cleaned)
    }

    // --- updates ---

    /// Whether tsuburu asks for a newer version as it starts. On until the
    /// reader turns it off: the asking is one request and fetches nothing.
    pub fn checks_for_updates_at_start(&self) -> Result<bool, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(META) else { return Ok(true) };
        Ok(t.get(CHECK_UPDATES_AT_START).map_err(db_err)?.is_none_or(|v| v.value() != "off"))
    }

    pub fn set_checks_for_updates_at_start(&self, on: bool) -> Result<(), StoreError> {
        let tx = begin_write(&self.db)?;
        {
            let mut t = tx.open_table(META).map_err(db_err)?;
            t.insert(CHECK_UPDATES_AT_START, if on { "on" } else { "off" }).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    // --- remembered cards ---

    /// What a work looked like the last time it was drawn.
    ///
    /// Every cache the program keeps otherwise lives in memory, so closing it
    /// threw away everything it had learned and the next launch asked hitomi
    /// for all of it again - measured at 1.8 s for one screen of twenty-five
    /// on a wired desktop, and the larger part of the ten seconds a phone was
    /// waiting. A gallery's title and tags do not change, so they are kept.
    ///
    /// The caller decides what a row means and how old is too old; this
    /// stores and returns the text.
    pub fn remembered_card(&self, id: i32) -> Result<Option<String>, StoreError> {
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let t = match tx.open_table(CARDS) {
                Ok(t) => t,
                // Nothing has been remembered yet, which is not a failure.
                Err(_) => return Ok(None),
            };
            Ok(t.get(id).map_err(db_err)?.map(|v| v.value().to_string()))
        })
    }

    /// Writes a page of cards in one commit.
    ///
    /// A commit is an fsync, and a page of results that hitomi answered cold
    /// is fifty of them: measured at 206 ms against 4 ms for the same rows
    /// written together, and worse on a phone's flash.
    pub fn remember_cards<'a>(
        &self,
        cards: impl IntoIterator<Item = (i32, &'a str)>,
    ) -> Result<(), StoreError> {
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = begin_write(db)?;
            {
                let mut t = tx.open_table(CARDS).map_err(db_err)?;
                for (id, json) in cards {
                    t.insert(id, json).map_err(db_err)?;
                }
            }
            tx.commit().map_err(db_err)
        })
    }

    /// What hitomi was found to carry a word under, as it was written down.
    ///
    /// Offering a word means knowing whether hitomi has it about a woman, a
    /// man, or nobody, and how many works each has - which is three small
    /// requests per word, most of them answering "no such list". The answer
    /// does not change often, so it is asked once and kept: after the first
    /// time a word is offered, suggesting it costs nothing.
    pub fn known_words(&self, words: &[String]) -> Result<Vec<(String, String)>, StoreError> {
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let Ok(t) = tx.open_table(WORDS) else { return Ok(Vec::new()) };
            let mut out = Vec::new();
            for word in words {
                if let Some(found) = t.get(word.as_str()).map_err(db_err)? {
                    out.push((word.clone(), found.value().to_string()));
                }
            }
            Ok(out)
        })
    }

    /// Writes down what a round of asking found, in one commit.
    pub fn learn_words<'a>(
        &self,
        words: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<(), StoreError> {
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = begin_write(db)?;
            {
                let mut t = tx.open_table(WORDS).map_err(db_err)?;
                for (word, found) in words {
                    t.insert(word, found).map_err(db_err)?;
                }
            }
            tx.commit().map_err(db_err)
        })
    }

    /// Every card kept from browsing, as the JSON it was stored as.
    ///
    /// The names in them are the only vocabulary of artists this machine has
    /// without a metadata snapshot: hitomi publishes no list of who draws for
    /// it, so what the reader has already seen is what can be suggested.
    pub fn kept_cards(&self) -> Result<Vec<String>, StoreError> {
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let Ok(t) = tx.open_table(CARDS) else { return Ok(Vec::new()) };
            let mut out = Vec::new();
            for row in t.iter().map_err(db_err)? {
                out.push(row.map_err(db_err)?.1.value().to_string());
            }
            Ok(out)
        })
    }

    /// How many are held, and throwing them away. Offered in settings because
    /// this is the one thing here that grows without the reader asking it to.
    pub fn remembered_cards(&self) -> Result<usize, StoreError> {
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let Ok(t) = tx.open_table(CARDS) else { return Ok(0) };
            Ok(t.len().map_err(db_err)? as usize)
        })
    }

    /// Throws away every kept card, in the library's old table as well while
    /// one is left, so the next open has nothing to bring back, and removes
    /// the files set aside in [`CACHE_SET_ASIDE_DIR`]. Returns how many the
    /// cache file held.
    ///
    /// # Errors
    ///
    /// [`StoreError::Cache`] when the cache file is unavailable, after the
    /// old table has been emptied all the same.
    pub fn forget_cards(&self) -> Result<usize, StoreError> {
        self.empty_old_table(CARDS)?;
        self.remove_set_aside(CACHE_SET_ASIDE_DIR);
        let db = self.cache_database()?;
        File::Cache.run(|| {
            let tx = begin_write(db)?;
            let held = {
                let mut t = tx.open_table(CARDS).map_err(db_err)?;
                let held = t.len().map_err(db_err)? as usize;
                t.retain(|_, _| false).map_err(db_err)?;
                held
            };
            tx.commit().map_err(db_err)?;
            Ok(held)
        })
    }

    // --- 공통 ---

    /// The file a table lives in. `put`, `get`, `delete` and `list` pick it
    /// here; code that opens `HISTORY` by hand must use the history file, as
    /// a write into the library's table would be moved on the next open.
    fn database_for(
        &self,
        table: TableDefinition<i32, &'static str>,
    ) -> Result<(&Database, File), StoreError> {
        if table.name() == HISTORY.name() {
            Ok((self.history_database()?, File::History))
        } else {
            Ok((&self.db, File::Library))
        }
    }

    fn put<T: Serialize>(
        &self,
        table: TableDefinition<i32, &'static str>,
        id: i32,
        value: &T,
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(value)?;
        let (db, file) = self.database_for(table)?;
        file.run(|| {
            let tx = begin_write(db)?;
            tx.open_table(table).map_err(db_err)?.insert(id, json.as_str()).map_err(db_err)?;
            tx.commit().map_err(db_err)
        })
    }

    fn get<T: for<'de> Deserialize<'de>>(
        &self,
        table: TableDefinition<i32, &'static str>,
        id: i32,
    ) -> Result<Option<T>, StoreError> {
        let (db, file) = self.database_for(table)?;
        file.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let t = tx.open_table(table).map_err(db_err)?;
            match t.get(id).map_err(db_err)? {
                Some(v) => Ok(Some(serde_json::from_str(v.value())?)),
                None => Ok(None),
            }
        })
    }

    fn delete(
        &self,
        table: TableDefinition<i32, &'static str>,
        id: i32,
    ) -> Result<bool, StoreError> {
        let (db, file) = self.database_for(table)?;
        file.run(|| {
            let tx = begin_write(db)?;
            let existed =
                tx.open_table(table).map_err(db_err)?.remove(id).map_err(db_err)?.is_some();
            tx.commit().map_err(db_err)?;
            Ok(existed)
        })
    }

    fn list<T: for<'de> Deserialize<'de>>(
        &self,
        table: TableDefinition<i32, &'static str>,
    ) -> Result<Vec<T>, StoreError> {
        let (db, file) = self.database_for(table)?;
        file.run(|| {
            let tx = db.begin_read().map_err(db_err)?;
            let t = tx.open_table(table).map_err(db_err)?;
            let mut out = Vec::new();
            for row in t.iter().map_err(db_err)? {
                let (_, value) = row.map_err(db_err)?;
                // 한 줄이 깨졌다고 목록 전체를 버리지 않는다.
                match serde_json::from_str(value.value()) {
                    Ok(parsed) => out.push(parsed),
                    Err(err) => tracing::warn!(%err, "skipping an unreadable library record"),
                }
            }
            Ok(out)
        })
    }
}

/// The text of one traces row, if it has been written.
fn text_row(
    table: &impl ReadableTable<&'static str, &'static str>,
    row: &str,
) -> Result<Option<String>, StoreError> {
    Ok(table.get(row).map_err(db_err)?.map(|value| value.value().to_string()))
}

/// One traces row read as a list. A row that does not read is taken as
/// empty rather than failing every search after it; the next write
/// replaces it.
fn list_row<T: for<'de> Deserialize<'de>>(
    table: &impl ReadableTable<&'static str, &'static str>,
    row: &str,
) -> Result<Vec<T>, StoreError> {
    let Some(text) = text_row(table, row)? else { return Ok(Vec::new()) };
    Ok(serde_json::from_str(&text).unwrap_or_else(|error| {
        tracing::warn!(%error, row, "skipping an unreadable traces row");
        Vec::new()
    }))
}

fn put_row<T: Serialize>(
    table: &mut redb::Table<'_, &'static str, &'static str>,
    row: &str,
    value: &T,
) -> Result<(), StoreError> {
    let json = serde_json::to_string(value)?;
    table.insert(row, json.as_str()).map_err(db_err)?;
    Ok(())
}

/// Empties the history table of `db`.
fn empty_history_in(db: &Database) -> Result<(), StoreError> {
    let tx = begin_write(db)?;
    tx.open_table(HISTORY).map_err(db_err)?.retain(|_, _| false).map_err(db_err)?;
    tx.commit().map_err(db_err)
}

/// The works owed a reading mark, from a meta table that is already open.
fn read_marks_owed(
    meta: &impl ReadableTable<&'static str, &'static str>,
) -> Result<Vec<i32>, StoreError> {
    match meta.get(READING_MARKS_OWED).map_err(db_err)? {
        Some(json) => Ok(serde_json::from_str(json.value())?),
        None => Ok(Vec::new()),
    }
}

/// The shelves that have been made, from a table that is already open.
fn read_declared(
    meta: &impl redb::ReadableTable<&'static str, &'static str>,
) -> Result<Vec<String>, StoreError> {
    match meta.get("folders").map_err(db_err)? {
        Some(v) => Ok(serde_json::from_str(v.value())?),
        None => Ok(Vec::new()),
    }
}

/// Reads the list of shelves, lets `change` edit it, and writes it back -
/// all inside the caller's transaction.
///
/// Read and write used to be two transactions, so two readers making a shelf
/// at the same moment both read the list as it was and both wrote the whole
/// of it back: one shelf survived and the other was never made, both having
/// been told they were.
fn declare_within(
    meta: &mut redb::Table<'_, &'static str, &'static str>,
    change: impl FnOnce(&mut Vec<String>) -> bool,
) -> Result<bool, StoreError> {
    let mut names = read_declared(meta)?;
    if !change(&mut names) {
        return Ok(false);
    }
    let json = serde_json::to_string(&names)?;
    meta.insert("folders", json.as_str()).map_err(db_err)?;
    Ok(true)
}

/// A shelf and every shelf it is inside, outermost last.
fn ancestry(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = name;
    loop {
        out.push(rest.to_string());
        match rest.rsplit_once('/') {
            Some((upto, _)) => rest = upto,
            None => return out,
        }
    }
}

/// A shelf name as it is stored: segments separated by `/`, none of them
/// empty.
///
/// `/` is how a shelf says which shelf it is inside, so a name that is only
/// slashes, or one typed as `읽을 것 / 단편`, has to settle on one spelling or
/// the same shelf ends up written two ways and shows up twice.
fn tidy_shelf(name: &str) -> Option<String> {
    let tidied = name
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    (!tidied.is_empty()).then_some(tidied)
}

/// Whether a shelf is the named one or sits inside it.
///
/// Taking away `읽을 것` takes `읽을 것/단편` with it: a shelf inside one that
/// is gone has nothing holding it up.
fn within(shelf: &str, name: &str) -> bool {
    shelf == name || shelf.strip_prefix(name).is_some_and(|rest| rest.starts_with('/'))
}

/// Which works name this shelf, from a table that is already open.
fn on_shelf(
    folders: &impl redb::ReadableTable<i32, &'static str>,
    name: &str,
) -> Result<Vec<i32>, StoreError> {
    let mut out = Vec::new();
    for row in folders.iter().map_err(db_err)? {
        let (id, on) = row.map_err(db_err)?;
        if within(on.value(), name) {
            out.push(id.value());
        }
    }
    Ok(out)
}

/// Starts a write whose commit leaves enough behind to reopen at once.
///
/// A phone never closes this database: Android ends the process instead,
/// and redb then walks the whole file on the next open to work out what is
/// in use. For a dialogue index of two gigabytes that was minutes before the
/// first screen. Each commit costs a few milliseconds more for it.
fn begin_write(db: &Database) -> Result<redb::WriteTransaction, StoreError> {
    let mut tx = db.begin_write().map_err(db_err)?;
    tx.set_quick_repair(true);
    Ok(tx)
}

fn db_err(err: impl std::fmt::Display) -> StoreError {
    StoreError::Database(err.to_string())
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod system_backup;

#[cfg(all(test, unix))]
mod private_files {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_new_data_directory_is_the_owners_alone() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a").join("data");
        make_private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    /// Others lose access to an existing directory; the group is the
    /// owner's choice and is left as it was.
    #[test]
    fn an_existing_data_directory_others_can_read_is_closed_to_them() {
        let root = tempfile::tempdir().unwrap();
        let open = root.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        make_private_dir(&open).unwrap();
        assert_eq!(mode(&open), 0o750);

        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o770)).unwrap();
        make_private_dir(&shared).unwrap();
        assert_eq!(mode(&shared), 0o770);
    }

    /// Shared mounts and filesystems that refuse chmod still hold a working
    /// data directory; failing to tighten one is not a reason to stop.
    #[test]
    fn an_existing_data_directory_that_cannot_be_tightened_is_still_used() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();

        let refused = |_: &Path, _: std::fs::Permissions| {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        };
        make_private_dir_with(&shared, refused).unwrap();
        assert_eq!(mode(&shared), 0o755);
    }

    #[test]
    fn a_new_database_is_the_owners_alone_and_an_old_one_keeps_its_mode() {
        let root = tempfile::tempdir().unwrap();
        let fresh = root.path().join("fresh.redb");
        drop(Store::open(&fresh).unwrap());
        assert_eq!(mode(&fresh), 0o600);

        let old = root.path().join("old.redb");
        drop(Store::open(&old).unwrap());
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o640)).unwrap();
        drop(Store::open(&old).unwrap());
        assert_eq!(mode(&old), 0o640);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (Store, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        (store, dir)
    }

    fn summary(id: i32) -> Summary {
        Summary {
            id,
            title: Some(format!("Gallery {id}")),
            language: Some("japanese".into()),
            kind: Some("doujinshi".into()),
            pages: 20,
            thumbnail_hash: Some("a".repeat(64)),
            wide: false,
        }
    }

    #[test]
    fn favorites_round_trip() {
        let (store, _dir) = store();
        assert!(store.favorites().unwrap().is_empty());

        store.add_favorite(summary(1)).unwrap();
        let found = store.favorite(1).unwrap().unwrap();
        assert_eq!(found.summary.title.as_deref(), Some("Gallery 1"));
        assert_eq!(found.summary.pages, 20);

        assert!(store.remove_favorite(1).unwrap());
        assert!(store.favorite(1).unwrap().is_none());
        assert!(!store.remove_favorite(1).unwrap(), "removing twice is not an error");
    }

    #[test]
    fn favorites_are_listed_newest_first() {
        let (store, _dir) = store();
        for id in [1, 2, 3] {
            store.add_favorite(summary(id)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let ids: Vec<i32> = store.favorites().unwrap().iter().map(|f| f.summary.id).collect();
        assert_eq!(ids, vec![3, 2, 1]);
    }

    #[test]
    fn re_adding_a_favorite_keeps_its_original_position() {
        let (store, _dir) = store();
        let first = store.add_favorite(summary(1)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        store.add_favorite(summary(2)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));

        let again = store.add_favorite(summary(1)).unwrap();
        assert_eq!(again.added_at, first.added_at, "re-adding must not reorder");

        let ids: Vec<i32> = store.favorites().unwrap().iter().map(|f| f.summary.id).collect();
        assert_eq!(ids, vec![2, 1]);
    }

    #[test]
    fn artists_are_followed_case_insensitively_and_listed_newest_first() {
        let (store, _dir) = store();
        assert!(!store.follows_artist("Pallomi").unwrap());
        assert!(store.follow_artist("Pallomi").unwrap());
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.follow_artist("quenrow").unwrap();
        assert!(store.follows_artist("pallomi").unwrap(), "the spelling varies by upload");

        assert_eq!(store.followed_artists().unwrap(), vec!["quenrow", "pallomi"]);

        // Following again must not reorder what the user has arranged.
        store.follow_artist("pallomi").unwrap();
        assert_eq!(store.followed_artists().unwrap(), vec!["quenrow", "pallomi"]);

        assert!(store.unfollow_artist("PALLOMI").unwrap());
        assert_eq!(store.followed_artists().unwrap(), vec!["quenrow"]);
        assert!(!store.unfollow_artist("pallomi").unwrap());
    }

    #[test]
    fn an_empty_artist_name_is_not_followed() {
        let (store, _dir) = store();
        assert!(!store.follow_artist("   ").unwrap());
        assert!(store.followed_artists().unwrap().is_empty());
    }

    #[test]
    fn progress_is_recorded_and_updated() {
        let (store, _dir) = store();
        store.record_progress(summary(7), 3).unwrap();
        assert_eq!(store.history_entry(7).unwrap().unwrap().last_page, 3);

        store.record_progress(summary(7), 11).unwrap();
        assert_eq!(store.history_entry(7).unwrap().unwrap().last_page, 11);
        assert_eq!(store.history().unwrap().len(), 1, "same gallery is one entry");
    }

    #[test]
    fn history_is_listed_most_recent_first() {
        let (store, _dir) = store();
        for id in [10, 20, 30] {
            store.record_progress(summary(id), 0).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let ids: Vec<i32> = store.history().unwrap().iter().map(|h| h.summary.id).collect();
        assert_eq!(ids, vec![30, 20, 10]);
    }

    /// The boot's reconcile reads only the ids, a row that does not parse
    /// included: it still says the work was read.
    #[test]
    fn history_ids_name_every_work_in_the_history() {
        let (store, _dir) = store();
        for id in [777_000_010, 777_000_020] {
            store.record_progress(summary(id), 0).unwrap();
        }
        store.put(HISTORY, 777_000_030, &"not a history entry").unwrap();

        let mut ids = store.history_ids().unwrap();
        ids.sort_unstable();
        assert_eq!(ids, [777_000_010, 777_000_020, 777_000_030]);
        assert_eq!(store.history().unwrap().len(), 2);
    }

    /// A work read while no mark could be written is kept until the next
    /// open of the dialogue index writes it, across a restart; settling
    /// removes only the works that open was given.
    #[test]
    fn marks_owed_survive_a_restart_until_settled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        let store = Store::open(&path).unwrap();
        assert!(store.reading_marks_owed().unwrap().is_empty());
        for id in [777_000_040, 777_000_050, 777_000_040] {
            store.owe_reading_mark(id).unwrap();
        }
        drop(store);

        let store = Store::open(&path).unwrap();
        let owed = store.reading_marks_owed().unwrap();
        assert_eq!(owed, [777_000_040, 777_000_050]);
        store.owe_reading_mark(777_000_060).unwrap();
        store.settle_reading_marks(&owed).unwrap();
        assert_eq!(store.reading_marks_owed().unwrap(), [777_000_060]);
    }

    /// Only a library that never had a meta table owes nothing; a meta table
    /// that cannot be opened is an error, so the caller refuses rather than
    /// letting owed works through.
    #[test]
    fn marks_owed_fail_closed_when_the_meta_table_cannot_be_opened() {
        let (store, _dir) = store();
        let tx = store.db.begin_write().unwrap();
        tx.delete_table(META).unwrap();
        tx.commit().unwrap();
        assert!(store.reading_marks_owed().unwrap().is_empty());

        let tx = store.db.begin_write().unwrap();
        tx.open_table(TableDefinition::<u64, u64>::new("meta")).unwrap();
        tx.commit().unwrap();
        assert!(store.reading_marks_owed().is_err());
    }

    /// Owing a work already owed takes no write, so a reader resting on page
    /// after page of one work does not commit the library for each.
    #[test]
    fn owing_an_owed_work_again_writes_nothing() {
        let (store, _dir) = store();
        store.owe_reading_mark(777_000_070).unwrap();
        let writing = store.db.begin_write().unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| done.send(store.owe_reading_mark(777_000_070).is_ok()).unwrap());
            let owed = finished.recv_timeout(std::time::Duration::from_secs(5));
            drop(writing);
            assert_eq!(owed, Ok(true), "owing it again waited for a write");
        });
    }

    #[test]
    fn history_can_be_cleared() {
        let (store, _dir) = store();
        store.record_progress(summary(1), 0).unwrap();
        store.add_favorite(summary(1)).unwrap();

        store.clear_history().unwrap();

        assert!(store.history().unwrap().is_empty());
        assert_eq!(store.favorites().unwrap().len(), 1, "clearing history keeps favorites");
    }

    #[test]
    fn data_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let store = Store::open(&path).unwrap();
            store.add_favorite(summary(42)).unwrap();
            store.record_progress(summary(42), 9).unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert!(store.favorite(42).unwrap().is_some());
        assert_eq!(store.history_entry(42).unwrap().unwrap().last_page, 9);
    }

    #[test]
    fn a_shelf_belongs_to_the_work_not_to_the_star() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        store.set_folder(7, Some("  읽는 중  ")).unwrap();
        assert_eq!(store.folder(7).unwrap().as_deref(), Some("읽는 중"));

        // Filed without being starred, and still filed once it is.
        store.add_favorite(summary(7)).unwrap();
        assert_eq!(store.favorites().unwrap()[0].folder.as_deref(), Some("읽는 중"));

        // Un-starring and starring again is how a reader fixes a misclick;
        // it should not empty the shelf they put it on.
        store.remove_favorite(7).unwrap();
        store.add_favorite(summary(7)).unwrap();
        assert_eq!(store.favorites().unwrap()[0].folder.as_deref(), Some("읽는 중"));

        store.set_folder(7, None).unwrap();
        assert_eq!(store.folder(7).unwrap(), None);
    }

    #[test]
    fn a_shelf_outlives_the_last_thing_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.add_folder("나중에").unwrap());
            assert!(!store.add_folder("  나중에  ").unwrap(), "the same shelf once");
            assert!(!store.add_folder("   ").unwrap(), "a shelf needs a name");
            assert_eq!(store.folders().unwrap(), vec![("나중에".to_string(), 0)]);

            store.set_folder(5, Some("나중에")).unwrap();
            assert_eq!(store.folders().unwrap(), vec![("나중에".to_string(), 1)]);

            // Taking the last thing off does not take the shelf with it.
            store.set_folder(5, None).unwrap();
            assert_eq!(store.folders().unwrap(), vec![("나중에".to_string(), 0)]);
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.folders().unwrap(), vec![("나중에".to_string(), 0)]);
    }

    /// A shelf inside a shelf, which is `/` in the name and nothing else: the
    /// reader wanted 폴더1 폴더2 폴더3 under one 상위폴더, and the shelf a work
    /// names is still one string.
    #[test]
    fn a_shelf_can_be_inside_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        store.set_folder(1, Some("읽을 것/단편")).unwrap();
        store.set_folder(2, Some(" 읽을 것 / 장편 ")).unwrap();
        store.set_folder(3, Some("읽을 것")).unwrap();

        // The one they are inside counts all three, and is there to be found
        // even though nobody made it.
        assert_eq!(
            store.folders().unwrap(),
            vec![
                ("읽을 것".to_string(), 3),
                ("읽을 것/단편".to_string(), 1),
                ("읽을 것/장편".to_string(), 1),
            ]
        );

        assert!(store.rename_folder("읽을 것", "나중에").unwrap());
        assert_eq!(store.folder(1).unwrap().as_deref(), Some("나중에/단편"));
        assert_eq!(store.folder(3).unwrap().as_deref(), Some("나중에"));

        // Taking the outer one away takes the ones inside it with it.
        store.remove_folder("나중에").unwrap();
        assert!(store.folders().unwrap().is_empty());
        assert_eq!(store.folder(1).unwrap(), None);
    }

    /// A shelf whose name is only separators is no name at all.
    #[test]
    fn a_shelf_settles_on_one_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        assert!(!store.add_folder(" / / ").unwrap());
        assert!(store.add_folder("//읽을 것//단편//").unwrap());
        assert!(!store.add_folder("읽을 것/단편").unwrap(), "the same shelf once");
        assert_eq!(
            store.folders().unwrap(),
            vec![("읽을 것".to_string(), 0), ("읽을 것/단편".to_string(), 0)]
        );
    }

    #[test]
    fn a_shelf_can_be_renamed_and_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        store.set_folder(1, Some("읽는 중")).unwrap();
        store.set_folder(2, Some("읽는 중")).unwrap();

        assert!(store.rename_folder("읽는 중", "읽음").unwrap());
        assert_eq!(store.folders().unwrap(), vec![("읽음".to_string(), 2)]);
        assert_eq!(store.folder(1).unwrap().as_deref(), Some("읽음"));
        assert!(!store.rename_folder("읽음", "  ").unwrap(), "a shelf needs a name");

        store.remove_folder("읽음").unwrap();
        assert!(store.folders().unwrap().is_empty());
        assert_eq!(store.folder(1).unwrap(), None, "the work stays, off every shelf");
        assert!(store.favorites().unwrap().is_empty());
    }

    /// Two readers making a shelf at once used to read the same list and
    /// write it back over each other, so one shelf was never made although
    /// the call said it was.
    #[test]
    fn shelves_made_at_the_same_time_all_survive() {
        let (store, _dir) = store();
        let store = std::sync::Arc::new(store);
        let hands: Vec<_> = (0..8)
            .map(|n| {
                let store = std::sync::Arc::clone(&store);
                std::thread::spawn(move || store.add_folder(&format!("shelf {n}")).unwrap())
            })
            .collect();
        for hand in hands {
            assert!(hand.join().unwrap());
        }
        assert_eq!(store.declared_folders().unwrap().len(), 8);
    }

    #[test]
    fn taking_a_shelf_away_takes_its_works_off_it_too() {
        let (store, _dir) = store();
        store.set_folder(1, Some("읽는 중")).unwrap();
        store.set_folder(2, Some("읽는 중")).unwrap();

        store.remove_folder("읽는 중").unwrap();

        assert!(store.declared_folders().unwrap().is_empty());
        assert_eq!(store.folder(1).unwrap(), None);
        assert_eq!(store.folder(2).unwrap(), None);
        // It does not come back from the works that used to name it.
        assert!(store.folders().unwrap().is_empty());
    }

    #[test]
    fn folders_are_counted_from_the_works_that_name_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        store.set_folder(1, Some("나중에")).unwrap();
        store.set_folder(2, Some("나중에")).unwrap();
        assert_eq!(store.folders().unwrap(), vec![("나중에".to_string(), 2)]);

        // Emptying it leaves the shelf, with nothing on it.
        store.set_folder(1, Some("")).unwrap();
        store.set_folder(2, None).unwrap();
        assert_eq!(store.folders().unwrap(), vec![("나중에".to_string(), 0)]);
    }

    #[test]
    fn shelves_written_by_the_older_version_are_carried_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            // What v0.3.9 wrote: the shelf on the starred row itself.
            let store = Store::open(&path).unwrap();
            store.add_favorite(summary(4)).unwrap();
            let mut favorite = store.favorite(4).unwrap().unwrap();
            favorite.folder = Some("옛날 폴더".into());
            store.put(FAVORITES, 4, &favorite).unwrap();
            // That version left no note saying the shelves had been moved,
            // because there was nowhere to move them to.
            let tx = begin_write(&store.db).unwrap();
            {
                let mut meta = tx.open_table(META).unwrap();
                meta.remove("folders_moved").unwrap();
            }
            tx.commit().unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.folder(4).unwrap().as_deref(), Some("옛날 폴더"));
        assert_eq!(store.folders().unwrap(), vec![("옛날 폴더".to_string(), 1)]);
    }

    #[test]
    fn hidden_tags_are_kept_lower_case_and_once_each() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.hidden_tags().unwrap().is_empty());
            let saved = store
                .set_hidden_tags(&["Yaoi".into(), " yaoi ".into(), "".into(), "big breasts".into()])
                .unwrap();
            assert_eq!(saved, vec!["yaoi".to_string(), "big breasts".to_string()]);
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.hidden_tags().unwrap(),
            vec!["yaoi".to_string(), "big breasts".to_string()]
        );
        assert!(store.set_hidden_tags(&[]).unwrap().is_empty());
        assert!(store.hidden_tags().unwrap().is_empty());
    }

    /// On until the reader turns it off, and the answer outlives the run.
    #[test]
    fn checking_for_updates_at_start_is_on_until_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let store = Store::open(&path).unwrap();
            assert!(store.checks_for_updates_at_start().unwrap());
            store.set_checks_for_updates_at_start(false).unwrap();
            assert!(!store.checks_for_updates_at_start().unwrap());
        }
        let store = Store::open(&path).unwrap();
        assert!(!store.checks_for_updates_at_start().unwrap());
        store.set_checks_for_updates_at_start(true).unwrap();
        assert!(store.checks_for_updates_at_start().unwrap());
    }

    /// The two lists sit side by side and mean opposite things, so writing
    /// one must not touch the other.
    #[test]
    fn home_tags_are_kept_apart_from_hidden_ones() {
        let (store, _dir) = store();
        store.set_hidden_tags(&["yaoi".into()]).unwrap();
        let saved =
            store.set_home_tags(&["Female:Glasses".into(), "female:glasses".into()]).unwrap();
        assert_eq!(saved, vec!["female:glasses".to_string()]);
        assert_eq!(store.hidden_tags().unwrap(), vec!["yaoi".to_string()]);
        assert_eq!(store.home_tags().unwrap(), vec!["female:glasses".to_string()]);
    }

    #[test]
    fn a_card_outlives_the_run_that_drew_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.remembered_card(42).unwrap(), None);
            store.remember_cards([(42, r#"{"id":42}"#)]).unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.remembered_card(42).unwrap().as_deref(), Some(r#"{"id":42}"#));
        assert_eq!(store.remembered_cards().unwrap(), 1);
        assert_eq!(store.forget_cards().unwrap(), 1);
        assert_eq!(store.remembered_card(42).unwrap(), None);
    }

    #[test]
    fn asking_for_a_card_before_any_is_kept_is_not_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        assert_eq!(store.remembered_card(1).unwrap(), None);
        assert_eq!(store.remembered_cards().unwrap(), 0);
    }

    #[test]
    fn refuses_a_library_from_a_newer_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.redb");
        {
            let store = Store::open(&path).unwrap();
            let tx = begin_write(&store.db).unwrap();
            {
                let mut meta = tx.open_table(META).unwrap();
                meta.insert("schema", "99").unwrap();
            }
            tx.commit().unwrap();
        }
        assert!(matches!(Store::open(&path), Err(StoreError::NewerSchema { .. })));
    }

    fn entry(id: i32, last_seen_at: u64, last_page: usize) -> HistoryEntry {
        HistoryEntry { summary: summary(id), last_seen_at, last_page }
    }

    /// Writes reading history where versions up to 0.6.19 kept it: a table
    /// inside the library file. The library must not be open.
    fn plant_in_library(library: &Path, entries: &[HistoryEntry]) {
        let db = Database::open(library).unwrap();
        let tx = db.begin_write().unwrap();
        {
            let mut table = tx.open_table(HISTORY).unwrap();
            for entry in entries {
                let json = serde_json::to_string(entry).unwrap();
                table.insert(entry.summary.id, json.as_str()).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    fn plant_in_history_file(dir: &Path, entries: &[HistoryEntry]) {
        let db = Database::create(dir.join(HISTORY_FILE)).unwrap();
        let tx = db.begin_write().unwrap();
        {
            let mut table = tx.open_table(HISTORY).unwrap();
            for entry in entries {
                let json = serde_json::to_string(entry).unwrap();
                table.insert(entry.summary.id, json.as_str()).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    /// The rows of a history table, raw, or `None` when the file has no such
    /// table. The file must not be open.
    fn rows_in(file: &Path) -> Option<Vec<(i32, String)>> {
        let db = Database::open(file).unwrap();
        let tx = db.begin_read().unwrap();
        let table = match tx.open_table(HISTORY) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return None,
            Err(error) => panic!("{error}"),
        };
        let rows = table
            .iter()
            .unwrap()
            .map(|row| {
                let (id, value) = row.unwrap();
                (id.value(), value.value().to_string())
            })
            .collect();
        Some(rows)
    }

    /// A library as 0.6.19 left it: favorites, artists, a shelf and both tag
    /// lists in `library.redb`, the reading history beside them, and no
    /// history or cache file yet.
    fn library_from_before_the_split(dir: &Path, history: &[HistoryEntry]) -> PathBuf {
        let library = dir.join("library.redb");
        {
            let store = Store::open(&library).unwrap();
            store.add_favorite(summary(1)).unwrap();
            store.set_folder(1, Some("shelf")).unwrap();
            store.follow_artist("someone").unwrap();
            store.set_hidden_tags(&["yaoi".into()]).unwrap();
            store.set_home_tags(&["female:glasses".into()]).unwrap();
        }
        std::fs::remove_file(dir.join(HISTORY_FILE)).unwrap();
        std::fs::remove_file(dir.join(CACHE_FILE)).unwrap();
        plant_in_library(&library, history);
        library
    }

    fn by_id(store: &Store) -> Vec<(i32, u64, usize)> {
        let mut all: Vec<_> = store
            .history()
            .unwrap()
            .into_iter()
            .map(|h| (h.summary.id, h.last_seen_at, h.last_page))
            .collect();
        all.sort_unstable();
        all
    }

    #[test]
    fn history_from_before_the_split_moves_to_its_own_file() {
        let dir = tempfile::tempdir().unwrap();
        let old = [entry(10, 100, 1), entry(20, 200, 2), entry(30, 300, 3)];
        let library = library_from_before_the_split(dir.path(), &old);
        {
            let store = Store::open(&library).unwrap();
            assert_eq!(by_id(&store), vec![(10, 100, 1), (20, 200, 2), (30, 300, 3)]);
            assert_eq!(store.history_entry(20).unwrap(), Some(old[1].clone()));

            assert_eq!(store.favorites().unwrap().len(), 1);
            assert_eq!(store.folder(1).unwrap().as_deref(), Some("shelf"));
            assert_eq!(store.followed_artists().unwrap(), vec!["someone".to_string()]);
            assert_eq!(store.hidden_tags().unwrap(), vec!["yaoi".to_string()]);
            assert_eq!(store.home_tags().unwrap(), vec!["female:glasses".to_string()]);
        }
        assert_eq!(rows_in(&library), None, "the library keeps no history table");
        assert_eq!(rows_in(&dir.path().join(HISTORY_FILE)).unwrap().len(), 3);
    }

    #[test]
    fn a_second_open_moves_nothing_again() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            library_from_before_the_split(dir.path(), &[entry(10, 100, 1), entry(20, 200, 2)]);
        drop(Store::open(&library).unwrap());
        let after_first = rows_in(&dir.path().join(HISTORY_FILE)).unwrap();

        drop(Store::open(&library).unwrap());

        assert_eq!(rows_in(&dir.path().join(HISTORY_FILE)).unwrap(), after_first);
        assert_eq!(rows_in(&library), None);
        let store = Store::open(&library).unwrap();
        assert_eq!(store.history().unwrap().len(), 2, "no row is doubled");
        assert_eq!(store.favorites().unwrap().len(), 1);
    }

    /// The copy was committed and the process ended before the library let
    /// go of its rows: both files hold the same history and the library has
    /// no note yet.
    #[test]
    fn a_move_cut_off_after_the_copy_finishes_on_the_next_open() {
        let dir = tempfile::tempdir().unwrap();
        let old = [entry(10, 100, 1), entry(20, 200, 2), entry(30, 300, 3)];
        let library = library_from_before_the_split(dir.path(), &old);
        plant_in_history_file(dir.path(), &old);

        let store = Store::open(&library).unwrap();
        assert_eq!(by_id(&store), vec![(10, 100, 1), (20, 200, 2), (30, 300, 3)]);
        drop(store);
        assert_eq!(rows_in(&library), None);
        assert_eq!(rows_in(&dir.path().join(HISTORY_FILE)).unwrap().len(), 3);
    }

    /// The copy is one transaction, so an interruption cannot leave half of
    /// it. The history file can still hold a different set of rows than the
    /// library - after a downgrade wrote to the old table, say - and then each
    /// work keeps the reading seen last, with the history file winning a tie.
    #[test]
    fn rows_in_both_files_keep_the_reading_seen_last() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(
            dir.path(),
            &[entry(1, 100, 2), entry(2, 200, 7), entry(3, 300, 3), entry(5, 500, 5)],
        );
        plant_in_history_file(
            dir.path(),
            &[entry(1, 900, 9), entry(2, 50, 0), entry(4, 400, 4), entry(5, 500, 6)],
        );

        let store = Store::open(&library).unwrap();
        assert_eq!(
            by_id(&store),
            vec![(1, 900, 9), (2, 200, 7), (3, 300, 3), (4, 400, 4), (5, 500, 6)]
        );
        drop(store);
        assert_eq!(rows_in(&library), None);
    }

    #[test]
    fn a_new_library_has_both_files_and_nothing_to_move() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        drop(Store::open(&library).unwrap());

        assert!(library.exists());
        assert_eq!(rows_in(&dir.path().join(HISTORY_FILE)), Some(Vec::new()));
        assert_eq!(rows_in(&library), None, "the library never gets a history table");
    }

    #[test]
    fn history_after_the_move_is_written_to_its_own_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        {
            let store = Store::open(&library).unwrap();
            store.record_progress(summary(99), 4).unwrap();
        }
        assert_eq!(rows_in(&library), None);
        let ids: Vec<i32> = rows_in(&dir.path().join(HISTORY_FILE))
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, vec![10, 99]);

        let store = Store::open(&library).unwrap();
        store.clear_history().unwrap();
        assert!(store.history().unwrap().is_empty());
        assert_eq!(store.favorites().unwrap().len(), 1, "clearing history keeps favorites");
    }

    /// What 0.6.19 does when it opens a library: create its tables if they
    /// are missing, check the schema note, then read.
    fn open_as_0_6_19(library: &Path) -> (usize, usize) {
        let db = Database::open(library).unwrap();
        let tx = db.begin_write().unwrap();
        {
            tx.open_table(FAVORITES).unwrap();
            tx.open_table(HISTORY).unwrap();
            tx.open_table(ARTISTS).unwrap();
            let meta = tx.open_table(META).unwrap();
            assert_eq!(meta.get("schema").unwrap().unwrap().value(), SCHEMA_VERSION);
        }
        tx.commit().unwrap();
        let tx = db.begin_read().unwrap();
        let favorites = tx.open_table(FAVORITES).unwrap().len().unwrap() as usize;
        let history = tx.open_table(HISTORY).unwrap().len().unwrap() as usize;
        (favorites, history)
    }

    #[test]
    fn the_previous_version_still_opens_a_library_whose_history_moved() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        drop(Store::open(&library).unwrap());

        assert_eq!(open_as_0_6_19(&library), (1, 0), "favorites stay, history reads as empty");
    }

    /// Going back to 0.6.19 and forward again: what it wrote to its own
    /// table in the meantime is brought over too, not left behind.
    #[test]
    fn history_written_by_the_previous_version_moves_on_the_next_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        drop(Store::open(&library).unwrap());
        open_as_0_6_19(&library);
        plant_in_library(&library, &[entry(20, 200, 2)]);

        let store = Store::open(&library).unwrap();
        assert_eq!(by_id(&store), vec![(10, 100, 1), (20, 200, 2)]);
        drop(store);
        assert_eq!(rows_in(&library), None);
    }

    #[test]
    fn a_library_from_a_newer_version_keeps_its_history_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        {
            let db = Database::open(&library).unwrap();
            let tx = db.begin_write().unwrap();
            tx.open_table(META).unwrap().insert("schema", "99").unwrap();
            tx.commit().unwrap();
        }
        assert!(matches!(Store::open(&library), Err(StoreError::NewerSchema { .. })));
        assert_eq!(rows_in(&library).unwrap().len(), 1);
    }

    /// Runs `body` with [`Store::open`] made to fail at `step`.
    fn failing_at<T>(step: Step, body: impl FnOnce() -> T) -> T {
        FAIL_AT.set(Some(step));
        let out = body();
        FAIL_AT.set(None);
        out
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    const MARKER: &str = "QZXVmarkerOfTheOldHistory";

    /// Many rows whose titles, hashes and ids are easy to find in raw bytes.
    fn marked_history() -> Vec<HistoryEntry> {
        (0..400)
            .map(|i| HistoryEntry {
                summary: Summary {
                    id: 7_770_000 + i,
                    title: Some(format!("{MARKER} title {i}")),
                    thumbnail_hash: Some(format!("{MARKER}{i:0>40}")),
                    ..summary(7_770_000 + i)
                },
                last_seen_at: 1_000 + i as u64,
                last_page: 3,
            })
            .collect()
    }

    /// Whether any trace of [`marked_history`] is in the file's bytes.
    fn holds_marked_history(file: &Path) -> bool {
        let raw = std::fs::read(file).unwrap();
        contains(&raw, MARKER.as_bytes()) || contains(&raw, br#""id":7770"#)
    }

    fn assert_library_intact(store: &Store) {
        assert_eq!(store.favorites().unwrap().len(), 1);
        assert_eq!(store.folder(1).unwrap().as_deref(), Some("shelf"));
        assert_eq!(store.followed_artists().unwrap(), vec!["someone".to_string()]);
        assert_eq!(store.hidden_tags().unwrap(), vec!["yaoi".to_string()]);
        assert_eq!(store.home_tags().unwrap(), vec!["female:glasses".to_string()]);
    }

    fn assert_history_unavailable(store: &Store) {
        let error = store.history().unwrap_err();
        assert!(matches!(error, StoreError::History(_)), "{error:?}");
        assert!(error.to_string().contains(HISTORY_FILE), "{error}");
        assert!(store.record_progress(summary(5), 1).is_err());
    }

    fn spare(library: &Path) -> PathBuf {
        library.with_file_name(format!("library.redb{REBUILD_SUFFIX}"))
    }

    #[test]
    fn after_the_move_the_library_file_holds_no_trace_of_the_history() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &marked_history());
        assert!(holds_marked_history(&library), "the check can see the rows");

        drop(Store::open(&library).unwrap());

        assert!(!holds_marked_history(&library), "old history bytes are left in the library");
        assert!(holds_marked_history(&dir.path().join(HISTORY_FILE)));
        assert!(!spare(&library).exists());
        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_eq!(store.history().unwrap().len(), 400);
    }

    #[test]
    fn a_rebuild_cut_off_before_the_swap_keeps_the_old_library_and_finishes_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &marked_history());

        let store = failing_at(Step::Swap, || Store::open(&library)).unwrap();
        assert_library_intact(&store);
        assert_eq!(store.history().unwrap().len(), 400, "the history moved all the same");
        drop(store);
        assert_eq!(rows_in(&library).unwrap().len(), 400, "the old library is still whole");
        // What a crash part way through writing the copy would leave.
        std::fs::write(spare(&library), b"half a database").unwrap();

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_eq!(store.history().unwrap().len(), 400);
        drop(store);
        assert_eq!(rows_in(&library), None);
        assert!(!holds_marked_history(&library));
        assert!(!spare(&library).exists());
    }

    #[test]
    fn a_rebuild_refuses_a_library_holding_a_table_it_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        {
            let db = Database::open(&library).unwrap();
            let tx = db.begin_write().unwrap();
            let unknown: TableDefinition<u8, u8> = TableDefinition::new("unknown");
            tx.open_table(unknown).unwrap().insert(1, 2).unwrap();
            tx.commit().unwrap();
        }

        COPIES_STARTED.set(0);
        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_eq!(by_id(&store), vec![(10, 100, 1)]);
        drop(store);
        drop(Store::open(&library).unwrap());
        assert_eq!(COPIES_STARTED.get(), 0, "refused before any copy, every time");
        assert_eq!(rows_in(&library).unwrap().len(), 1, "nothing is dropped");
    }

    #[test]
    fn a_failed_merge_leaves_the_library_usable_and_retries_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            library_from_before_the_split(dir.path(), &[entry(10, 100, 1), entry(20, 200, 2)]);

        let store = failing_at(Step::Merge, || Store::open(&library)).unwrap();
        assert_library_intact(&store);
        store.add_favorite(summary(2)).unwrap();
        assert_history_unavailable(&store);
        drop(store);
        assert_eq!(rows_in(&library).unwrap().len(), 2, "the old table stays");

        let store = Store::open(&library).unwrap();
        assert_eq!(by_id(&store), vec![(10, 100, 1), (20, 200, 2)]);
        assert_eq!(store.favorites().unwrap().len(), 2);
    }

    /// redb writes the header, syncs, and only then the magic number, so a
    /// first creation cut short leaves a file every later open refuses.
    fn cut_short(file: &Path) {
        std::fs::write(file, vec![0u8; 4096]).unwrap();
    }

    fn broken_files_in(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries
            .map(|e| e.unwrap().path())
            .filter(|p| file_label(p).starts_with("history.redb.broken-"))
            .collect()
    }

    /// The history files set aside beside the library, checking they are in
    /// the folder the system backup leaves out and nowhere else.
    fn set_aside_files(dir: &Path) -> Vec<PathBuf> {
        assert!(broken_files_in(dir).is_empty(), "set aside outside {HISTORY_SET_ASIDE_DIR}");
        assert!(KEPT_OUT_OF_SYSTEM_BACKUP.contains(&HISTORY_SET_ASIDE_DIR));
        broken_files_in(&dir.join(HISTORY_SET_ASIDE_DIR))
    }

    #[test]
    fn a_cut_short_history_file_is_set_aside_while_nothing_has_moved_yet() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            library_from_before_the_split(dir.path(), &[entry(10, 100, 1), entry(20, 200, 2)]);
        cut_short(&dir.path().join(HISTORY_FILE));

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_eq!(by_id(&store), vec![(10, 100, 1), (20, 200, 2)]);
        drop(store);
        let aside = set_aside_files(dir.path());
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(&aside[0]).unwrap(), vec![0u8; 4096], "kept as it was");
        assert_eq!(rows_in(&library), None);
    }

    /// A finished file redb refuses for its contents: the first commit
    /// slot names a file format that does not exist.
    fn unreadable_but_finished(file: &Path) {
        let mut raw = std::fs::read(file).unwrap();
        assert_eq!(raw[..REDB_MAGIC.len()], REDB_MAGIC, "a finished file to start from");
        raw[64] = 0xEE;
        std::fs::write(file, raw).unwrap();
    }

    #[test]
    fn an_unreadable_history_file_is_left_alone_once_the_history_has_moved() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        drop(Store::open(&library).unwrap());
        let history = dir.path().join(HISTORY_FILE);
        unreadable_but_finished(&history);
        let before = std::fs::read(&history).unwrap();

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        store.set_hidden_tags(&["other".into()]).unwrap();
        assert_history_unavailable(&store);
        assert!(store.clear_history().is_err());
        drop(store);
        assert_eq!(std::fs::read(&history).unwrap(), before, "left untouched");
        assert!(set_aside_files(dir.path()).is_empty());
        assert_eq!(rows_in(&library), None, "no table appears in the library");
    }

    /// A history file redb never finished creating holds no committed row,
    /// so setting it aside loses nothing even with no old table to refill
    /// it from.
    #[test]
    fn a_history_file_never_finished_is_set_aside_on_a_new_install() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        cut_short(&dir.path().join(HISTORY_FILE));

        let store = Store::open(&library).unwrap();
        store.record_progress(summary(5), 2).unwrap();
        assert_eq!(by_id(&store).len(), 1);
        drop(store);
        let aside = set_aside_files(dir.path());
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(&aside[0]).unwrap(), vec![0u8; 4096], "kept as it was");
    }

    #[test]
    fn a_history_file_never_finished_is_set_aside_once_the_history_has_moved() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        drop(Store::open(&library).unwrap());
        cut_short(&dir.path().join(HISTORY_FILE));

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert!(store.history().unwrap().is_empty());
        store.record_progress(summary(5), 2).unwrap();
        drop(store);
        assert_eq!(set_aside_files(dir.path()).len(), 1);
        assert_eq!(rows_in(&library), None);
    }

    #[test]
    fn never_finished_is_only_a_non_empty_file_without_the_magic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        assert!(!never_finished(&path), "no file");
        std::fs::write(&path, b"").unwrap();
        assert!(!never_finished(&path), "an empty file is one redb starts afresh");
        std::fs::write(&path, b"redb").unwrap();
        assert!(never_finished(&path), "shorter than the magic");
        cut_short(&path);
        assert!(never_finished(&path));
        let mut finished = REDB_MAGIC.to_vec();
        finished.extend([0u8; 100]);
        std::fs::write(&path, finished).unwrap();
        assert!(!never_finished(&path));
    }

    /// Clearing empties the library's old table even when the history file
    /// cannot be reached, and still says the history was not cleared.
    #[test]
    fn clearing_while_the_history_file_is_unavailable_still_empties_the_old_table() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            library_from_before_the_split(dir.path(), &[entry(10, 100, 1), entry(20, 200, 2)]);
        let store = failing_at(Step::Merge, || Store::open(&library)).unwrap();

        let error = store.clear_history().unwrap_err();
        assert!(matches!(error, StoreError::History(_)), "{error:?}");
        assert_eq!(rows_in_open(&store.db), Some(0), "the old table is emptied");
        drop(store);

        let store = Store::open(&library).unwrap();
        assert!(store.history().unwrap().is_empty(), "nothing comes back");
        assert_library_intact(&store);
    }

    /// Another copy of the program holding the history file is refused the
    /// way a held library is, so it reads as already running. This is the
    /// moment a first copy is rebuilding the library and has let go of it.
    #[test]
    fn a_history_file_held_by_another_copy_stops_the_open_like_a_held_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        let held = Database::create(dir.path().join(HISTORY_FILE)).unwrap();

        let error = Store::open(&library).err().expect("the open is refused");
        assert!(
            matches!(&error, StoreError::AlreadyOpen(file) if file == HISTORY_FILE),
            "{error:?}"
        );
        assert_eq!(rows_in(&library).unwrap().len(), 1, "nothing moved");
        drop(held);

        let held = Database::open(&library).unwrap();
        let library_error = Store::open(&library).err().expect("a held library is refused");
        assert!(
            matches!(&library_error, StoreError::AlreadyOpen(file) if file == "library.redb"),
            "{library_error:?}"
        );
        drop(held);
    }

    /// Holds the file at `path` open, as another copy of the program would,
    /// and lets go of it after `held_for`.
    fn hold_for(path: &Path, held_for: std::time::Duration) -> std::thread::JoinHandle<()> {
        let held = Database::open(path).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(held_for);
            drop(held);
        })
    }

    /// A second copy that took the library while the first had it closed
    /// for the swap lets go within moments; the first waits for it rather
    /// than exiting as already running too.
    #[test]
    fn the_reopen_after_a_swap_waits_for_a_copy_that_lets_go() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        drop(Database::create(&library).unwrap());
        let other_copy = hold_for(&library, std::time::Duration::from_millis(300));

        reopen_library(&library).expect("opened once the other copy let go");
        other_copy.join().unwrap();
    }

    #[test]
    fn the_reopen_after_a_swap_gives_up_on_a_copy_that_keeps_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        drop(Database::create(&library).unwrap());
        let other_copy = hold_for(&library, REOPEN_PATIENCE * 3);

        let started = Instant::now();
        let error = reopen_library(&library).expect_err("still held");
        assert!(matches!(error, StoreError::AlreadyOpen(_)), "{error:?}");
        assert!(started.elapsed() >= REOPEN_PATIENCE, "{:?}", started.elapsed());
        other_copy.join().unwrap();
    }

    #[test]
    fn clearing_the_history_removes_the_files_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        cut_short(&dir.path().join(HISTORY_FILE));
        let store = Store::open(&library).unwrap();
        assert_eq!(set_aside_files(dir.path()).len(), 1);

        store.clear_history().unwrap();

        assert!(set_aside_files(dir.path()).is_empty());
        assert!(store.history().unwrap().is_empty());
    }

    #[test]
    fn a_set_aside_entry_that_cannot_be_removed_does_not_fail_the_clear() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        cut_short(&dir.path().join(HISTORY_FILE));
        let store = Store::open(&library).unwrap();
        // A folder: removing it as a file fails on every system.
        std::fs::create_dir(dir.path().join(HISTORY_SET_ASIDE_DIR).join("a folder")).unwrap();

        store.clear_history().expect("the clear goes through");

        assert!(set_aside_files(dir.path()).is_empty(), "the file beside it is still removed");
        assert!(store.history().unwrap().is_empty());
    }

    #[test]
    fn a_rebuild_whose_copy_does_not_read_back_keeps_the_old_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &marked_history());

        let store = failing_at(Step::CopyDiffers, || Store::open(&library)).unwrap();
        assert_library_intact(&store);
        assert_eq!(store.favorites().unwrap()[0].summary, summary(1), "the row is the original");
        assert_eq!(store.history().unwrap().len(), 400, "the history moved all the same");
        drop(store);
        assert_eq!(rows_in(&library).unwrap().len(), 400, "the old library is still whole");
        assert!(!spare(&library).exists());
    }

    /// The handle a file is synced through has to be able to write, or the
    /// sync fails on Windows. A read-only handle fails this on every system.
    #[test]
    fn the_handle_a_file_is_synced_through_can_write() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, b"abc").unwrap();
        let mut handle = open_for_sync(&path).unwrap();
        handle.write_all(b"x").expect("a handle opened for writing");
        handle.sync_all().unwrap();
    }

    #[test]
    fn a_history_file_from_a_newer_version_leaves_the_library_usable() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        drop(Store::open(&library).unwrap());
        {
            let db = Database::open(dir.path().join(HISTORY_FILE)).unwrap();
            let tx = db.begin_write().unwrap();
            tx.open_table(META).unwrap().insert("schema", "99").unwrap();
            tx.commit().unwrap();
        }

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_history_unavailable(&store);
        assert!(store.history().unwrap_err().to_string().contains("newer version"));
        assert!(store.history_ids().is_err(), "an unavailable history names no work");
    }

    /// Clearing has to reach a table the library still holds, or the next
    /// open would bring the rows back.
    #[test]
    fn clearing_sticks_while_the_old_table_is_still_there() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            library_from_before_the_split(dir.path(), &[entry(10, 100, 1), entry(20, 200, 2)]);
        let store = failing_at(Step::Swap, || Store::open(&library)).unwrap();
        assert!(rows_in_open(&store.db).is_some(), "the old table is still there");

        store.clear_history().unwrap();
        drop(store);

        let store = Store::open(&library).unwrap();
        assert!(store.history().unwrap().is_empty());
        assert_library_intact(&store);
        drop(store);
        assert_eq!(rows_in(&library), None);
    }

    fn rows_in_open(db: &Database) -> Option<u64> {
        let tx = db.begin_read().unwrap();
        tx.open_table(HISTORY).ok().map(|t| t.len().unwrap())
    }

    fn plant_rows(file: &Path, rows: &[(i32, &str)]) {
        let db = Database::create(file).unwrap();
        let tx = db.begin_write().unwrap();
        {
            let mut table = tx.open_table(HISTORY).unwrap();
            for (id, row) in rows {
                table.insert(*id, *row).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    /// The rule `seen_later` states: the history file's row wins unless the
    /// library's row reads as seen strictly later, and a library row that
    /// cannot be read never wins over one that is there.
    #[test]
    fn unreadable_rows_are_merged_by_the_stated_rule() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[]);
        let valid_old = serde_json::to_string(&entry(3, 300, 3)).unwrap();
        let valid_file = serde_json::to_string(&entry(2, 200, 2)).unwrap();
        plant_rows(&library, &[(1, "not json"), (2, "not json"), (3, &valid_old)]);
        plant_rows(&dir.path().join(HISTORY_FILE), &[(2, &valid_file), (3, "not json")]);

        let store = Store::open(&library).unwrap();
        assert_eq!(by_id(&store), vec![(2, 200, 2), (3, 300, 3)], "unreadable rows are skipped");
        drop(store);
        assert_eq!(
            rows_in(&dir.path().join(HISTORY_FILE)).unwrap(),
            vec![(1, "not json".into()), (2, valid_file), (3, valid_old)],
            "a row only the library had is kept as stored"
        );
        assert_eq!(rows_in(&library), None);
    }

    fn history_db_with(dir: &Path, rows: &[(i32, &str)]) -> Database {
        let path = dir.join(HISTORY_FILE);
        plant_rows(&path, rows);
        Database::open(path).unwrap()
    }

    /// Whether the history table of `db` holds every row of `kept` exactly.
    fn reads_back(db: &Database, kept: &[(i32, String)]) -> Result<bool, StoreError> {
        let history = HISTORY_SPLIT.tables.first().unwrap();
        let rows: Vec<Row> = kept
            .iter()
            .map(|(id, row)| (id.to_le_bytes().to_vec(), row.as_bytes().to_vec()))
            .collect();
        holds_all(db, &[(history, rows)])
    }

    #[test]
    fn reads_back_needs_every_kept_row_exactly() {
        let kept = vec![(1, "one".to_string()), (2, "two".to_string())];

        let dir = tempfile::tempdir().unwrap();
        let missing = history_db_with(dir.path(), &[(1, "one")]);
        assert!(!reads_back(&missing, &kept).unwrap(), "a kept row is missing");

        let dir = tempfile::tempdir().unwrap();
        let differs = history_db_with(dir.path(), &[(1, "one"), (2, "TWO")]);
        assert!(!reads_back(&differs, &kept).unwrap(), "a kept row differs");

        let dir = tempfile::tempdir().unwrap();
        let full = history_db_with(dir.path(), &[(1, "one"), (2, "two"), (3, "other")]);
        assert!(reads_back(&full, &kept).unwrap());
    }

    #[test]
    fn a_library_from_before_the_split_with_an_empty_history_table_drops_it() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[]);
        assert_eq!(rows_in(&library), Some(Vec::new()));

        let store = Store::open(&library).unwrap();
        assert!(store.history().unwrap().is_empty());
        assert_library_intact(&store);
        drop(store);
        assert_eq!(rows_in(&library), None);
    }

    #[test]
    fn the_history_file_cannot_be_opened_as_a_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HISTORY_FILE);
        assert!(matches!(Store::open(&path), Err(StoreError::Open(_))));
        assert!(!path.exists());
    }

    #[test]
    fn errors_name_the_file_they_are_about() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        cut_short(&library);
        let error = Store::open(&library).err().unwrap();
        assert!(error.to_string().contains("library.redb"), "{error}");

        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        drop(Store::open(&library).unwrap());
        {
            let db = Database::open(&library).unwrap();
            let tx = db.begin_write().unwrap();
            tx.open_table(META).unwrap().insert("schema", "99").unwrap();
            tx.commit().unwrap();
        }
        let error = Store::open(&library).err().unwrap();
        assert!(error.to_string().contains("library.redb was written by a newer"), "{error}");
    }

    /// How the program ended after a launch.
    #[derive(Debug, Clone, Copy)]
    enum Ending {
        /// Closed, so redb saved its allocator state on the way out.
        Closed,
        /// Killed, as a phone ends an app: the files are left as the last
        /// commit wrote them.
        Killed,
    }

    /// The endings this OS can imitate. A kill is imitated by copying the
    /// files while the store still holds them, which Windows refuses: redb
    /// locks the open file's byte range there.
    const ENDINGS: &[Ending] =
        if cfg!(windows) { &[Ending::Closed] } else { &[Ending::Closed, Ending::Killed] };

    /// The size of `library.redb` after each of `launches` opens of a
    /// library the move off it has just rebuilt, each running `during`
    /// before ending as `ending` says.
    fn library_sizes(launches: usize, ending: Ending, during: impl Fn(&Store)) -> Vec<u64> {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 50, 20);
        let files = [library.clone(), dir.path().join(HISTORY_FILE), dir.path().join(CACHE_FILE)];
        let size = |path: &Path| std::fs::metadata(path).unwrap().len();
        (0..launches)
            .map(|_| {
                let store = Store::open(&library).unwrap();
                during(&store);
                match ending {
                    Ending::Closed => drop(store),
                    Ending::Killed => {
                        let bytes: Vec<Vec<u8>> =
                            files.iter().map(|file| std::fs::read(file).unwrap()).collect();
                        drop(store);
                        for (file, bytes) in files.iter().zip(bytes) {
                            std::fs::write(file, bytes).unwrap();
                        }
                    }
                }
                size(&library)
            })
            .collect()
    }

    /// What a launch writes besides opening: a page read, a page of cards
    /// drawn again and a setting changed. The same rows each time, so the
    /// data does not grow and neither should the file.
    fn a_session(store: &Store) {
        store.record_progress(summary(7), 3).unwrap();
        let at = now_millis();
        let cards: Vec<(i32, String)> =
            (100..125).map(|id| (id, format!(r#"{{"at":{at},"card":{{"id":{id}}}}}"#))).collect();
        store.remember_cards(cards.iter().map(|(id, card)| (*id, card.as_str()))).unwrap();
        store.set_hidden_tags(&["yaoi".into(), format!("t{at}")]).unwrap();
    }

    /// redb grows a file once after it is rebuilt (on the Android emulator
    /// 3,686,400 to 6,836,224 bytes), when saving its allocator state no
    /// longer fits the free space. It must not keep growing launch after
    /// launch, which would push the phone's system backup past its limit.
    #[test]
    fn the_library_file_stops_growing_after_the_second_launch() {
        const LAUNCHES: usize = 6;
        for &ending in ENDINGS {
            let opened = library_sizes(LAUNCHES, ending, |_| {});
            let used = library_sizes(LAUNCHES, ending, a_session);
            for sizes in [&opened, &used] {
                assert!(
                    sizes[2..].iter().all(|size| *size <= sizes[1]),
                    "{ending:?}: grew after the second launch: {sizes:?}"
                );
            }
        }
    }

    #[test]
    fn recent_searches_are_newest_first_once_each_and_cut_to_the_bound() {
        let (store, _dir) = store();
        store.remember_search("one").unwrap();
        store.remember_search("  two ").unwrap();
        assert_eq!(store.remember_search("one").unwrap(), vec!["one", "two"]);
        assert_eq!(store.remember_search("   ").unwrap(), vec!["one", "two"], "empty is ignored");
        for i in 0..20 {
            store.remember_search(&format!("q{i}")).unwrap();
        }
        let searches = store.traces().unwrap().searches;
        assert_eq!(searches.len(), RECENT_SEARCHES_KEPT);
        assert_eq!(searches[0], "q19");
        assert_eq!(searches[RECENT_SEARCHES_KEPT - 1], "q8");
    }

    #[test]
    fn recent_searches_can_be_forgotten_one_or_all() {
        let (store, _dir) = store();
        for query in ["a", "b", "c"] {
            store.remember_search(query).unwrap();
        }
        assert_eq!(store.forget_searches(Some("b")).unwrap(), vec!["c", "a"]);
        assert_eq!(store.forget_searches(Some("nothing")).unwrap(), vec!["c", "a"]);
        assert!(store.forget_searches(None).unwrap().is_empty());
        assert!(store.traces().unwrap().searches.is_empty());
    }

    #[test]
    fn kept_results_come_back_exactly_as_sent() {
        let (store, dir) = store();
        assert_eq!(store.traces().unwrap().results, None);
        let rows = r#"[["sections korean",{"ids":[1,2,3],"scrollY":120,"foundAt":17}]]"#;
        store.keep_results(rows).unwrap();
        drop(store);
        let store = Store::open(dir.path().join("test.redb")).unwrap();
        assert_eq!(store.traces().unwrap().results.as_deref(), Some(rows));
    }

    #[test]
    fn scroll_places_keep_the_latest_written_up_to_the_bound() {
        let (store, _dir) = store();
        store.mark_scroll("first", 10).unwrap();
        for i in 0..SCROLL_PLACES_KEPT {
            store.mark_scroll(&format!("k{i}"), i as u32).unwrap();
        }
        store.mark_scroll("k0", 999).unwrap();
        let scroll = store.traces().unwrap().scroll;
        assert_eq!(scroll.len(), SCROLL_PLACES_KEPT);
        assert!(!scroll.iter().any(|(key, _)| key == "first"), "the oldest went");
        assert_eq!(scroll.last(), Some(&("k0".to_string(), 999)), "rewritten is newest");
        assert_eq!(scroll.iter().filter(|(key, _)| key == "k0").count(), 1);
    }

    fn old_traces() -> Traces {
        Traces {
            searches: vec!["old".into(), "shared".into()],
            results: Some(r#"[["old",{"ids":[9]}]]"#.into()),
            scroll: vec![("old screen".into(), 50), ("shared screen".into(), 60)],
        }
    }

    #[test]
    fn taking_in_traces_twice_is_the_same_as_once() {
        let (store, _dir) = store();
        let once = store.take_in_traces(&old_traces()).unwrap();
        let twice = store.take_in_traces(&old_traces()).unwrap();
        assert_eq!(once, twice);
        assert_eq!(store.traces().unwrap(), once);
        assert_eq!(once, old_traces());
    }

    #[test]
    fn traces_taken_in_go_behind_what_is_stored() {
        let (store, _dir) = store();
        store.remember_search("shared").unwrap();
        store.remember_search("new").unwrap();
        store.keep_results("[]").unwrap();
        store.mark_scroll("shared screen", 1).unwrap();

        let merged = store.take_in_traces(&old_traces()).unwrap();
        assert_eq!(merged.searches, vec!["new", "shared", "old"]);
        assert_eq!(merged.results.as_deref(), Some("[]"), "stored results win");
        assert_eq!(
            merged.scroll,
            vec![("old screen".to_string(), 50), ("shared screen".to_string(), 1)]
        );
    }

    #[test]
    fn traces_are_kept_in_the_history_file_and_not_in_the_library() {
        const TRACE: &str = "QZXVmarkerOfARecentSearch";
        let (store, dir) = store();
        store.remember_search(TRACE).unwrap();
        store.mark_scroll(&format!("sections {TRACE}"), 300).unwrap();
        store.keep_results(&format!(r#"[["{TRACE}",{{}}]]"#)).unwrap();
        drop(store);
        let library = std::fs::read(dir.path().join("test.redb")).unwrap();
        let history = std::fs::read(dir.path().join(HISTORY_FILE)).unwrap();
        assert!(!contains(&library, TRACE.as_bytes()));
        assert!(contains(&history, TRACE.as_bytes()));
    }

    #[test]
    fn clearing_reading_history_leaves_recent_searches() {
        let (store, _dir) = store();
        store.remember_search("kept").unwrap();
        store.record_progress(summary(1), 2).unwrap();
        store.clear_history().unwrap();
        assert!(store.history().unwrap().is_empty());
        assert_eq!(store.traces().unwrap().searches, vec!["kept"]);
    }

    #[test]
    fn traces_are_unavailable_with_the_history_file_and_the_library_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_before_the_split(dir.path(), &[entry(10, 100, 1)]);
        drop(Store::open(&library).unwrap());
        unreadable_but_finished(&dir.path().join(HISTORY_FILE));

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        let failures = [
            store.traces().map(drop).unwrap_err(),
            store.remember_search("q").map(drop).unwrap_err(),
            store.forget_searches(None).map(drop).unwrap_err(),
            store.keep_results("[]").unwrap_err(),
            store.mark_scroll("k", 1).unwrap_err(),
            store.take_in_traces(&old_traces()).map(drop).unwrap_err(),
        ];
        for error in failures {
            assert!(matches!(error, StoreError::History(_)), "{error:?}");
        }
        store.add_favorite(summary(2)).unwrap();
        assert_eq!(store.favorites().unwrap().len(), 2);
    }

    #[test]
    fn an_unreadable_traces_row_reads_as_empty_and_is_replaced() {
        let (store, _dir) = store();
        store
            .write_traces(|table| {
                table.insert(SEARCHES_ROW, "not json").map_err(db_err)?;
                table.insert(SCROLL_ROW, "{}").map_err(db_err)?;
                Ok(())
            })
            .unwrap();
        let traces = store.traces().unwrap();
        assert!(traces.searches.is_empty() && traces.scroll.is_empty());
        assert_eq!(store.remember_search("q").unwrap(), vec!["q"]);
    }

    const CARD_MARKER: &str = "QZXVmarkerOfAnOldCard";
    const WORD_MARKER: &str = "qzxvmarkerofanoldword";
    const FIRST_CARD: i32 = 8_880_000;

    /// A card row as `keep_cards` in the server writes it, about the size of
    /// a real one (some 700 bytes), with a title and an artist easy to find
    /// in raw bytes.
    fn card_row(id: i32) -> String {
        let tags: Vec<String> = (0..20).map(|t| format!(r#""female:tag number {t}""#)).collect();
        format!(
            r#"{{"at":1700000000,"card":{{"id":{id},"title":"{CARD_MARKER} {id}","language":"japanese","type":"doujinshi","artists":["{CARD_MARKER} artist"],"tags":[{}],"pages":24,"thumbnail_hash":"{}"}}}}"#,
            tags.join(","),
            "b".repeat(64)
        )
    }

    /// A word and what hitomi was found to carry it under.
    fn word_row(i: usize) -> (String, String) {
        (format!("{WORD_MARKER} {i}"), format!(r#"[["female",{i}],["tag",{}]]"#, i + 1))
    }

    /// Writes `cards` cards and `words` words into the tables 0.6.19 kept
    /// them in, creating `file` if needed. The file must not be open.
    fn plant_cards_and_words(file: &Path, cards: i32, words: usize) {
        let db = Database::create(file).unwrap();
        let tx = db.begin_write().unwrap();
        {
            let mut table = tx.open_table(CARDS).unwrap();
            for id in FIRST_CARD..FIRST_CARD + cards {
                table.insert(id, card_row(id).as_str()).unwrap();
            }
            let mut table = tx.open_table(WORDS).unwrap();
            for i in 0..words {
                let (word, row) = word_row(i);
                table.insert(word.as_str(), row.as_str()).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    /// A library as 0.6.19 left it with reading history, cards and words
    /// all inside `library.redb`.
    fn library_from_0_6_19(
        dir: &Path,
        history: &[HistoryEntry],
        cards: i32,
        words: usize,
    ) -> PathBuf {
        let library = library_from_before_the_split(dir, history);
        plant_cards_and_words(&library, cards, words);
        library
    }

    /// Which of the tables moved off the library `file` still holds. The
    /// file must not be open.
    fn moved_tables_in(file: &Path) -> Vec<String> {
        let db = Database::open(file).unwrap();
        let tx = db.begin_read().unwrap();
        let names: Vec<String> = tx.list_tables().unwrap().map(|t| t.name().to_string()).collect();
        moved_off().map(|t| t.table_name().to_string()).filter(|n| names.contains(n)).collect()
    }

    /// Whether any trace of the planted cards or words is in the file's
    /// bytes.
    fn holds_marked_cache(file: &Path) -> bool {
        let raw = std::fs::read(file).unwrap();
        contains(&raw, CARD_MARKER.as_bytes()) || contains(&raw, WORD_MARKER.as_bytes())
    }

    fn assert_cache_moved(store: &Store, cards: usize, words: usize) {
        assert_eq!(store.remembered_cards().unwrap(), cards);
        assert_eq!(store.kept_cards().unwrap().len(), cards);
        assert_eq!(store.remembered_card(FIRST_CARD).unwrap(), Some(card_row(FIRST_CARD)));
        let asked: Vec<String> = (0..words).map(|i| word_row(i).0).collect();
        let known = store.known_words(&asked).unwrap();
        assert_eq!(known, (0..words).map(word_row).collect::<Vec<_>>());
    }

    fn assert_cache_unavailable(store: &Store) {
        let error = store.remembered_card(FIRST_CARD).unwrap_err();
        assert!(matches!(error, StoreError::Cache(_)), "{error:?}");
        assert!(error.to_string().contains(CACHE_FILE), "{error}");
        assert!(matches!(store.remember_cards([(1, "{}")]), Err(StoreError::Cache(_))));
        assert!(matches!(store.known_words(&["w".into()]), Err(StoreError::Cache(_))));
        assert!(matches!(store.learn_words([("w", "{}")]), Err(StoreError::Cache(_))));
        assert!(matches!(store.kept_cards(), Err(StoreError::Cache(_))));
        assert!(matches!(store.remembered_cards(), Err(StoreError::Cache(_))));
    }

    /// The cache files set aside beside the library, checking the folder is
    /// one the system backup leaves out.
    fn cache_set_aside_files(dir: &Path) -> Vec<PathBuf> {
        assert!(KEPT_OUT_OF_SYSTEM_BACKUP.contains(&CACHE_SET_ASIDE_DIR));
        let Ok(entries) = std::fs::read_dir(dir.join(CACHE_SET_ASIDE_DIR)) else {
            return Vec::new();
        };
        entries
            .map(|e| e.unwrap().path())
            .filter(|p| file_label(p).starts_with("cache.redb.broken-"))
            .collect()
    }

    #[test]
    fn history_cards_and_words_from_0_6_19_move_in_one_open_with_one_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            library_from_0_6_19(dir.path(), &[entry(10, 100, 1), entry(20, 200, 2)], 30, 10);

        COPIES_STARTED.set(0);
        {
            let store = Store::open(&library).unwrap();
            assert_eq!(COPIES_STARTED.get(), 1, "one rebuild for the three tables");
            assert_eq!(by_id(&store), vec![(10, 100, 1), (20, 200, 2)]);
            assert_cache_moved(&store, 30, 10);
            assert_library_intact(&store);
        }
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
        assert_eq!(rows_in(&dir.path().join(HISTORY_FILE)).unwrap().len(), 2);
        assert!(holds_marked_cache(&dir.path().join(CACHE_FILE)));
        assert!(!holds_marked_cache(&dir.path().join(HISTORY_FILE)));
    }

    #[test]
    fn a_second_launch_after_the_cache_move_moves_and_rebuilds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 30, 10);
        drop(Store::open(&library).unwrap());

        COPIES_STARTED.set(0);
        let store = Store::open(&library).unwrap();
        assert_eq!(COPIES_STARTED.get(), 0, "no second rebuild");
        assert_cache_moved(&store, 30, 10);
        assert_eq!(store.history().unwrap().len(), 1);
        assert_library_intact(&store);
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
    }

    #[test]
    fn a_new_library_has_a_cache_file_and_nothing_to_move() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("library.redb");
        COPIES_STARTED.set(0);
        let store = Store::open(&library).unwrap();
        store.remember_cards([(1, "{}")]).unwrap();
        store.learn_words([("w", "[]")]).unwrap();
        drop(store);

        assert_eq!(COPIES_STARTED.get(), 0);
        assert!(dir.path().join(CACHE_FILE).exists());
        assert_eq!(moved_tables_in(&library), Vec::<String>::new(), "written to the cache file");
    }

    #[test]
    fn after_the_move_the_library_file_holds_no_trace_of_the_cards_or_words() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &marked_history(), 400, 200);
        assert!(holds_marked_cache(&library), "the check can see the rows");

        drop(Store::open(&library).unwrap());

        assert!(!holds_marked_cache(&library), "old card or word bytes are left in the library");
        assert!(!holds_marked_history(&library), "old history bytes are left in the library");
        assert!(holds_marked_cache(&dir.path().join(CACHE_FILE)));
        assert!(!spare(&library).exists());
        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_cache_moved(&store, 400, 200);
        assert_eq!(store.history().unwrap().len(), 400);
    }

    #[test]
    fn a_failed_cache_move_leaves_the_rest_usable_and_retries_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 30, 10);

        let store = failing_at(Step::CacheMerge, || Store::open(&library)).unwrap();
        assert_library_intact(&store);
        store.add_favorite(summary(2)).unwrap();
        assert_eq!(by_id(&store), vec![(10, 100, 1)], "the history moved all the same");
        assert_cache_unavailable(&store);
        drop(store);
        assert_eq!(
            moved_tables_in(&library),
            vec!["cards".to_string(), "words".to_string()],
            "the rebuild dropped the history and kept the cards and words"
        );

        let store = Store::open(&library).unwrap();
        assert_cache_moved(&store, 30, 10);
        assert_eq!(store.favorites().unwrap().len(), 2);
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
        assert!(!holds_marked_cache(&library));
    }

    /// The mirror of the test above: the history move fails while the
    /// cards and words move, so the rebuild must carry the old `history`
    /// table, the only copy of those rows, through copy, read-back and
    /// rename.
    #[test]
    fn a_failed_history_move_keeps_the_old_table_through_the_rebuild_and_retries() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 30, 10);

        COPIES_STARTED.set(0);
        let store = failing_at(Step::Merge, || Store::open(&library)).unwrap();
        assert_eq!(COPIES_STARTED.get(), 1, "the cards and words were rebuilt away");
        assert_library_intact(&store);
        store.add_favorite(summary(2)).unwrap();
        assert_history_unavailable(&store);
        assert_cache_moved(&store, 30, 10);
        drop(store);
        assert!(!spare(&library).exists(), "the rebuilt copy was put in place");
        assert_eq!(
            moved_tables_in(&library),
            vec!["history".to_string()],
            "the rebuild dropped the cards and words and kept the history"
        );
        assert_eq!(rows_in(&library).unwrap().len(), 1, "the old history row came through");
        assert!(!holds_marked_cache(&library));

        let store = Store::open(&library).unwrap();
        assert_eq!(by_id(&store), vec![(10, 100, 1)]);
        assert_eq!(store.favorites().unwrap().len(), 2);
        assert_cache_moved(&store, 30, 10);
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
    }

    #[test]
    fn a_combined_rebuild_cut_off_before_the_swap_finishes_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &marked_history(), 400, 200);

        let store = failing_at(Step::Swap, || Store::open(&library)).unwrap();
        assert_library_intact(&store);
        assert_eq!(store.history().unwrap().len(), 400);
        assert_cache_moved(&store, 400, 200);
        drop(store);
        assert_eq!(moved_tables_in(&library).len(), 3, "the old library is still whole");
        // What a crash part way through writing the copy would leave.
        std::fs::write(spare(&library), b"half a database").unwrap();

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_eq!(store.history().unwrap().len(), 400);
        assert_cache_moved(&store, 400, 200);
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
        assert!(!holds_marked_history(&library) && !holds_marked_cache(&library));
        assert!(!spare(&library).exists());
    }

    /// The copy into the cache file was committed and the process ended
    /// before the library let go of its rows: both hold the same ones.
    #[test]
    fn a_cache_move_cut_off_after_the_copy_finishes_on_the_next_open() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[], 30, 10);
        plant_cards_and_words(&dir.path().join(CACHE_FILE), 30, 10);

        let store = Store::open(&library).unwrap();
        assert_cache_moved(&store, 30, 10);
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
    }

    #[test]
    fn a_card_or_word_the_cache_file_already_holds_stays() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[], 2, 2);
        {
            let db = Database::create(dir.path().join(CACHE_FILE)).unwrap();
            let tx = db.begin_write().unwrap();
            tx.open_table(CARDS).unwrap().insert(FIRST_CARD, "held card").unwrap();
            tx.open_table(WORDS).unwrap().insert(word_row(0).0.as_str(), "held word").unwrap();
            tx.commit().unwrap();
        }

        let store = Store::open(&library).unwrap();
        assert_eq!(store.remembered_card(FIRST_CARD).unwrap().as_deref(), Some("held card"));
        assert_eq!(store.remembered_card(FIRST_CARD + 1).unwrap(), Some(card_row(FIRST_CARD + 1)));
        let known = store.known_words(&[word_row(0).0, word_row(1).0]).unwrap();
        assert_eq!(known, vec![(word_row(0).0, "held word".to_string()), word_row(1)]);
    }

    /// Everything in the cache can be asked for again, so an unreadable
    /// cache file is always set aside, never deleted, and a fresh one made.
    #[test]
    fn an_unreadable_cache_file_is_set_aside_and_started_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 30, 10);
        drop(Store::open(&library).unwrap());
        let cache = dir.path().join(CACHE_FILE);
        unreadable_but_finished(&cache);
        let before = std::fs::read(&cache).unwrap();

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        store.add_favorite(summary(2)).unwrap();
        assert_eq!(store.history().unwrap().len(), 1);
        assert_eq!(store.remembered_cards().unwrap(), 0, "cards are drawn again");
        store.remember_cards([(1, "{}")]).unwrap();
        let aside = cache_set_aside_files(dir.path());
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(&aside[0]).unwrap(), before, "kept as it was");
        assert!(set_aside_files(dir.path()).is_empty(), "not in the history's folder");

        assert_eq!(store.forget_cards().unwrap(), 1);
        assert!(cache_set_aside_files(dir.path()).is_empty(), "forgetting takes the copy too");
    }

    #[test]
    fn a_card_table_larger_than_a_batch_moves_whole() {
        let dir = tempfile::tempdir().unwrap();
        let cards = 2 * MOVE_BATCH_ROWS + 7;
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], cards as i32, 10);

        let store = Store::open(&library).unwrap();
        assert_cache_moved(&store, cards, 10);
        let last = FIRST_CARD + cards as i32 - 1;
        assert_eq!(store.remembered_card(last).unwrap(), Some(card_row(last)));
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
    }

    /// Each work's two readings meet in whichever batch holds its key, so a
    /// history longer than a batch keeps the same reading per work as one
    /// moved in a single pass.
    #[test]
    fn a_history_larger_than_a_batch_keeps_the_reading_seen_last_in_every_batch() {
        let dir = tempfile::tempdir().unwrap();
        let count = (MOVE_BATCH_ROWS + 5) as i32;
        let in_library: Vec<HistoryEntry> =
            (1..=count).map(|id| entry(id, 1_000 + id as u64, 1)).collect();
        let library = library_from_before_the_split(dir.path(), &in_library);
        let first_batch = 7;
        let second_batch = MOVE_BATCH_ROWS as i32 + 3;
        let tie = 100;
        let only_in_file = count + 50;
        plant_in_history_file(
            dir.path(),
            &[
                entry(first_batch, 999_999, 9),
                entry(second_batch, 1, 0),
                entry(tie, 1_000 + tie as u64, 6),
                entry(only_in_file, 5, 5),
            ],
        );

        let store = Store::open(&library).unwrap();
        let mut expected: Vec<(i32, u64, usize)> =
            (1..=count).map(|id| (id, 1_000 + id as u64, 1)).collect();
        expected[(first_batch - 1) as usize] = (first_batch, 999_999, 9);
        expected[(tie - 1) as usize] = (tie, 1_000 + tie as u64, 6);
        expected.push((only_in_file, 5, 5));
        let moved = by_id(&store);
        assert_eq!(moved.len(), count as usize + 1, "every row arrives once");
        assert_eq!(moved, expected);
        drop(store);
        assert_eq!(rows_in(&library), None);
    }

    #[test]
    fn a_move_cut_off_between_batches_keeps_the_library_whole_and_finishes_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let cards = MOVE_BATCH_ROWS + 5;
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], cards as i32, 10);

        let store = failing_at(Step::NextBatch, || Store::open(&library)).unwrap();
        assert_library_intact(&store);
        assert_eq!(by_id(&store), vec![(10, 100, 1)], "the history fits one batch and moved");
        assert_cache_unavailable(&store);
        drop(store);
        assert_eq!(
            moved_tables_in(&library),
            vec!["cards".to_string(), "words".to_string()],
            "the cards and words stay whole in the library"
        );

        let store = Store::open(&library).unwrap();
        assert_cache_moved(&store, cards, 10);
        assert_eq!(by_id(&store), vec![(10, 100, 1)]);
        drop(store);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
    }

    #[test]
    fn only_the_newest_set_aside_cache_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 3, 1);
        drop(Store::open(&library).unwrap());
        let cache = dir.path().join(CACHE_FILE);
        let mut newest = Vec::new();
        for _ in 0..3 {
            unreadable_but_finished(&cache);
            newest = std::fs::read(&cache).unwrap();
            drop(Store::open(&library).unwrap());
        }

        let aside = cache_set_aside_files(dir.path());
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert_eq!(std::fs::read(&aside[0]).unwrap(), newest);
    }

    #[test]
    fn a_cut_short_cache_file_is_set_aside_and_the_cards_still_move() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[], 30, 10);
        cut_short(&dir.path().join(CACHE_FILE));

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        assert_cache_moved(&store, 30, 10);
        drop(store);
        assert_eq!(cache_set_aside_files(dir.path()).len(), 1);
        assert_eq!(moved_tables_in(&library), Vec::<String>::new());
    }

    #[test]
    fn a_cache_file_that_cannot_be_used_leaves_favorites_and_history_working() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 30, 10);
        drop(Store::open(&library).unwrap());
        {
            let db = Database::open(dir.path().join(CACHE_FILE)).unwrap();
            let tx = db.begin_write().unwrap();
            tx.open_table(META).unwrap().insert("schema", "99").unwrap();
            tx.commit().unwrap();
        }

        let store = Store::open(&library).unwrap();
        assert_library_intact(&store);
        store.add_favorite(summary(2)).unwrap();
        store.set_hidden_tags(&["other".into()]).unwrap();
        assert_eq!(store.favorites().unwrap().len(), 2);
        assert_eq!(store.history().unwrap().len(), 1);
        store.record_progress(summary(3), 1).unwrap();
        assert_cache_unavailable(&store);
        assert!(store.remembered_cards().unwrap_err().to_string().contains("newer version"));
        assert!(matches!(store.forget_cards(), Err(StoreError::Cache(_))));
        assert!(cache_set_aside_files(dir.path()).is_empty(), "a newer file is left as it is");
    }

    /// Forgetting has to reach a cards table the library still holds, or
    /// the next open would bring the cards back.
    #[test]
    fn forgetting_cards_sticks_while_the_old_table_is_still_there() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[], 30, 10);
        let store = failing_at(Step::CacheMerge, || Store::open(&library)).unwrap();

        assert!(matches!(store.forget_cards(), Err(StoreError::Cache(_))));
        drop(store);

        let store = Store::open(&library).unwrap();
        assert_eq!(store.remembered_cards().unwrap(), 0, "no card comes back");
        assert_eq!(store.known_words(&[word_row(0).0]).unwrap().len(), 1, "words are not cards");
    }

    #[test]
    fn a_cache_file_held_by_another_copy_stops_the_open_like_a_held_library() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], 3, 1);
        let held = Database::create(dir.path().join(CACHE_FILE)).unwrap();

        let error = Store::open(&library).err().expect("the open is refused");
        assert!(matches!(&error, StoreError::AlreadyOpen(file) if file == CACHE_FILE), "{error:?}");
        drop(held);
        assert_eq!(moved_tables_in(&library).len(), 3, "nothing is dropped from the library");

        let store = Store::open(&library).unwrap();
        assert_cache_moved(&store, 3, 1);
        assert_eq!(store.history().unwrap().len(), 1);
    }

    #[test]
    fn the_cache_file_cannot_be_opened_as_a_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CACHE_FILE);
        assert!(matches!(Store::open(&path), Err(StoreError::Open(_))));
        assert!(!path.exists());
    }

    /// A `/proc/self/status` field in kB, on Linux.
    fn proc_status_kb(field: &str) -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|line| line.starts_with(field))?;
        line.split_whitespace().nth(1)?.parse().ok()
    }

    /// Time and peak memory of the first open after the update on a card
    /// table the size of a heavy reader's. Peak memory is the process's
    /// (`VmHWM`, reset just before the open), so run it alone:
    /// `cargo test -p tsuburu-store --release -- --ignored --exact
    /// tests::measure_the_move_of_a_large_card_table --nocapture`.
    #[test]
    #[ignore = "a measurement, run on its own"]
    fn measure_the_move_of_a_large_card_table() {
        for cards in [20_000, 50_000] {
            let dir = tempfile::tempdir().unwrap();
            let library = library_from_0_6_19(dir.path(), &[entry(10, 100, 1)], cards, 1_000);
            let data: usize =
                (FIRST_CARD..FIRST_CARD + cards).map(|id| card_row(id).len() + 4).sum();
            let file = std::fs::metadata(&library).unwrap().len();
            // Writing 5 resets VmHWM to the current resident size.
            let reset = std::fs::write("/proc/self/clear_refs", "5").is_ok();
            let rss_before = proc_status_kb("VmRSS:");

            let started = Instant::now();
            let store = Store::open(&library).unwrap();
            let took = started.elapsed();
            let peak = proc_status_kb("VmHWM:");

            assert_cache_moved(&store, cards as usize, 1_000);
            assert_eq!(store.history().unwrap().len(), 1);
            drop(store);
            assert_eq!(moved_tables_in(&library), Vec::<String>::new());
            println!(
                "{cards} cards: card data {data} B, library {file} B, open {took:?}, \
                 VmRSS before {rss_before:?} kB, VmHWM during {peak:?} kB (reset: {reset})"
            );
        }
    }

    /// Rows and bytes in pages of every table in `file`. The file must not
    /// be open.
    fn table_sizes(file: &Path) -> Vec<(String, u64, u64)> {
        let db = Database::open(file).unwrap();
        let tx = db.begin_read().unwrap();
        let names: Vec<String> = tx.list_tables().unwrap().map(|t| t.name().to_string()).collect();
        names
            .into_iter()
            .map(|name| {
                let table =
                    tx.open_untyped_table(TableDefinition::<&str, &str>::new(&name)).unwrap();
                let stats = table.stats().unwrap();
                let bytes = (stats.leaf_pages() + stats.branch_pages()) * 4096;
                (name, table.len().unwrap(), bytes)
            })
            .collect()
    }

    /// A library the size of one used for months (300 favorites on 40
    /// shelves, 60 artists, 2,000 works read, 5,000 cards drawn, 1,000
    /// words asked), measured table by table before and after the move,
    /// and the file size over five opens.
    #[test]
    fn a_used_library_keeps_only_the_readers_choices_after_the_move() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_from_0_6_19(dir.path(), &[], 0, 0);
        {
            let db = Database::open(&library).unwrap();
            let tx = db.begin_write().unwrap();
            {
                let mut favorites = tx.open_table(FAVORITES).unwrap();
                let mut folders = tx.open_table(FOLDERS).unwrap();
                for id in 0..300 {
                    let favorite = Favorite { summary: summary(id), added_at: 1_000, folder: None };
                    let json = serde_json::to_string(&favorite).unwrap();
                    favorites.insert(id, json.as_str()).unwrap();
                    folders.insert(id, format!("shelf {}", id % 40).as_str()).unwrap();
                }
                let mut artists = tx.open_table(ARTISTS).unwrap();
                for i in 0..60u64 {
                    artists.insert(format!("artist {i}").as_str(), i).unwrap();
                }
                let mut history = tx.open_table(HISTORY).unwrap();
                for id in 0..2_000 {
                    let json = serde_json::to_string(&entry(1_000_000 + id, 5, 3)).unwrap();
                    history.insert(1_000_000 + id, json.as_str()).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        plant_cards_and_words(&library, 5_000, 1_000);
        let size = |path: &Path| std::fs::metadata(path).unwrap().len();
        let before = table_sizes(&library);
        let file_before = size(&library);

        let mut file_sizes = Vec::new();
        for _ in 0..5 {
            drop(Store::open(&library).unwrap());
            file_sizes.push(size(&library));
        }
        let after = table_sizes(&library);

        let names: Vec<&str> = after.iter().map(|(name, _, _)| name.as_str()).collect();
        for moved in moved_off() {
            assert!(!names.contains(&moved.table_name()), "{names:?}");
        }
        for (name, rows, _) in &after {
            let was = before.iter().find(|(n, _, _)| n == name).map(|(_, r, _)| *r);
            assert_eq!(was, Some(*rows), "{name} keeps every row");
        }
        assert!(file_sizes[0] < file_before, "{file_sizes:?} against {file_before}");
        assert!(file_sizes[2..].iter().all(|s| *s <= file_sizes[1]), "{file_sizes:?}");
    }
}
