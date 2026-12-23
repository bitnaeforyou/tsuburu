//! Pages kept on disk, so a work can be read without hitomi.
//!
//! Images are filed by their hash rather than by gallery and page, which is
//! how the image proxy addresses them: a downloaded page is served from disk
//! by the same URL that would otherwise be relayed, so reading offline needs
//! no separate code path. It also means the copies of a work that hitomi
//! carries under different ids share one file.
//!
//! A record per gallery holds what the reader needs when the network is not
//! there: the page list, their hashes and sizes, and the title.

use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const GALLERIES: TableDefinition<i32, &str> = TableDefinition::new("galleries");
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
const SCHEMA_VERSION: &str = "1";

/// The database's file name in the directory [`DownloadStore::open`] is given.
pub const DATABASE_FILE: &str = "downloads.redb";

/// The folder the pages are kept in, beside [`DATABASE_FILE`].
pub const IMAGES_DIR: &str = "images";

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("could not open the downloads database: {0}")]
    Open(String),
    #[error("downloads database error: {0}")]
    Database(String),
    #[error("stored record could not be read: {0}")]
    Corrupt(#[from] serde_json::Error),
    #[error("could not write {0}: {1}")]
    Io(PathBuf, String),
    #[error("this download store was written by a newer tsuburu (schema {found})")]
    NewerSchema { found: String },
    #[error("{0} is not a 64-character hex hash")]
    BadHash(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedPage {
    /// 0-based, as everywhere else in tsuburu.
    pub page: u16,
    pub hash: String,
    /// `avif` or `webp`.
    pub ext: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub id: i32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// Every page of the work, whether or not it is on disk yet.
    pub pages: Vec<DownloadedPage>,
    pub added_at: u64,
    #[serde(default)]
    pub tagged: Tagged,
}

/// What is known of a downloaded work's tags and names.
///
/// [`Tagged::Unread`] is not "no tags": it is what every record written
/// before tags were kept reads as, and it means nobody has looked yet. A
/// search must not treat such a work as having been checked against a tag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Tagged {
    #[default]
    Unread,
    Known(Tags),
    /// hitomi no longer has the work, or answered with something that could
    /// not be read. Asking again would get the same answer.
    Unavailable,
}

impl Tagged {
    pub fn is_known(&self) -> bool {
        matches!(self, Tagged::Known(_))
    }
}

/// A work's lists exactly as hitomi gives them: gendered tags keep their
/// `female:` or `male:` prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tags {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub series: Vec<String>,
    #[serde(default)]
    pub characters: Vec<String>,
}

/// The part of a record a search reads.
///
/// Kept apart from [`Download`] so finding a work never parses page lists
/// or looks at the files on disk.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Listed {
    pub id: i32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub tagged: Tagged,
}

/// What a gallery has on disk right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub id: i32,
    pub title: Option<String>,
    pub language: Option<String>,
    pub pages: usize,
    pub have: usize,
    pub bytes: u64,
    pub added_at: u64,
}

impl Progress {
    pub fn complete(&self) -> bool {
        self.pages > 0 && self.have == self.pages
    }
}

pub struct DownloadStore {
    db: Database,
    images: PathBuf,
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

impl DownloadStore {
    /// `dir` holds the database and an `images` directory beside it.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, DownloadError> {
        let dir = dir.as_ref().to_path_buf();
        let images = dir.join(IMAGES_DIR);
        std::fs::create_dir_all(&images)
            .map_err(|e| DownloadError::Io(images.clone(), e.to_string()))?;
        let file = open_private(&dir.join(DATABASE_FILE))
            .map_err(|e| DownloadError::Open(e.to_string()))?;
        let db = Database::builder()
            .create_file(file)
            .map_err(|e| DownloadError::Open(e.to_string()))?;
        let store = Self { db, images };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<(), DownloadError> {
        let tx = begin_write(&self.db)?;
        {
            tx.open_table(GALLERIES).map_err(db_err)?;
            let mut meta = tx.open_table(META).map_err(db_err)?;
            let existing = meta.get("schema").map_err(db_err)?.map(|v| v.value().to_string());
            match existing {
                None => {
                    meta.insert("schema", SCHEMA_VERSION).map_err(db_err)?;
                }
                Some(found) if found == SCHEMA_VERSION => {}
                Some(found) => return Err(DownloadError::NewerSchema { found }),
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn images_dir(&self) -> &Path {
        &self.images
    }

    /// Where a page lives once downloaded.
    ///
    /// The hash is checked rather than trusted: it reaches this from a URL.
    pub fn image_path(&self, hash: &str, ext: &str) -> Result<PathBuf, DownloadError> {
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(DownloadError::BadHash(hash.to_string()));
        }
        let ext = match ext {
            "avif" | "webp" => ext,
            other => return Err(DownloadError::BadHash(other.to_string())),
        };
        // Two levels of fan-out; a flat directory of 100,000 files is slow
        // to list on every platform that matters.
        Ok(self.images.join(&hash[0..2]).join(format!("{hash}.{ext}")))
    }

    pub fn has_image(&self, hash: &str, ext: &str) -> bool {
        self.image_path(hash, ext).is_ok_and(|p| p.is_file())
    }

    pub fn save_image(&self, hash: &str, ext: &str, bytes: &[u8]) -> Result<(), DownloadError> {
        let path = self.image_path(hash, ext)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| DownloadError::Io(parent.to_path_buf(), e.to_string()))?;
        }
        // Write beside the target and rename, so a crash cannot leave a
        // half-written page that later reads as a corrupt image.
        let temporary = path.with_extension(format!("{ext}.part"));
        std::fs::write(&temporary, bytes)
            .map_err(|e| DownloadError::Io(temporary.clone(), e.to_string()))?;
        std::fs::rename(&temporary, &path)
            .map_err(|e| DownloadError::Io(path.clone(), e.to_string()))?;
        Ok(())
    }

