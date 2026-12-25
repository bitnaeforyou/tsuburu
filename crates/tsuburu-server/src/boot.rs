//! Everything a running tsuburu needs, opened and wired together.
//!
//! The desktop program and the phone one differ in how they are started and
//! what they are shown in, and in nothing else: the same stores, the same
//! sweep, the same router. This is that part, in one place, so the two cannot
//! drift apart.

use std::path::Path;
use std::sync::Arc;

use tsuburu_dialogue::{DialogueError, DialogueStore, ReadingHistory, ReadingMark};
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;

use crate::AppState;

#[derive(Debug)]
pub enum BootError {
    /// The databases take a lock, so there is one copy at a time. Starting a
    /// second would come up with favorites, history, dialogue and downloads
    /// all switched off, which looks like a broken program rather than a
    /// program that is already running.
    AlreadyRunning,
    Fatal(String),
}

impl std::fmt::Display for BootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("tsuburu is already running"),
            Self::Fatal(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for BootError {}

/// Whether the library refused to open because another copy holds it.
fn already_running(error: &tsuburu_store::StoreError) -> bool {
    matches!(error, tsuburu_store::StoreError::AlreadyOpen(_))
}

/// Opens what can be opened and reports what cannot.
///
/// Only one failure stops it: another copy already holding the databases.
/// Everything else is a feature switching itself off - the search still works
/// without a library, and saying so is more use than refusing to start.
pub async fn assemble(cfg: Config) -> Result<Arc<AppState>, BootError> {
    let store = match tsuburu_store::Store::open_default() {
        Ok(store) => {
            tracing::info!(path = %store.path().display(), "opened the library");
            Some(store)
        }
        Err(err) if already_running(&err) => return Err(BootError::AlreadyRunning),
        Err(err) => {
            tracing::warn!(%err, "favorites and history are disabled");
            None
        }
    };

    let fetcher = Arc::new(
        HttpFetcher::new(FetchConfig::default())
            .map_err(|e| BootError::Fatal(format!("failed to build the HTTP client: {e}")))?,
    );

    // Asked before the index opens: whether pages can be recognised here
    // decides how works read before this version are kept out of the share.
    let ocr = tsuburu_ocr::platform_ocr(tsuburu_ocr::OcrOptions::default());
    let dialogue = open_dialogue(store.as_ref(), ocr.is_some());
    let grinder = match (&dialogue, ocr) {
        (Some(dialogue), Some(ocr)) => Some(open_grinder(&cfg, Arc::clone(dialogue), ocr)?),
        (Some(_), None) => {
            tracing::info!("no text recognition on this platform; the index cannot grow here");
            None
        }
        (None, _) => None,
    };
    if let Some(grinder) = &grinder {
        tokio::spawn(Arc::clone(grinder).run());
    }

    let mut state = AppState::full(fetcher, cfg, store, grinder);
    if let Some(dialogue) = dialogue {
        state = state.with_dialogue(dialogue);
    }
    if let Ok(dir) = tsuburu_store::data_dir() {
        state = state.with_model(model_runner(&dir));
        state = state.with_shards_dir(shards_dir(&dir));
        match tsuburu_downloads::DownloadStore::open(&dir) {
            Ok(downloads) => {
                tracing::info!(path = %downloads.images_dir().display(), "opened downloads");
                state = state.with_downloads(Arc::new(downloads));
            }
            Err(err) => tracing::warn!(%err, "downloads are disabled"),
        }
        let keywords = dir.join(tsuburu_store::KEYWORDS_FILE);
        if keywords.is_file() {
            match tsuburu_keywords::KeywordStore::open(&keywords) {
                Ok(keywords) => state = state.with_keywords(Arc::new(keywords)),
                Err(err) => tracing::warn!(%err, "keywords are unavailable"),
            }
        }
        let meta = dir.join(tsuburu_store::META_SNAPSHOT_FILE);
        if meta.is_file() {
            match tsuburu_meta::MetaStore::open(&meta) {
                Ok(opened) => {
                    tracing::info!(path = %meta.display(), "opened the metadata snapshot");
                    state = state.with_meta(Arc::new(opened));
                }
                Err(err) => tracing::warn!(%err, "metadata snapshot is disabled"),
            }
        }
    }

    let state = Arc::new(state);
    // Switched on once, on again now: a reader who turned it on did not agree
    // to turn it on every time. Only if its files are here - nothing is
    // fetched without being asked.
    state.model.resume();
    // The sweep embeds what it reads, and the model it should embed against is
    // the one this program runs rather than an address from a setting.
    if let Some(grinder) = &state.grinder {
        grinder.use_model(Arc::clone(&state.model));
    }
    // Opening the index may have marked works read before this start, which
    // withdraws the earlier export files holding them.
    // Awaited: nothing has asked for the folder yet, and a computer's
    // hand-over opens it as it is.
    if let Err(err) = crate::dialogue::remove_withdrawn_exports_now(&state).await {
        tracing::warn!(%err, "the removal of withdrawn export files stopped");
    }
    Ok(state)
}

/// The embedding model, kept in its folder under the data directory.
fn model_runner(data: &std::path::Path) -> Arc<tsuburu_embed::runner::Runner> {
    tsuburu_embed::runner::Runner::new(Some(data.join(tsuburu_store::MODEL_DIR)))
}

/// Where an exported dialogue shard is written.
///
/// On a computer, beside everything else tsuburu keeps: the reader can open
/// the folder, and the file stays there until they move it.
///
/// On a phone there is no folder a reader can open - an app's own storage is
/// reachable by nothing else on the device - so the file leaves through the
/// share sheet, and the file provider serves only this `shards` directory
/// (and the update's) out of the cache. Staging it there also means a phone short of space reclaims
/// copies of files that have already been sent somewhere, which costs an
/// export rather than any data.
fn shards_dir(data: &std::path::Path) -> std::path::PathBuf {
    match tsuburu_host::cache_dir() {
        Some(cache) => cache.join("shards"),
        None => data.join(tsuburu_store::SHARDS_DIR),
    }
}

/// The dialogue index, which holds text and nothing else.
///
/// Opened on every platform. Searching what is in it, and taking in a corpus
/// somebody else's machine recognised, is text work - only growing it from
/// pictures needs recognition, and that is [`open_grinder`].
fn open_dialogue(
    library: Option<&tsuburu_store::Store>,
    recognition: bool,
) -> Option<Arc<DialogueStore>> {
    let opened = tsuburu_store::data_dir().map_err(|e| e.to_string()).and_then(|dir| {
        open_dialogue_at(&dir.join(tsuburu_store::DIALOGUE_FILE), library, recognition)
            .map_err(|e| e.to_string())
    });
    match opened {
        Ok(dialogue) => {
            tracing::info!(path = %dialogue.path().display(), "opened the dialogue index");
            Some(Arc::new(dialogue))
        }
        Err(err) => {
            tracing::warn!(%err, "dialogue search is disabled");
            None
        }
    }
}

/// Opens the dialogue index at `path` with the reading history of
/// `library`, so the first open of this version keeps every work read before
/// it out of the background-only share (see
/// [`DialogueStore::open_with_history`]). `recognition` says whether this
/// machine can recognise pages, which with the stored read-indexing switch
/// decides the mark, as the history route decides it.
///
/// A library that could not be opened, or whose history cannot be read,
/// reconciles nothing now; the next start tries again. Works read while the
/// index was not open (the library notes them) are marked at every open that
/// can read that note, which is then cleared.
///
/// # Errors
///
/// As [`DialogueStore::open`].
pub fn open_dialogue_at(
    path: &Path,
    library: Option<&tsuburu_store::Store>,
    recognition: bool,
) -> Result<DialogueStore, DialogueError> {
    let history = reading_history(library, recognition);
    let owed = history.unmarked.clone().unwrap_or_default();
    let dialogue = DialogueStore::open_with_history(path, history)?;
    // After the open has written them; a failure here only writes them again
    // at the next open, which changes nothing.
    if !owed.is_empty()
        && let Some(library) = library
        && let Err(err) = library.settle_reading_marks(&owed)
    {
        tracing::warn!(%err, "could not note that the owed reading marks are written");
    }
    Ok(dialogue)
}

fn reading_history(library: Option<&tsuburu_store::Store>, recognition: bool) -> ReadingHistory {
    let works = match library {
        Some(library) => library.history_ids().map_err(|err| err.to_string()),
        None => Err("the library could not be opened".to_string()),
    };
    let unmarked = match library {
        Some(library) => library.reading_marks_owed().map_err(|err| err.to_string()),
        None => Err("the library could not be opened".to_string()),
    };
    ReadingHistory {
        works,
        unmarked,
        setting: crate::grinder::SETTINGS_KEY,
        mark: if recognition { crate::grinder::reading_mark } else { |_| ReadingMark::Withheld },
    }
}

/// The sweep that turns pages into text with the platform's OCR.
///
/// Where there is none the index is still searchable; it just cannot grow
/// from pictures on this machine.
fn open_grinder(
    cfg: &Config,
    dialogue: Arc<DialogueStore>,
    ocr: Box<dyn tsuburu_ocr::Ocr>,
) -> Result<Arc<crate::grinder::Grinder>, BootError> {
    // Its own connection pool: a page burst must not queue behind the index
    // warm-up, and must never slow down browsing.
    let fetcher = HttpFetcher::new(FetchConfig {
        max_concurrent: 8,
        // This one reads pages, not index nodes, and never looks at the same
        // one twice; it is here only so a burst does not queue behind the
        // browsing client.
        cache_bytes: 4 * 1024 * 1024,
        ..FetchConfig::default()
    })
    .map_err(|e| BootError::Fatal(format!("failed to build the indexing HTTP client: {e}")))?;
    Ok(Arc::new(crate::grinder::Grinder::with_factory(
        Arc::new(fetcher),
        cfg.clone(),
        dialogue,
        Arc::from(ocr),
        tsuburu_ocr::platform_ocr,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsuburu_store::{HISTORY_FILE, StoreError};

    #[test]
    fn a_held_library_or_history_file_reads_as_already_running() {
        assert!(already_running(&StoreError::AlreadyOpen("library.redb".into())));
        assert!(already_running(&StoreError::AlreadyOpen(HISTORY_FILE.into())));
    }

    #[test]
    fn another_failure_that_mentions_a_lock_does_not() {
        let error = StoreError::Open("library.redb: could not acquire lock: already open".into());
        assert!(!already_running(&error));
        assert!(!already_running(&StoreError::NoDataDir));
    }

    #[test]
    fn the_system_backup_leaves_out_the_downloads_and_their_pages() {
        let kept_out = tsuburu_store::KEPT_OUT_OF_SYSTEM_BACKUP;
        assert!(kept_out.contains(&tsuburu_downloads::DATABASE_FILE), "{kept_out:?}");
        assert!(kept_out.contains(&tsuburu_downloads::IMAGES_DIR), "{kept_out:?}");
    }

    #[test]
    fn the_model_runner_reads_the_model_folder_in_the_data_directory() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join("model")).unwrap();
        std::fs::write(data.path().join("model").join("wanted"), b"").unwrap();
        assert!(model_runner(data.path()).wanted());
    }

    #[test]
    fn making_the_model_runner_creates_nothing() {
        let data = tempfile::tempdir().unwrap();
        let runner = model_runner(data.path());
        assert!(!runner.wanted());
        assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
    }

    /// A library holding a reading history from 0.6.22, and a dialogue index
    /// with one work read then (swept, imported, no record) and one never
    /// read, with the stored read-indexing switch as given.
    fn upgraded_from_0_6_22(
        data: &Path,
        read_indexing: Option<bool>,
    ) -> (tsuburu_store::Store, std::path::PathBuf) {
        let library = tsuburu_store::Store::open(data.join("library.redb")).unwrap();
        for id in [777_000_011, 777_000_012, 777_000_013] {
            let summary: tsuburu_store::Summary =
                serde_json::from_value(serde_json::json!({ "id": id })).unwrap();
            library.record_progress(summary, 0).unwrap();
        }
        let path = data.join(tsuburu_store::DIALOGUE_FILE);
        let dialogue = DialogueStore::open(&path).unwrap();
        let page = |line: &str| tsuburu_dialogue::PageText { page: 0, lines: vec![line.into()] };
        for id in [777_000_011, 777_000_014] {
            dialogue.enqueue(&[id], tsuburu_dialogue::Priority::Background).unwrap();
            let recorded = dialogue.complete(id, &[page("쓸어 둔 줄")]).unwrap();
            assert_eq!(recorded, tsuburu_dialogue::Recorded::Stored);
        }
        dialogue
            .import_works(vec![(777_000_012, vec![page("가져온 줄")])], "corpus", 10, |_| {})
            .unwrap();
        if let Some(read_indexing) = read_indexing {
            let settings = crate::grinder::GrinderSettings {
                read_indexing,
                ..crate::grinder::GrinderSettings::default()
            };
            dialogue
                .set_setting(
                    crate::grinder::SETTINGS_KEY,
                    &serde_json::to_string(&settings).unwrap(),
                )
                .unwrap();
        }
        (library, path)
    }

    fn published_background_only(dialogue: &DialogueStore) -> Vec<i32> {
        let shards =
            dialogue.export_shards_with(tsuburu_dialogue::SHARD_RANGE, true, true).unwrap();
        shards.iter().flat_map(|s| s.entries.iter().map(|e| e.gallery_id)).collect()
    }

    /// The boot's open keeps every work in the reading history out, marked
    /// read or withheld as the history route would mark it now.
    #[test]
    fn the_first_start_keeps_works_read_before_the_upgrade_out_of_the_share() {
        let cases = [
            (Some(true), true, tsuburu_dialogue::ReadingMark::Read),
            (None, true, tsuburu_dialogue::ReadingMark::Read),
            (Some(false), true, tsuburu_dialogue::ReadingMark::Withheld),
            (Some(true), false, tsuburu_dialogue::ReadingMark::Withheld),
        ];
        for (read_indexing, recognition, mark) in cases {
            let data = tempfile::tempdir().unwrap();
            let (library, path) = upgraded_from_0_6_22(data.path(), read_indexing);

            let dialogue = open_dialogue_at(&path, Some(&library), recognition).unwrap();

            let case = format!("{read_indexing:?} {recognition}");
            assert_eq!(published_background_only(&dialogue), [777_000_014], "{case}");
            assert_eq!(
                dialogue.export_shards(tsuburu_dialogue::SHARD_RANGE, true).unwrap().len(),
                1
            );
            for id in [777_000_011, 777_000_012, 777_000_013] {
                let job = dialogue.job(id).unwrap().unwrap();
                let kept = match mark {
                    tsuburu_dialogue::ReadingMark::Read => job.from_reading,
                    tsuburu_dialogue::ReadingMark::Withheld => {
                        job.is_withheld() && !job.from_reading
                    }
                };
                assert!(kept, "{case}: {id} {job:?}");
            }
            assert_eq!(dialogue.next_pending().unwrap(), None, "{case}: queued");
        }
    }

    /// No library at this start: nothing is reconciled, so every export is
    /// refused with what to do (`export-corpus --background-only` goes
    /// through `export_published`): which works were read is not known, so a
    /// full one would carry the same gap. The start that has the library
    /// reconciles, and the refusal is gone.
    #[test]
    fn a_start_without_the_library_refuses_exports_until_the_next() {
        let data = tempfile::tempdir().unwrap();
        let (library, path) = upgraded_from_0_6_22(data.path(), Some(false));

        let dialogue = open_dialogue_at(&path, None, true).unwrap();
        let refused = dialogue.export_shards(tsuburu_dialogue::SHARD_RANGE, true).unwrap_err();
        assert!(matches!(refused, DialogueError::HistoryUnread), "{refused}");
        assert!(refused.to_string().contains("start tsuburu again"), "{refused}");
        let out = data.path().join("published");
        std::fs::create_dir_all(&out).unwrap();
        let published = crate::corpus::export_published(&dialogue, &out, true).unwrap_err();
        assert!(published.to_string().contains("start tsuburu again"), "{published}");
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "a refused export wrote files");
        let full =
            dialogue.export_shards_with(tsuburu_dialogue::SHARD_RANGE, false, true).unwrap_err();
        assert!(matches!(full, DialogueError::HistoryUnread), "{full}");
        drop(dialogue);

        let dialogue = open_dialogue_at(&path, Some(&library), true).unwrap();
        assert_eq!(published_background_only(&dialogue), [777_000_014]);
    }

    /// The start reopens the index with the library, which marks the works
    /// read before it; the removal the start awaits then takes the earlier
    /// export holding one out of the folder before anything asks for it.
    #[tokio::test]
    async fn the_start_removes_an_earlier_export_holding_a_work_it_marked() {
        let data = tempfile::tempdir().unwrap();
        let (library, path) = upgraded_from_0_6_22(data.path(), Some(true));
        let shards = data.path().join("shards");
        let state_over = |dialogue: DialogueStore| {
            let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
            Arc::new(
                AppState::new(fetcher, Config::default())
                    .with_dialogue(Arc::new(dialogue))
                    .with_shards_dir(shards.clone()),
            )
        };
        let before = state_over(DialogueStore::open(&path).unwrap());
        let body = axum::Json(crate::dialogue::ExportBody { background_only: true });
        let axum::Json(written) =
            crate::dialogue::export(axum::extract::State(Arc::clone(&before)), body).await.unwrap();
        assert!(!written.files.is_empty());
        drop(before);

        let state = state_over(open_dialogue_at(&path, Some(&library), true).unwrap());
        assert_eq!(std::fs::read_dir(&shards).unwrap().count(), written.files.len());
        crate::dialogue::remove_withdrawn_exports_now(&state).await.unwrap();

        assert_eq!(std::fs::read_dir(&shards).unwrap().count(), 0, "left in the folder");
        let dialogue = state.dialogue.as_ref().unwrap();
        let removed = dialogue.setting("exported_shards_removed").unwrap();
        assert_eq!(removed, Some(written.files.len().to_string()));
    }

    #[test]
    fn already_running_says_so_as_before() {
        assert_eq!(BootError::AlreadyRunning.to_string(), "tsuburu is already running");
    }
}
