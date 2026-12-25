//! Dialogue search API.
//!
//! Every response says how much of the corpus is covered. A miss has to be
//! readable as "not indexed yet" rather than "does not exist", or the user
//! cannot trust the feature.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use tsuburu_dialogue::{Counts, DialogueError, DialogueStore, Hit, ImportSummary, Priority, Shard};
use tsuburu_embed::embedder::INDEX_MODEL;
use tsuburu_embed::runner::Progress;
use tsuburu_hitomi::FetchError;

use crate::error::{ApiError, ErrorKind};
use crate::grinder::{
    Coverage, Grinder, GrinderSettings, GrinderStatus, ImportProgress, ids_from_text,
};
use crate::state::AppState;

mod exported;
mod removals;

pub(crate) use removals::Removals;

const MAX_RESULTS: usize = 100;
/// The most works one hunt may queue for recognition.
///
/// Not the page limit the screens use: this one is a reader saying "index
/// everything that matches", and the ceiling is only there so a typo cannot
/// queue the whole of hitomi.
const MOST_TO_HUNT: usize = 5_000;

/// The sweep that reads pictures. Only what adds to the index asks for this;
/// a platform without recognition still searches what is already in.
fn grinder(state: &AppState) -> Result<&Arc<Grinder>, ApiError> {
    state.grinder.as_ref().ok_or_else(|| ApiError {
        error: ErrorKind::Unsupported,
        message: "indexing dialogue needs text recognition, which this platform does not provide"
            .into(),
        code: Some("no_recognition"),
    })
}

/// The index itself, which is text.
///
/// Searching it, and taking in a corpus somebody else's machine recognised,
/// is text work and needs no recognition of our own - which is the whole of
/// what a phone can do here, and nearly the whole of what anyone wants.
fn dialogue(state: &AppState) -> Result<&Arc<DialogueStore>, ApiError> {
    state.dialogue.as_ref().ok_or_else(|| ApiError {
        error: ErrorKind::Unsupported,
        message: "the dialogue index could not be opened".into(),
        code: Some("no_dialogue"),
    })
}

#[derive(Debug, Serialize)]
pub struct StatusResponse {
    /// Whether dialogue can be searched at all.
    pub supported: bool,
    /// Whether this machine can add to the index from pictures. False on a
    /// phone, which can still fetch the published corpus and search it.
    pub recognition: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<GrinderSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<GrinderStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportProgress>,
    /// What the platform is missing, when installing it would help.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

pub async fn status(State(state): State<Arc<AppState>>) -> Result<Json<StatusResponse>, ApiError> {
    let Some(store) = state.dialogue.as_ref() else {
        return Ok(Json(StatusResponse {
            supported: false,
            recognition: false,
            settings: None,
            status: None,
            counts: None,
            coverage: None,
            import: None,
            note: None,
        }));
    };
    // Everything below the counts describes the sweep, and there is no sweep
    // without recognition. The counts are the index itself, which is here
    // either way - and they are what the search screen reads to know the
    // scope is worth offering.
    let Some(grinder) = state.grinder.as_ref() else {
        return Ok(Json(StatusResponse {
            supported: true,
            recognition: false,
            settings: None,
            status: None,
            counts: Some(store.counts()?),
            coverage: None,
            import: None,
            note: tsuburu_ocr::platform_note(),
        }));
    };
    // Coverage needs the popularity list; if hitomi is unreachable the
    // rest of the status is still useful.
    let coverage = grinder.coverage().await.ok();
    Ok(Json(StatusResponse {
        supported: true,
        recognition: true,
        settings: Some(grinder.settings().await),
        status: Some(grinder.status().await),
        counts: Some(store.counts()?),
        coverage,
        import: grinder.import_progress(),
        note: None,
    }))
}

#[derive(Debug, Deserialize)]
pub struct ImportArtifactBody {
    /// Path to the `llm-search-index` directory on this machine.
    pub dir: String,
}

/// Loads a recognised Korean corpus. Runs in the background;
/// `status` reports progress.
pub async fn import_artifact(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ImportArtifactBody>,
) -> Result<Json<ImportProgress>, ApiError> {
    let grinder = grinder(&state)?;
    let dir = PathBuf::from(body.dir.trim());
    if !dir.is_dir() {
        return Err(ApiError::bad_request(format!("{} is not a directory", dir.display())));
    }
    grinder.start_artifact_import(dir).map_err(ApiError::bad_request)?;
    Ok(Json(grinder.import_progress().unwrap_or_default()))
}

pub async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(settings): Json<GrinderSettings>,
) -> Result<Json<GrinderSettings>, ApiError> {
    let grinder = grinder(&state)?;
    if settings.kinds.is_empty() {
        return Err(ApiError::bad_request("choose at least one gallery type"));
    }
    grinder.update_settings(settings.clone()).await?;
    Ok(Json(settings))
}

#[derive(Debug, Deserialize)]
pub struct SearchParams {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// `default` (best match) or `asc` (smallest number first).
    #[serde(default)]
    pub order: Option<String>,
}

fn default_limit() -> usize {
    25
}

#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub hits: Vec<Hit>,
    /// How many works said it, which is usually more than one page of them.
    pub total: usize,
    /// How far into that total a reader can actually go. Past it the phrase
    /// wants narrowing rather than paging.
    pub reachable: usize,
    pub counts: Counts,
    /// Whether the first screen's tags narrowed this, as they do browsing.
    pub narrowed: bool,
}

pub async fn search(
    State(state): State<Arc<AppState>>,
    Query(params): Query<SearchParams>,
) -> Result<Json<SearchResponse>, ApiError> {
    let store = dialogue(&state)?;
    if params.q.trim().is_empty() {
        return Err(ApiError::bad_request("give a phrase to look for"));
    }
    let order = match crate::api::parse_order(params.order.as_deref())? {
        tsuburu_hitomi::Order::BySort => tsuburu_dialogue::HitOrder::BestMatch,
        tsuburu_hitomi::Order::LowestIdFirst => tsuburu_dialogue::HitOrder::LowestIdFirst,
    };
    let limit = params.limit.clamp(1, MAX_RESULTS);
    let offset = params.offset;
    let (home, hidden) = (state.home().await, state.hidden().await);
    let narrowed = home.is_some();
    // The scan is CPU work over the whole store; keep it off the runtime.
    let scanning = Arc::clone(store);
    let query = params.q.clone();
    let found = tokio::task::spawn_blocking(move || {
        let among = tsuburu_dialogue::Among { within: home.as_deref(), hidden: Some(&hidden) };
        scanning.search_page(&query, offset, limit, among, order)
    })
    .await
    .map_err(|e| storage_error(&e))??;
    Ok(Json(SearchResponse {
        hits: found.hits,
        total: found.total,
        reachable: found.reachable,
        counts: store.counts()?,
        narrowed,
    }))
}

#[derive(Debug, Deserialize)]
pub struct EnqueueBody {
    /// Pasted ids or hitomi URLs, one per line or comma separated.
    pub text: String,
    #[serde(default = "default_priority")]
    pub priority: Priority,
    /// Re-recognise galleries that already have text.
    #[serde(default)]
    pub force: bool,
}

fn default_priority() -> Priority {
    Priority::Imported
}

#[derive(Debug, Serialize)]
pub struct EnqueueResponse {
    pub found: usize,
    pub added: usize,
}

pub async fn enqueue(
    State(state): State<Arc<AppState>>,
    Json(body): Json<EnqueueBody>,
) -> Result<Json<EnqueueResponse>, ApiError> {
    let grinder = grinder(&state)?;
    let ids = ids_from_text(&body.text);
    if ids.is_empty() {
        return Err(ApiError::bad_request("no gallery ids found in the text"));
    }
    let added = grinder.store().enqueue_with(&ids, body.priority, body.force)?;
    remove_withdrawn_exports(&state);
    Ok(Json(EnqueueResponse { found: ids.len(), added }))
}

