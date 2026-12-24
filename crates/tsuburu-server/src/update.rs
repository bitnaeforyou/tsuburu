//! Saying that a newer tsuburu exists, and becoming it when asked.

use std::sync::Arc;

use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::library::store;
use crate::state::AppState;

/// Set by the container image. Its program file belongs to root and is
/// replaced with the image, so the update button cannot work there.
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

fn platform() -> &'static str {
    if std::env::var_os(IN_A_CONTAINER).is_some() { "container" } else { std::env::consts::OS }
}

fn state_of(state: &AppState) -> UpdateState {
    UpdateState {
        progress: state.updater.progress(),
        here: tsuburu_update::HERE,
        published: state.updater.publishable(),
        platform: platform(),
        check_at_start: checks_at_start(state),
    }
}

/// Whether the reader left the check at start on.
///
/// Without a library there is nowhere the switch could have been turned off,
/// and a library that will not open is no reason to stop hearing about the
/// version that may fix it, so that asks.
pub fn checks_at_start(state: &AppState) -> bool {
    let Some(library) = &state.store else { return true };
    library.checks_for_updates_at_start().unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read whether to check for updates at start");
        true
    })
}

/// The check a program makes as it starts, unless the reader turned it off.
///
/// Both the desktop program and the phone shell start here. It spawns onto
/// the Tokio runtime, so it must be called from inside one.
pub fn check_at_start(state: &Arc<AppState>) {
    if checks_at_start(state) {
        state.updater.check_at_start();
    } else {
        tracing::info!("not checking for updates at start: turned off in Settings");
    }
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
