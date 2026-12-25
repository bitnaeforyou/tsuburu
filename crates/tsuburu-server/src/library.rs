//! 즐겨찾기와 읽음 기록.
//!
//! 저장소를 열지 못했더라도 검색은 계속 동작해야 한다(스펙 7절). 그래서
//! [`AppState::store`]는 `Option`이고, 여기서는 없을 때 명확한 오류를 낸다.

use axum::Json;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tsuburu_store::{Favorite, HistoryEntry, Store, Summary};

use crate::error::{ApiError, ErrorKind};
use crate::state::AppState;

pub(crate) fn store(state: &AppState) -> Result<&Store, ApiError> {
    state.store.as_ref().ok_or_else(|| ApiError {
        error: ErrorKind::Storage,
        message: "the local library is unavailable, so favorites and history are disabled".into(),
        code: Some("no_library"),
    })
}

#[derive(Debug, Serialize)]
pub struct FavoritesResponse {
    pub items: Vec<Favorite>,
}

pub async fn list_favorites(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FavoritesResponse>, ApiError> {
    let items = store(&state)?
        .favorites()?
        .into_iter()
        .map(|f| Favorite { summary: with_checked_cover(f.summary), ..f })
        .collect();
    Ok(Json(FavoritesResponse { items }))
}

/// 카드 요약을 함께 받는다. 목록을 그릴 때 갤러리 메타를 다시 받지 않기 위한
/// 것이다(스펙 5.1절).
#[derive(Debug, Deserialize)]
pub struct SummaryBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub pages: usize,
    #[serde(default)]
    pub thumbnail_hash: Option<String>,
    #[serde(default)]
    pub wide: bool,
}

/// Longest stored title, in bytes. A long hitomi title is a few hundred
/// characters, under a kilobyte even all in CJK; this leaves room for that
/// several times over while keeping a crafted backup from storing megabytes.
const MAX_TITLE_BYTES: usize = 4 * 1024;
/// Longest language or kind, in bytes. Both are short words such as
/// "japanese" or "doujinshi".
const MAX_LABEL_BYTES: usize = 64;

fn within(field: &str, value: Option<&str>, limit: usize) -> Result<(), ApiError> {
    match value {
        Some(text) if text.len() > limit => {
            Err(ApiError::bad_request(format!("{field} is longer than {limit} bytes")))
        }
        _ => Ok(()),
    }
}

impl SummaryBody {
    fn into_summary(self, id: i32) -> Result<Summary, ApiError> {
        within("title", self.title.as_deref(), MAX_TITLE_BYTES)?;
        within("language", self.language.as_deref(), MAX_LABEL_BYTES)?;
        within("kind", self.kind.as_deref(), MAX_LABEL_BYTES)?;
        Ok(Summary {
            id,
            title: self.title,
            language: self.language,
            kind: self.kind,
            pages: self.pages,
            thumbnail_hash: cover(self.thumbnail_hash),
            wide: self.wide,
        })
    }
}

/// A cover hash if it is one, and none otherwise.
///
/// The screen puts it into an address on this server, so a value that is not
/// a hash would be a request of somebody else's choosing. Dropped rather than
/// refused: a restored backup with one bad cover should still restore.
fn cover(hash: Option<String>) -> Option<String> {
    hash.filter(|h| tsuburu_hitomi::is_image_hash(h))
}

/// The same check for rows written before it existed.
fn with_checked_cover(mut summary: Summary) -> Summary {
    summary.thumbnail_hash = cover(summary.thumbnail_hash);
    summary
}

pub async fn add_favorite(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
    Json(body): Json<SummaryBody>,
) -> Result<Json<Favorite>, ApiError> {
    Ok(Json(store(&state)?.add_favorite(body.into_summary(id)?)?))
}

#[derive(Debug, Serialize)]
pub struct Removed {
    pub removed: bool,
}

pub async fn remove_favorite(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
) -> Result<Json<Removed>, ApiError> {
    Ok(Json(Removed { removed: store(&state)?.remove_favorite(id)? }))
}

