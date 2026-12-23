//! What the page keeps between visits about what was looked for: recent
//! searches, the result lists it can put back and where each screen was
//! left.
//!
//! Kept in the store's history file rather than in the page's own storage,
//! which a phone copies into its system backup with the settings. When the
//! history file is unavailable every route here answers the store's error
//! and the page keeps these for the visit only.

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use tsuburu_store::{
    KEPT_RESULTS, MAX_KEPT_RESULTS_BYTES, MAX_SCROLL_KEY_BYTES, MAX_SEARCH_BYTES,
    RECENT_SEARCHES_KEPT, SCROLL_PLACES_KEPT, Traces,
};

use crate::error::ApiError;
use crate::library::store;
use crate::state::AppState;

/// Everything kept, as the page reads it on load.
#[derive(Debug, Serialize)]
pub struct TracesResponse {
    pub searches: Vec<String>,
    /// The page's own rows, as it sent them; an empty list when none.
    pub results: Value,
    /// Screen key and scroll offset, oldest written first.
    pub scroll: Vec<(String, u32)>,
}

impl From<Traces> for TracesResponse {
    fn from(traces: Traces) -> Self {
        let results = traces
            .results
            .and_then(|text| serde_json::from_str(&text).ok())
            .filter(Value::is_array)
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Self { searches: traces.searches, results, scroll: traces.scroll }
    }
}

pub async fn all(State(state): State<Arc<AppState>>) -> Result<Json<TracesResponse>, ApiError> {
    Ok(Json(store(&state)?.traces()?.into()))
}

#[derive(Debug, Serialize)]
pub struct Searches {
    pub searches: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SearchBody {
    pub query: String,
}

pub async fn remember_search(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SearchBody>,
) -> Result<Json<Searches>, ApiError> {
    let query = body.query.trim();
    if query.is_empty() {
        return Err(ApiError::bad_request("query is empty"));
    }
    if query.len() > MAX_SEARCH_BYTES {
        return Err(ApiError::bad_request(format!(
            "query is longer than {MAX_SEARCH_BYTES} bytes"
        )));
    }
    Ok(Json(Searches { searches: store(&state)?.remember_search(query)? }))
}

#[derive(Debug, Deserialize)]
pub struct ForgetQuery {
    /// One search to forget; absent forgets them all.
    #[serde(default)]
    pub query: Option<String>,
}

pub async fn forget_searches(
    State(state): State<Arc<AppState>>,
    Query(asked): Query<ForgetQuery>,
) -> Result<Json<Searches>, ApiError> {
    Ok(Json(Searches { searches: store(&state)?.forget_searches(asked.query.as_deref())? }))
}

#[derive(Debug, Serialize)]
pub struct Kept {
    pub kept: usize,
}

/// The page's rows as text, once they are known to be a list within bounds.
fn results_text(rows: &Value) -> Result<String, ApiError> {
    let Some(items) = rows.as_array() else {
        return Err(ApiError::bad_request("results must be a list"));
    };
    if items.len() > KEPT_RESULTS {
        return Err(ApiError::bad_request(format!("more than {KEPT_RESULTS} result lists")));
    }
    let text = rows.to_string();
    if text.len() > MAX_KEPT_RESULTS_BYTES {
        return Err(ApiError::bad_request(format!(
            "results are larger than {MAX_KEPT_RESULTS_BYTES} bytes"
        )));
    }
    Ok(text)
}

pub async fn keep_results(
    State(state): State<Arc<AppState>>,
    Json(rows): Json<Value>,
) -> Result<Json<Kept>, ApiError> {
    let text = results_text(&rows)?;
    store(&state)?.keep_results(&text)?;
    Ok(Json(Kept { kept: rows.as_array().map_or(0, Vec::len) }))
}

#[derive(Debug, Deserialize)]
pub struct ScrollBody {
    pub key: String,
    pub y: f64,
}

/// A scroll offset in whole pixels, if it is one.
fn offset(y: f64) -> Option<u32> {
    let rounded = y.round();
    (rounded.is_finite() && (0.0..=f64::from(u32::MAX)).contains(&rounded))
        .then_some(rounded as u32)
}

fn scroll_key_fits(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_SCROLL_KEY_BYTES
}

#[derive(Debug, Serialize)]
pub struct Marked {}

pub async fn mark_scroll(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ScrollBody>,
) -> Result<Json<Marked>, ApiError> {
    if !scroll_key_fits(&body.key) {
        return Err(ApiError::bad_request(format!(
            "key is empty or longer than {MAX_SCROLL_KEY_BYTES} bytes"
        )));
    }
    let Some(y) = offset(body.y) else {
        return Err(ApiError::bad_request("y is not a scroll offset"));
    };
    store(&state)?.mark_scroll(&body.key, y)?;
    Ok(Json(Marked {}))
}

/// Traces the page kept in its own storage before, or a backup holds.
#[derive(Debug, Default, Deserialize)]
pub struct ImportBody {
    #[serde(default)]
    pub searches: Vec<Value>,
    #[serde(default)]
    pub results: Option<Value>,
    /// Screen key and scroll offset, oldest written first.
    #[serde(default)]
    pub scroll: Vec<(Value, Value)>,
}

impl ImportBody {
    /// What can be kept of it. Older pages bounded none of these, so a part
    /// out of bounds is left out rather than refusing the rest: a refused
    /// move would leave the old copy in the page's storage on every load.
    fn into_traces(self) -> Traces {
        let searches = self
            .searches
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty() && query.len() <= MAX_SEARCH_BYTES)
            .take(RECENT_SEARCHES_KEPT)
            .map(String::from)
            .collect();
        let results = self.results.as_ref().and_then(|rows| results_text(rows).ok());
        let mut scroll: Vec<(String, u32)> = self
            .scroll
            .iter()
            .filter_map(|(key, y)| {
                let key = key.as_str().filter(|key| scroll_key_fits(key))?;
                Some((key.to_string(), offset(y.as_f64()?)?))
            })
            .collect();
        let over = scroll.len().saturating_sub(SCROLL_PLACES_KEPT);
        scroll.drain(..over);
        Traces { searches, results, scroll }
    }
}