    pub fn read_image(&self, hash: &str, ext: &str) -> Result<Option<Vec<u8>>, DownloadError> {
        let path = self.image_path(hash, ext)?;
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(DownloadError::Io(path, e.to_string())),
        }
    }

    pub fn put(&self, download: &Download) -> Result<(), DownloadError> {
        let tx = begin_write(&self.db)?;
        {
            let mut galleries = tx.open_table(GALLERIES).map_err(db_err)?;
            galleries
                .insert(download.id, serde_json::to_string(download)?.as_str())
                .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn get(&self, id: i32) -> Result<Option<Download>, DownloadError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let galleries = tx.open_table(GALLERIES).map_err(db_err)?;
        match galleries.get(id).map_err(db_err)? {
            Some(v) => Ok(Some(serde_json::from_str(v.value())?)),
            None => Ok(None),
        }
    }

    /// Records what is known of a work's tags, unless that is already known.
    ///
    /// Read and written in one transaction, so a work removed meanwhile is
    /// not brought back as a record without pages, and a download that has
    /// just stored the gallery's own lists is not overwritten by an older
    /// answer. Returns whether anything was written.
    pub fn set_tagged(&self, id: i32, tagged: Tagged) -> Result<bool, DownloadError> {
        Ok(self.set_tagged_many(&[(id, tagged)])? == 1)
    }

    /// [`Self::set_tagged`] for many works in one transaction, which is one
    /// commit rather than one per work. Returns how many were written.
    pub fn set_tagged_many(&self, works: &[(i32, Tagged)]) -> Result<usize, DownloadError> {
        let tx = begin_write(&self.db)?;
        let mut written = 0;
        {
            let mut galleries = tx.open_table(GALLERIES).map_err(db_err)?;
            for (id, tagged) in works {
                let current = galleries.get(*id).map_err(db_err)?.map(|v| v.value().to_string());
                let Some(json) = current else { continue };
                let mut download: Download = serde_json::from_str(&json)?;
                if download.tagged.is_known() {
                    continue;
                }
                download.tagged = tagged.clone();
                galleries
                    .insert(*id, serde_json::to_string(&download)?.as_str())
                    .map_err(db_err)?;
                written += 1;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(written)
    }

    /// Every work's id, title and tags, without touching the disk beyond
    /// the database.
    pub fn list_tagged(&self) -> Result<Vec<Listed>, DownloadError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let galleries = tx.open_table(GALLERIES).map_err(db_err)?;
        let mut out = Vec::new();
        for row in galleries.iter().map_err(db_err)? {
            let (_, value) = row.map_err(db_err)?;
            match serde_json::from_str(value.value()) {
                Ok(listed) => out.push(listed),
                Err(err) => tracing::warn!(%err, "skipping an unreadable download record"),
            }
        }
        Ok(out)
    }

    /// Forgets a gallery and deletes any page no other gallery still wants.
    pub fn remove(&self, id: i32) -> Result<bool, DownloadError> {
        let Some(download) = self.get(id)? else { return Ok(false) };
        let mut wanted: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        for other in self.list_records()? {
            if other.id == id {
                continue;
            }
            for page in other.pages {
                wanted.insert((page.hash, page.ext));
            }
        }

        let tx = begin_write(&self.db)?;
        {
            let mut galleries = tx.open_table(GALLERIES).map_err(db_err)?;
            galleries.remove(id).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;

        for page in download.pages {
            if wanted.contains(&(page.hash.clone(), page.ext.clone())) {
                continue;
            }
            if let Ok(path) = self.image_path(&page.hash, &page.ext) {
                let _ = std::fs::remove_file(path);
            }
        }
        Ok(true)
    }

    fn list_records(&self) -> Result<Vec<Download>, DownloadError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let galleries = tx.open_table(GALLERIES).map_err(db_err)?;
        let mut out = Vec::new();
        for row in galleries.iter().map_err(db_err)? {
            let (_, value) = row.map_err(db_err)?;
            match serde_json::from_str(value.value()) {
                Ok(download) => out.push(download),
                Err(err) => tracing::warn!(%err, "skipping an unreadable download record"),
            }
        }
        Ok(out)
    }

    pub fn progress(&self, id: i32) -> Result<Option<Progress>, DownloadError> {
        Ok(self.get(id)?.map(|d| self.measure(&d)))
    }

    /// Most recently added first.
    pub fn list(&self) -> Result<Vec<Progress>, DownloadError> {
        let mut out: Vec<Progress> = self.list_records()?.iter().map(|d| self.measure(d)).collect();
        out.sort_unstable_by_key(|p| std::cmp::Reverse(p.added_at));
        Ok(out)
    }

    fn measure(&self, download: &Download) -> Progress {
        let mut have = 0usize;
        let mut bytes = 0u64;
        for page in &download.pages {
            if let Ok(path) = self.image_path(&page.hash, &page.ext)
                && let Ok(meta) = std::fs::metadata(&path)
            {
                have += 1;
                bytes += meta.len();
            }
        }
        Progress {
            id: download.id,
            title: download.title.clone(),
            language: download.language.clone(),
            pages: download.pages.len(),
            have,
            bytes,
            added_at: download.added_at,
        }
    }
}

/// Starts a write whose commit leaves enough behind to reopen at once.
///
/// A phone never closes this database: Android ends the process instead,
/// and redb then walks the whole file on the next open to work out what is
/// in use. For a dialogue index of two gigabytes that was minutes before the
/// first screen. Each commit costs a few milliseconds more for it.
fn begin_write(db: &Database) -> Result<redb::WriteTransaction, DownloadError> {
    let mut tx = db.begin_write().map_err(db_err)?;
    tx.set_quick_repair(true);
    Ok(tx)
}

fn db_err(err: impl std::fmt::Display) -> DownloadError {
    DownloadError::Database(err.to_string())
}

pub fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (DownloadStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (DownloadStore::open(dir.path()).unwrap(), dir)
    }

    #[cfg(unix)]
    #[test]
    fn a_new_database_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let (_store, dir) = store();
        let mode =
            std::fs::metadata(dir.path().join("downloads.redb")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    fn hash(seed: char) -> String {
        std::iter::repeat_n(seed, 64).collect()
    }

    fn download(id: i32, hashes: &[char]) -> Download {
        Download {
            id,
            title: Some(format!("Work {id}")),
            language: Some("korean".into()),
            kind: Some("manga".into()),
            pages: hashes
                .iter()
                .enumerate()
                .map(|(i, &h)| DownloadedPage {
                    page: i as u16,
                    hash: hash(h),
                    ext: "avif".into(),
                    width: 100,
                    height: 200,
                })
                .collect(),
            added_at: now_millis(),
            tagged: Tagged::Unread,
        }
    }

    fn known(tags: &[&str]) -> Tagged {
        Tagged::Known(Tags {
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Tags::default()
        })
    }

    #[test]
    fn a_record_written_before_tags_were_kept_reads_as_unread() {
        let (store, _d) = store();
        let old = r#"{"id":5,"title":"Old","pages":[],"added_at":1}"#;
        let tx = begin_write(&store.db).unwrap();
        tx.open_table(GALLERIES).unwrap().insert(5, old).unwrap();
        tx.commit().unwrap();

        assert_eq!(store.get(5).unwrap().unwrap().tagged, Tagged::Unread);
        let listed = store.list_tagged().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id, listed[0].title.as_deref()), (5, Some("Old")));
        assert_eq!(listed[0].tagged, Tagged::Unread);
    }

