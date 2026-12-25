//! The background worker that turns pages into searchable text.
//!
//! One gallery at a time: fetch its metadata, stream the pages down under a
//! bandwidth cap, recognise each one on a blocking thread, and commit the
//! text. Images never touch the disk. When the queue runs dry it refills
//! itself from the popularity list, so the galleries most likely to have
//! been read are indexed first (spec, section 3).

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, Semaphore, mpsc};
use tsuburu_dialogue::artifact::{ChunkReader, WorkGrouper};
use tsuburu_dialogue::{DialogueError, DialogueStore, PageText, Priority, Recorded};
use tsuburu_fetch::HttpFetcher;
use tsuburu_hitomi::Fetcher;
use tsuburu_hitomi::{Config, Sort, nozomi};
use tsuburu_ocr::{Ocr, OcrError, reading_order};

/// How often a sweep waiting for recognition data asks the engine again.
///
/// Asking costs no request (tesseract re-lists its models at most once a
/// minute), so data installed while tsuburu runs is picked up within about a
/// minute and a half and the queued gallery loses nothing.
const HOLD_RECHECK: Duration = Duration::from_secs(30);

/// Vision saturates the Neural Engine; more than this just queues.
const OCR_WORKERS: usize = 3;
/// Pages of a work being read that are recognised at once. Reading has to
/// stay smooth, so this is smaller than the sweep's.
const READ_WORKERS: usize = 2;
/// Pages buffered between the downloader and recognition.
const PIPELINE_DEPTH: usize = 4;
/// Page fetches in flight. The CDN throttles each connection to roughly
/// 150 KB/s, so parallel connections are the only way to keep recognition
/// fed; measured aggregate is about 1.2 MB/s at four and rises slowly.
const DOWNLOAD_WORKERS: usize = 6;
/// How many galleries to pull from the popularity list per refill.
const REFILL_BATCH: usize = 200;
pub(crate) const SETTINGS_KEY: &str = "grinder";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GrinderSettings {
    /// Off by default. An app must not start hammering someone else's
    /// server the moment it is opened.
    pub enabled: bool,
    pub language: String,
    /// Gallery types to sweep, in order.
    pub kinds: Vec<String>,
    /// Download cap. Recognition only consumes about 2.8 MB/s, so a higher
    /// cap would just pile pages up.
    pub bytes_per_second: u64,
    /// Recognise galleries whose text was imported from elsewhere.
    ///
    /// An imported corpus has gaps: bubbles its OCR missed that Vision reads.
    /// Off by default because re-reading 108,000 galleries costs the same
    /// as indexing them from nothing.
    #[serde(default)]
    pub reindex_imported: bool,
    /// Recognise the pages of works the reader opens.
    ///
    /// On by default, unlike the sweep: those pages are already coming down
    /// the wire to be looked at, so this costs no download at all - only the
    /// recognition itself, which is what makes a work you have read findable
    /// by a line you remember.
    #[serde(default = "yes")]
    pub read_indexing: bool,
}

fn yes() -> bool {
    true
}

/// The settings a stored value under [`SETTINGS_KEY`] holds; the defaults
/// when there is none or it does not parse.
fn stored_settings(stored: Option<&str>) -> GrinderSettings {
    stored.and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default()
}

/// How a work read with these stored settings is kept out of the share, as
/// the history route decides it when the sweep can recognise pages.
pub(crate) fn reading_mark(stored: Option<&str>) -> tsuburu_dialogue::ReadingMark {
    if stored_settings(stored).read_indexing {
        tsuburu_dialogue::ReadingMark::Read
    } else {
        tsuburu_dialogue::ReadingMark::Withheld
    }
}

impl Default for GrinderSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            language: "korean".into(),
            kinds: vec!["doujinshi".into(), "manga".into()],
            bytes_per_second: 3 * 1024 * 1024,
            reindex_imported: false,
            read_indexing: true,
        }
    }
}

