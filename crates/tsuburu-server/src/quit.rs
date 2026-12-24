//! Quitting tsuburu from its own Settings, so nobody has to find the window.
//!
//! Only the desktop program offers it, and only while it listens on this
//! machine alone. It started from a console window, and closing that window
//! is the other way to quit. A phone shell has no such window and quits like
//! any other app. A server on a network, the container for one, is stopped
//! by whoever runs it, never by a page somebody else can open.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Serialize;
use tokio::sync::watch;

use crate::error::{ApiError, ErrorKind};
use crate::guard::Reach;
use crate::state::AppState;

/// Whether quitting is offered, and the signal the program waits on.
#[derive(Debug)]
pub struct Quit {
    offered: AtomicBool,
    asked: watch::Sender<bool>,
}

impl Default for Quit {
    fn default() -> Self {
        Self { offered: AtomicBool::new(false), asked: watch::Sender::new(false) }
    }
}

impl Quit {
    /// Lets the interface ask. Called by a program that will stop its server
    /// when [`Self::asked`] completes.
    pub fn offer(&self) {
        self.offered.store(true, Ordering::Relaxed);
    }

    pub fn is_offered(&self) -> bool {
        self.offered.load(Ordering::Relaxed)
    }

    /// Completes once the interface has asked to quit, including when it
    /// asked before this was awaited.
    pub async fn asked(&self) {
        let mut asked = self.asked.subscribe();
        // The sender lives in `self`, which outlives this borrow, so the
        // wait cannot end with the channel closed.
        let _ = asked.wait_for(|&asked| asked).await;
    }

    fn ask(&self) {
        self.asked.send_replace(true);
    }
}

#[derive(Debug, Serialize)]
pub struct QuitState {
    /// Whether Settings shows the button.
    pub available: bool,
}

fn available(state: &AppState, reach: Reach) -> bool {
    reach == Reach::ThisMachine && state.quit.is_offered()
}

pub async fn state(
    State(state): State<Arc<AppState>>,
    Extension(reach): Extension<Reach>,
) -> Json<QuitState> {
    Json(QuitState { available: available(&state, reach) })
}

/// Stops the server the way ctrl+c does, after this answer is sent.
///
/// # Errors
///
/// [`ErrorKind::Unsupported`] where quitting is not offered: on a phone, and
/// on a server reached over a network.
pub async fn ask(
    State(state): State<Arc<AppState>>,
    Extension(reach): Extension<Reach>,
) -> Result<(StatusCode, Json<QuitState>), ApiError> {
    if !available(&state, reach) {
        return Err(ApiError {
            error: ErrorKind::Unsupported,
            message: "tsuburu can be quit from here only on the computer it runs on; \
                      stop it where it was started"
                .into(),
            code: None,
        });
    }
    state.quit.ask();
    Ok((StatusCode::ACCEPTED, Json(QuitState { available: true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn an_ask_made_before_anyone_waits_is_not_lost() {
        let quit = Quit::default();
        quit.ask();
        tokio::time::timeout(Duration::from_secs(2), quit.asked())
            .await
            .expect("the earlier ask was lost");
    }

    #[test]
    fn nothing_is_offered_until_the_program_offers_it() {
        let quit = Quit::default();
        assert!(!quit.is_offered());
        quit.offer();
        assert!(quit.is_offered());
    }
}