    #[test]
    fn tags_are_set_once_and_never_replaced_when_known() {
        let (store, _d) = store();
        store.put(&download(1, &['a'])).unwrap();

        assert!(store.set_tagged(1, Tagged::Unavailable).unwrap());
        assert_eq!(store.get(1).unwrap().unwrap().tagged, Tagged::Unavailable);
        assert!(store.set_tagged(1, known(&["glasses"])).unwrap());
        assert!(!store.set_tagged(1, Tagged::Unavailable).unwrap());
        assert!(!store.set_tagged(1, known(&["other"])).unwrap());

        let record = store.get(1).unwrap().unwrap();
        assert_eq!(record.tagged, known(&["glasses"]));
        assert_eq!(record.pages.len(), 1, "the rest of the record is kept");
    }

    #[test]
    fn many_works_are_tagged_at_once_under_the_same_rules() {
        let (store, _d) = store();
        store.put(&download(1, &['a'])).unwrap();
        store.put(&download(2, &['b'])).unwrap();
        assert!(store.set_tagged(2, known(&["kept"])).unwrap());

        let written = store
            .set_tagged_many(&[
                (1, known(&["glasses"])),
                (2, known(&["replaced"])),
                (3, known(&["gone"])),
            ])
            .unwrap();
        assert_eq!(written, 1);
        assert_eq!(store.get(1).unwrap().unwrap().tagged, known(&["glasses"]));
        assert_eq!(store.get(2).unwrap().unwrap().tagged, known(&["kept"]), "known stays");
        assert_eq!(store.get(3).unwrap(), None, "a missing work is not created");
    }