#[derive(Debug, Deserialize)]
pub struct HuntBody {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// How many of the matching galleries to queue, most recent first.
    #[serde(default = "default_hunt_limit")]
    pub limit: usize,
    /// Re-recognise galleries that already have text.
    #[serde(default)]
    pub force: bool,
}

fn default_hunt_limit() -> usize {
    500
}

/// Narrows the corpus with the ordinary search and queues the result ahead
/// of the background sweep.
pub async fn hunt(
    State(state): State<Arc<AppState>>,
    Json(body): Json<HuntBody>,
) -> Result<Json<EnqueueResponse>, ApiError> {
    let filters = tsuburu_hitomi::Filters {
        language: crate::api::list_filter(body.language, "language")?,
        kind: crate::api::list_filter(body.kind, "kind")?,
    };
    let grinder = grinder(&state)?;
    let (_terms, query) = crate::api::asked_for(&body.q);
    if query.include.is_empty() && filters.is_empty() {
        return Err(ApiError::bad_request("narrow the hunt with a term or a filter"));
    }
    let limit = body.limit.clamp(1, MOST_TO_HUNT);
    let version = state.version().await?;
    let page = tsuburu_hitomi::search_page(
        state.fetcher.as_ref(),
        &state.cfg,
        &version,
        &tsuburu_hitomi::SearchRequest {
            query: &query,
            filters: &filters,
            sort: tsuburu_hitomi::Sort::Date,
            order: tsuburu_hitomi::Order::BySort,
            offset: 0,
            limit,
            // Not the reader's hidden tags: this is naming outright what to
            // read, and what was named is what is meant.
            hidden: &Default::default(),
            within: None,
        },
    )
    .await?;
    let added = grinder.store().enqueue_with(&page.ids, Priority::Hunt, body.force)?;
    remove_withdrawn_exports(&state);
    Ok(Json(EnqueueResponse { found: page.ids.len(), added }))
}

// --- exchange ---
//
// The expensive artefact is the text, not the images. Shards let one
// machine's work travel to another as a file; how the file travels is the
// user's business.

/// Starts removing the export files withdrawn by a mark just written (a
/// work read, chosen or queued), so the folder a computer's hand-over opens
/// does not show them, and returns without waiting.
///
/// The removal waits while an export or another removal holds the lock, so
/// a request that made the mark must not wait for it. While one is pending,
/// another ask only makes it sweep once more (see [`Removals`]). Nothing
/// waits on it to stay private: the withdrawn files are never offered from
/// the moment of the mark, since the list, a download and a hand-over judge
/// every file again under the lock and remove the withdrawn ones first. A
/// failure here is logged.
pub(crate) fn remove_withdrawn_exports(state: &AppState) {
    let (Some(store), Some(dir)) = (state.dialogue.clone(), state.shards_dir.clone()) else {
        return;
    };
    state.export_removals.request(move |held| remove_withdrawn_logged(held, &store, &dir));
}

/// Removes the export files withdrawn by now and waits for it, as the start
/// does before anything has asked for the folder.
pub(crate) async fn remove_withdrawn_exports_now(
    state: &AppState,
) -> Result<(), tokio::task::JoinError> {
    let (Some(store), Some(dir)) = (state.dialogue.clone(), state.shards_dir.clone()) else {
        return Ok(());
    };
    tokio::task::spawn_blocking(move || {
        remove_withdrawn_logged(&exported::exclusive(), &store, &dir);
    })
    .await
}

fn remove_withdrawn_logged(
    held: &exported::Exclusive,
    store: &DialogueStore,
    dir: &std::path::Path,
) {
    if let Err(err) = exported::remove_withdrawn(held, store, dir) {
        tracing::warn!(%err, "could not remove withdrawn export files");
    }
}

fn shards_dir(state: &AppState) -> Result<&PathBuf, ApiError> {
    state
        .shards_dir
        .as_ref()
        .ok_or_else(|| storage_error(&"no directory is configured for dialogue shards"))
}

#[derive(Debug, Deserialize)]
pub struct ExportBody {
    /// Leave out galleries indexed on request (history, hunts): they say
    /// what the user read.
    #[serde(default)]
    pub background_only: bool,
}

#[derive(Debug, Serialize)]
pub struct ShardFile {
    pub name: String,
    pub bytes: u64,
    pub galleries: usize,
}

#[derive(Debug, Serialize)]
pub struct ExportResponse {
    pub directory: String,
    pub files: Vec<ShardFile>,
    /// Files an earlier export wrote that held a work the reader has made
    /// theirs since and were removed for it, since the last export.
    pub removed: u64,
    /// Such files that could not be removed: they are not offered.
    pub withdrawn: usize,
}

/// Writes the shards and removes the ones earlier exports wrote, so a full
/// export made once is not handed over beside a later background-only one.
pub async fn export(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ExportBody>,
) -> Result<Json<ExportResponse>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    let dir = shards_dir(&state)?.clone();
    std::fs::create_dir_all(&dir).map_err(|e| storage_error(&e))?;

    let into = dir.clone();
    let files = tokio::task::spawn_blocking(move || -> Result<Vec<ShardFile>, ApiError> {
        // From the snapshot to the record, so "Delete all of it" cannot run
        // in between and have this write what it deleted back.
        let held = exported::exclusive();
        let shards = match store.export_shards(tsuburu_dialogue::SHARD_RANGE, body.background_only)
        {
            Ok(shards) => shards,
            // Refused, not failed: which works the reader read is not known,
            // so no earlier file may stay offered either, as after a failed
            // write.
            Err(err @ DialogueError::HistoryUnread) => {
                if let Err(left) = exported::remove_all(&held, &store, &into) {
                    tracing::warn!(%left, "a refused export left earlier exports in place");
                }
                return Err(err.into());
            }
            Err(err) => return Err(err.into()),
        };
        let share = exported::Share::of(body.background_only);
        write_export(&held, &store, &into, share, &shards, Shard::encode)
    })
    .await
    .map_err(|e| storage_error(&e))??;
    Ok(Json(ExportResponse {
        directory: dir.display().to_string(),
        files,
        removed: 0,
        withdrawn: 0,
    }))
}

/// Packs `shards` with `encode` and puts them in `dir` in place of what
/// earlier exports wrote.
///
/// A shard that cannot be packed stops the export before anything is written,
/// and the earlier exports are removed all the same: one of them may hold
/// works the reader has read since, and a failed background-only export must
/// not leave it offered.
fn write_export(
    held: &exported::Exclusive,
    store: &DialogueStore,
    dir: &std::path::Path,
    share: exported::Share,
    shards: &[Shard],
    encode: impl Fn(&Shard) -> Result<Vec<u8>, tsuburu_dialogue::ShardError>,
) -> Result<Vec<ShardFile>, ApiError> {
    let mut files = Vec::with_capacity(shards.len());
    let mut listed = Vec::with_capacity(shards.len());
    for shard in shards {
        let encoded = match encode(shard) {
            Ok(encoded) => encoded,
            Err(err) => {
                if let Err(left) = exported::remove_all(held, store, dir) {
                    tracing::warn!(%left, "an export that failed left earlier exports in place");
                }
                return Err(storage_error(&err));
            }
        };
        let name = shard.file_name(&encoded);
        listed.push(ShardFile {
            name: name.clone(),
            bytes: encoded.len() as u64,
            galleries: shard.entries.len(),
        });
        let galleries = shard.entries.iter().map(|entry| entry.gallery_id).collect();
        files.push(exported::NewFile { name, bytes: encoded, galleries });
    }
    exported::replace(held, store, dir, share, &files).map_err(|e| storage_error(&e))?;
    Ok(listed)
}

