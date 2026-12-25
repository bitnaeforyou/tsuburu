//! Getting a written file off the machine: what is refused, and what is said.
//!
//! Nothing here lets a request reach the platform itself. Handing a file over
//! on a computer opens the file manager, and a test suite that opens windows
//! on the machine running it is not one anybody can run while working - so
//! every case stops at a refusal, and existence is checked before the
//! platform is asked, which is what makes that possible.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

fn app(shards: Option<std::path::PathBuf>) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let mut state = AppState::full(fetcher, cfg, None, None);
    if let Some(dir) = shards {
        state = state.with_shards_dir(dir);
    }
    router(Arc::new(state), Reach::ThisMachine)
}

/// As [`app`], with a dialogue index kept beside the shard folder.
fn app_with_index(shards: &std::path::Path) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let store = tsuburu_dialogue::DialogueStore::open(shards.join("dialogue.redb")).unwrap();
    let state = AppState::full(fetcher, cfg, None, None)
        .with_dialogue(Arc::new(store))
        .with_shards_dir(shards.to_path_buf());
    router(Arc::new(state), Reach::ThisMachine)
}

async fn call(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: Body,
) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// The interface asks this before it offers anything, so it has to answer on
/// every platform rather than only where there is something to do.
#[tokio::test]
async fn the_machine_says_what_it_does_with_a_written_file() {
    let (status, body) = call(app(None), "GET", "/api/handoff", Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    let said = body["handoff"].as_str().unwrap();
    assert!(matches!(said, "share" | "reveal" | "none"), "{said}");
    // A computer shows a file where it is; only a phone has to send it.
    assert_eq!(
        said,
        if cfg!(any(target_os = "android", target_os = "ios")) { "share" } else { "reveal" }
    );
}

#[tokio::test]
async fn a_name_that_is_a_path_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["../escaped.json", "sub/escaped.json", "..", ""] {
        let uri = format!("/api/handoff?name={}", urlencoding(name));
        let (status, _) = call(app(Some(dir.path().into())), "POST", &uri, Body::from("{}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name} was taken");
    }
    // Nothing was written on the way to any of those refusals.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn an_empty_body_is_refused_rather_than_written() {
    let dir = tempfile::tempdir().unwrap();
    let (status, body) = call(
        app(Some(dir.path().into())),
        "POST",
        "/api/handoff?name=tsuburu-backup.json",
        Body::empty(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().contains("nothing"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn only_a_shard_name_names_a_shard() {
    let dir = tempfile::tempdir().unwrap();
    let body = serde_json::json!({ "names": ["../library.redb"] }).to_string();
    let request = Request::builder()
        .method("POST")
        .uri("/api/dialogue/shards/hand-over")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap();
    let response = app(Some(dir.path().into())).oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// A well-formed name of a file no export recorded stops before the platform
/// is asked, whether the file is there or not, which is why handing over can
/// be tested at all.
#[tokio::test]
async fn a_shard_tsuburu_did_not_export_is_not_handed_over() {
    let dir = tempfile::tempdir().unwrap();
    let present = "dialogue-1-2-0123456789abcdef.tsd";
    std::fs::write(dir.path().join(present), b"copied in").unwrap();
    for name in [present, "dialogue-3-4-0123456789abcdef.tsd"] {
        let body = serde_json::json!({ "names": [name] }).to_string();
        let request = Request::builder()
            .method("POST")
            .uri("/api/dialogue/shards/hand-over")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        let response = app_with_index(dir.path()).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            json["message"].as_str().unwrap().contains("not a shard tsuburu exported"),
            "{json}"
        );
    }
}

/// Only what an export recorded is offered: a file named like a shard that
/// no export wrote, and everything else in the folder, are not listed.
#[tokio::test]
async fn a_shard_named_file_no_export_wrote_is_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("dialogue-100-199-fedcba9876543210.tsd"), b"not ours").unwrap();
    std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();

    let (status, body) =
        call(app_with_index(dir.path()), "GET", "/api/dialogue/shards", Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["files"], serde_json::json!([]));
}

fn urlencoding(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Checked before the name, so the name here is one that is refused anyway and
/// no case can reach the platform even if this check were gone.
#[tokio::test]
async fn a_file_is_taken_only_as_raw_bytes() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [Some("text/plain"), Some("application/x-www-form-urlencoded"), None] {
        let mut request =
            Request::builder().method("POST").uri("/api/handoff?name=..%2Fescaped.json");
        if let Some(kind) = kind {
            request = request.header(header::CONTENT_TYPE, kind);
        }
        let request = request.body(Body::from("{}")).unwrap();
        let response = app(Some(dir.path().into())).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{kind:?}");
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(json["message"].as_str().unwrap().contains("octet-stream"), "{kind:?}: {json}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