/// The most an import body may hold. The page leaves out every part past
/// the store's bounds before sending, which keeps its body near one kept
/// results list (`MAX_KEPT_RESULTS_BYTES`) plus small change; this leaves
/// room for that, and a part past the bounds that still arrives is left
/// out by [`ImportBody::into_traces`].
pub const IMPORT_BODY_LIMIT: usize = 2 * MAX_KEPT_RESULTS_BYTES;

/// Takes traces kept elsewhere in beside the stored ones and answers with
/// everything now kept. The answer comes only after the write is committed,
/// so the page can then drop its own copy.
pub async fn take_in(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ImportBody>,
) -> Result<Json<TracesResponse>, ApiError> {
    Ok(Json(store(&state)?.take_in_traces(&body.into_traces())?.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_offset_is_whole_non_negative_pixels() {
        assert_eq!(offset(120.6), Some(121));
        assert_eq!(offset(0.0), Some(0));
        assert_eq!(offset(-1.0), None);
        assert_eq!(offset(f64::NAN), None);
        assert_eq!(offset(f64::INFINITY), None);
        assert_eq!(offset(1e12), None);
    }

    #[test]
    fn an_import_keeps_what_is_in_bounds_and_drops_the_rest() {
        let body: ImportBody = serde_json::from_value(serde_json::json!({
            "searches": ["  a ", "", 3, "x".repeat(MAX_SEARCH_BYTES + 1)],
            "results": [1, 2, 3, 4, 5, 6, 7],
            "scroll": (0..SCROLL_PLACES_KEPT + 5)
                .map(|i| serde_json::json!([format!("k{i}"), i]))
                .chain([serde_json::json!(["", 1]), serde_json::json!(["bad", -4])])
                .collect::<Vec<_>>(),
        }))
        .unwrap();
        let traces = body.into_traces();
        assert_eq!(traces.searches, vec!["a"]);
        assert_eq!(traces.results, None, "seven lists are more than the page keeps");
        assert_eq!(traces.scroll.len(), SCROLL_PLACES_KEPT);
        assert_eq!(traces.scroll[0], ("k5".to_string(), 5), "the oldest written go");
    }
}