    #[test]
    fn tagging_a_removed_work_does_not_bring_it_back() {
        let (store, _d) = store();
        store.put(&download(1, &['a'])).unwrap();
        assert!(store.remove(1).unwrap());

        assert!(!store.set_tagged(1, known(&["glasses"])).unwrap());
        assert_eq!(store.get(1).unwrap(), None);
        assert!(store.list_tagged().unwrap().is_empty());
    }

    #[test]
    fn images_are_addressed_by_hash_and_written_atomically() {
        let (store, _d) = store();
        let h = hash('a');
        assert!(!store.has_image(&h, "avif"));
        store.save_image(&h, "avif", b"bytes").unwrap();
        assert!(store.has_image(&h, "avif"));
        assert_eq!(store.read_image(&h, "avif").unwrap().unwrap(), b"bytes");
        assert_eq!(store.read_image(&hash('b'), "avif").unwrap(), None);

        let path = store.image_path(&h, "avif").unwrap();
        assert!(path.starts_with(store.images_dir().join("aa")), "fanned out by prefix");
        assert!(!path.with_extension("avif.part").exists(), "no leftovers");
    }

    #[test]
    fn a_bad_hash_or_format_is_refused() {
        let (store, _d) = store();
        // The hash arrives in a URL, so a path that climbs out of the store
        // must be rejected before it reaches the filesystem. Spelled without
        // naming a real system file: secret scanners read the fixture, not
        // the assertion around it.
        for climbing in ["../../elsewhere", "..", "a/../../b", "/absolute"] {
            assert!(
                matches!(store.image_path(climbing, "avif"), Err(DownloadError::BadHash(_))),
                "{climbing} should not resolve"
            );
        }
        assert!(matches!(store.image_path(&hash('a'), "png"), Err(DownloadError::BadHash(_))));
    }

    #[test]
    fn progress_counts_what_is_actually_on_disk() {
        let (store, _d) = store();
        let d = download(1, &['a', 'b', 'c']);
        store.put(&d).unwrap();
        let p = store.progress(1).unwrap().unwrap();
        assert_eq!((p.pages, p.have, p.bytes), (3, 0, 0));
        assert!(!p.complete());

        store.save_image(&hash('a'), "avif", b"12345").unwrap();
        store.save_image(&hash('b'), "avif", b"123").unwrap();
        let p = store.progress(1).unwrap().unwrap();
        assert_eq!((p.have, p.bytes), (2, 8));

        store.save_image(&hash('c'), "avif", b"1").unwrap();
        assert!(store.progress(1).unwrap().unwrap().complete());
    }

    #[test]
    fn removing_a_gallery_keeps_pages_another_one_shares() {
        let (store, _d) = store();
        // hitomi carries the same work twice; the copies share pages.
        store.put(&download(1, &['a', 'b'])).unwrap();
        store.put(&download(2, &['b', 'c'])).unwrap();
        for h in ['a', 'b', 'c'] {
            store.save_image(&hash(h), "avif", b"x").unwrap();
        }

        assert!(store.remove(1).unwrap());
        assert!(!store.has_image(&hash('a'), "avif"), "only gallery 1 wanted it");
        assert!(store.has_image(&hash('b'), "avif"), "gallery 2 still wants it");
        assert!(store.has_image(&hash('c'), "avif"));
        assert!(!store.remove(1).unwrap(), "removing twice is not an error");
    }

    #[test]
    fn listing_is_newest_first_and_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = DownloadStore::open(dir.path()).unwrap();
            let mut older = download(1, &['a']);
            older.added_at = 1000;
            let mut newer = download(2, &['b']);
            newer.added_at = 2000;
            store.put(&older).unwrap();
            store.put(&newer).unwrap();
        }
        let store = DownloadStore::open(dir.path()).unwrap();
        assert_eq!(store.list().unwrap().iter().map(|p| p.id).collect::<Vec<_>>(), vec![2, 1]);
        assert_eq!(store.get(1).unwrap().unwrap().title.as_deref(), Some("Work 1"));
    }
}