/// The shard files the last exports wrote that are still as written.
///
/// The export says what it just wrote, but a reader who restarts tsuburu
/// still has the files and had no way to see them: the list only existed in
/// the page that made it. Any other file in the folder, a shard copied in or
/// one an earlier version exported included, is not offered.
pub async fn stored_shards(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ExportResponse>, ApiError> {
    let dir = shards_dir(&state)?.clone();
    let directory = dir.display().to_string();
    let Some(store) = state.dialogue.as_ref().map(Arc::clone) else {
        return Ok(Json(ExportResponse { directory, files: Vec::new(), removed: 0, withdrawn: 0 }));
    };
    let offered = tokio::task::spawn_blocking(move || {
        exported::offered(&exported::exclusive(), &store, &dir)
    })
    .await
    .map_err(|e| storage_error(&e))??;
    // How many works are in one is in the file, and decoding every shard to
    // draw a list is a second of waiting for a number beside a name.
    let files = offered
        .files
        .into_iter()
        .map(|(name, bytes)| ShardFile { name, bytes, galleries: 0 })
        .collect();
    Ok(Json(ExportResponse {
        directory,
        files,
        removed: offered.removed,
        withdrawn: offered.withdrawn,
    }))
}

#[derive(Debug, Serialize)]
pub struct OldShards {
    /// Plain files named like shards that no export of this program
    /// recorded, as they were when counted.
    pub files: Vec<exported::OldFile>,
}

/// The shard-named files in the folder that tsuburu did not record writing.
pub async fn old_shards(State(state): State<Arc<AppState>>) -> Result<Json<OldShards>, ApiError> {
    let dir = shards_dir(&state)?.clone();
    let store = Arc::clone(dialogue(&state)?);
    let files = tokio::task::spawn_blocking(move || exported::unrecorded(&store, &dir))
        .await
        .map_err(|e| storage_error(&e))??;
    Ok(Json(OldShards { files }))
}

#[derive(Debug, Deserialize)]
pub struct RemoveOldShardsBody {
    /// The files the reader was shown when they confirmed, as they were
    /// then; nothing else is removed, a file that turned up or changed since
    /// included.
    pub files: Vec<exported::OldFile>,
}

/// Removes the old shard files the reader confirmed, of those that still
/// qualify.
pub async fn remove_old_shards(
    State(state): State<Arc<AppState>>,
    Json(body): Json<RemoveOldShardsBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let dir = shards_dir(&state)?.clone();
    let store = Arc::clone(dialogue(&state)?);
    let removed = tokio::task::spawn_blocking(move || {
        let held = exported::exclusive();
        exported::remove_unrecorded(&held, &store, &dir, &body.files)
    })
    .await
    .map_err(|e| storage_error(&e))?
    .map_err(|e| storage_error(&e))?;
    Ok(Json(serde_json::json!({ "removed": removed })))
}

#[derive(Debug, Deserialize)]
pub struct HandOverBody {
    /// Which of the exported shards to hand over. Several at once because an
    /// export makes several, and sending them one at a time is the same
    /// share sheet eleven times.
    pub names: Vec<String>,
}

/// Hands exported shards to the platform: a share sheet on a phone, the file
/// manager on a computer.
///
/// Beside the download link rather than instead of it. The link is right in a
/// browser - including a browser on another machine, which is the whole point
/// of serving on a port - and does nothing at all in the webview a phone
/// shows, where this is the only thing that works.
pub async fn hand_over_shards(
    State(state): State<Arc<AppState>>,
    Json(body): Json<HandOverBody>,
) -> Result<Json<crate::handoff::HandoffState>, ApiError> {
    if body.names.is_empty() {
        return Err(ApiError::bad_request("no shard was named"));
    }
    for name in &body.names {
        if !exported::is_shard_name(name) {
            return Err(ApiError::bad_request("not a shard file name"));
        }
    }
    let dir = shards_dir(&state)?.clone();
    let store = Arc::clone(dialogue(&state)?);
    let names = body.names;
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        // Held until the platform has been asked, so no export or delete
        // replaces or removes a file between its check and the hand-over.
        let held = exported::exclusive();
        let mut paths = Vec::with_capacity(names.len());
        for name in &names {
            if exported::read_offered(&held, &store, &dir, name)?.is_none() {
                return Err(ApiError::bad_request("not a shard tsuburu exported"));
            }
            paths.push(dir.join(name));
        }
        crate::handoff::hand_over(&paths)
    })
    .await
    .map_err(|e| storage_error(&e))??;
    Ok(Json(crate::handoff::HandoffState { handoff: tsuburu_host::handoff() }))
}