/// Progress of a bulk import from a published corpus.
#[derive(Debug, Default, Clone, Serialize)]
pub struct ImportProgress {
    pub running: bool,
    pub directory: String,
    pub chunks_total: usize,
    pub works_seen: usize,
    pub added: usize,
    pub skipped: usize,
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct GrinderStatus {
    pub running: bool,
    pub current: Option<i32>,
    pub current_title: Option<String>,
    pub pages_per_second: f32,
    pub last_error: Option<String>,
    pub galleries_this_session: u64,
    /// The store refused a write or a read, so indexing (the sweep and pages
    /// the reader opens) has stopped until tsuburu is started again. redb
    /// refuses every write on a handle after one failed, and only a new
    /// process opens a new one.
    pub needs_restart: bool,
}

/// Messages already logged, so one that every page of a work would repeat
/// is logged once.
#[derive(Debug, Default)]
struct Reported(std::sync::Mutex<HashSet<String>>);

impl Reported {
    /// True the first time `message` is seen.
    fn first(&self, message: &str) -> bool {
        self.0.lock().expect("reported messages lock poisoned").insert(message.to_string())
    }
}

/// Why one gallery of the sweep was not indexed.
#[derive(Debug)]
enum GalleryError {
    /// No page in the sweep language can be read on this system.
    Unreadable {
        language: String,
        err: OcrError,
    },
    Failed(String),
}

/// Why a refill added nothing.
#[derive(Debug)]
enum RefillError {
    /// hitomi's lists could not be fetched.
    Lists(String),
    Store(DialogueError),
}

impl From<DialogueError> for RefillError {
    fn from(err: DialogueError) -> Self {
        Self::Store(err)
    }
}

impl From<String> for GalleryError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl std::fmt::Display for GalleryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable { err, .. } => write!(f, "{err}"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

/// What became of one gallery the sweep took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Processed {
    Indexed,
    /// Recorded as failed and taken off the queue.
    Failed,
    /// Left queued: the sweep language has no recognition data here.
    Held,
    /// Left queued because the store could not record the result, done or
    /// failed. The sweep stops: every later write on the same store would be
    /// refused too, so going on would only download galleries for nothing.
    NotStored,
    /// Neither stored nor counted: the work was deleted while it was read.
    Dropped,
}

/// How long the sweep waits after one gallery before it takes the next.
fn pause_after(processed: Processed) -> Option<Duration> {
    match processed {
        Processed::Indexed | Processed::Failed | Processed::NotStored | Processed::Dropped => None,
        Processed::Held => Some(HOLD_RECHECK),
    }
}

/// What `process` does about a gallery that was not indexed.
#[derive(Debug, PartialEq, Eq)]
enum Setback {
    /// Leave the gallery queued and show `status`; nothing is logged per
    /// gallery, since the missing data is logged once per language.
    Hold { status: String },
    /// Record `reason` against the gallery and show it.
    Fail { reason: String },
}

/// Decides from the error alone, so a settings change while the gallery was
/// being fetched cannot turn a missing-data stop into a recorded failure.
fn setback(err: GalleryError) -> Setback {
    match err {
        GalleryError::Unreadable { language, err } => {
            Setback::Hold { status: hold_message(&language, &err) }
        }
        GalleryError::Failed(reason) => Setback::Fail { reason },
    }
}

/// What Settings shows while the sweep waits for recognition data. It is
/// about the language, not one gallery, and its words are those of the
/// Settings button.
fn hold_message(language: &str, err: &OcrError) -> String {
    let install = match err {
        OcrError::MissingLanguage(models) if models.len() > 1 => "install one of them",
        _ => "install it",
    };
    format!(
        "{language}: {err}; {install} or stop indexing. \
         Indexing goes on by itself once it is installed"
    )
}

/// Recognised pages and failures, gathered as recognition tasks finish.
#[derive(Debug, Default)]
struct Tally {
    pages: Vec<PageText>,
    failures: usize,
    why: Option<String>,
}

type Recognised = (u16, Result<Vec<String>, OcrError>);

impl Tally {
    /// Counts one finished task. Returns the error when it says the
    /// language has no recognition data, which every other page would
    /// repeat.
    fn add(&mut self, joined: Result<Recognised, tokio::task::JoinError>) -> Option<OcrError> {
        match joined {
            Ok((page, Ok(lines))) => self.pages.push(PageText { page, lines }),
            Ok((_, Err(err @ OcrError::MissingLanguage(_)))) => return Some(err),
            Ok((page, Err(err))) => {
                self.failures += 1;
                self.why.get_or_insert_with(|| err.to_string());
                tracing::debug!(page, %err, "page recognition failed");
            }
            Err(err) => {
                self.failures += 1;
                self.why.get_or_insert_with(|| err.to_string());
                tracing::debug!(%err, "recognition task panicked");
            }
        }
        None
    }
}

pub struct Grinder {
    fetcher: Arc<HttpFetcher>,
    cfg: Config,
    store: Arc<DialogueStore>,
    /// Rebuilt when the corpus language changes, so recognition is told
    /// which script to expect.
    ocr: RwLock<Arc<dyn Ocr>>,
    /// The language `ocr` was built for.
    ocr_language: RwLock<String>,
    /// How to build one; `None` where the platform has no recognition.
    make_ocr: fn(tsuburu_ocr::OcrOptions) -> Option<Box<dyn Ocr>>,
    /// Bounds recognition of pages the reader is looking at.
    read_permits: Arc<Semaphore>,
    settings: RwLock<GrinderSettings>,
    status: RwLock<GrinderStatus>,
    stop: AtomicBool,
    pages_done: AtomicU64,
    galleries_done: AtomicU64,
    /// Where the background sweep is in the popularity list.
    refill_cursor: RwLock<usize>,
    /// Updated from a blocking thread, hence a std mutex.
    import: std::sync::Mutex<Option<ImportProgress>>,
    /// The model tsuburu fetched and runs, when it is running. It answers on
    /// a port chosen at the time, so the address in the settings - which is
    /// there for a reader who runs their own - cannot name it.
    running_model: std::sync::RwLock<Option<Arc<tsuburu_embed::runner::Runner>>>,
    /// Missing-recognition-data messages already logged.
    reported_missing: Reported,
    /// The hold message last written to the status, so a hold rewrites it
    /// only when it changes and can take it back when the hold ends.
    shown_hold: RwLock<Option<String>>,
}

impl Grinder {
    pub fn new(
        fetcher: Arc<HttpFetcher>,
        cfg: Config,
        store: Arc<DialogueStore>,
        ocr: Arc<dyn Ocr>,
    ) -> Self {
        Self::with_factory(fetcher, cfg, store, ocr, |_| None)
    }

    /// `make_ocr` is called when the corpus language changes.
    pub fn with_factory(
        fetcher: Arc<HttpFetcher>,
        cfg: Config,
        store: Arc<DialogueStore>,
        ocr: Arc<dyn Ocr>,
        make_ocr: fn(tsuburu_ocr::OcrOptions) -> Option<Box<dyn Ocr>>,
    ) -> Self {
        let settings = stored_settings(store.setting(SETTINGS_KEY).ok().flatten().as_deref());
        Self {
            fetcher,
            cfg,
            store,
            read_permits: Arc::new(Semaphore::new(READ_WORKERS)),
            ocr_language: RwLock::new(settings.language.clone()),
            ocr: RwLock::new(ocr),
            make_ocr,
            settings: RwLock::new(settings),
            status: RwLock::new(GrinderStatus::default()),
            stop: AtomicBool::new(false),
            pages_done: AtomicU64::new(0),
            galleries_done: AtomicU64::new(0),
            refill_cursor: RwLock::new(0),
            import: std::sync::Mutex::new(None),
            running_model: std::sync::RwLock::new(None),
            reported_missing: Reported::default(),
            shown_hold: RwLock::new(None),
        }
    }

