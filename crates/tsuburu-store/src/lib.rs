//! 로컬 라이브러리 — 즐겨찾기, 읽음 기록, 이어보기.
//!
//! redb 파일에 담는다. 순수 Rust라 C 의존성이 없고, 단일 바이너리 배포와
//! 크로스컴파일이 조건 없이 성립한다.
//!
//! The reading history has a file of its own, [`HISTORY_FILE`], beside the
//! library: a phone's system backup and device transfer work file by file, and
//! they are to carry favorites and settings without the history.
//!
//! 즐겨찾기와 기록은 **카드 요약을 함께 저장한다.** 목록을 그리려고 갤러리
//! 메타데이터를 다시 받으면 한 건에 최대 230 KB가 오간다. 요약을 들고 있으면
//! 목록이 즉시 뜨고 오프라인에서도 보인다.

use redb::{Database, ReadableTable, ReadableTableMetadata, TableDefinition, TableHandle};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const FAVORITES: TableDefinition<i32, &str> = TableDefinition::new("favorites");
const HISTORY: TableDefinition<i32, &str> = TableDefinition::new("history");
/// Artist name (lower case) -> when it was followed.
const ARTISTS: TableDefinition<&str, u64> = TableDefinition::new("artists");
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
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

const SCHEMA_VERSION: &str = "1";

/// The file the reading history is kept in, beside the library file.
pub const HISTORY_FILE: &str = "history.redb";

/// Files in the data directory a phone's own system backup and device
/// transfer leave out, so they carry favorites and settings but not what was
/// read. The Android rules in `mobile/src-tauri/gen/android` list the same
/// names, and the iOS shell marks these files.
pub const KEPT_OUT_OF_SYSTEM_BACKUP: &[&str] = &[HISTORY_FILE];

/// Left in the library once its history has been moved to [`HISTORY_FILE`].
const HISTORY_MOVED: &str = "history_moved";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("could not open the library database: {0}")]
    Open(String),
    #[error("library database error: {0}")]
    Database(String),
    #[error("stored record could not be read: {0}")]
    Corrupt(#[from] serde_json::Error),
    #[error("no suitable data directory for this platform")]
    NoDataDir,
    #[error(
        "this library was written by a newer version of tsuburu (schema {found}, expected {expected})"
    )]
    NewerSchema { found: String, expected: String },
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

pub struct Store {
    db: Database,
    /// [`HISTORY_FILE`], holding only the `history` table and its own schema
    /// note.
    history: Database,
    path: PathBuf,
}