pub async fn download_shard(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    if !exported::is_shard_name(&name) {
        return Err(ApiError::bad_request("not a shard file name"));
    }
    let dir = shards_dir(&state)?.clone();
    let store = Arc::clone(dialogue(&state)?);
    let wanted = name.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        exported::read_offered(&exported::exclusive(), &store, &dir, &wanted)
    })
    .await
    .map_err(|e| storage_error(&e))??
    .ok_or_else(|| ApiError::bad_request("no such shard"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
pub struct ImportParams {
    /// The file's original name, so its hash can be checked.
    pub name: String,
}

pub async fn import(
    State(state): State<Arc<AppState>>,
    Query(params): Query<ImportParams>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Result<Json<ImportSummary>, ApiError> {
    // A body with no declared type is a request a browser sends without
    // asking permission first, which would let another site write pages of
    // its own choosing into the corpus. Saying what it is makes it one this
    // server is asked about before it arrives.
    let kind = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !kind.starts_with("application/octet-stream") {
        return Err(ApiError::bad_request("a shard is application/octet-stream"));
    }
    let store = Arc::clone(dialogue(&state)?);
    if !exported::is_shard_name(&params.name) {
        return Err(ApiError::bad_request("not a shard file name"));
    }
    let shard = Shard::decode_named(&params.name, &body)
        .map_err(|e| ApiError::bad_request(format!("could not read the shard: {e}")))?;
    let summary = tokio::task::spawn_blocking(move || store.import_shard(shard))
        .await
        .map_err(|e| storage_error(&e))??;
    Ok(Json(summary))
}

/// A failure of the dialogue index or what it keeps beside it (shards,
/// vectors, its saved settings). Named apart from the main store, whose
/// sentence says favorites, history and downloads are off.
/// What "Delete all of it" answers when the lines are gone but exported
/// files could not be removed, so the reader is not told the lines are kept.
fn files_left(err: &exported::ExportedError) -> ApiError {
    match err {
        exported::ExportedError::Remove { count, first } => ApiError {
            error: ErrorKind::Storage,
            message: format!(
                "what was read is deleted, but {count} exported shard files could not be removed and are still there: {first}"
            ),
            code: Some("exports_left"),
        },
        other => storage_error(other),
    }
}

fn storage_error(err: &dyn std::fmt::Display) -> ApiError {
    ApiError { error: ErrorKind::Storage, message: err.to_string(), code: Some("index_storage") }
}

// --- what a phrase search hands back ---

#[derive(Debug, Serialize)]
pub struct SimilarHit {
    pub gallery_id: i32,
    pub page: u16,
    pub score: f32,
    pub snippet: Vec<String>,
}

// --- phrase search, through a model the user supplies ---

/// Where phrases get turned into vectors. Stored so it survives a restart.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EmbedderSettings {
    pub url: String,
    pub model: String,
}

/// The server a reader saved, if they saved one.
///
/// A setting that cannot be read is reported as such: taking it for none would
/// tell the reader to save a server they already saved.
fn stored_embedder(store: &DialogueStore) -> Result<Option<EmbedderSettings>, ApiError> {
    let Some(json) = store.embedder()? else { return Ok(None) };
    serde_json::from_str(&json).map(Some).map_err(|err| {
        storage_error(&format!("the saved embedding server could not be read: {err}"))
    })
}

/// Where to turn a phrase into a vector, and whose server that is.
#[derive(Debug, Clone)]
struct ResolvedEmbedder {
    settings: EmbedderSettings,
    whose: Embedder,
}

/// Where to turn a phrase into a vector, or why there is nowhere.
///
/// Whose server it is comes with the address: the model can stop while the
/// index loads, and asking the model again afterwards would then take its
/// address for one the reader saved.
///
/// The model this program runs answers on a port it picks at the time, so it
/// is asked for its address rather than assumed. While it is coming up there
/// is no address to have - and falling back to whatever was saved before the
/// switch existed meant blaming the network for a port nobody chose. Once the
/// switch is on, the model is the answer or the reason there isn't one. With
/// it off, only a server the reader saved is asked; none is assumed.
///
/// While meaning search is hidden nothing is asked, as with the sweep: a pack
/// saved before it was hidden has no switch left to see or clear it.
fn embedder_settings(
    state: &AppState,
    store: &DialogueStore,
) -> Result<ResolvedEmbedder, ApiError> {
    if !state.model.meaning_search_offered() {
        return Err(ApiError {
            error: ErrorKind::Unsupported,
            message: "meaning search is not offered in this version".into(),
            code: Some("no_embedder"),
        });
    }
    let stored = stored_embedder(store)?;
    if let Some(url) = state.model.url() {
        let model = stored.map_or_else(|| INDEX_MODEL.to_string(), |saved| saved.model);
        return Ok(ResolvedEmbedder {
            settings: EmbedderSettings { url, model },
            whose: Embedder::RunningModel,
        });
    }
    if state.model.wanted() {
        return Err(match state.model.progress() {
            Progress::Fetching { .. } => ApiError {
                error: ErrorKind::Unsupported,
                message: "the model is still downloading; this works once it is here".into(),
                code: Some("model_busy"),
            },
            Progress::Failed { error } => ApiError {
                error: ErrorKind::Network,
                message: format!("the model did not start: {error}"),
                code: Some("embedder_unreachable"),
            },
            _ => ApiError {
                error: ErrorKind::Unsupported,
                message: "the model is still starting up; try again in a moment".into(),
                code: Some("model_busy"),
            },
        });
    }
    let saved = stored.ok_or_else(|| ApiError {
        error: ErrorKind::Unsupported,
        message: "there is no model to match meanings with: switch the model on or save an \
                  embedding server"
            .into(),
        code: Some("no_embedder"),
    })?;
    Ok(ResolvedEmbedder { settings: saved, whose: Embedder::Saved })
}

pub async fn get_embedder(
    State(state): State<Arc<AppState>>,
) -> Result<Json<EmbedderSettings>, ApiError> {
    // Nothing saved reads as an empty address for the form to fill in.
    let saved = stored_embedder(dialogue(&state)?)?
        .unwrap_or_else(|| EmbedderSettings { url: String::new(), model: INDEX_MODEL.into() });
    Ok(Json(saved))
}

pub async fn set_embedder(
    State(state): State<Arc<AppState>>,
    Json(settings): Json<EmbedderSettings>,
) -> Result<Json<EmbedderSettings>, ApiError> {
    let store = dialogue(&state)?;
    if settings.url.trim().is_empty() {
        return Err(
            ApiError::bad_request("give the embedding server's URL").coded("no_embedder_url")
        );
    }
    if !tsuburu_fetch::is_sendable_url(&settings.url) {
        return Err(unusable_embedder_url(&settings.url));
    }
    let json = serde_json::to_string(&settings).map_err(|e| storage_error(&e))?;
    store.set_embedder(&json)?;
    Ok(Json(settings))
}

/// Asks the user's embedding server for a vector.
async fn embed(
    state: &AppState,
    embedder: &ResolvedEmbedder,
    text: &str,
    dims: usize,
) -> Result<Vec<f32>, ApiError> {
    let config = tsuburu_embed::embedder::EmbedderConfig {
        url: embedder.settings.url.clone(),
        model: embedder.settings.model.clone(),
        dims,
    };
    // An address saved before addresses were checked would fail before
    // anything is sent, which the fetcher reports as no answer.
    if !tsuburu_fetch::is_sendable_url(&config.url) {
        return Err(unusable_embedder_url(&config.url));
    }
    let body = tsuburu_embed::embedder::request_body(&config, text);
    let key = state.model.key_for(&config.url);
    let reply = state
        .fetcher
        .post_json(&config.url, &body, key.as_deref())
        .await
        .map_err(|err| embedder_failure(embedder.whose, &config.url, &Failure::Fetch(&err)))?;
    tsuburu_embed::embedder::parse_embedding(&reply, dims).map_err(|err| {
        embedder_failure(embedder.whose, &config.url, &Failure::NoVector(&err.to_string()))
    })
}

fn unusable_embedder_url(url: &str) -> ApiError {
    ApiError::bad_request(format!(
        "{url:?} is not an address the embedding server can be reached at; give one that \
         starts with http:// or https://"
    ))
    .coded("bad_embedder_url")
}

/// How asking an embedding server for a vector went wrong.
#[derive(Debug, Clone, Copy)]
enum Failure<'a> {
    /// The request itself: no answer, a refusal, or a redirect not followed.
    Fetch(&'a FetchError),
    /// An answer that holds no vector of the expected size.
    NoVector(&'a str),
}

impl Failure<'_> {
    /// True when nothing usable came back from the server at all.
    ///
    /// That includes a reply cut off partway through its body and a TLS
    /// failure such as a certificate the client refuses: both come back as
    /// [`FetchError::Network`], and neither leaves an answer to name the
    /// server by, so "check that it is running" is still the useful advice.
    fn is_silence(self) -> bool {
        matches!(self, Self::Fetch(FetchError::Network(_)))
    }
}

impl fmt::Display for Failure<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fetch(err) => write!(f, "{err}"),
            Self::NoVector(why) => f.write_str(why),
        }
    }
}

/// Whose embedding server a phrase is sent to.
#[derive(Debug, Clone, Copy)]
enum Embedder {
    /// The model this program fetched and runs.
    RunningModel,
    /// A server the reader saved and runs themselves.
    Saved,
}

/// Why `url` gave no vector, told apart by whose server it is: the model
/// this program runs is fixed by turning it off and on, a saved server only
/// by whoever runs it. A saved server that answered, with a refusal, a
/// redirect or something that is not a vector, is running, so it is not
/// called silent.
fn embedder_failure(whose: Embedder, url: &str, failure: &Failure<'_>) -> ApiError {
    let (message, code) = match whose {
        Embedder::RunningModel => (
            format!(
                "could not get a vector from the model at {url} ({failure}). Turn \"say it in \
                 your own words\" off and back on in settings."
            ),
            "embedder_unreachable",
        ),
        Embedder::Saved if failure.is_silence() => (
            format!(
                "could not reach the saved embedding server at {url} ({failure}). Check that it \
                 is running, or save another one."
            ),
            "saved_embedder_unreachable",
        ),
        Embedder::Saved => (
            format!(
                "the saved embedding server at {url} answered but gave no vector ({failure}). \
                 Check its URL and model name."
            ),
            "saved_embedder_refused",
        ),
    };
    ApiError { error: ErrorKind::Network, message, code: Some(code) }
}

fn similarity_dir(store: &DialogueStore) -> Result<PathBuf, ApiError> {
    store.artifact_dir()?.ok_or_else(|| ApiError {
        error: ErrorKind::Unsupported,
        message: "no embeddings are available; import artifact's llm-search-index first".into(),
        code: Some("no_embeddings"),
    })
}

/// The imported corpus, if there is one. Searching by a phrase does not need
/// it: the vectors for what this machine has read are searched the same way,
/// and somebody who has never imported anything still has those.
fn imported_index(store: &DialogueStore) -> Option<PathBuf> {
    store.artifact_dir().ok().flatten()
}

/// What the published corpus is doing, if anything.
#[derive(Serialize)]
pub struct CorpusState {
    /// False where the build does not know where it was published from, and
    /// so has nowhere to fetch from.
    pub available: bool,
    /// How many of the published shards are already in. A program started
    /// again is idle whether it has the corpus or not, and this is what
    /// tells "never fetched" from "fetched, and nothing running now".
    pub taken: usize,
    #[serde(flatten)]
    pub progress: crate::corpus::Progress,
}

fn shards_taken(state: &AppState) -> usize {
    state.dialogue.as_ref().and_then(|d| d.taken_shards().ok()).map_or(0, |taken| taken.len())
}

