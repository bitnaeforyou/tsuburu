//! Quitting from Settings: offered only where a console started the program
//! on this machine, and refused everywhere else.
//!
//! Nothing here stops a process: the tests watch the signal the CLI waits on.

#[allow(dead_code, reason = "each test binary uses a different part of the fixture")]
mod support;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::json;
use support::{Fixture, send};
use tower::ServiceExt;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

/// How long a test waits for a signal that should already have been given.
const PROMPTLY: Duration = Duration::from_secs(2);

/// How long a test waits before deciding a signal was not given.
const NOT_GIVEN: Duration = Duration::from_millis(200);

fn serve(state: &Arc<AppState>, reach: Reach) -> Router {
    router(Arc::clone(state), reach)
}

async fn was_asked(state: &AppState, within: Duration) -> bool {
    tokio::time::timeout(within, state.quit.asked()).await.is_ok()
}

#[tokio::test]
async fn a_console_on_this_machine_quits_when_asked() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::ThisMachine);

    let reply = send(&app, Method::GET, "/api/quit").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({ "available": true }));
    assert!(!was_asked(&state, NOT_GIVEN).await, "asked before anybody pressed it");

    let reply = send(&app, Method::POST, "/api/quit").await;
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    assert_eq!(reply.json(), json!({ "available": true }));
    assert!(was_asked(&state, PROMPTLY).await);
}

#[tokio::test]
async fn without_a_console_it_is_neither_offered_nor_taken() {
    // The phone shells build the state the same way and never offer it.
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    let app = serve(&state, Reach::ThisMachine);

    let reply = send(&app, Method::GET, "/api/quit").await;
    assert_eq!(reply.json(), json!({ "available": false }));

    let reply = send(&app, Method::POST, "/api/quit").await;
    assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(reply.json()["error"], "unsupported");
    assert!(!was_asked(&state, NOT_GIVEN).await);
}

#[tokio::test]
async fn a_server_on_a_network_cannot_be_quit_from_a_page() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::Network);

    let reply = send(&app, Method::GET, "/api/quit").await;
    assert_eq!(reply.json(), json!({ "available": false }));

    let reply = send(&app, Method::POST, "/api/quit").await;
    assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED);
    assert!(!was_asked(&state, NOT_GIVEN).await);
}

#[tokio::test]
async fn another_page_cannot_quit_it() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::ThisMachine);

    for (name, value) in [("sec-fetch-site", "cross-site"), ("origin", "http://evil.example")] {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/quit")
            .header("host", "127.0.0.1:8420")
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        let status = app.clone().oneshot(request).await.unwrap().status();
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}: {value}");
    }
    assert!(!was_asked(&state, NOT_GIVEN).await);
}

#[tokio::test]
async fn a_read_never_quits_it() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::ThisMachine);

    for method in [Method::GET, Method::HEAD] {
        let reply = send(&app, method.clone(), "/api/quit").await;
        assert_eq!(reply.status, StatusCode::OK, "{method}");
    }
    assert!(!was_asked(&state, NOT_GIVEN).await);
}