    pub fn import_progress(&self) -> Option<ImportProgress> {
        self.import.lock().ok().and_then(|g| g.clone())
    }

    /// Starts importing an `llm-search-index` directory in the
    /// background. Returns an error if one is already running.
    pub fn start_artifact_import(self: &Arc<Self>, dir: PathBuf) -> Result<(), String> {
        let reader = ChunkReader::open(&dir).map_err(|e| e.to_string())?;
        if let Err(err) = self.store.set_artifact_dir(&dir) {
            tracing::warn!(%err, "could not remember the artefact directory");
        }
        {
            let mut guard = self.import.lock().map_err(|e| e.to_string())?;
            if guard.as_ref().is_some_and(|p| p.running) {
                return Err("an import is already running".into());
            }
            *guard = Some(ImportProgress {
                running: true,
                directory: dir.display().to_string(),
                chunks_total: reader.len(),
                ..ImportProgress::default()
            });
        }

        let grinder = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let store = grinder.store();
            let progress_ref = &grinder.import;
            let mut failed: Option<String> = None;
            let works = WorkGrouper::new(reader).filter_map(|item| match item {
                Ok(work) => Some(work),
                Err(err) => {
                    // One bad record must not lose the rest of the corpus.
                    tracing::warn!(%err, "skipping an unreadable record");
                    None
                }
            });
            let result = store.import_works(works, "artifact", 500, |seen| {
                if let Ok(mut guard) = progress_ref.lock()
                    && let Some(p) = guard.as_mut()
                {
                    p.works_seen = seen;
                }
            });
            match result {
                Ok(summary) => {
                    if let Ok(mut guard) = progress_ref.lock()
                        && let Some(p) = guard.as_mut()
                    {
                        p.added = summary.added;
                        p.skipped = summary.skipped;
                        p.works_seen = summary.galleries;
                    }
                }
                Err(err) => failed = Some(err.to_string()),
            }
            if let Ok(mut guard) = progress_ref.lock()
                && let Some(p) = guard.as_mut()
            {
                p.running = false;
                p.error = failed;
            }
        });
        Ok(())
    }

    pub async fn settings(&self) -> GrinderSettings {
        self.settings.read().await.clone()
    }

    /// Recognises one page the reader just looked at and files it.
    ///
    /// The bytes have already been fetched to be displayed, so nothing is
    /// downloaded here. Recognition is bounded by the same permit count as
    /// the sweep so that reading stays smooth.
    pub async fn recognise_read_page(
        self: &Arc<Self>,
        gallery: i32,
        page: u16,
        bytes: axum::body::Bytes,
        language: &str,
    ) {
        // The page would be recognised only to be refused by the store.
        if self.status.read().await.needs_restart {
            return;
        }
        let Ok(permit) = Arc::clone(&self.read_permits).acquire_owned().await else { return };
        let ocr = self.ocr_for(language).await;
        let store = Arc::clone(&self.store);
        let recognised = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            ocr.recognize(&bytes).map(|mut lines| {
                reading_order(&mut lines);
                lines.into_iter().map(|l| l.text).collect::<Vec<_>>()
            })
        })
        .await;

        match recognised {
            Ok(Ok(lines)) if !lines.is_empty() => {
                let text = lines.join("\n");
                let pages = vec![PageText { page, lines }];
                match store.merge_pages(gallery, &pages, true) {
                    Ok(0) => {}
                    Ok(_) => self.embed_read_page(gallery, page, &text).await,
                    Err(err) if err.is_corrupt_record() => {
                        tracing::debug!(gallery, page, %err, "could not file a read page");
                    }
                    Err(err) => {
                        self.stop_for_restart(format!(
                            "could not store page {} of {gallery}: {err}",
                            page + 1
                        ))
                        .await;
                    }
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(err @ OcrError::MissingLanguage(_))) => {
                self.report_missing_language(&err, language);
                self.status.write().await.last_error =
                    Some(format!("page {} of {gallery} ({language}): {err}", page + 1));
            }
            Ok(Err(err)) => {
                tracing::debug!(gallery, page, %err, "read page recognition failed");
                self.note_error(format!("page {} of {gallery}: {err}", page + 1)).await;
            }
            Err(err) => {
                tracing::debug!(gallery, page, %err, "read page task failed");
                self.note_error(format!("page {} of {gallery}: {err}", page + 1)).await;
            }
        }
    }

    /// Embeds a passage this machine read, if a pack is configured.
    ///
    /// An imported index covers its own corpus and stops there. A page read
    /// afterwards is scanned beside it, so meaning search reaches what you
    /// have actually read. Without a pack there is nothing to embed with and
    /// this quietly does nothing.
    /// Tells the sweep about the model the program is running itself.
    pub fn use_model(&self, model: Arc<tsuburu_embed::runner::Runner>) {
        if let Ok(mut held) = self.running_model.write() {
            *held = Some(model);
        }
    }

    /// Where to embed against: the model this program runs, if it is running,
    /// and otherwise whatever server the settings name.
    fn embedder_url(&self, saved: String) -> String {
        self.running_model
            .read()
            .ok()
            .and_then(|held| held.as_ref().and_then(|model| model.url()))
            .unwrap_or(saved)
    }

    /// The key for `url`, if it is the model this program runs.
    fn embedder_key(&self, url: &str) -> Option<String> {
        self.running_model.read().ok()?.as_ref()?.key_for(url)
    }

    async fn embed_read_page(&self, gallery: i32, page: u16, text: &str) {
        // A pack saved before meaning search was hidden has no switch left to
        // see or clear it, so nothing read may leave for it.
        if !tsuburu_embed::MEANING_SEARCH_OFFERED {
            return;
        }
        let Ok(Some(json)) = self.store.embedder() else { return };
        // The setting holds the address and the model; the width is the
        // index's. Read as the type that writes it, so a third field cannot
        // be added there and silently not arrive here.
        let Ok(saved) = serde_json::from_str::<crate::dialogue::EmbedderSettings>(&json) else {
            return;
        };
        let config = tsuburu_embed::embedder::EmbedderConfig {
            url: self.embedder_url(saved.url),
            model: saved.model,
            dims: tsuburu_embed::embedder::INDEX_DIMS,
        };
        let body = tsuburu_embed::embedder::request_body(&config, text);
        let key = self.embedder_key(&config.url);
        let reply = match self.fetcher.post_json(&config.url, &body, key.as_deref()).await {
            Ok(reply) => reply,
            Err(err) => {
                tracing::debug!(gallery, page, %err, "no embedding server for a read page");
                return;
            }
        };
        match tsuburu_embed::embedder::parse_embedding(&reply, config.dims) {
            Ok(vector) => match self.store.put_vector(gallery, page, &vector) {
                Ok(()) => {}
                Err(err) if err.is_corrupt_record() => {
                    tracing::debug!(gallery, page, %err, "could not keep a read page's vector");
                }
                Err(err) => {
                    self.stop_for_restart(format!(
                        "could not store the meaning of page {} of {gallery}: {err}",
                        page + 1
                    ))
                    .await;
                }
            },
            Err(err) => tracing::debug!(gallery, page, %err, "read page could not be embedded"),
        }
    }

    /// Swaps in an engine for `language` if the current one is for another.
    async fn ocr_for(&self, language: &str) -> Arc<dyn Ocr> {
        if self.ocr_language.read().await.as_str() == language {
            return Arc::clone(&*self.ocr.read().await);
        }
        if let Some(engine) = (self.make_ocr)(tsuburu_ocr::OcrOptions::for_language(language)) {
            let engine: Arc<dyn Ocr> = Arc::from(engine);
            *self.ocr.write().await = Arc::clone(&engine);
            *self.ocr_language.write().await = language.to_string();
            tracing::info!(language, "switched text recognition");
            return engine;
        }
        Arc::clone(&*self.ocr.read().await)
    }

    /// Saves `next` and then uses it.
    ///
    /// # Errors
    ///
    /// The store's error when it refused the write. The settings in use stay
    /// as they were: a change that is used but not saved would be undone by
    /// the restart the refusal asks for.
    pub async fn update_settings(&self, next: GrinderSettings) -> Result<(), DialogueError> {
        let json = serde_json::to_string(&next)?;
        let mut settings = self.settings.write().await;
        if let Err(err) = self.store.set_setting(SETTINGS_KEY, &json) {
            drop(settings);
            self.stop_for_restart(format!("could not save the indexing settings: {err}")).await;
            return Err(err);
        }
        *settings = next;
        Ok(())
    }

    pub async fn status(&self) -> GrinderStatus {
        let mut status = self.status.read().await.clone();
        status.galleries_this_session = self.galleries_done.load(Ordering::Relaxed);
        status
    }

    pub fn store(&self) -> &DialogueStore {
        &self.store
    }

    /// A handle of its own, for work that outlives the borrow - importing on
    /// a blocking thread, say.
    pub fn store_handle(&self) -> Arc<DialogueStore> {
        Arc::clone(&self.store)
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Runs until shutdown. Idles cheaply while disabled.
    pub async fn run(self: Arc<Self>) {
        while !self.stop.load(Ordering::Relaxed) {
            if self.status.read().await.needs_restart {
                self.status.write().await.running = false;
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            if !self.settings.read().await.enabled {
                self.status.write().await.running = false;
                // Stopping is what the hold message asks for, so it goes.
                self.take_back_hold().await;
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            self.status.write().await.running = true;

            // Asked before the queue, so an empty queue is not refilled over
            // the network with galleries that cannot be read.
            let language = self.settings.read().await.language.clone();
            match self.readable_engine(&language).await {
                Ok(_) => self.take_back_hold().await,
                Err(GalleryError::Unreadable { language, err }) => {
                    self.show_hold(hold_message(&language, &err)).await;
                    tokio::time::sleep(HOLD_RECHECK).await;
                    continue;
                }
                Err(GalleryError::Failed(reason)) => {
                    self.note_error(format!("could not ask text recognition: {reason}")).await;
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    continue;
                }
            }

            // The queue is one table with no records to parse, so any error
            // here is the database's.
            let next = match self.store.next_pending() {
                Ok(next) => next,
                Err(err) => {
                    self.stop_for_restart(format!("queue unavailable: {err}")).await;
                    continue;
                }
            };

            match next {
                // A held gallery stays at the head of the queue; the next try
                // asks the engine again before any request.
                Some(id) => {
                    if let Some(pause) = pause_after(self.process(id).await) {
                        tokio::time::sleep(pause).await;
                    }
                }
                None => match self.refill().await {
                    Ok(0) => tokio::time::sleep(Duration::from_secs(30)).await,
                    Ok(_) => {}
                    Err(RefillError::Store(err)) if !err.is_corrupt_record() => {
                        self.stop_for_restart(format!("could not refill the queue: {err}")).await;
                    }
                    Err(RefillError::Store(err)) => {
                        self.note_error(format!("could not refill the queue: {err}")).await;
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                    Err(RefillError::Lists(err)) => {
                        self.note_error(format!("could not refill the queue: {err}")).await;
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                },
            }
        }
        self.status.write().await.running = false;
    }

    /// Pulls the next slice of the popularity list that matches the
    /// configured types and is not already done.
    ///
    /// The store is read before hitomi is asked, so a store that refuses
    /// reads costs no request.
    async fn refill(&self) -> Result<usize, RefillError> {
        let settings = self.settings.read().await.clone();
        let language = settings.language.as_str();
        // With re-indexing on, only what this machine has read counts as done.
        let done = if settings.reindex_imported {
            self.store.locally_indexed_ids()?
        } else {
            self.store.done_ids()?
        };
        let popular = self.cfg.sort_list_url(Sort::PopularYear, language);
        let total = nozomi::count(self.fetcher.as_ref(), &popular)
            .await
            .map_err(|e| RefillError::Lists(e.to_string()))?;

        let mut allowed: HashSet<i32> = HashSet::new();
        for kind in &settings.kinds {
            let url = self.cfg.type_list_url(kind, language);
            match nozomi::id_set(self.fetcher.as_ref(), &url).await {
                Ok(set) => allowed.extend(set),
                Err(err) => tracing::warn!(kind, %err, "type list unavailable"),
            }
        }

        let mut cursor = self.refill_cursor.write().await;
        let mut batch = Vec::new();
        while batch.len() < REFILL_BATCH && *cursor < total {
            let ids = nozomi::page(self.fetcher.as_ref(), &popular, *cursor, REFILL_BATCH)
                .await
                .map_err(|e| RefillError::Lists(e.to_string()))?;
            if ids.is_empty() {
                break;
            }
            *cursor += ids.len();
            batch.extend(ids.into_iter().filter(|id| allowed.contains(id) && !done.contains(id)));
        }
        if batch.is_empty() {
            return Ok(0);
        }
        Ok(self.store.enqueue_with(&batch, Priority::Background, settings.reindex_imported)?)
    }

    /// Logs missing recognition data the first time a language runs into it.
    fn report_missing_language(&self, err: &OcrError, language: &str) {
        if self.reported_missing.first(&err.to_string()) {
            tracing::warn!(language, "{err}; works in this language are not indexed");
        }
    }

    /// Shows `message` unless it is already the hold shown, so a hold does
    /// not overwrite another problem every recheck.
    async fn show_hold(&self, message: String) {
        let mut shown = self.shown_hold.write().await;
        if shown.as_deref() == Some(message.as_str()) {
            return;
        }
        self.status.write().await.last_error = Some(message.clone());
        *shown = Some(message);
    }

    /// Clears the hold message, if it is still the one shown.
    async fn take_back_hold(&self) {
        let Some(message) = self.shown_hold.write().await.take() else { return };
        let mut status = self.status.write().await;
        if status.last_error.as_deref() == Some(message.as_str()) {
            status.last_error = None;
        }
    }

    /// The engine for `language`, once it says it can read it. Costs no
    /// request.
    async fn readable_engine(&self, language: &str) -> Result<Arc<dyn Ocr>, GalleryError> {
        let ocr = self.ocr_for(language).await;
        let probe = Arc::clone(&ocr);
        if let Some(err) = tokio::task::spawn_blocking(move || probe.unreadable())
            .await
            .map_err(|e| e.to_string())?
        {
            self.report_missing_language(&err, language);
            return Err(GalleryError::Unreadable { language: language.to_string(), err });
        }
        Ok(ocr)
    }

    /// Stops indexing after the store refused a write or a read, and says
    /// why.
    async fn stop_for_restart(&self, message: String) {
        let message = format!("{message}; indexing stopped, restart tsuburu to go on");
        tracing::warn!("{message}");
        let mut status = self.status.write().await;
        status.last_error = Some(message);
        status.needs_restart = true;
    }

    async fn note_error(&self, message: String) {
        tracing::warn!("{message}");
        self.status.write().await.last_error = Some(message);
    }

    /// Downloads and recognises one gallery, then commits it.
    ///
    /// A gallery in a language with no recognition data here is left queued,
    /// and that is found out before any request is made. A gallery whose
    /// result the store could not record is left queued too, as
    /// [`Processed::NotStored`], and stops the sweep. A damaged stored record
    /// is replaced, so it neither fails the gallery nor stops the sweep.
    pub async fn process(&self, id: i32) -> Processed {
        let started = Instant::now();
        let language = self.settings.read().await.language.clone();
        let result = match self.readable_engine(&language).await {
            Ok(ocr) => {
                {
                    let mut status = self.status.write().await;
                    status.current = Some(id);
                    status.current_title = None;
                }
                self.process_inner(id, &language, ocr).await
            }
            Err(err) => Err(err),
        };
        let elapsed = started.elapsed().as_secs_f32().max(0.001);

        let processed = match result {
            Ok(pages) => self.record_indexed(id, &pages, elapsed).await,
            Err(err) => match setback(err) {
                Setback::Hold { status } => {
                    self.show_hold(status).await;
                    Processed::Held
                }
                Setback::Fail { reason } => self.fail_gallery(id, reason).await,
            },
        };

        self.status.write().await.current = None;
        processed
    }

    /// Stores the text recognised for gallery `id` in `elapsed` seconds and
    /// counts it for this session.
    async fn record_indexed(&self, id: i32, pages: &[PageText], elapsed: f32) -> Processed {
        match self.store.complete(id, pages) {
            Err(err) => {
                self.stop_for_restart(format!("could not store gallery {id}: {err}")).await;
                return Processed::NotStored;
            }
            Ok(Recorded::Dropped) => return Processed::Dropped,
            Ok(Recorded::Stored) => {}
        }
        let count = pages.len() as u64;
        self.pages_done.fetch_add(count, Ordering::Relaxed);
        self.galleries_done.fetch_add(1, Ordering::Relaxed);
        let mut status = self.status.write().await;
        let rate = count as f32 / elapsed;
        status.pages_per_second = if status.pages_per_second == 0.0 {
            rate
        } else {
            status.pages_per_second * 0.8 + rate * 0.2
        };
        status.last_error = None;
        Processed::Indexed
    }

    /// Records `reason` against gallery `id` and takes it off the queue.
    ///
    /// Any refusal here stops the sweep. The store writes a fresh record over
    /// one it cannot read, so a refusal is the database's, and a gallery it
    /// cannot record would be taken from the head of the queue again at once.
    async fn fail_gallery(&self, id: i32, reason: String) -> Processed {
        tracing::warn!(id, err = %reason, "gallery failed");
        match self.store.fail(id, &reason) {
            Err(err) => {
                self.stop_for_restart(format!("could not record failure for {id}: {err}")).await;
                return Processed::NotStored;
            }
            Ok(Recorded::Dropped) => return Processed::Dropped,
            Ok(Recorded::Stored) => {}
        }
        self.status.write().await.last_error = Some(format!("gallery {id}: {reason}"));
        Processed::Failed
    }

    async fn process_inner(
        &self,
        id: i32,
        language: &str,
        ocr: Arc<dyn Ocr>,
    ) -> Result<Vec<PageText>, GalleryError> {
        let started = Instant::now();
        let gallery = tsuburu_hitomi::fetch_gallery(self.fetcher.as_ref(), &self.cfg, id)
            .await
            .map_err(|e| e.to_string())?;
        self.status.write().await.current_title = gallery.title.clone();
        let gg = tsuburu_hitomi::fetch_gg(self.fetcher.as_ref(), &self.cfg)
            .await
            .map_err(|e| e.to_string())?;
        tracing::debug!(
            id,
            ms = started.elapsed().as_millis() as u64,
            pages = gallery.files.len(),
            "metadata ready"
        );

        let urls: Vec<(u16, String)> = gallery
            .files
            .iter()
            .enumerate()
            .filter_map(|(i, file)| {
                tsuburu_hitomi::image_url(&self.cfg, &gg, file).ok().map(|u| (i as u16, u))
            })
            .collect();

        // Downloader feeds a bounded channel; recognition drains it on
        // blocking threads. Both sides overlap.
        let (tx, mut rx) = mpsc::channel::<(u16, Vec<u8>)>(PIPELINE_DEPTH);
        let fetcher = Arc::clone(&self.fetcher);
        let cap = self.settings.read().await.bytes_per_second.max(64 * 1024);
        let downloader = tokio::spawn(async move {
            let started = Instant::now();
            let mut bytes_total = 0u64;
            let mut inflight = tokio::task::JoinSet::new();
            let mut remaining = urls.into_iter();
            loop {
                if tx.is_closed() {
                    break;
                }
                while inflight.len() < DOWNLOAD_WORKERS {
                    let Some((page, url)) = remaining.next() else { break };
                    let fetcher = Arc::clone(&fetcher);
                    inflight.spawn(async move {
                        (page, fetcher.get_at_most(&url, crate::proxy::MOST_A_PAGE_IS as u64).await)
                    });
                }
                let Some(joined) = inflight.join_next().await else {
                    tracing::debug!(
                        ms = started.elapsed().as_millis() as u64,
                        bytes = bytes_total,
                        "downloads finished"
                    );
                    break;
                };
                let body = match joined {
                    Ok((page, Ok(body))) => (page, body),
                    Ok((page, Err(err))) => {
                        tracing::debug!(page, %err, "page download failed; skipping");
                        continue;
                    }
                    Err(err) => {
                        tracing::debug!(%err, "download task panicked");
                        continue;
                    }
                };
                bytes_total += body.1.len() as u64;
                if tx.send(body).await.is_err() {
                    break;
                }
                // Stay under the cap by holding back the next dispatch.
                let budget = Duration::from_secs_f64(bytes_total as f64 / cap as f64);
                if let Some(wait) = budget.checked_sub(started.elapsed()) {
                    tokio::time::sleep(wait).await;
                }
            }
        });

        let pages = self.recognise_with(&mut rx, ocr, language).await;
        downloader.await.map_err(|e| e.to_string())?;
        tracing::debug!(id, ms = started.elapsed().as_millis() as u64, "gallery recognised");
        pages
    }

    /// Recognises pages as they arrive. Public so the pipeline can be
    /// exercised with in-memory bytes and a mock OCR.
    pub async fn recognise(
        &self,
        rx: &mut mpsc::Receiver<(u16, Vec<u8>)>,
    ) -> Result<Vec<PageText>, String> {
        let ocr = Arc::clone(&*self.ocr.read().await);
        let language = self.ocr_language.read().await.clone();
        self.recognise_with(rx, ocr, &language).await.map_err(|err| err.to_string())
    }

    async fn recognise_with(
        &self,
        rx: &mut mpsc::Receiver<(u16, Vec<u8>)>,
        ocr: Arc<dyn Ocr>,
        language: &str,
    ) -> Result<Vec<PageText>, GalleryError> {
        let limiter = Arc::new(Semaphore::new(OCR_WORKERS));
        let mut tasks = tokio::task::JoinSet::new();
        let mut tally = Tally::default();
        while let Some((page, bytes)) = rx.recv().await {
            // Results are looked at while pages still arrive, so a language
            // with no recognition data stops the download at once.
            while let Some(joined) = tasks.try_join_next() {
                if let Some(err) = tally.add(joined) {
                    return Err(self.stop_for_missing_language(rx, err, language));
                }
            }
            let permit = Arc::clone(&limiter).acquire_owned().await.map_err(|e| e.to_string())?;
            let ocr = Arc::clone(&ocr);
            tasks.spawn_blocking(move || {
                let _permit = permit;
                // What the sweep stores is the work's text in its language,
                // so no other language's model may read it.
                let text = ocr.recognize_exact(&bytes).map(|mut lines| {
                    reading_order(&mut lines);
                    lines.into_iter().map(|l| l.text).collect::<Vec<_>>()
                });
                (page, text)
            });
        }

        let ocr_started = Instant::now();
        while let Some(joined) = tasks.join_next().await {
            if let Some(err) = tally.add(joined) {
                return Err(self.stop_for_missing_language(rx, err, language));
            }
        }
        let Tally { mut pages, failures, why } = tally;
        tracing::debug!(
            ms = ocr_started.elapsed().as_millis() as u64,
            pages = pages.len(),
            failures,
            "recognition drained"
        );
        if pages.is_empty() {
            return Err(GalleryError::Failed(match why {
                Some(why) => format!("no page could be recognised ({failures} failures): {why}"),
                None => format!("no page could be recognised ({failures} failures)"),
            }));
        }
        pages.sort_by_key(|p| p.page);
        Ok(pages)
    }

    /// Stops taking pages, since none in `language` can be read.
    fn stop_for_missing_language(
        &self,
        rx: &mut mpsc::Receiver<(u16, Vec<u8>)>,
        err: OcrError,
        language: &str,
    ) -> GalleryError {
        // Closing, not just returning: the sweep still holds `rx` while it
        // awaits the downloader, which would otherwise wait on a full channel.
        rx.close();
        self.report_missing_language(&err, language);
        GalleryError::Unreadable { language: language.to_string(), err }
    }

    /// Fraction of the most popular galleries that are indexed, so the
    /// UI can say "top 12% covered" rather than a raw count.
    pub async fn coverage(&self) -> Result<Coverage, String> {
        let settings = self.settings.read().await.clone();
        let language = settings.language.as_str();
        let popular = self.cfg.sort_list_url(Sort::PopularYear, language);
        // With re-indexing on, only what this machine has read counts as done.
        let done = if settings.reindex_imported {
            self.store.locally_indexed_ids().map_err(|e| e.to_string())?
        } else {
            self.store.done_ids().map_err(|e| e.to_string())?
        };
        let top = nozomi::page(self.fetcher.as_ref(), &popular, 0, 10_000)
            .await
            .map_err(|e| e.to_string())?;

        let covered = |n: usize| top.iter().take(n).filter(|id| done.contains(id)).count();
        let mut total = 0usize;
        for kind in &settings.kinds {
            let url = self.cfg.type_list_url(kind, language);
            total += nozomi::count(self.fetcher.as_ref(), &url).await.unwrap_or(0);
        }
        // An imported corpus can cover types outside the sweep's own list,
        // so the total is at least what is already done.
        Ok(Coverage {
            top_1k: covered(1_000),
            top_10k: covered(10_000.min(top.len())),
            top_10k_total: 10_000.min(top.len()),
            done: done.len(),
            total: total.max(done.len()),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Coverage {
    pub top_1k: usize,
    pub top_10k: usize,
    pub top_10k_total: usize,
    pub done: usize,
    pub total: usize,
}

/// Pulls gallery ids out of pasted text: bare numbers or hitomi URLs
/// such as `https://hitomi.la/doujinshi/title-korean-777000777.html`.
pub fn ids_from_text(text: &str) -> Vec<i32> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for token in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let candidate =
            token.trim().trim_end_matches(".html").rsplit(['-', '/']).next().unwrap_or("");
        if let Ok(id) = candidate.parse::<i32>()
            && id > 0
            && seen.insert(id)
        {
            out.push(id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held gallery is asked about again after a pause; a store that could
    /// not record one stops the sweep instead, so it needs no pause.
    #[test]
    fn only_a_held_gallery_waits_before_the_next() {
        assert_eq!(pause_after(Processed::NotStored), None);
        assert_eq!(pause_after(Processed::Held), Some(HOLD_RECHECK));
        assert_eq!(pause_after(Processed::Indexed), None);
        assert_eq!(pause_after(Processed::Failed), None);
        assert_eq!(pause_after(Processed::Dropped), None);
    }

    fn grinder_over(dir: &tempfile::TempDir) -> Grinder {
        let store = DialogueStore::open(dir.path().join("dialogue.redb")).unwrap();
        let fetcher = Arc::new(HttpFetcher::new(tsuburu_fetch::FetchConfig::default()).unwrap());
        Grinder::new(
            fetcher,
            Config::default(),
            Arc::new(store),
            Arc::new(tsuburu_ocr::MockOcr::saying(&[])),
        )
    }

    /// A work deleted while the sweep read it is not stored, so it is not
    /// one more work indexed this session either.
    #[tokio::test]
    async fn a_dropped_result_is_not_counted_as_indexed() {
        let dir = tempfile::tempdir().unwrap();
        let grinder = grinder_over(&dir);
        grinder.store.enqueue(&[46, 47], Priority::Background).unwrap();
        grinder.store.forget(46).unwrap();
        let pages = [PageText { page: 0, lines: vec!["읽은 줄".into()] }];

        assert_eq!(grinder.record_indexed(46, &pages, 1.0).await, Processed::Dropped);
        let status = grinder.status().await;
        assert_eq!(status.galleries_this_session, 0, "a dropped work was counted");
        assert_eq!(status.pages_per_second, 0.0);

        assert_eq!(grinder.record_indexed(47, &pages, 1.0).await, Processed::Indexed);
        assert_eq!(grinder.status().await.galleries_this_session, 1);
    }

    /// The sweep's own step that stores what it recognised keeps every mark
    /// reading left: a read work, a withheld one, and works read before
    /// anything was stored for them, in either mode. None of them reaches a
    /// background-only share, the published corpus included.
    #[tokio::test]
    async fn the_sweep_storing_a_work_keeps_the_mark_reading_left() {
        let dir = tempfile::tempdir().unwrap();
        let grinder = grinder_over(&dir);
        let store = &grinder.store;
        let (read, withheld, marked_read, marked_withheld, swept) =
            (777_000_901, 777_000_902, 777_000_903, 777_000_904, 777_000_905);
        store.enqueue(&[read, withheld, swept], Priority::Background).unwrap();
        assert!(store.mark_read(read).unwrap());
        assert!(store.mark_source_unknown(withheld).unwrap());
        assert!(store.mark_read(marked_read).unwrap());
        assert!(store.mark_source_unknown(marked_withheld).unwrap());
        store.enqueue(&[marked_read, marked_withheld], Priority::Background).unwrap();
        let pages = [PageText { page: 0, lines: vec!["읽은 줄".into()] }];

        for id in [read, withheld, marked_read, marked_withheld, swept] {
            assert_eq!(grinder.record_indexed(id, &pages, 1.0).await, Processed::Indexed, "{id}");
        }

        for id in [read, marked_read] {
            assert!(store.job(id).unwrap().unwrap().from_reading, "{id}");
        }
        for id in [withheld, marked_withheld] {
            assert!(store.job(id).unwrap().unwrap().is_withheld(), "{id}");
        }
        for include_imported in [false, true] {
            let shared: Vec<i32> = store
                .export_shards_with(tsuburu_dialogue::SHARD_RANGE, true, include_imported)
                .unwrap()
                .iter()
                .flat_map(|shard| shard.entries.iter().map(|entry| entry.gallery_id))
                .collect();
            assert_eq!(shared, [swept], "include_imported={include_imported}");
        }
    }

    /// A reader paging through a work in a language with no recognition data
    /// hears about it once, not once a page.
    #[test]
    fn a_message_is_logged_the_first_time_only() {
        let reported = Reported::default();
        assert!(reported.first("recognition data for spa is not installed"));
        assert!(!reported.first("recognition data for spa is not installed"));
        assert!(reported.first("recognition data for fra is not installed"));
    }

    /// A language with no recognition data leaves the gallery queued and
    /// tells the reader what to do, with no countdown to go stale.
    #[test]
    fn missing_recognition_data_holds_the_gallery_instead_of_failing_it() {
        let err = GalleryError::Unreadable {
            language: "spanish".into(),
            err: OcrError::MissingLanguage(vec!["spa".into()]),
        };
        let Setback::Hold { status } = setback(err) else {
            panic!("a missing-data stop must not be recorded as a failure");
        };
        assert_eq!(
            status,
            "spanish: recognition data for spa is not installed; install it or stop indexing. \
             Indexing goes on by itself once it is installed"
        );
    }

    /// Either of two models is enough, and the message says so.
    #[test]
    fn a_language_with_two_models_asks_for_one_of_them() {
        let err = OcrError::MissingLanguage(vec!["chi_sim".into(), "chi_tra".into()]);
        assert_eq!(
            hold_message("chinese", &err),
            "chinese: recognition data for chi_sim and chi_tra are not installed; install one \
             of them or stop indexing. Indexing goes on by itself once it is installed"
        );
    }

    /// Any other error is recorded against the gallery, in its own words.
    #[test]
    fn any_other_error_fails_the_gallery() {
        let err = GalleryError::Failed("no page could be recognised (3 failures)".into());
        assert_eq!(
            setback(err),
            Setback::Fail { reason: "no page could be recognised (3 failures)".into() }
        );
    }

    #[test]
    fn extracts_ids_from_urls_and_numbers() {
        let text = "https://hitomi.la/doujinshi/some-title-korean-777000111.html\n\
                    hitomi.la/reader/777000222.html, 777000333 ; 777000333 junk";
        assert_eq!(ids_from_text(text), vec![777000111, 777000222, 777000333]);
    }

    #[test]
    fn default_settings_are_off() {
        assert!(!GrinderSettings::default().enabled);
    }

    /// The sweep's settings as the dialogue index's `meta` table holds them.
    const DEFAULT_SETTINGS: &str = r#"{"enabled":false,"language":"korean","kinds":["doujinshi","manga"],"bytes_per_second":3145728,"reindex_imported":false,"read_indexing":true}"#;

    #[test]
    fn settings_are_written_in_the_format_the_index_holds() {
        let settings = GrinderSettings {
            enabled: true,
            language: "japanese".into(),
            kinds: vec!["manga".into()],
            bytes_per_second: 1024,
            reindex_imported: true,
            read_indexing: false,
        };
        assert_eq!(
            serde_json::to_string(&settings).unwrap(),
            r#"{"enabled":true,"language":"japanese","kinds":["manga"],"bytes_per_second":1024,"reindex_imported":true,"read_indexing":false}"#
        );
    }

    #[test]
    fn settings_written_today_read_back_as_the_same_settings() {
        let read: GrinderSettings = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
        assert_eq!(read, GrinderSettings::default());
    }

    #[test]
    fn settings_written_before_the_two_later_switches_read_as_their_defaults() {
        let old =
            r#"{"enabled":true,"language":"japanese","kinds":["manga"],"bytes_per_second":1024}"#;
        let read: GrinderSettings = serde_json::from_str(old).unwrap();
        assert_eq!(
            read,
            GrinderSettings {
                enabled: true,
                language: "japanese".into(),
                kinds: vec!["manga".into()],
                bytes_per_second: 1024,
                reindex_imported: false,
                read_indexing: true,
            }
        );
    }
}
