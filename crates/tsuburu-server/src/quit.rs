//! Quitting tsuburu from its own Settings, so nobody has to find the window.
//!
//! Only the desktop program offers it, and only while it listens on this
//! machine alone and runs in a console window, which is where it is started
//! from again. A phone shell has no such window and quits like
//! any other app. A server on a network, the container for one, is stopped
//! by whoever runs it, never by a page somebody else can open.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::Serialize;
use tokio::sync::watch;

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

    /// Asks the program to quit, as the Quit button does.
    pub fn ask(&self) {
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

/// Stops the server the way ctrl+c does, after this empty 202 is sent.
///
/// Where quitting is not offered (a phone, a server reached over a network,
/// a program with no window) it answers 403, as the guard does for a request
/// that may not come from where it came from. That is not a fault of the
/// server, so it is not logged as one.
pub async fn ask(
    State(state): State<Arc<AppState>>,
    Extension(reach): Extension<Reach>,
) -> (StatusCode, &'static str) {
    if !available(&state, reach) {
        return (
            StatusCode::FORBIDDEN,
            "tsuburu can be quit from here only in the window it runs in on this computer; \
             stop it where it was started",
        );
    }
    state.quit.ask();
    (StatusCode::ACCEPTED, "")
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