#[derive(Debug, Serialize)]
pub struct HistoryResponse {
    pub items: Vec<HistoryEntry>,
}

pub async fn list_history(
    State(state): State<Arc<AppState>>,
) -> Result<Json<HistoryResponse>, ApiError> {
    let items = store(&state)?
        .history()?
        .into_iter()
        .map(|h| HistoryEntry { summary: with_checked_cover(h.summary), ..h })
        .collect();
    Ok(Json(HistoryResponse { items }))
}

#[derive(Debug, Deserialize)]
pub struct ProgressBody {
    pub page: usize,
    #[serde(flatten)]
    pub summary: SummaryBody,
}

pub async fn record_progress(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
    Json(body): Json<ProgressBody>,
) -> Result<Json<HistoryEntry>, ApiError> {
    // Sent by the reader's page for the page on screen (once it rests there,
    // and when the reader leaves), never for a cover, a search result or a
    // page decoded ahead, and by a backup restore for every work in the
    // restored history. Either way the work was read, so it leaves every
    // background-only share here whether or not the history can be kept.
    let kept_out = keep_out_of_share(&state, id).await;
    // Kept before the removal starts, which may wait for an export to end:
    // a later page's request must not be written over by this one.
    let page = body.page;
    let entry = store(&state)
        .and_then(|library| Ok(library.record_progress(body.summary.into_summary(id)?, page)?));
    if !matches!(kept_out, Ok(false)) {
        drop(crate::dialogue::remove_withdrawn_exports(&state));
    }
    let entry = entry?;
    kept_out?;
    Ok(Json(entry))
}

/// Keeps the work the reader is reading out of what the reader shares.
///
/// With read indexing on it is marked read, as recognising its pages would
/// have marked it. With read indexing off, or with no recognition at all,
/// the reader asked for no trace of reading, so it is only withheld, as an
/// unknown source. A work with no record gets a text-less one carrying that
/// mark, so a later sweep of it does not share it either. Where there is no
/// dialogue index, or the mark could not be written, the library notes the
/// work so the next open of the index marks it; until then this session
/// refuses exports.
///
/// Returns whether the mark changed anything, and so may have withdrawn an
/// earlier export file.
async fn keep_out_of_share(state: &AppState, id: i32) -> Result<bool, ApiError> {
    let Some(dialogue) = state.dialogue.as_ref() else {
        store(state)?.owe_reading_mark(id)?;
        return Ok(true);
    };
    let read_indexing = match state.grinder.as_ref() {
        Some(grinder) => grinder.settings().await.read_indexing,
        None => false,
    };
    let marking = Arc::clone(dialogue);
    let marked = tokio::task::spawn_blocking(move || {
        if read_indexing { marking.mark_read(id) } else { marking.mark_source_unknown(id) }
    })
    .await;
    if !matches!(marked, Ok(Ok(_))) {
        dialogue.owe_mark();
        if let Err(err) = store(state).and_then(|library| Ok(library.owe_reading_mark(id)?)) {
            tracing::warn!(id, message = %err.message, "a read work's mark is neither written nor owed");
        }
    }
    let changed = marked.map_err(|err| ApiError {
        error: ErrorKind::Storage,
        message: format!("could not keep the work out of the share ({err})"),
        code: Some("index_storage"),
    })??;
    Ok(changed)
}

pub async fn clear_history(State(state): State<Arc<AppState>>) -> Result<Json<Removed>, ApiError> {
    store(&state)?.clear_history()?;
    Ok(Json(Removed { removed: true }))
}

/// What the program is holding on to so a screen it has already drawn draws
/// again without the network, and throwing it away.
///
/// Offered because it is the one thing here that grows without the reader
/// asking for anything: every work whose cover is scrolled past is kept.
#[derive(Debug, Serialize)]
pub struct KeptCards {
    pub cards: usize,
}

pub async fn kept_cards(State(state): State<Arc<AppState>>) -> Result<Json<KeptCards>, ApiError> {
    Ok(Json(KeptCards { cards: store(&state)?.remembered_cards()? }))
}

