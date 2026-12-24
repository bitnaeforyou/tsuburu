//! The update panel's own setting: whether tsuburu asks for a newer version
//! as it starts.
//!
//! Nothing here asks: a build from a checkout has nowhere to ask, and the
//! tests only read what the startup paths would decide.

#[allow(dead_code, reason = "each test binary uses a different part of the fixture")]
mod support;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use support::{Fixture, app, send};
use tower::ServiceExt;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router, update};

async fn put_json(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::PUT)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_check_at_start_is_on_by_default() {
    let fixture = Fixture::new().await;
    let state = fixture.with_library(fixture.library());
    assert!(update::start_check_enabled(&state));

    let reply = send(&app(state), Method::GET, "/api/update").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json()["check_at_start"], json!(true));
}

#[tokio::test]
async fn turning_it_off_is_kept_for_the_next_start() {
    let fixture = Fixture::new().await;
    {
        let app = app(fixture.with_library(fixture.library()));
        let (status, body) =
            put_json(&app, "/api/update/settings", json!({ "check_at_start": false })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["check_at_start"], json!(false), "{body}");
        // The answer is the whole update state, so the panel redraws from it.
        assert!(body["state"].is_string(), "{body}");
    }

    // A new state over the same library is the next start.
    let state = fixture.with_library(fixture.library());
    assert!(!update::start_check_enabled(&state));
    let reply = send(&app(state), Method::GET, "/api/update").await;
    assert_eq!(reply.json()["check_at_start"], json!(false));
}

#[tokio::test]
async fn turning_it_off_leaves_the_update_unasked() {
    let fixture = Fixture::new().await;
    let library = fixture.library();
    library.set_checks_for_updates_at_start(false).unwrap();
    let state = Arc::new(fixture.with_library(library));

    assert!(!update::ask_at_start(&state), "the switch is off, so the start must not ask");

    let reply = send(&app_of(&state), Method::GET, "/api/update").await;
    assert_eq!(reply.json()["state"], json!("idle"));
}

#[tokio::test]
async fn left_on_the_start_asks() {
    let fixture = Fixture::new().await;
    let state = Arc::new(fixture.with_library(fixture.library()));

    assert!(update::ask_at_start(&state), "the switch is on, so the start must ask");
}

#[tokio::test]
async fn without_a_library_it_still_asks_and_cannot_be_turned_off() {
    // The library failing to open is no reason to stop hearing about the
    // version that may fix it.
    let fixture = Fixture::new().await;
    let state = fixture.bare();
    assert!(update::start_check_enabled(&state));

    let (status, body) =
        put_json(&app(state), "/api/update/settings", json!({ "check_at_start": false })).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!("no_library"), "{body}");
}

#[tokio::test]
async fn the_setting_takes_nothing_but_the_switch() {
    let fixture = Fixture::new().await;
    let app = app(fixture.with_library(fixture.library()));
    let (status, _) =
        put_json(&app, "/api/update/settings", json!({ "check_at_start": "no" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = put_json(&app, "/api/update/settings", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

fn app_of(state: &Arc<AppState>) -> Router {
    router(Arc::clone(state), Reach::ThisMachine)
}
