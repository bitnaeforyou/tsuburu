//! Saying that a newer tsuburu exists, and becoming it when asked.

use std::ffi::OsStr;
use std::sync::Arc;

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::library::store;
use crate::state::AppState;

/// Set to `1` by the container image. Its program file belongs to root and
/// is replaced with the image, so the update button cannot work there. Any
/// other value, empty included, means this is not the image.
const IN_A_CONTAINER: &str = "TSUBURU_CONTAINER";

#[derive(Debug, Serialize)]
pub struct UpdateState {
    #[serde(flatten)]
    pub progress: tsuburu_update::Progress,
    /// What is running now.
    pub here: &'static str,
    /// Whether this copy came from a release at all. A build from a checkout
    /// has nowhere to ask and nothing to offer.
    pub published: bool,
    /// What becoming the newer version means here. A computer replaces the
    /// program and is started again; a phone opens the system installer, and
    /// the screen has to say so rather than asking for a restart that is not
    /// how a phone works.
    /// `container` in the container image, where neither applies.
    pub platform: &'static str,
    /// Whether this asks for a newer version as it starts.
    pub check_at_start: bool,
}

/// The platform name for the value of [`IN_A_CONTAINER`], if it is set.
fn platform_of(in_a_container: Option<&OsStr>) -> &'static str {
    if in_a_container.is_some_and(|value| value == "1") {
        "container"
    } else {
        std::env::consts::OS
    }
}

fn platform() -> &'static str {
    platform_of(std::env::var_os(IN_A_CONTAINER).as_deref())
}

fn state_of(state: &AppState) -> UpdateState {
    UpdateState {
        progress: state.updater.progress(),
        here: tsuburu_update::HERE,
        published: state.updater.publishable(),
        platform: platform(),
        check_at_start: start_check_enabled(state),
    }
}

/// What the library says about the switch; `None` without a library.
fn stored_start_check(state: &AppState) -> Option<Result<bool, tsuburu_store::StoreError>> {
    state.store.as_ref().map(tsuburu_store::Store::checks_for_updates_at_start)
}

/// Whether the reader left the check at start on.
///
/// Without a library there is nowhere the switch could have been turned off,
/// and a library that will not open is no reason to stop hearing about the
/// version that may fix it, so both read as on. This is read at every poll of
/// the update state, so a failed read is not logged here; the start logs it.
#[must_use]
pub fn start_check_enabled(state: &AppState) -> bool {
    left_on(stored_start_check(state))
}

fn left_on(read: Option<Result<bool, tsuburu_store::StoreError>>) -> bool {
    read.is_none_or(|read| read.unwrap_or(true))
}

/// The check a program makes as it starts, unless the reader turned it off.
///
/// Both the desktop program and the phone shell start here. It spawns onto
/// the Tokio runtime, so it must be called from inside one.
pub fn check_at_start(state: &Arc<AppState>) {
    let _asked = ask_at_start(state);
}

/// [`check_at_start`], answering whether it handed the check to the updater.
///
/// The updater itself asks nothing in a build without a release listing, so
/// this answer is what a test can see of the switch.
#[must_use = "use check_at_start when the answer is not needed"]
pub fn ask_at_start(state: &Arc<AppState>) -> bool {
    let read = stored_start_check(state);
    if let Some(Err(error)) = &read {
        tracing::warn!(%error, "could not read whether to check for updates at start");
    }
    if !left_on(read) {
        tracing::info!("not checking for updates at start: turned off in Settings");
        return false;
    }
    state.updater.check_at_start();
    true
}

/// What the update panel's switch sends.
#[derive(Debug, Deserialize)]
pub struct UpdateSettings {
    pub check_at_start: bool,
}

pub async fn set_settings(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdateSettings>,
) -> Result<Json<UpdateState>, ApiError> {
    store(&state)?.set_checks_for_updates_at_start(body.check_at_start)?;
    Ok(Json(state_of(&state)))
}

pub async fn state(State(state): State<Arc<AppState>>) -> Json<UpdateState> {
    // The permission a phone update can be stuck on is granted elsewhere, so
    // the screen asking is what notices it was.
    state.updater.reconsider();
    Json(state_of(&state))
}

pub async fn check(State(state): State<Arc<AppState>>) -> Json<UpdateState> {
    state.updater.check();
    Json(state_of(&state))
}

pub async fn apply(State(state): State<Arc<AppState>>) -> Json<UpdateState> {
    state.updater.apply();
    Json(state_of(&state))
}

/// Opens the phone's screen for allowing this app to install applications.
///
/// It is a screen rather than a dialogue because Android gives this one no
/// other way to be granted, so the reader leaves tsuburu, flips it and comes
/// back to ask for the update again.
pub async fn allow(State(state): State<Arc<AppState>>) -> Json<UpdateState> {
    state.updater.allow();
    Json(state_of(&state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_image_reports_itself_instead_of_the_system() {
        assert_eq!(platform_of(Some(OsStr::new("1"))), "container");
    }

    /// Only `1` names the image: unset, empty or any other value is the system.
    #[test]
    fn any_other_container_value_reports_the_system() {
        for value in [None, Some(""), Some("0")] {
            assert_eq!(platform_of(value.map(OsStr::new)), std::env::consts::OS, "{value:?}");
        }
    }
}
