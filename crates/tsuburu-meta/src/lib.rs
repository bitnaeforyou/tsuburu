//! A local snapshot of gallery metadata.
//!
//! The first design deliberately avoided downloading a metadata snapshot
//! (hundreds of megabytes, periodic syncing). A published `data.db` is exactly
//! that snapshot, and when the user already has it, keeping it locally turns
//! cards into a lookup instead of a 200 KB fetch and makes Korean titles,
//! artists, series and characters searchable offline.
//!
//! Anything newer than the snapshot still goes to the network; callers
//! check [`MetaStore::latest_id`].

use redb::{
    Database, MultimapTableDefinition, ReadableTable, ReadableTableMetadata, TableDefinition,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tsuburu_text::{codes_bounded, codes_bounded_into};

const WORKS: TableDefinition<i32, &[u8]> = TableDefinition::new("works");
/// id -> the title's match codes. Scanning these avoids decoding a work and
/// re-normalising 1.4 million titles on every query.
const TITLES: TableDefinition<i32, &[u8]> = TableDefinition::new("titles");
/// "tag:glasses" -> ids. Sorted keys make prefix suggestions a range scan.
const TERMS: MultimapTableDefinition<&str, i32> = MultimapTableDefinition::new("terms");
const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
/// 2: titles stored as match codes. 3: those codes keep Latin word bounds.
/// 4: they cover scripts other than Hangul.
const SCHEMA_VERSION: &str = "4";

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
/// Page cache; the title scan streams rather than revisiting, so the
/// operating system's own cache is the one that matters.
const CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("could not open the metadata database: {0}")]
    Open(String),
    #[error("metadata database error: {0}")]
    Database(String),
    #[error("stored record could not be read: {0}")]
    Corrupt(String),
    #[error("this metadata snapshot was written by a newer tsuburu (schema {found})")]
    NewerSchema { found: String },
    #[error("this metadata snapshot uses an old layout (schema {found}); import it again")]
    OlderSchema { found: String },
}

impl From<serde_json::Error> for MetaError {
    fn from(err: serde_json::Error) -> Self {
        MetaError::Corrupt(err.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub id: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artists: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub characters: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Unix seconds, when the source had a usable date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<i64>,
    #[serde(default)]
    pub pages: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_hash: Option<String>,
    #[serde(default)]
    pub exists: bool,
}

/// The one spelling of a work's kind.
///
/// hitomi writes "image set" in one place and "imageset" in another, and a
/// work that arrived through an import and the same work fetched live have to
/// end up saying the same thing or one of them stops matching a filter.
pub fn normalized_kind(said: &str) -> String {
    said.trim().to_lowercase().replace(' ', "")
}

impl Work {
    /// Every key this work is findable under.
    fn term_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let norm = |s: &str| s.trim().to_lowercase();
        if !self.kind.is_empty() {
            keys.push(format!("type:{}", norm(&self.kind)));
        }
        if !self.language.is_empty() {
            keys.push(format!("lang:{}", norm(&self.language)));
        }
        for (ns, values) in [
            ("artist", &self.artists),
            ("group", &self.groups),
            ("series", &self.series),
            ("character", &self.characters),
            ("tag", &self.tags),
        ] {
            for v in values {
                let v = norm(v);
                if !v.is_empty() {
                    keys.push(format!("{ns}:{v}"));
                }
            }
        }
        keys
    }
}

/// What to look for. Terms are namespaced (`tag:glasses`, `artist:pallomi`);
/// a bare word is tried in every namespace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetaQuery {
    pub title: Option<String>,
    pub terms: Vec<String>,
    pub language: Option<String>,
    pub kind: Option<String>,
    pub exists_only: bool,
}