/// The per-user directory every tsuburu database lives in.
pub fn data_dir() -> Result<PathBuf, StoreError> {
    // A phone has no home directory to keep things under: the operating
    // system hands the app a place of its own, and the app says where that
    // is. Nothing else sets this, so a desktop is unaffected.
    if let Some(given) = std::env::var_os("TSUBURU_DATA_DIR") {
        let dir = PathBuf::from(given);
        make_private_dir(&dir).map_err(|e| StoreError::Open(e.to_string()))?;
        return Ok(dir);
    }
    let dirs =
        directories::ProjectDirs::from("la", "tsuburu", "tsuburu").ok_or(StoreError::NoDataDir)?;
    let dir = dirs.data_dir().to_path_buf();
    make_private_dir(&dir).map_err(|e| StoreError::Open(e.to_string()))?;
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

fn open_database(path: &Path) -> Result<Database, StoreError> {
    let file = open_private(path).map_err(|e| StoreError::Open(e.to_string()))?;
    Database::builder().create_file(file).map_err(|e| StoreError::Open(e.to_string()))
}

/// 테이블을 만들고 스키마 버전을 확인한다.
///
/// 더 새로운 버전이 쓴 파일을 만나면 열지 않는다. 모르는 형식을 덮어써서
/// 사용자의 즐겨찾기를 날리는 것보다 열지 못하는 편이 낫다.
///
/// The `history` table is not made here: a library made by this version
/// never has one, and one that does is from before [`HISTORY_FILE`].
fn init_library_schema(db: &Database) -> Result<(), StoreError> {
    let tx = begin_write(db)?;
    tx.open_table(FAVORITES).map_err(db_err)?;
    tx.open_table(ARTISTS).map_err(db_err)?;
    check_schema(&tx)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

/// The history file carries a schema note of its own, so a later version
/// that changes it is refused here the same way a newer library is.
fn init_history_schema(db: &Database) -> Result<(), StoreError> {
    let tx = begin_write(db)?;
    tx.open_table(HISTORY).map_err(db_err)?;
    check_schema(&tx)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

fn check_schema(tx: &redb::WriteTransaction) -> Result<(), StoreError> {
    let mut meta = tx.open_table(META).map_err(db_err)?;
    let existing = meta.get("schema").map_err(db_err)?.map(|v| v.value().to_string());
    match existing {
        None => {
            meta.insert("schema", SCHEMA_VERSION).map_err(db_err)?;
            Ok(())
        }
        Some(found) if found == SCHEMA_VERSION => Ok(()),
        Some(found) => Err(StoreError::NewerSchema { found, expected: SCHEMA_VERSION.into() }),
    }
}

/// Moves reading history a library from before [`HISTORY_FILE`] still holds
/// into that file, and hands back the history file to use from here on.
///
/// In this order, so that stopping anywhere loses nothing: the rows are
/// copied in one transaction; the history file is closed, opened again and
/// read back against what was meant to be in it; only then does the library
/// drop its table and take a note, in one more transaction. Cut off before
/// that last commit, the next open finds the old table again and repeats the
/// move, which [`merge_history`] makes safe to do twice.
///
/// Whether to move is decided by the old table being there, not by the note:
/// 0.6.19 recreates the table when it opens a library, so after going back to
/// it and forward again, what it wrote is moved as well.
fn move_history_off_the_library(
    library: &Database,
    history: Database,
    history_path: &Path,
) -> Result<Database, StoreError> {
    let Some(old) = legacy_history(library)? else {
        return Ok(history);
    };
    let kept = merge_history(&history, &old)?;
    drop(history);
    let history = open_database(history_path)?;
    if !reads_back(&history, &kept)? {
        // Nothing is lost by stopping here: the library keeps its rows and
        // the next open tries again.
        tracing::warn!("the moved reading history did not read back; keeping the old copy");
        return Ok(history);
    }
    let tx = begin_write(library)?;
    tx.delete_table(HISTORY).map_err(db_err)?;
    tx.open_table(META).map_err(db_err)?.insert(HISTORY_MOVED, "1").map_err(db_err)?;
    tx.commit().map_err(db_err)?;
    tracing::info!(rows = old.len(), "moved the reading history to its own file");
    Ok(history)
}

/// The library's own history rows, as stored, or `None` when it has no
/// history table.
fn legacy_history(library: &Database) -> Result<Option<Vec<(i32, String)>>, StoreError> {
    let tx = library.begin_read().map_err(db_err)?;
    let table = match tx.open_table(HISTORY) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(db_err(error)),
    };
    let mut rows = Vec::new();
    for row in table.iter().map_err(db_err)? {
        let (id, value) = row.map_err(db_err)?;
        rows.push((id.value(), value.value().to_string()));
    }
    Ok(Some(rows))
}

/// Writes `old` into the history file in one transaction and returns, for
/// each of its works, the row the file holds afterwards.
///
/// A work already in the file keeps whichever reading was seen last, and the
/// file's row on a tie or when the library's row cannot be read: after an
/// interrupted move the two are the same row, and the file is where every
/// reading since the move went. Rows are copied as stored, not re-encoded.
fn merge_history(
    history: &Database,
    old: &[(i32, String)],
) -> Result<Vec<(i32, String)>, StoreError> {
    let tx = begin_write(history)?;
    let mut kept = Vec::with_capacity(old.len());
    {
        let mut table = tx.open_table(HISTORY).map_err(db_err)?;
        for (id, row) in old {
            let held = table.get(*id).map_err(db_err)?.map(|v| v.value().to_string());
            let chosen = match held {
                Some(held) if !seen_later(row, &held) => held,
                _ => {
                    table.insert(*id, row.as_str()).map_err(db_err)?;
                    row.clone()
                }
            };
            kept.push((*id, chosen));
        }
    }
    tx.commit().map_err(db_err)?;
    Ok(kept)
}

/// Whether history row `a` was seen strictly later than row `b`.
fn seen_later(a: &str, b: &str) -> bool {
    #[derive(Deserialize)]
    struct Seen {
        last_seen_at: u64,
    }
    let seen = |row: &str| serde_json::from_str::<Seen>(row).ok().map(|s| s.last_seen_at);
    match (seen(a), seen(b)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Whether the history file holds every row in `kept` exactly.
fn reads_back(history: &Database, kept: &[(i32, String)]) -> Result<bool, StoreError> {
    let tx = history.begin_read().map_err(db_err)?;
    let table = tx.open_table(HISTORY).map_err(db_err)?;
    if (table.len().map_err(db_err)? as usize) < kept.len() {
        return Ok(false);
    }
    for (id, row) in kept {
        match table.get(*id).map_err(db_err)? {
            Some(held) if held.value() == row.as_str() => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

impl Store {
    /// OS 표준 애플리케이션 데이터 디렉터리에 연다.
    pub fn open_default() -> Result<Self, StoreError> {
        Self::open(data_dir()?.join("library.redb"))
    }

    /// Opens the library at `path` and the reading history in
    /// [`HISTORY_FILE`] beside it, creating either if missing.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        let db = open_database(&path)?;
        init_library_schema(&db)?;
        let history_path = path.with_file_name(HISTORY_FILE);
        let history = open_database(&history_path)?;
        init_history_schema(&history)?;
        let history = move_history_off_the_library(&db, history, &history_path)?;
        let store = Self { db, history, path };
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

    /// 최근에 본 것부터.
    pub fn history(&self) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut all: Vec<HistoryEntry> = self.list(HISTORY)?;
        all.sort_unstable_by_key(|h| std::cmp::Reverse(h.last_seen_at));
        Ok(all)
    }

    pub fn clear_history(&self) -> Result<(), StoreError> {
        let tx = begin_write(&self.history)?;
        {
            let mut table = tx.open_table(HISTORY).map_err(db_err)?;
            table.retain(|_, _| false).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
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
        let tx = self.db.begin_read().map_err(db_err)?;
        let t = match tx.open_table(CARDS) {
            Ok(t) => t,
            // Nothing has been remembered yet, which is not a failure.
            Err(_) => return Ok(None),
        };
        Ok(t.get(id).map_err(db_err)?.map(|v| v.value().to_string()))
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
        let tx = begin_write(&self.db)?;
        {
            let mut t = tx.open_table(CARDS).map_err(db_err)?;
            for (id, json) in cards {
                t.insert(id, json).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// What hitomi was found to carry a word under, as it was written down.
    ///
    /// Offering a word means knowing whether hitomi has it about a woman, a
    /// man, or nobody, and how many works each has - which is three small
    /// requests per word, most of them answering "no such list". The answer
    /// does not change often, so it is asked once and kept: after the first
    /// time a word is offered, suggesting it costs nothing.
    pub fn known_words(&self, words: &[String]) -> Result<Vec<(String, String)>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(WORDS) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for word in words {
            if let Some(found) = t.get(word.as_str()).map_err(db_err)? {
                out.push((word.clone(), found.value().to_string()));
            }
        }
        Ok(out)
    }

    /// Writes down what a round of asking found, in one commit.
    pub fn learn_words<'a>(
        &self,
        words: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<(), StoreError> {
        let tx = begin_write(&self.db)?;
        {
            let mut t = tx.open_table(WORDS).map_err(db_err)?;
            for (word, found) in words {
                t.insert(word, found).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Every card kept from browsing, as the JSON it was stored as.
    ///
    /// The names in them are the only vocabulary of artists this machine has
    /// without a metadata snapshot: hitomi publishes no list of who draws for
    /// it, so what the reader has already seen is what can be suggested.
    pub fn kept_cards(&self) -> Result<Vec<String>, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(CARDS) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for row in t.iter().map_err(db_err)? {
            out.push(row.map_err(db_err)?.1.value().to_string());
        }
        Ok(out)
    }

    /// How many are held, and throwing them away. Offered in settings because
    /// this is the one thing here that grows without the reader asking it to.
    pub fn remembered_cards(&self) -> Result<usize, StoreError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let Ok(t) = tx.open_table(CARDS) else { return Ok(0) };
        Ok(t.len().map_err(db_err)? as usize)
    }

    pub fn forget_cards(&self) -> Result<usize, StoreError> {
        let held = self.remembered_cards()?;
        let tx = begin_write(&self.db)?;
        {
            let mut t = tx.open_table(CARDS).map_err(db_err)?;
            t.retain(|_, _| false).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(held)
    }

    // --- 공통 ---

    /// The file a table lives in. Every keyed read and write goes through
    /// this, so none of them can reach the history in the library file.
    fn database_for(&self, table: TableDefinition<i32, &'static str>) -> &Database {
        if table.name() == HISTORY.name() { &self.history } else { &self.db }
    }

    fn put<T: Serialize>(
        &self,
        table: TableDefinition<i32, &'static str>,
        id: i32,
        value: &T,
    ) -> Result<(), StoreError> {
        let json = serde_json::to_string(value)?;
        let tx = begin_write(self.database_for(table))?;
        {
            let mut t = tx.open_table(table).map_err(db_err)?;
            t.insert(id, json.as_str()).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn get<T: for<'de> Deserialize<'de>>(
        &self,
        table: TableDefinition<i32, &'static str>,
        id: i32,
    ) -> Result<Option<T>, StoreError> {
        let tx = self.database_for(table).begin_read().map_err(db_err)?;
        let t = tx.open_table(table).map_err(db_err)?;
        match t.get(id).map_err(db_err)? {
            Some(v) => Ok(Some(serde_json::from_str(v.value())?)),
            None => Ok(None),
        }
    }

    fn delete(
        &self,
        table: TableDefinition<i32, &'static str>,
        id: i32,
    ) -> Result<bool, StoreError> {
        let tx = begin_write(self.database_for(table))?;
        let existed;
        {
            let mut t = tx.open_table(table).map_err(db_err)?;
            existed = t.remove(id).map_err(db_err)?.is_some();
        }
        tx.commit().map_err(db_err)?;
        Ok(existed)
    }

    fn list<T: for<'de> Deserialize<'de>>(
        &self,
        table: TableDefinition<i32, &'static str>,
    ) -> Result<Vec<T>, StoreError> {
        let tx = self.database_for(table).begin_read().map_err(db_err)?;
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
        assert!(!store.follows_artist("Keso").unwrap());
        assert!(store.follow_artist("Keso").unwrap());
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.follow_artist("borusiti").unwrap();
        assert!(store.follows_artist("keso").unwrap(), "the spelling varies by upload");

        assert_eq!(store.followed_artists().unwrap(), vec!["borusiti", "keso"]);

        // Following again must not reorder what the user has arranged.
        store.follow_artist("keso").unwrap();
        assert_eq!(store.followed_artists().unwrap(), vec!["borusiti", "keso"]);

        assert!(store.unfollow_artist("KESO").unwrap());
        assert_eq!(store.followed_artists().unwrap(), vec!["borusiti"]);
        assert!(!store.unfollow_artist("keso").unwrap());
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

    fn moved_note(library: &Path) -> Option<String> {
        let db = Database::open(library).unwrap();
        let tx = db.begin_read().unwrap();
        let meta = tx.open_table(META).unwrap();
        meta.get(HISTORY_MOVED).unwrap().map(|v| v.value().to_string())
    }

    /// A library as 0.6.19 left it: favorites, artists, a shelf and both tag
    /// lists in `library.redb`, the reading history beside them, and no
    /// history file yet.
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
        assert_eq!(moved_note(&library).as_deref(), Some("1"));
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
        assert_eq!(moved_note(&library).as_deref(), Some("1"));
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
        assert_eq!(moved_note(&library), None, "there was nothing to move");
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
}
