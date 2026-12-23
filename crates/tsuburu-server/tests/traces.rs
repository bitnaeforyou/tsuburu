//! Recent searches, kept result lists and scroll places, kept in the
//! history file. Nothing here reaches the network.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

fn app_with_library(dir: &tempfile::TempDir) -> axum::Router {
    let store = tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    router(
        Arc::new(AppState::with_store(fetcher, Config::default(), Some(store))),
        Reach::ThisMachine,
    )
}

fn app_without_library() -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    router(Arc::new(AppState::new(fetcher, Config::default())), Reach::ThisMachine)
}

async fn call(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |json| Body::from(json.to_string())))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn nothing_is_kept_at_first() {
    let dir = tempfile::tempdir().unwrap();
    let (status, body) = call(app_with_library(&dir), "GET", "/api/traces", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "searches": [], "results": [], "scroll": [] }));
}

#[tokio::test]
async fn recent_searches_are_remembered_and_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    for query in ["one", "two", "one"] {
        let (status, _) = call(
            app_with_library(&dir),
            "POST",
            "/api/traces/searches",
            Some(json!({ "query": query })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (_, body) = call(app_with_library(&dir), "GET", "/api/traces", None).await;
    assert_eq!(body["searches"], json!(["one", "two"]));

    let (status, body) =
        call(app_with_library(&dir), "DELETE", "/api/traces/searches?query=one", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["searches"], json!(["two"]));

    let (_, body) = call(app_with_library(&dir), "DELETE", "/api/traces/searches", None).await;
    assert_eq!(body["searches"], json!([]));
}

#[tokio::test]
async fn kept_results_and_scroll_places_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let rows = json!([["sections korean", { "ids": [1, 2], "scrollY": 300, "foundAt": 5 }]]);
    let (status, body) =
        call(app_with_library(&dir), "PUT", "/api/traces/results", Some(rows.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["kept"], 1);
    let (status, _) = call(
        app_with_library(&dir),
        "PUT",
        "/api/traces/scroll",
        Some(json!({ "key": "artist:someone", "y": 812.4 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, body) = call(app_with_library(&dir), "GET", "/api/traces", None).await;
    assert_eq!(body["results"], rows);
    assert_eq!(body["scroll"], json!([["artist:someone", 812]]));
}

#[tokio::test]
async fn an_import_joins_what_is_stored_and_a_second_one_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    call(app_with_library(&dir), "POST", "/api/traces/searches", Some(json!({ "query": "new" })))
        .await;
    let old = json!({
        "searches": ["old", "new"],
        "results": [["old", { "ids": [9] }]],
        "scroll": [["old screen", 40]],
    });
    let (status, first) =
        call(app_with_library(&dir), "POST", "/api/traces/import", Some(old.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["searches"], json!(["new", "old"]));
    assert_eq!(first["results"], old["results"]);
    assert_eq!(first["scroll"], old["scroll"]);

    let (_, second) = call(app_with_library(&dir), "POST", "/api/traces/import", Some(old)).await;
    assert_eq!(second, first);
    let (_, stored) = call(app_with_library(&dir), "GET", "/api/traces", None).await;
    assert_eq!(stored, first);
}

#[tokio::test]
async fn an_import_of_nothing_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (status, body) =
        call(app_with_library(&dir), "POST", "/api/traces/import", Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["searches"], json!([]));
}

#[tokio::test]
async fn an_import_with_a_results_list_past_its_bound_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let old = json!({
        "searches": ["old"],
        "results": [["big", "x".repeat(tsuburu_store::MAX_KEPT_RESULTS_BYTES + 1)]],
        "scroll": [["home", 40]],
    });
    assert!(old.to_string().len() < tsuburu_server::traces::IMPORT_BODY_LIMIT);
    let (status, body) =
        call(app_with_library(&dir), "POST", "/api/traces/import", Some(old)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["searches"], json!(["old"]));
    assert_eq!(body["results"], json!([]));
    assert_eq!(body["scroll"], json!([["home", 40]]));
}

#[tokio::test]
async fn what_is_out_of_bounds_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let refused = [
        ("POST", "/api/traces/searches", json!({ "query": "   " })),
        ("POST", "/api/traces/searches", json!({ "query": "x".repeat(1025) })),
        ("PUT", "/api/traces/results", json!([1, 2, 3, 4, 5, 6, 7])),
        ("PUT", "/api/traces/results", json!({ "not": "a list" })),
        ("PUT", "/api/traces/results", json!([["big", "x".repeat(1024 * 1024)]])),
        ("PUT", "/api/traces/scroll", json!({ "key": "k", "y": -5 })),
        ("PUT", "/api/traces/scroll", json!({ "key": "", "y": 5 })),
        ("PUT", "/api/traces/scroll", json!({ "key": "k".repeat(1025), "y": 5 })),
    ];
    for (method, uri, body) in refused {
        let (status, answer) = call(app_with_library(&dir), method, uri, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}: {answer}");
        assert_eq!(answer["error"], "bad_request");
    }
    let (_, body) = call(app_with_library(&dir), "GET", "/api/traces", None).await;
    assert_eq!(body, json!({ "searches": [], "results": [], "scroll": [] }));
}

#[tokio::test]
async fn without_a_library_every_route_says_so() {
    let routes = [
        ("GET", "/api/traces", None),
        ("POST", "/api/traces/searches", Some(json!({ "query": "q" }))),
        ("DELETE", "/api/traces/searches", None),
        ("PUT", "/api/traces/results", Some(json!([]))),
        ("PUT", "/api/traces/scroll", Some(json!({ "key": "k", "y": 1 }))),
        ("POST", "/api/traces/import", Some(json!({}))),
    ];
    for (method, uri, body) in routes {
        let (status, answer) = call(app_without_library(), method, uri, body).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{method} {uri}");
        assert_eq!(answer["error"], "storage");
        assert_eq!(answer["code"], "no_library");
    }
}

/// A history file redb refuses for its contents, after the library and the
/// history file have both been made once.
fn unreadable_history(dir: &tempfile::TempDir) {
    drop(tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap());
    let file = dir.path().join(tsuburu_store::HISTORY_FILE);
    let mut raw = std::fs::read(&file).unwrap();
    raw[64] = 0xEE;
    std::fs::write(&file, raw).unwrap();
}

#[tokio::test]
async fn with_the_history_file_unavailable_every_route_answers_its_error() {
    let dir = tempfile::tempdir().unwrap();
    unreadable_history(&dir);
    let routes = [
        ("GET", "/api/traces", None),
        ("POST", "/api/traces/searches", Some(json!({ "query": "q" }))),
        ("DELETE", "/api/traces/searches", None),
        ("PUT", "/api/traces/results", Some(json!([]))),
        ("PUT", "/api/traces/scroll", Some(json!({ "key": "k", "y": 1 }))),
        ("POST", "/api/traces/import", Some(json!({ "searches": ["q"] }))),
    ];
    for (method, uri, body) in routes {
        let (status, answer) = call(app_with_library(&dir), method, uri, body).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{method} {uri}");
        assert_eq!(answer["error"], "storage");
        let message = answer["message"].as_str().unwrap();
        assert!(message.contains(tsuburu_store::HISTORY_FILE), "{message}");
    }
    let (status, _) = call(app_with_library(&dir), "GET", "/api/favorites", None).await;
    assert_eq!(status, StatusCode::OK);
}