impl MetaQuery {
    pub fn is_empty(&self) -> bool {
        self.title.as_deref().is_none_or(|t| t.trim().is_empty())
            && self.terms.is_empty()
            && self.language.is_none()
            && self.kind.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Page {
    pub total: usize,
    /// Newest first.
    pub ids: Vec<i32>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportSummary {
    pub works: usize,
    pub added: usize,
}

const NAMESPACES: [&str; 5] = ["tag", "artist", "series", "character", "group"];

/// Id boundaries to cut a scan into, one pair per worker.
type Ranges = Arc<Vec<(i32, i32)>>;

pub struct MetaStore {
    db: Database,
    path: PathBuf,
    /// The boundaries a title scan is cut into, and how many rows there were
    /// when they were taken. Every search walked the whole table once to
    /// collect them and then scanned it again - two passes for one question,
    /// and nothing kept between questions.
    ranges: RwLock<Option<(u64, Ranges)>>,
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

impl MetaStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MetaError> {
        let path = path.as_ref().to_path_buf();
        let file = open_private(&path).map_err(|e| MetaError::Open(e.to_string()))?;
        let db = Database::builder()
            .set_cache_size(CACHE_BYTES)
            .create_file(file)
            .map_err(|e| MetaError::Open(e.to_string()))?;
        let store = Self { db, path, ranges: RwLock::new(None) };
        store.init_schema()?;
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn init_schema(&self) -> Result<(), MetaError> {
        let tx = begin_write(&self.db)?;
        {
            tx.open_table(WORKS).map_err(db_err)?;
            tx.open_table(TITLES).map_err(db_err)?;
            tx.open_multimap_table(TERMS).map_err(db_err)?;
            let mut meta = tx.open_table(META).map_err(db_err)?;
            let existing = meta.get("schema").map_err(db_err)?.map(|v| v.value().to_string());
            match existing {
                None => {
                    meta.insert("schema", SCHEMA_VERSION).map_err(db_err)?;
                }
                Some(found) if found == SCHEMA_VERSION => {}
                Some(found) if older_schema(&found) => {
                    return Err(MetaError::OlderSchema { found });
                }
                Some(found) => return Err(MetaError::NewerSchema { found }),
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn count(&self) -> Result<usize, MetaError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let works = tx.open_table(WORKS).map_err(db_err)?;
        Ok(works.len().map_err(db_err)? as usize)
    }

    /// Stores works in batches; an id already present is replaced.
    pub fn import_works<I>(
        &self,
        works: I,
        batch: usize,
        mut progress: impl FnMut(usize),
    ) -> Result<ImportSummary, MetaError>
    where
        I: IntoIterator<Item = Work>,
    {
        let batch = batch.max(1);
        let mut summary = ImportSummary::default();
        let mut pending: Vec<Work> = Vec::with_capacity(batch);

        let flush = |pending: &mut Vec<Work>| -> Result<(), MetaError> {
            if pending.is_empty() {
                return Ok(());
            }
            let tx = begin_write(&self.db)?;
            {
                let mut table = tx.open_table(WORKS).map_err(db_err)?;
                let mut titles = tx.open_table(TITLES).map_err(db_err)?;
                let mut terms = tx.open_multimap_table(TERMS).map_err(db_err)?;
                for work in pending.drain(..) {
                    // A second import over the same snapshot replaces the
                    // record, and the index has to stop pointing at what the
                    // record no longer says - otherwise a work stays findable
                    // under a tag it lost, and every import compounds it.
                    if let Some(previous) = table.get(work.id).map_err(db_err)? {
                        let previous: Work = serde_json::from_slice(
                            &lz4_flex::decompress_size_prepended(previous.value())
                                .map_err(|e| MetaError::Corrupt(e.to_string()))?,
                        )?;
                        let keep: HashSet<String> = work.term_keys().into_iter().collect();
                        for key in previous.term_keys() {
                            if !keep.contains(&key) {
                                terms.remove(key.as_str(), work.id).map_err(db_err)?;
                            }
                        }
                    }
                    let encoded = lz4_flex::compress_prepend_size(&serde_json::to_vec(&work)?);
                    table.insert(work.id, encoded.as_slice()).map_err(db_err)?;
                    titles
                        .insert(work.id, codes_bounded(&work.title).as_slice())
                        .map_err(db_err)?;
                    for key in work.term_keys() {
                        terms.insert(key.as_str(), work.id).map_err(db_err)?;
                    }
                }
            }
            tx.commit().map_err(db_err)?;
            Ok(())
        };

        for work in works {
            summary.works += 1;
            summary.added += 1;
            pending.push(work);
            if pending.len() >= batch {
                flush(&mut pending)?;
                progress(summary.works);
            }
        }
        flush(&mut pending)?;
        progress(summary.works);
        Ok(summary)
    }

    /// Adds or replaces one work, keeping the term index in step.
    ///
    /// The snapshot stops at the day it was taken. Galleries fetched from
    /// hitomi afterwards are written here as they are seen, so the local
    /// scope keeps up with what the user actually browses instead of going
    /// stale until the next full import.
    pub fn upsert(&self, work: &Work) -> Result<(), MetaError> {
        let previous = self.work(work.id)?;
        let tx = begin_write(&self.db)?;
        {
            let mut works = tx.open_table(WORKS).map_err(db_err)?;
            let mut titles = tx.open_table(TITLES).map_err(db_err)?;
            let mut terms = tx.open_multimap_table(TERMS).map_err(db_err)?;

            // Terms that no longer apply have to go, or a corrected record
            // stays findable under its old artist.
            if let Some(previous) = &previous {
                let keep: HashSet<String> = work.term_keys().into_iter().collect();
                for key in previous.term_keys() {
                    if !keep.contains(&key) {
                        terms.remove(key.as_str(), previous.id).map_err(db_err)?;
                    }
                }
            }
            let encoded = lz4_flex::compress_prepend_size(&serde_json::to_vec(work)?);
            works.insert(work.id, encoded.as_slice()).map_err(db_err)?;
            titles.insert(work.id, codes_bounded(&work.title).as_slice()).map_err(db_err)?;
            for key in work.term_keys() {
                terms.insert(key.as_str(), work.id).map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn work(&self, id: i32) -> Result<Option<Work>, MetaError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let works = tx.open_table(WORKS).map_err(db_err)?;
        match works.get(id).map_err(db_err)? {
            Some(v) => Ok(Some(decode_work(v.value())?)),
            None => Ok(None),
        }
    }

    pub fn works(&self, ids: &[i32]) -> Result<Vec<Work>, MetaError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let works = tx.open_table(WORKS).map_err(db_err)?;
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            if let Some(v) = works.get(id).map_err(db_err)? {
                out.push(decode_work(v.value())?);
            }
        }
        Ok(out)
    }

    /// Ids under one exact key, e.g. `tag:glasses`.
    fn ids_for(&self, tx: &redb::ReadTransaction, key: &str) -> Result<HashSet<i32>, MetaError> {
        let terms = tx.open_multimap_table(TERMS).map_err(db_err)?;
        let mut out = HashSet::new();
        for v in terms.get(key).map_err(db_err)? {
            out.insert(v.map_err(db_err)?.value());
        }
        Ok(out)
    }

    /// A bare term is looked up in every namespace and the results merged.
    /// Tags carry a `female:`/`male:` prefix in the source, so a bare
    /// `glasses` also tries both, the way hitomi's own search reads it.
    fn ids_for_term(
        &self,
        tx: &redb::ReadTransaction,
        term: &str,
    ) -> Result<HashSet<i32>, MetaError> {
        let term = term.trim().to_lowercase();
        if let Some(tag) = term.strip_prefix("tag:") {
            let mut out = self.ids_for(tx, &term)?;
            if !tag.starts_with("female:") && !tag.starts_with("male:") {
                out.extend(self.ids_for(tx, &format!("tag:female:{tag}"))?);
                out.extend(self.ids_for(tx, &format!("tag:male:{tag}"))?);
            }
            return Ok(out);
        }
        if NAMESPACES.iter().any(|ns| term.starts_with(&format!("{ns}:"))) {
            return self.ids_for(tx, &term);
        }
        let mut out = HashSet::new();
        for ns in NAMESPACES {
            out.extend(self.ids_for(tx, &format!("{ns}:{term}"))?);
        }
        if !term.starts_with("female:") && !term.starts_with("male:") {
            out.extend(self.ids_for(tx, &format!("tag:female:{term}"))?);
            out.extend(self.ids_for(tx, &format!("tag:male:{term}"))?);
        }
        Ok(out)
    }

    /// Names in the snapshot that contain `typed`, with what they are.
    ///
    /// The index is keyed `artist:pallomi`, `series:blue archive` and so on, so
    /// a reader who imported a snapshot can be offered every name hitomi has
    /// rather than only the ones they happen to have seen.
    pub fn named_like(&self, typed: &str, limit: usize) -> Vec<(String, String)> {
        const OFFERED: [&str; 4] = ["artist", "series", "group", "character"];
        let Ok(tx) = self.db.begin_read() else { return Vec::new() };
        let Ok(terms) = tx.open_multimap_table(TERMS) else { return Vec::new() };
        let mut out = Vec::new();
        for namespace in OFFERED {
            // Everything under one namespace, which the key order groups.
            let from = format!("{namespace}:");
            let Ok(rows) = terms.range(from.as_str()..) else { continue };
            for row in rows.flatten() {
                let key = row.0;
                let Some(name) = key.value().strip_prefix(&from) else { break };
                if name.contains(typed) {
                    out.push((namespace.to_string(), name.to_string()));
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// Evaluates a query. Terms and filters intersect; the title, when
    /// given, is matched as a jamo-normalised substring so Korean titles
    /// match regardless of spacing.
    pub fn search(
        &self,
        query: &MetaQuery,
        offset: usize,
        limit: usize,
    ) -> Result<Page, MetaError> {
        if query.is_empty() {
            return Ok(Page::default());
        }
        let tx = self.db.begin_read().map_err(db_err)?;

        let mut candidates: Option<HashSet<i32>> = None;
        let mut narrow = |set: HashSet<i32>| {
            candidates = Some(match candidates.take() {
                None => set,
                Some(prev) => prev.intersection(&set).copied().collect(),
            });
        };
        for term in &query.terms {
            narrow(self.ids_for_term(&tx, term)?);
        }
        if let Some(language) = &query.language {
            narrow(self.ids_for(&tx, &format!("lang:{}", language.to_lowercase()))?);
        }
        if let Some(kind) = &query.kind {
            narrow(self.ids_for(&tx, &format!("type:{}", kind.to_lowercase()))?);
        }

        let mut ids: Vec<i32> = match (&query.title, candidates) {
            (Some(title), candidates) if !title.trim().is_empty() => {
                let mut needle = Vec::new();
                codes_bounded_into(title, &mut needle);
                // The scan opens its own read transactions; redb allows
                // several at once, so this one can stay open for the filter.
                self.scan_titles(&needle, candidates.as_ref())?
            }
            (_, Some(candidates)) => candidates.into_iter().collect(),
            (_, None) => Vec::new(),
        };

        if query.exists_only {
            let works = tx.open_table(WORKS).map_err(db_err)?;
            ids.retain(|id| {
                works
                    .get(*id)
                    .ok()
                    .flatten()
                    .and_then(|v| decode_work(v.value()).ok())
                    .is_some_and(|w| w.exists)
            });
        }

        ids.sort_unstable_by(|a, b| b.cmp(a));
        let total = ids.len();
        Ok(Page { total, ids: ids.into_iter().skip(offset).take(limit).collect() })
    }

    /// Every title is a candidate, so the scan is split across cores. Ranges
    /// are cut by count rather than id span because galleries cluster in
    /// recent ids.
    /// The id ranges to cut a title scan into, taken once per import.
    ///
    /// Held against the row count, which redb answers without reading them:
    /// the snapshot only changes when one is imported, and an import is not
    /// something that happens while somebody is typing.
    fn title_ranges(&self) -> Result<Ranges, MetaError> {
        let tx = self.db.begin_read().map_err(db_err)?;
        let titles = tx.open_table(TITLES).map_err(db_err)?;
        let rows = titles.len().map_err(db_err)?;
        if let Ok(held) = self.ranges.read()
            && let Some((at, ranges)) = held.as_ref()
            && *at == rows
        {
            return Ok(Arc::clone(ranges));
        }

        let mut keys = Vec::with_capacity(rows as usize);
        for row in titles.iter().map_err(db_err)? {
            keys.push(row.map_err(db_err)?.0.value());
        }
        let threads =
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let per = keys.len().div_ceil(threads).max(1);
        let ranges =
            Arc::new(keys.chunks(per).map(|c| (c[0], c[c.len() - 1])).collect::<Vec<(i32, i32)>>());
        if let Ok(mut held) = self.ranges.write() {
            *held = Some((rows, Arc::clone(&ranges)));
        }
        Ok(ranges)
    }

    fn scan_titles(
        &self,
        needle: &[u8],
        candidates: Option<&HashSet<i32>>,
    ) -> Result<Vec<i32>, MetaError> {
        let ranges = self.title_ranges()?;
        if ranges.is_empty() {
            return Ok(Vec::new());
        }

        Ok(std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(ranges.len());
            for &(lo, hi) in ranges.iter() {
                handles.push(scope.spawn(move || -> Result<Vec<i32>, MetaError> {
                    let tx = self.db.begin_read().map_err(db_err)?;
                    let titles = tx.open_table(TITLES).map_err(db_err)?;
                    let mut out = Vec::new();
                    for row in titles.range(lo..=hi).map_err(db_err)? {
                        let (key, value) = row.map_err(db_err)?;
                        let id = key.value();
                        if candidates.is_some_and(|c| !c.contains(&id)) {
                            continue;
                        }
                        if memchr::memmem::find(value.value(), needle).is_some() {
                            out.push(id);
                        }
                    }
                    Ok(out)
                }));
            }
            let mut all = Vec::new();
            for handle in handles {
                match handle.join() {
                    Ok(Ok(part)) => all.extend(part),
                    Ok(Err(err)) => tracing::warn!(%err, "a title scan thread failed"),
                    Err(_) => tracing::warn!("a title scan thread panicked"),
                }
            }
            all
        }))
    }
}

fn decode_work(bytes: &[u8]) -> Result<Work, MetaError> {
    let raw = lz4_flex::decompress_size_prepended(bytes)
        .map_err(|e| MetaError::Corrupt(e.to_string()))?;
    Ok(serde_json::from_slice(&raw)?)
}

/// Starts a write whose commit leaves enough behind to reopen at once.
///
/// A phone never closes this database: Android ends the process instead,
/// and redb then walks the whole file on the next open to work out what is
/// in use. For a dialogue index of two gigabytes that was minutes before the
/// first screen. Each commit costs a few milliseconds more for it.
fn begin_write(db: &Database) -> Result<redb::WriteTransaction, MetaError> {
    let mut tx = db.begin_write().map_err(db_err)?;
    tx.set_quick_repair(true);
    Ok(tx)
}

fn db_err(err: impl std::fmt::Display) -> MetaError {
    MetaError::Database(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (MetaStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (MetaStore::open(dir.path().join("meta.redb")).unwrap(), dir)
    }

    fn work(id: i32, title: &str, artist: &str, tags: &[&str], lang: &str, kind: &str) -> Work {
        Work {
            id,
            title: title.into(),
            kind: kind.into(),
            language: lang.into(),
            artists: vec![artist.into()],
            tags: tags.iter().map(|t| t.to_string()).collect(),
            pages: 20,
            exists: true,
            ..Work::default()
        }
    }

    fn seeded() -> (MetaStore, tempfile::TempDir) {
        let (store, dir) = store();
        store
            .import_works(
                vec![
                    work(
                        1,
                        "Quiet Kettle | 조용한 주전자→다시♡봄",
                        "quenrow",
                        &["female:ponytail"],
                        "korean",
                        "manga",
                    ),
                    work(
                        2,
                        "Mind the Lamp",
                        "pallomi",
                        &["female:glasses"],
                        "japanese",
                        "doujinshi",
                    ),
                    work(
                        3,
                        "Sea Garden | 바다정원",
                        "pallomi",
                        &["female:glasses", "female:ponytail"],
                        "korean",
                        "manga",
                    ),
                ],
                2,
                |_| {},
            )
            .unwrap();
        (store, dir)
    }

    #[test]
    fn upsert_adds_a_work_and_retires_its_old_terms() {
        let (store, _d) = seeded();
        let mut fresh = work(9, "새 작품", "newcomer", &["female:glasses"], "korean", "manga");
        store.upsert(&fresh).unwrap();
        let by_artist = |a: &str| {
            store
                .search(&MetaQuery { terms: vec![a.into()], ..MetaQuery::default() }, 0, 10)
                .unwrap()
                .ids
        };
        assert_eq!(by_artist("newcomer"), vec![9]);

        fresh.artists = vec!["corrected".into()];
        store.upsert(&fresh).unwrap();
        assert!(by_artist("newcomer").is_empty(), "the old artist must stop matching");
        assert_eq!(by_artist("corrected"), vec![9]);
        assert_eq!(store.count().unwrap(), 4, "replaced, not duplicated");
    }

    #[test]
    fn works_round_trip() {
        let (store, _d) = seeded();
        assert_eq!(store.count().unwrap(), 3);
        let w = store.work(3).unwrap().unwrap();
        assert_eq!(w.artists, vec!["pallomi"]);
        assert_eq!(store.works(&[1, 99, 2]).unwrap().len(), 2);
    }

    /// A second import over the same snapshot replaces the record, and the
    /// index has to stop pointing at what the record no longer says.
    #[test]
    fn re_importing_a_work_drops_the_tags_it_lost() {
        let (store, _dir) = store();
        let before = work(1, "제목", "pallomi", &["glasses"], "korean", "doujinshi");
        store.import_works(vec![before], 16, |_| {}).unwrap();

        let after = work(1, "제목", "pallomi", &["umbrella"], "korean", "doujinshi");
        store.import_works(vec![after], 16, |_| {}).unwrap();

        let gone = MetaQuery { terms: vec!["glasses".into()], ..MetaQuery::default() };
        assert_eq!(store.search(&gone, 0, 10).unwrap().total, 0);
        let kept = MetaQuery { terms: vec!["umbrella".into()], ..MetaQuery::default() };
        assert_eq!(store.search(&kept, 0, 10).unwrap().total, 1);
    }

    #[test]
    fn terms_intersect_and_filters_apply() {
        let (store, _d) = seeded();
        let q = MetaQuery { terms: vec!["artist:pallomi".into()], ..MetaQuery::default() };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![3, 2]);

        let q = MetaQuery {
            terms: vec!["pallomi".into(), "female:ponytail".into()],
            ..MetaQuery::default()
        };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![3]);

        let q = MetaQuery {
            terms: vec!["glasses".into()],
            language: Some("korean".into()),
            ..MetaQuery::default()
        };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![3]);
    }

    #[test]
    fn explicit_tag_terms_also_cover_gendered_variants() {
        let (store, _d) = seeded();
        let q = MetaQuery {
            terms: vec!["tag:glasses".into(), "artist:pallomi".into()],
            ..MetaQuery::default()
        };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![3, 2]);
    }

    #[test]
    fn bare_terms_search_every_namespace() {
        let (store, _d) = seeded();
        let q = MetaQuery { terms: vec!["quenrow".into()], ..MetaQuery::default() };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![1]);
    }

    #[test]
    fn latin_words_do_not_run_together_in_titles() {
        let (store, _d) = store();
        store
            .import_works(
                vec![work(9, "una Bella tomorrow 2", "someone", &[], "japanese", "manga")],
                10,
                |_| {},
            )
            .unwrap();
        let hit = |t: &str| {
            store
                .search(&MetaQuery { title: Some(t.into()), ..MetaQuery::default() }, 0, 10)
                .unwrap()
                .ids
        };
        assert!(hit("llato").is_empty(), "a run of two words must not form a match");
        assert_eq!(hit("bella"), vec![9]);
    }

    #[test]
    fn korean_titles_match_regardless_of_spacing() {
        let (store, _d) = seeded();
        let q = MetaQuery { title: Some("바다 정원".into()), ..MetaQuery::default() };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![3]);
        let q = MetaQuery {
            title: Some("조용한주전자".into()),
            kind: Some("manga".into()),
            ..MetaQuery::default()
        };
        assert_eq!(store.search(&q, 0, 10).unwrap().ids, vec![1]);
    }

    #[test]
    fn paging_and_totals() {
        let (store, _d) = seeded();
        let q = MetaQuery { kind: Some("manga".into()), ..MetaQuery::default() };
        let page = store.search(&q, 1, 1).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.ids, vec![1]);
    }

    #[test]
    fn empty_query_returns_nothing() {
        let (store, _d) = seeded();
        assert_eq!(store.search(&MetaQuery::default(), 0, 10).unwrap(), Page::default());
    }
}
