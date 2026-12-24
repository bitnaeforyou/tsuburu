//! Quitting from Settings: offered only where a console window on this
//! machine runs the program, and refused everywhere else.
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
    assert!(reply.body.is_empty(), "{:?}", reply.body);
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
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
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
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(!was_asked(&state, NOT_GIVEN).await);
}

/// Where the server in these tests is opened.
const HOST: &str = "127.0.0.1:8420";

/// Sends `method /api/quit` to a server on 127.0.0.1:8420 with `headers`
/// and `body`, and answers the status.
async fn quit_request(
    app: &Router,
    method: Method,
    headers: &[(&str, &str)],
    body: &'static str,
) -> StatusCode {
    let mut request = Request::builder().method(method).uri("/api/quit").header("host", HOST);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body)).unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn another_page_cannot_quit_it() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::ThisMachine);

    let cross_site: [&[(&str, &str)]; 4] = [
        &[("sec-fetch-site", "cross-site")],
        &[("origin", "http://evil.example")],
        &[("origin", "http://evil.example"), ("content-type", "text/plain")],
        // A browser that sends both is judged by what it says about the site,
        // so an origin copied from this server does not help.
        &[("sec-fetch-site", "cross-site"), ("origin", "http://127.0.0.1:8420")],
    ];
    for headers in cross_site {
        let status = quit_request(&app, Method::POST, headers, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
    }
    assert!(!was_asked(&state, NOT_GIVEN).await);
}

#[tokio::test]
async fn a_page_that_hides_where_it_is_cannot_quit_it() {
    // `Origin: null` comes from a sandboxed frame or a form under
    // `no-referrer`, which any site can arrange; with a body a browser sends
    // to another origin without asking first, it is somebody else's page.
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::ThisMachine);

    let unasked: [(&[(&str, &str)], &str); 4] = [
        (&[("origin", "null")], ""),
        (&[("origin", "null"), ("content-type", "text/plain")], "quit"),
        (&[("origin", "null"), ("content-type", "text/plain;charset=UTF-8")], ""),
        (&[("origin", "null"), ("content-type", "application/x-www-form-urlencoded")], "a=b"),
    ];
    for (headers, body) in unasked {
        let status = quit_request(&app, Method::POST, headers, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?} {body:?}");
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

#[tokio::test]
async fn a_read_from_its_own_page_never_quits_it() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.bare());
    state.quit.offer();
    let app = serve(&state, Reach::ThisMachine);

    let own_page: &[(&str, &str)] =
        &[("sec-fetch-site", "same-origin"), ("origin", "http://127.0.0.1:8420")];
    for method in [Method::GET, Method::HEAD] {
        let status = quit_request(&app, method.clone(), own_page, "").await;
        assert_eq!(status, StatusCode::OK, "{method}");
    }
    assert!(!was_asked(&state, NOT_GIVEN).await, "a read from Settings asked to quit");
}