pub async fn corpus_state(State(state): State<Arc<AppState>>) -> Json<CorpusState> {
    // Nowhere to put it is as good a reason not to offer it as nowhere to
    // fetch it from. Offering on either count is what had a phone being asked
    // to download half a gigabyte it would then refuse.
    let available = state.corpus.publishable() && state.dialogue.is_some();
    Json(CorpusState { available, taken: shards_taken(&state), progress: state.corpus.progress() })
}

/// Fetches the published corpus, in the background.
pub async fn fetch_corpus(
    State(state): State<Arc<AppState>>,
) -> Result<Json<CorpusState>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    if !state.corpus.publishable() {
        return Err(ApiError {
            error: ErrorKind::Unsupported,
            message: "this build does not say where it was published from".into(),
            code: Some("unpublished"),
        });
    }
    state.corpus.fetch(store, Arc::clone(&state.fetcher));
    Ok(Json(CorpusState {
        available: true,
        taken: shards_taken(&state),
        progress: state.corpus.progress(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct PhraseParams {
    pub q: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

/// Scenes that mean something like the phrase given.
/// How much text a page needs before it is worth offering as an answer.
///
/// Vectors for one or two words land near everything, so without this the
/// nearest passages to any phrase are the pages that say almost nothing.
const LEAST_TEXT: usize = 12;

pub async fn phrase(
    State(state): State<Arc<AppState>>,
    Query(params): Query<PhraseParams>,
) -> Result<Json<Vec<SimilarHit>>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    if params.q.trim().is_empty() {
        return Err(ApiError::bad_request("give a phrase to look for"));
    }
    let dir = imported_index(&store);
    let embedder = embedder_settings(&state, &store)?;
    let limit = params.limit.clamp(1, MAX_RESULTS);

    // Nothing to search at all is worth saying plainly: a reader who has just
    // switched the model on and read nothing yet is not looking at a fault.
    //
    // But one whose pages cannot be recognised at all is, and that reader has
    // been opening works and watching nothing happen. The sweep already knows
    // why; it is said here, where the emptiness is noticed.
    if dir.is_none() && store.vector_count().unwrap_or(0) == 0 {
        let blocked = match state.grinder.as_ref() {
            Some(grinder) => grinder.status().await.last_error,
            None => None,
        };
        return Err(ApiError {
            error: ErrorKind::Unsupported,
            message: match blocked {
                Some(why) => format!("nothing has been read yet, because: {why}"),
                None => "nothing has been read with the model on yet. Open a work and read \
                         it - its pages are recognised as you go, and this searches what \
                         they said."
                    .into(),
            },
            code: Some("nothing_embedded"),
        });
    }

    let dims = match &dir {
        Some(dir) => {
            let state = Arc::clone(&state);
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || state.similarity.get(&dir).map(|s| s.dims()))
                .await
                .map_err(|e| storage_error(&e))?
                .map_err(|message| storage_error(&message))?
        }
        // What the model is asked for, which is what the stored vectors are.
        None => tsuburu_embed::embedder::INDEX_DIMS,
    };
    let query = embed(&state, &embedder, &params.q, dims).await?;
    let (home, hidden) = (state.home().await, state.hidden().await);

    let hits = tokio::task::spawn_blocking(move || -> Result<Vec<SimilarHit>, String> {
        let store = store.as_ref();
        let passage = |work: i32, page: u16| -> Option<Vec<u8>> {
            let pages = store.text(work).ok().flatten()?;
            let text = pages.into_iter().find(|p| p.page == page)?.lines.concat();
            Some(tsuburu_dialogue::jamo::codes(&text))
        };
        // Ask for more than will be shown: most of what comes back nearest a
        // phrase is a page whose whole text is "오빠" or "부글부글", and a
        // vector that short sits near everything. They are dropped below, and
        // dropping them from a list of exactly `limit` would leave gaps.
        let wide = (limit * 6).min(MAX_RESULTS * 6);
        let from_index = match &dir {
            Some(dir) => state.similarity.get(dir)?.near_vector(&query, wide, &passage),
            None => Vec::new(),
        };
        let from_here = crate::similar::near_local(store, &query, wide, None);
        Ok(crate::similar::merge(from_index, from_here, wide)
            .into_iter()
            .map(|m| SimilarHit {
                gallery_id: m.gallery_id,
                page: m.page,
                score: m.score,
                snippet: store
                    .text(m.gallery_id)
                    .ok()
                    .flatten()
                    .and_then(|pages| {
                        pages
                            .into_iter()
                            .find(|p| p.page == m.page)
                            .map(|p| p.lines.into_iter().take(3).collect::<Vec<_>>())
                    })
                    .unwrap_or_default(),
            })
            .filter(|hit| {
                hit.snippet.iter().map(|line| line.chars().count()).sum::<usize>() >= LEAST_TEXT
            })
            .filter(|hit| {
                tsuburu_dialogue::Among { within: home.as_deref(), hidden: Some(&hidden) }
                    .admits(hit.gallery_id)
            })
            .take(limit)
            .collect())
    })
    .await
    .map_err(|e| storage_error(&e))?
    .map_err(|message| storage_error(&message))?;

    Ok(Json(hits))
}

#[derive(Debug, Serialize)]
pub struct PackCheck {
    pub ok: bool,
    /// How close the server's vector for a known passage is to the stored one.
    pub cosine: f32,
    pub sample_gallery: i32,
    pub sample_page: u16,
    pub note: String,
}

/// Checks the user's model really is the one that built the index.
///
/// A passage already in the corpus is sent to the server and the answer
/// compared with the vector stored for it. Anything near 1 means the pack is
/// right; a low number means a different model, or a different way of
/// prompting it, and phrase search would return nonsense that looks fine.
#[derive(Debug, Deserialize)]
pub struct StoredParams {
    /// Only what reading produced. That is the part the reader did not ask
    /// for explicitly, so it is the part worth offering to delete.
    #[serde(default = "yes")]
    pub reading_only: bool,
    #[serde(default = "default_stored_limit")]
    pub limit: usize,
}

fn yes() -> bool {
    true
}

fn default_stored_limit() -> usize {
    50
}

#[derive(Debug, Serialize)]
pub struct StoredResponse {
    pub items: Vec<tsuburu_dialogue::Stored>,
    /// Everything matching, not just the page returned.
    pub total: usize,
    pub bytes: u64,
    /// Passages that also have an embedding, so meaning search reaches them.
    pub vectors: u64,
    /// Works the reader opened that are kept out of every share and not
    /// listed, so "Delete all of it" is offered for them too.
    #[serde(flatten)]
    pub kept_out: tsuburu_dialogue::KeptOut,
}

/// What this machine is keeping, newest first.
pub async fn stored(
    State(state): State<Arc<AppState>>,
    Query(params): Query<StoredParams>,
) -> Result<Json<StoredResponse>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    let limit = params.limit.clamp(1, 500);
    let ((all, kept_out), vectors) = tokio::task::spawn_blocking(move || {
        Ok::<_, DialogueError>((
            store.stored_and_kept_out(params.reading_only, usize::MAX)?,
            store.vector_count()?,
        ))
    })
    .await
    .map_err(|e| storage_error(&e))??;

    let total = all.len();
    let bytes = all.iter().map(|s| s.bytes).sum();
    Ok(Json(StoredResponse {
        items: all.into_iter().take(limit).collect(),
        total,
        bytes,
        vectors,
        kept_out,
    }))
}

/// Forgets one gallery's text, and first withdraws every earlier export
/// file that may hold it, for good: once the record is gone nothing says the
/// work was the reader's, and the sweep may store it again. Those files are
/// then removed.
pub async fn forget(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    let dir = state.shards_dir.clone();
    let removed = tokio::task::spawn_blocking(move || -> Result<bool, DialogueError> {
        // Held across all three, so no export records a file holding the
        // work in between.
        let held = exported::exclusive();
        // Before the delete: a withdrawal that fails leaves the work in
        // place, and deleting it again retries both.
        exported::withdraw_holding(&held, &store, id)?;
        let removed = store.forget(id)?;
        if let Some(dir) = dir {
            // The files are withdrawn by now, so a removal that fails only
            // leaves them unoffered until the next list tries again.
            if let Err(err) = exported::remove_withdrawn(&held, &store, &dir) {
                tracing::warn!(id, %err, "could not remove the export files a deleted work was in");
            }
        }
        Ok(removed)
    })
    .await
    .map_err(|e| storage_error(&e))??;
    Ok(Json(serde_json::json!({ "removed": removed })))
}

/// Forgets everything reading produced, and removes every shard file an
/// export recorded writing, since any of them may hold it.
pub async fn forget_read(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    let dir = state.shards_dir.clone();
    let removed = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        // Held throughout, so an export cannot take its snapshot before the
        // works are forgotten and write its files after they are removed.
        let held = exported::exclusive();
        // Before the delete, as for a single work: a record that cannot be
        // written leaves everything in place.
        exported::withdraw_all(&held, &store)?;
        let removed = store.forget_read()?;
        let removal = dir.map(|dir| exported::remove_all(&held, &store, &dir)).transpose();
        let set_aside = exported::forget_set_aside(&held, &store);
        // Files left are named before a failed settings write: the answer
        // that they are still there also says the lines are deleted.
        removal.map_err(|err| files_left(&err))?;
        set_aside?;
        Ok(removed)
    })
    .await
    .map_err(|e| storage_error(&e))??;
    Ok(Json(serde_json::json!({ "removed": removed })))
}

