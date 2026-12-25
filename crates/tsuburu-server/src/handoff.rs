//! Getting a file the program wrote off the machine it wrote it on.
//!
//! A page in a browser has one way to save a file - a link with `download` on
//! it - and on a computer that is the right one. In the webview a phone shows
//! it does nothing at all: there is no download listener behind it, so the
//! click is dropped without an error, and an export that reported success had
//! written nothing anywhere the reader could reach. So the interface asks what
//! this machine does instead, and the answer is acted on here.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use serde::{Deserialize, Serialize};
use tsuburu_host::Handoff;

use crate::error::{ApiError, ErrorKind};
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct HandoffState {
    /// Which of showing a file and sending it this machine does.
    pub handoff: Handoff,
}

/// Said before anything is written, so the interface can offer the one thing
/// that will work rather than the one that happens to be a web standard.
pub async fn state() -> Json<HandoffState> {
    Json(HandoffState { handoff: tsuburu_host::handoff() })
}

#[derive(Debug, Deserialize)]
pub struct HandoffParams {
    /// What to call the file. A plain name: it is joined onto a directory of
    /// our choosing, never used as a path.
    pub name: String,
}

/// Writes a body the page is holding to a file and hands it over.
///
/// For what the page made rather than the server: a library backup is packed
/// in the interface, and reimplementing that packing here to save a round
/// trip would be two formats that have to agree forever.
pub async fn take(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HandoffParams>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<HandoffState>, ApiError> {
    if !is_raw_bytes(&headers) {
        return Err(ApiError::bad_request("a file is sent as application/octet-stream"));
    }
    if body.is_empty() {
        return Err(ApiError::bad_request("nothing was sent to hand over"));
    }
    let name = plain_name(&params.name)?;
    let dir = staging(&state)?;
    std::fs::create_dir_all(&dir).map_err(storage)?;
    let path = dir.join(name);
    std::fs::write(&path, &body).map_err(storage)?;
    hand_over(&[path])?;
    Ok(Json(HandoffState { handoff: tsuburu_host::handoff() }))
}

/// Whether the body was sent as the interface sends it.
///
/// A form on another page can post only the three safelisted types, so
/// requiring this one keeps every such post out on its own.
fn is_raw_bytes(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .and_then(|kind| kind.split(';').next())
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(RAW_BYTES))
}

const RAW_BYTES: &str = "application/octet-stream";

/// Hands paths to the platform, said in terms a reader can act on.
#[cfg(not(test))]
pub fn hand_over(paths: &[PathBuf]) -> Result<(), ApiError> {
    tsuburu_host::hand_over(paths).map_err(|message| ApiError {
        error: ErrorKind::Unsupported,
        message,
        code: Some("no_handoff"),
    })
}

/// What unit tests handed over, in order. On a computer the platform opens
/// the file manager, which a test must never do, so a test build keeps the
/// paths here instead and the routes are tested up to the platform call.
#[cfg(test)]
static HANDED_OVER: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub fn hand_over(paths: &[PathBuf]) -> Result<(), ApiError> {
    HANDED_OVER.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend_from_slice(paths);
    Ok(())
}

/// Takes from [`HANDED_OVER`] the paths under `dir` and leaves the rest, so
/// tests running at once, each in its own folder, never see each other's.
#[cfg(test)]
pub(crate) fn take_handed_over_under(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut all = HANDED_OVER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (taken, rest): (Vec<PathBuf>, Vec<PathBuf>) =
        all.drain(..).partition(|path| path.starts_with(dir));
    *all = rest;
    taken
}

/// A file name and nothing else.
///
/// The name arrives from the interface, and the interface is a web page: a
/// name with a separator or a `..` in it would be a request to write wherever
/// it led. Checked rather than sanitised, because a name that needed cleaning
/// up is a name nobody meant to send.
///
/// Only what the interface sends is taken: a library backup, `<stem>.json`
/// with a stem of ASCII letters, digits, `-` and `_`. That leaves out drive
/// prefixes and stream names (`C:x`, `x:y`), which are not separators but
/// still lead elsewhere on Windows, the names Windows keeps for devices, and
/// every extension a double click would run.
fn plain_name(name: &str) -> Result<&str, ApiError> {
    let stem = name.strip_suffix(BACKUP_EXTENSION).unwrap_or_default();
    let sound = !stem.is_empty()
        && name.len() <= MAX_NAME_LEN
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !is_windows_device(stem);
    if sound { Ok(name) } else { Err(ApiError::bad_request("not a file name")) }
}

const BACKUP_EXTENSION: &str = ".json";
const MAX_NAME_LEN: usize = 128;

/// `CON`, `NUL`, `COM1` and the rest name a device on Windows whatever
/// extension follows them.
fn is_windows_device(stem: &str) -> bool {
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
}

/// Where a file waits to be handed over.
///
/// Beside the exported shards, which is the directory chosen for the same
/// reason: on a phone it is the one place the file provider may serve out of.
fn staging(state: &AppState) -> Result<PathBuf, ApiError> {
    state.shards_dir.clone().ok_or_else(|| ApiError {
        error: ErrorKind::Storage,
        message: "no directory is configured to write files to".into(),
        code: None,
    })
}

fn storage(error: std::io::Error) -> ApiError {
    ApiError { error: ErrorKind::Storage, message: error.to_string(), code: None }
}

#[cfg(test)]
mod tests {
    use super::plain_name;

    #[test]
    fn the_name_a_backup_is_given_is_taken() {
        for name in ["tsuburu-2026-09-12.json", "tsuburu-backup.json", "a_b-1.json"] {
            assert_eq!(plain_name(name).ok(), Some(name), "{name}");
        }
    }

    /// Checked here rather than over HTTP: a name that got past this would be
    /// written and handed over, which opens the file manager mid-test.
    #[test]
    fn anything_else_is_not_a_backup_name() {
        for name in [
            "",
            ".json",
            ".hidden.json",
            "..",
            "../x.json",
            "a/b.json",
            "a\\b.json",
            "C:x.json",
            "x.json:stream",
            "x.bat",
            "x.html",
            "x.json.html",
            "x.tar.json",
            "x",
            "CON.json",
            "nul.json",
            "com1.json",
            "LPT9.json",
            "x .json",
            "\u{e9}.json",
        ] {
            assert!(plain_name(name).is_err(), "{name:?} was taken");
        }
        assert!(plain_name(&format!("{}.json", "a".repeat(200))).is_err());
    }
}