pub async fn forget_kept_cards(
    State(state): State<Arc<AppState>>,
) -> Result<Json<KeptCards>, ApiError> {
    let cards = store(&state)?.forget_cards()?;
    // The run's own copy goes with it, or the next screen draws from memory
    // what was just thrown off the disk.
    state.cards.clear();
    Ok(Json(KeptCards { cards }))
}

/// A list of tags the reader keeps: the ones never to see, and the ones the
/// first screen is for.
///
/// A standing answer rather than one search, so it lives here beside the
/// favorites rather than in an address.
#[derive(Debug, Serialize, Deserialize)]
pub struct TagList {
    pub tags: Vec<String>,
}

/// Tags the reader never wants to see, on every screen that asks hitomi.
pub async fn hidden_tags(State(state): State<Arc<AppState>>) -> Result<Json<TagList>, ApiError> {
    Ok(Json(TagList { tags: store(&state)?.hidden_tags()? }))
}

pub async fn set_hidden_tags(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TagList>,
) -> Result<Json<TagList>, ApiError> {
    let tags = store(&state)?.set_hidden_tags(&body.tags)?;
    // The set of works behind them is resolved once and held; a new list is a
    // different set.
    state.forget_hidden().await;
    Ok(Json(TagList { tags }))
}

/// Tags the first screen keeps to, any one of them being enough.
pub async fn home_tags(State(state): State<Arc<AppState>>) -> Result<Json<TagList>, ApiError> {
    Ok(Json(TagList { tags: store(&state)?.home_tags()? }))
}

pub async fn set_home_tags(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TagList>,
) -> Result<Json<TagList>, ApiError> {
    let tags = store(&state)?.set_home_tags(&body.tags)?;
    state.forget_home().await;
    Ok(Json(TagList { tags }))
}

// --- folders ---
//
// A shelf is only its name and the works that name it, so there is nothing
// to create and nothing left empty when the last work moves off it.

#[derive(Debug, Serialize)]
pub struct Folder {
    pub name: String,
    pub works: usize,
}

pub async fn list_folders(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<Folder>>, ApiError> {
    folders_of(store(&state)?)
}

#[derive(Debug, Deserialize)]
pub struct FolderBody {
    /// Empty or absent takes it off every shelf.
    #[serde(default)]
    pub folder: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Filed {
    pub id: i32,
    pub folder: Option<String>,
}

/// Puts one work on a shelf, or takes it off every shelf.
///
/// Addressed by the work rather than by its starred row: the downloads
/// screen files the same works, and a work can be filed without being
/// starred at all.
pub async fn set_folder(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
    Json(body): Json<FolderBody>,
) -> Result<Json<Filed>, ApiError> {
    let folder = store(&state)?.set_folder(id, body.folder.as_deref())?;
    Ok(Json(Filed { id, folder }))
}

#[derive(Debug, Deserialize)]
pub struct FolderName {
    pub name: String,
    /// Given when the shelf is being called something else.
    #[serde(default)]
    pub to: Option<String>,
}

/// Makes an empty shelf, so a reader can set up where things go before
/// deciding what goes there.
pub async fn add_folder(
    State(state): State<Arc<AppState>>,
    Json(body): Json<FolderName>,
) -> Result<Json<Vec<Folder>>, ApiError> {
    let store = store(&state)?;
    match body.to {
        Some(to) => store.rename_folder(&body.name, &to)?,
        None => store.add_folder(&body.name)?,
    };
    folders_of(store)
}

/// Takes a shelf away, and everything off it. The works stay.
pub async fn remove_folder(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Vec<Folder>>, ApiError> {
    let store = store(&state)?;
    store.remove_folder(&name)?;
    folders_of(store)
}

fn folders_of(store: &Store) -> Result<Json<Vec<Folder>>, ApiError> {
    Ok(Json(store.folders()?.into_iter().map(|(name, works)| Folder { name, works }).collect()))
}