/// What the interface needs to draw one switch: what it is doing, whether the
/// weights are already here, and whether anybody publishes a model server for
/// this computer at all.
#[derive(Debug, Serialize)]
pub struct ModelState {
    #[serde(flatten)]
    pub progress: tsuburu_embed::runner::Progress,
    pub kept: bool,
    pub bytes: u64,
    /// Whether there is a model server published for this computer and a
    /// data directory to keep it in. False on a phone, where the switch was
    /// offered and then failed on being used.
    pub supported: bool,
}

fn model_state(state: &AppState) -> ModelState {
    ModelState {
        progress: state.model.progress(),
        kept: state.model.kept(),
        bytes: state.model.bytes_kept(),
        supported: state.model.available(),
    }
}

pub async fn get_model(State(state): State<Arc<AppState>>) -> Json<ModelState> {
    Json(model_state(&state))
}

pub async fn enable_model(State(state): State<Arc<AppState>>) -> Json<ModelState> {
    state.model.enable();
    Json(model_state(&state))
}

pub async fn disable_model(State(state): State<Arc<AppState>>) -> Json<ModelState> {
    state.model.disable();
    Json(model_state(&state))
}

pub async fn check_pack(State(state): State<Arc<AppState>>) -> Result<Json<PackCheck>, ApiError> {
    let store = Arc::clone(dialogue(&state)?);
    let dir = similarity_dir(&store)?;
    let embedder = embedder_settings(&state, &store)?;

    // Any indexed gallery will do; take the first one the corpus has.
    let sample = store.done_ids()?.into_iter().min().ok_or_else(|| {
        ApiError::bad_request("the corpus is empty, so there is nothing to check")
            .coded("corpus_empty")
    })?;
    let pages = store
        .text(sample)?
        .ok_or_else(|| ApiError::bad_request("that gallery has no stored text"))?;
    let page = pages.first().cloned().ok_or_else(|| ApiError::bad_request("no pages"))?;
    let text = page.lines.join("\n");

    let (dims, stored) = {
        let state = Arc::clone(&state);
        let dir = dir.clone();
        let page_no = page.page;
        tokio::task::spawn_blocking(move || {
            state.similarity.get(&dir).map(|s| (s.dims(), s.stored_vector(sample, page_no)))
        })
        .await
        .map_err(|e| storage_error(&e))?
        .map_err(|message| storage_error(&message))?
    };
    let stored = stored.ok_or_else(|| ApiError::bad_request("that passage is not in the index"))?;

    let fresh = embed(&state, &embedder, &text, dims).await?;
    let cosine = tsuburu_embed::embedder::cosine(&fresh, &stored);
    let ok = cosine > 0.9;
    Ok(Json(PackCheck {
        ok,
        cosine,
        sample_gallery: sample,
        sample_page: page.page,
        note: if ok {
            "the server's vectors line up with the index".into()
        } else {
            "the vectors do not line up: this is a different model, or it needs a different \
             prompt. Phrase search would return plausible-looking nonsense."
                .into()
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        DialogueStore, EmbedderSettings, ExportBody, HandOverBody, download_shard, embed,
        embedder_settings, export, exported, forget, forget_read, hand_over_shards, write_export,
    };
    use crate::state::AppState;
    use axum::Json;
    use axum::extract::{Path, State};
    use std::sync::Arc;
    use tsuburu_embed::runner::Runner;
    use tsuburu_fetch::{FetchConfig, HttpFetcher};
    use tsuburu_hitomi::Config;

    /// A saved embedding server as the dialogue index's `meta` table holds it.
    const SAVED: &str = r#"{"url":"http://127.0.0.1:8080","model":"Qwen3-Embedding-4B"}"#;

    fn saved() -> EmbedderSettings {
        EmbedderSettings { url: "http://127.0.0.1:8080".into(), model: "Qwen3-Embedding-4B".into() }
    }

    /// A machine holding one work the reader read, exporting into a
    /// folder of its own.
    fn exchanging(dir: &tempfile::TempDir) -> (Arc<AppState>, Arc<DialogueStore>) {
        let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
        read(&store, 777_000_201);
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let state = AppState::new(fetcher, Config::default())
            .with_dialogue(Arc::clone(&store))
            .with_shards_dir(dir.path().join("shards"));
        (Arc::new(state), store)
    }

    /// A work the reader read, as reading files it.
    fn read(store: &DialogueStore, id: i32) {
        let page = tsuburu_dialogue::PageText { page: 0, lines: vec![format!("{id}")] };
        assert_eq!(store.merge_pages(id, &[page], true).unwrap(), 1);
    }

    /// Long enough for a request that does not wait for the lock to finish.
    const UNLOCKED_REQUEST: std::time::Duration = std::time::Duration::from_millis(300);

    #[tokio::test]
    async fn delete_all_forgets_nothing_while_an_export_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = exchanging(&dir);
        let held = exported::exclusive();

        let deleting = tokio::spawn(forget_read(State(Arc::clone(&state))));
        tokio::time::sleep(UNLOCKED_REQUEST).await;

        assert!(store.text(777_000_201).unwrap().is_some(), "forgot while an export ran");
        drop(held);
        let Json(answer) = deleting.await.unwrap().unwrap();
        assert_eq!(answer["removed"], 1);
        assert!(store.text(777_000_201).unwrap().is_none());
    }

    /// A single delete withdraws the files holding the work before it
    /// forgets it, both under the export lock, so no export records a file
    /// holding the work in between.
    #[tokio::test]
    async fn a_single_delete_forgets_nothing_while_an_export_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = exchanging(&dir);
        let held = exported::exclusive();

        let deleting = tokio::spawn(forget(State(Arc::clone(&state)), Path(777_000_201)));
        tokio::time::sleep(UNLOCKED_REQUEST).await;

        assert!(store.text(777_000_201).unwrap().is_some(), "forgot while an export ran");
        drop(held);
        let Json(answer) = deleting.await.unwrap().unwrap();
        assert_eq!(answer["removed"], true);
        assert!(store.text(777_000_201).unwrap().is_none());
    }

    /// The hand-over checks a file under the export lock, so no export or
    /// delete replaces it between the check and the platform being asked.
    /// A name no export recorded is refused, which keeps the platform out
    /// of the test, but only once the lock is free.
    #[tokio::test]
    async fn a_hand_over_checks_its_files_only_once_it_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (state, _store) = exchanging(&dir);
        let held = exported::exclusive();

        let handing = tokio::spawn(hand_over_shards(
            State(Arc::clone(&state)),
            Json(HandOverBody { names: vec!["dialogue-1-2-0123456789abcdef.tsd".into()] }),
        ));
        tokio::time::sleep(UNLOCKED_REQUEST).await;

        assert!(!handing.is_finished(), "checked while an export held the lock");
        drop(held);
        let refused = handing.await.unwrap().unwrap_err();
        assert_eq!(refused.message, "not a shard tsuburu exported");
    }

    /// The reader's page keeps its place while an export holds the lock: the
    /// history request writes the mark and the entry and returns, and the
    /// export file the mark withdrew is never offered meanwhile and is
    /// removed once the lock is free, without anything asking for the list.
    #[tokio::test]
    async fn a_history_request_returns_while_an_export_holds_the_lock() {
        const OPENED: i32 = 777_000_203;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
        store.enqueue(&[OPENED], tsuburu_dialogue::Priority::Background).unwrap();
        let page = tsuburu_dialogue::PageText { page: 0, lines: vec!["swept".into()] };
        assert_eq!(store.complete(OPENED, &[page]).unwrap(), tsuburu_dialogue::Recorded::Stored);
        let library = tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap();
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let shards = dir.path().join("shards");
        let state = Arc::new(
            AppState::full(fetcher, Config::default(), Some(library), None)
                .with_dialogue(Arc::clone(&store))
                .with_shards_dir(shards.clone()),
        );
        let Json(written) =
            export(State(Arc::clone(&state)), Json(ExportBody { background_only: true }))
                .await
                .unwrap();
        assert_eq!(written.files.len(), 1);
        let held = exported::exclusive();

        let body: crate::library::ProgressBody = serde_json::from_value(serde_json::json!({
            "page": 3, "title": "Test Gallery", "pages": 4,
        }))
        .unwrap();
        let answered = tokio::time::timeout(
            UNLOCKED_REQUEST * 10,
            crate::library::record_progress(State(Arc::clone(&state)), Path(OPENED), Json(body)),
        )
        .await
        .expect("the history request waited for the export lock")
        .unwrap();

        assert_eq!(answered.0.last_page, 3);
        let history = crate::library::store(&state).unwrap().history().unwrap();
        assert_eq!(history.iter().map(|entry| entry.summary.id).collect::<Vec<_>>(), [OPENED]);
        assert!(!store.shares_all(&[OPENED], true).unwrap(), "the file would still be offered");
        assert_eq!(std::fs::read_dir(&shards).unwrap().count(), 1, "removed under the lock");
        drop(held);
        // The file goes before the count is written, so both are waited for.
        let removed_and_counted = || {
            std::fs::read_dir(&shards).unwrap().count() == 0
                && store.setting("exported_shards_removed").unwrap().as_deref() == Some("1")
        };
        let deadline = std::time::Instant::now() + UNLOCKED_REQUEST * 30;
        while !removed_and_counted() {
            assert!(std::time::Instant::now() < deadline, "not removed once the lock was free");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// Queueing a work the sweep brought in returns while an export holds
    /// the lock, like the history request: the file holding it is not
    /// offered meanwhile and is removed once the lock is free.
    #[tokio::test]
    async fn queueing_a_work_returns_while_an_export_holds_the_lock() {
        const QUEUED: i32 = 777_000_204;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
        store.enqueue(&[QUEUED], tsuburu_dialogue::Priority::Background).unwrap();
        let page = tsuburu_dialogue::PageText { page: 0, lines: vec!["swept".into()] };
        assert_eq!(store.complete(QUEUED, &[page]).unwrap(), tsuburu_dialogue::Recorded::Stored);
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let grinder = Arc::new(crate::grinder::Grinder::new(
            Arc::clone(&fetcher),
            Config::default(),
            Arc::clone(&store),
            Arc::new(tsuburu_ocr::MockOcr::saying(&[])),
        ));
        let shards = dir.path().join("shards");
        let state = Arc::new(
            AppState::full(fetcher, Config::default(), None, Some(grinder))
                .with_shards_dir(shards.clone()),
        );
        let Json(written) =
            export(State(Arc::clone(&state)), Json(ExportBody { background_only: true }))
                .await
                .unwrap();
        assert_eq!(written.files.len(), 1);
        let held = exported::exclusive();

        let body = super::EnqueueBody {
            text: QUEUED.to_string(),
            priority: tsuburu_dialogue::Priority::Imported,
            force: false,
        };
        let answered = tokio::time::timeout(
            UNLOCKED_REQUEST * 10,
            super::enqueue(State(Arc::clone(&state)), Json(body)),
        )
        .await
        .expect("queueing waited for the export lock")
        .unwrap();

        assert_eq!(answered.0.found, 1);
        assert!(!store.shares_all(&[QUEUED], true).unwrap(), "the file would still be offered");
        assert_eq!(std::fs::read_dir(&shards).unwrap().count(), 1, "removed under the lock");
        drop(held);
        let deadline = std::time::Instant::now() + UNLOCKED_REQUEST * 30;
        while std::fs::read_dir(&shards).unwrap().count() != 0 {
            assert!(std::time::Instant::now() < deadline, "not removed once the lock was free");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// Deleting everything forgets the lines first, so a file that then
    /// cannot be removed must not be reported as the lines being kept.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_delete_that_leaves_exported_files_says_so_and_not_that_the_lines_are_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = exchanging(&dir);
        let Json(written) =
            export(State(Arc::clone(&state)), Json(ExportBody { background_only: false }))
                .await
                .unwrap();
        assert_eq!(written.files.len(), 1);
        let shards = dir.path().join("shards");
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::File::create(shards.join("probe")).is_ok() {
            // Running as root, which writes anywhere: nothing to test here.
            std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let failed = forget_read(State(Arc::clone(&state))).await;

        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = failed.unwrap_err();
        assert_eq!(err.code, Some("exports_left"), "{}", err.message);
        assert!(err.message.contains("1 exported shard files"), "{}", err.message);
        assert!(store.text(777_000_201).unwrap().is_none(), "the lines are gone");
    }

    /// The export reads the store only once it holds the lock, so it writes
    /// what the store holds then, not what it held when it was asked.
    #[tokio::test]
    async fn an_export_reads_the_store_only_once_it_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = exchanging(&dir);
        let held = exported::exclusive();

        let exporting = tokio::spawn(export(
            State(Arc::clone(&state)),
            Json(ExportBody { background_only: false }),
        ));
        tokio::time::sleep(UNLOCKED_REQUEST).await;
        read(&store, 777_000_202);
        drop(held);

        let Json(written) = exporting.await.unwrap().unwrap();
        let galleries: usize = written.files.iter().map(|file| file.galleries).sum();
        assert_eq!(galleries, 2);
    }

    /// A shard that cannot be packed stops the export, and the full export
    /// made earlier is not left offered beside nothing.
    #[tokio::test]
    async fn an_export_whose_shard_cannot_be_packed_still_removes_the_earlier_files() {
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = exchanging(&dir);
        let Json(written) =
            export(State(Arc::clone(&state)), Json(ExportBody { background_only: false }))
                .await
                .unwrap();
        assert_eq!(written.files.len(), 1);
        let shards = dir.path().join("shards");
        let again = store.export_shards(tsuburu_dialogue::SHARD_RANGE, false).unwrap();

        let share = exported::Share::Full;
        let failed = write_export(&exported::exclusive(), &store, &shards, share, &again, |_| {
            Err(tsuburu_dialogue::ShardError::Corrupt("too big to pack".into()))
        });

        assert!(failed.is_err());
        assert_eq!(std::fs::read_dir(&shards).unwrap().count(), 0, "the earlier file stayed");
        assert_eq!(
            exported::offered(&exported::exclusive(), &store, &shards).unwrap(),
            exported::Offered::default()
        );
    }

    /// Swept works the sweep alone put here.
    const SWEPT: [i32; 2] = [777_000_401, 777_000_402];
    /// Swept, then read with read indexing on.
    const READ: i32 = 777_000_403;
    /// Swept, then read with read indexing off.
    const WITHHELD: i32 = 777_000_404;
    /// From a corpus, then read with read indexing off.
    const IMPORT_WITHHELD: i32 = 777_000_405;
    /// From a corpus, never read.
    const IMPORT: i32 = 777_000_406;
    /// Read before anything was stored, read indexing on, then off.
    const MARKED_READ: i32 = 777_000_407;
    const MARKED_WITHHELD: i32 = 777_000_408;
    /// Hunted, then swept.
    const HUNTED: i32 = 777_000_409;

    /// A store holding one work of every kind an export has to tell apart,
    /// each put there by the store call its real path makes (the history
    /// route marks read or withholds; the sweep completes; an import imports).
    fn every_kind_of_work(store: &DialogueStore) {
        let line =
            |id: i32| vec![tsuburu_dialogue::PageText { page: 0, lines: vec![format!("{id}")] }];
        store
            .enqueue(&[SWEPT[0], SWEPT[1], READ, WITHHELD], tsuburu_dialogue::Priority::Background)
            .unwrap();
        store.enqueue(&[HUNTED], tsuburu_dialogue::Priority::Hunt).unwrap();
        for id in [SWEPT[0], SWEPT[1], READ, WITHHELD, HUNTED] {
            assert_eq!(store.complete(id, &line(id)).unwrap(), tsuburu_dialogue::Recorded::Stored);
        }
        let imported = [IMPORT_WITHHELD, IMPORT].map(|id| (id, line(id)));
        store.import_works(imported, "corpus", 10, |_| {}).unwrap();
        assert!(store.mark_read(READ).unwrap());
        assert!(store.mark_read(MARKED_READ).unwrap());
        for id in [WITHHELD, IMPORT_WITHHELD, MARKED_WITHHELD] {
            assert!(store.mark_source_unknown(id).unwrap(), "{id}");
        }
    }

    fn ids_in(files: impl IntoIterator<Item = Vec<u8>>) -> Vec<i32> {
        let mut ids: Vec<i32> = files
            .into_iter()
            .flat_map(|bytes| tsuburu_dialogue::Shard::decode(&bytes).unwrap().entries)
            .map(|entry| entry.gallery_id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Every way a work leaves this machine, over the same store, with what
    /// each must pass on written out. A new export path that skips the shared
    /// rule, or a change to the rule, shows up here.
    #[tokio::test]
    async fn every_export_path_passes_on_exactly_the_works_its_share_allows() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
        every_kind_of_work(&store);
        let shards = dir.path().join("shards");
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let state = Arc::new(
            AppState::new(fetcher, Config::default())
                .with_dialogue(Arc::clone(&store))
                .with_shards_dir(shards.clone()),
        );

        let mut settings = Vec::new();
        for background_only in [false, true] {
            let Json(written) =
                export(State(Arc::clone(&state)), Json(ExportBody { background_only }))
                    .await
                    .unwrap();
            let names: Vec<String> = written.files.into_iter().map(|file| file.name).collect();
            let on_disk = names.iter().map(|name| std::fs::read(shards.join(name)).unwrap());
            let exported = ids_in(on_disk);

            let mut downloaded = Vec::new();
            for name in &names {
                let response =
                    download_shard(State(Arc::clone(&state)), axum::extract::Path(name.clone()))
                        .await
                        .unwrap();
                let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap();
                downloaded.push(body.to_bytes().to_vec());
            }

            let handed = {
                let Json(_handed) =
                    hand_over_shards(State(Arc::clone(&state)), Json(HandOverBody { names }))
                        .await
                        .unwrap();
                let paths = crate::handoff::take_handed_over_under(&shards);
                ids_in(paths.iter().map(|path| std::fs::read(path).unwrap()))
            };
            settings.push((exported, ids_in(downloaded), handed));
        }
        let full = [SWEPT[0], SWEPT[1], READ, HUNTED].to_vec();
        let background_only = SWEPT.to_vec();
        assert_eq!(settings[0], (full.clone(), full.clone(), full), "Settings, full");
        assert_eq!(
            settings[1],
            (background_only.clone(), background_only.clone(), background_only),
            "Settings, background only"
        );

        let mut published = Vec::new();
        for background_only in [false, true] {
            let out = dir.path().join(format!("published-{background_only}"));
            std::fs::create_dir_all(&out).unwrap();
            crate::corpus::export_published(&store, &out, background_only).unwrap();
            let files = std::fs::read_dir(&out)
                .unwrap()
                .map(|entry| std::fs::read(entry.unwrap().path()).unwrap());
            published.push(ids_in(files));
        }
        assert_eq!(published[0], [SWEPT[0], SWEPT[1], READ, IMPORT, HUNTED], "export-corpus");
        assert_eq!(published[1], [SWEPT[0], SWEPT[1], IMPORT], "export-corpus --background-only");
    }

    /// While works read before this version could not be kept out (the
    /// reading history was unreadable at this start), every Settings export
    /// is refused with a code the screen explains: a full one would carry the
    /// same gap. The next open with a readable history lifts it.
    #[tokio::test]
    async fn an_export_waits_for_a_readable_reading_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dialogue.redb");
        let history = |works| tsuburu_dialogue::ReadingHistory {
            works,
            unmarked: Ok(Vec::new()),
            setting: crate::grinder::SETTINGS_KEY,
            mark: |_| tsuburu_dialogue::ReadingMark::Read,
        };
        let exporting = |store: Arc<DialogueStore>| {
            let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
            Arc::new(
                AppState::new(fetcher, Config::default())
                    .with_dialogue(store)
                    .with_shards_dir(dir.path().join("shards")),
            )
        };
        let store = Arc::new(
            DialogueStore::open_with_history(&path, history(Err("history.redb: locked".into())))
                .unwrap(),
        );
        assert_eq!(
            store.enqueue(&[777_000_211], tsuburu_dialogue::Priority::Background).unwrap(),
            1
        );
        let line = tsuburu_dialogue::PageText { page: 0, lines: vec!["쓸어 둔 줄".into()] };
        assert_eq!(
            store.complete(777_000_211, &[line]).unwrap(),
            tsuburu_dialogue::Recorded::Stored
        );
        let state = exporting(Arc::clone(&store));

        for background_only in [true, false] {
            let refused = export(State(Arc::clone(&state)), Json(ExportBody { background_only }))
                .await
                .unwrap_err();
            assert_eq!(refused.code, Some("history_unread"), "{}", refused.message);
            assert!(refused.message.contains("start tsuburu again"), "{}", refused.message);
        }
        drop(state);
        drop(store);

        let store =
            Arc::new(DialogueStore::open_with_history(&path, history(Ok(Vec::new()))).unwrap());
        let state = exporting(store);
        for background_only in [true, false] {
            let Json(allowed) =
                export(State(Arc::clone(&state)), Json(ExportBody { background_only }))
                    .await
                    .unwrap();
            assert_eq!(allowed.files.len(), 1);
        }
    }

    #[test]
    fn a_saved_server_is_written_in_the_format_the_index_holds() {
        assert_eq!(serde_json::to_string(&saved()).unwrap(), SAVED);
    }

    #[test]
    fn a_server_saved_today_reads_back_as_the_same_server() {
        let read: EmbedderSettings = serde_json::from_str(SAVED).unwrap();
        let want = saved();
        assert_eq!((read.url, read.model), (want.url, want.model));
    }

    /// The model was chosen while it was up; it stops before the phrase is
    /// sent (here, while the index would be loading). The reader saved no
    /// server, so being told to check one would point at nothing.
    #[tokio::test]
    async fn a_model_that_stops_after_it_was_chosen_is_still_the_one_named() {
        let dir = tempfile::tempdir().unwrap();
        let store = DialogueStore::open(dir.path().join("dialogue.redb")).unwrap();
        let runner = Runner::serving_at(9, "fake-key");
        runner.set_meaning_search_offered(true);
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let state = AppState::new(fetcher, Config::default()).with_model(Arc::clone(&runner));

        let embedder = embedder_settings(&state, &store).unwrap();
        runner.disable();
        let err = embed(&state, &embedder, "hello", 4).await.unwrap_err();

        assert_eq!(err.code, Some("embedder_unreachable"), "{}", err.message);
    }
}
