//! 즐겨찾기와 읽음 기록 API. 네트워크를 타지 않는다.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

fn app_with_library(dir: &tempfile::TempDir) -> axum::Router {
    let store = tsuburu_store::Store::open(dir.path().join("test.redb")).unwrap();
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
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    let request = match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json.to_string()))
            .unwrap(),
        None => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::empty()).unwrap()
        }
    };
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

fn summary() -> serde_json::Value {
    serde_json::json!({
        "title": "Test Gallery",
        "language": "japanese",
        "kind": "doujinshi",
        "pages": 20,
        "thumbnail_hash": "a".repeat(64),
    })
}

#[tokio::test]
async fn favorites_can_be_added_listed_and_removed() {
    let dir = tempfile::tempdir().unwrap();

    let (status, body) =
        call(app_with_library(&dir), "PUT", "/api/favorites/42", Some(summary())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], 42);
    assert_eq!(body["title"], "Test Gallery");

    let (status, body) = call(app_with_library(&dir), "GET", "/api/favorites", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["pages"], 20);

    let (status, body) = call(app_with_library(&dir), "DELETE", "/api/favorites/42", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["removed"], true);

    let (_, body) = call(app_with_library(&dir), "GET", "/api/favorites", None).await;
    assert!(body["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn progress_is_stored_and_returned() {
    let dir = tempfile::tempdir().unwrap();
    let mut body = summary();
    body["page"] = serde_json::json!(7);

    let (status, stored) = call(app_with_library(&dir), "PUT", "/api/history/9", Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored["last_page"], 7);

    let (_, listed) = call(app_with_library(&dir), "GET", "/api/history", None).await;
    assert_eq!(listed["items"][0]["id"], 9);
    assert_eq!(listed["items"][0]["last_page"], 7);
}

#[tokio::test]
async fn clearing_history_keeps_favorites() {
    let dir = tempfile::tempdir().unwrap();
    let mut progress = summary();
    progress["page"] = serde_json::json!(1);

    call(app_with_library(&dir), "PUT", "/api/favorites/5", Some(summary())).await;
    call(app_with_library(&dir), "PUT", "/api/history/5", Some(progress)).await;

    let (status, _) = call(app_with_library(&dir), "DELETE", "/api/history", None).await;
    assert_eq!(status, StatusCode::OK);

    let (_, history) = call(app_with_library(&dir), "GET", "/api/history", None).await;
    assert!(history["items"].as_array().unwrap().is_empty());

    let (_, favorites) = call(app_with_library(&dir), "GET", "/api/favorites", None).await;
    assert_eq!(favorites["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn library_endpoints_report_a_storage_error_when_unavailable() {
    let (status, body) = call(app_without_library(), "GET", "/api/favorites", None).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["error"], "storage");
    assert!(
        body["message"].as_str().unwrap().contains("favorites and history are disabled"),
        "the message must say what stopped working: {body}"
    );
}

/// A cover's hash becomes an address the screen asks this server for, so a
/// value that is not a hash - from an old backup, or anywhere else - is kept
/// out rather than failing the whole restore.
#[tokio::test]
async fn a_cover_that_is_not_a_hash_is_dropped_and_the_rest_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut body = summary();
    body["thumbnail_hash"] = serde_json::json!("../api/cards?ids=1,2&x=");

    let (status, stored) =
        call(app_with_library(&dir), "PUT", "/api/favorites/42", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored["thumbnail_hash"], serde_json::Value::Null);
    assert_eq!(stored["title"], "Test Gallery");

    body["page"] = serde_json::json!(3);
    let (status, stored) = call(app_with_library(&dir), "PUT", "/api/history/42", Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored["thumbnail_hash"], serde_json::Value::Null);
    assert_eq!(stored["last_page"], 3);
}

#[tokio::test]
async fn a_cover_that_is_a_hash_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (_, stored) =
        call(app_with_library(&dir), "PUT", "/api/favorites/42", Some(summary())).await;
    assert_eq!(stored["thumbnail_hash"], "a".repeat(64));
}

/// Rows written before the check existed are answered without the bad value.
#[tokio::test]
async fn a_cover_stored_before_it_was_checked_is_not_handed_back() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = tsuburu_store::Store::open(dir.path().join("test.redb")).unwrap();
        let summary = tsuburu_store::Summary {
            id: 7,
            title: Some("Old".into()),
            language: None,
            kind: None,
            pages: 1,
            thumbnail_hash: Some("../api/words?q=x&".into()),
            wide: false,
        };
        store.add_favorite(summary.clone()).unwrap();
        store.record_progress(summary, 0).unwrap();
    }
    for uri in ["/api/favorites", "/api/history"] {
        let (status, body) = call(app_with_library(&dir), "GET", uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"][0]["title"], "Old", "{uri}");
        assert_eq!(body["items"][0]["thumbnail_hash"], serde_json::Value::Null, "{uri}");
    }
}

/// Real titles are a few hundred bytes at most; a restored file is what
/// could send more, and it is refused rather than stored.
#[tokio::test]
async fn a_summary_field_past_its_limit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let too_long =
        [("title", "가".repeat(1366)), ("language", "j".repeat(65)), ("kind", "d".repeat(65))];
    for (field, value) in too_long {
        let mut body = summary();
        body[field] = serde_json::Value::String(value);
        let (status, _) =
            call(app_with_library(&dir), "PUT", "/api/favorites/42", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "favorite with long {field}");

        body["page"] = serde_json::json!(3);
        let (status, _) = call(app_with_library(&dir), "PUT", "/api/history/42", Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "progress with long {field}");
    }
    let (_, body) = call(app_with_library(&dir), "GET", "/api/favorites", None).await;
    assert!(body["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_summary_at_its_limits_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut body = summary();
    body["title"] = serde_json::Value::String("가".repeat(1365));
    body["language"] = serde_json::Value::String("j".repeat(64));
    body["kind"] = serde_json::Value::String("d".repeat(64));
    let (status, _) = call(app_with_library(&dir), "PUT", "/api/favorites/42", Some(body)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn an_artist_name_past_its_limit_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("/api/artists/{}/follow", "a".repeat(257));
    let (status, _) = call(app_with_library(&dir), "PUT", &long, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let at_limit = format!("/api/artists/{}/follow", "a".repeat(256));
    let (status, _) = call(app_with_library(&dir), "PUT", &at_limit, None).await;
    assert_eq!(status, StatusCode::OK);
}

/// A library from before the reading history had a file of its own: the
/// rows sit in a `history` table inside it, as 0.6.19 wrote them.
fn library_with_history_inside(dir: &tempfile::TempDir, ids: &[i32]) {
    const HISTORY: redb::TableDefinition<i32, &str> = redb::TableDefinition::new("history");
    let db = redb::Database::create(dir.path().join("test.redb")).unwrap();
    let tx = db.begin_write().unwrap();
    {
        let mut table = tx.open_table(HISTORY).unwrap();
        for (seen, id) in ids.iter().enumerate() {
            let row = serde_json::json!({
                "id": id,
                "title": format!("Read {id}"),
                "pages": 20,
                "last_seen_at": 1_000 + seen as u64,
                "last_page": 3,
            });
            table.insert(*id, row.to_string().as_str()).unwrap();
        }
    }
    tx.commit().unwrap();
}

fn history_rows(file: &std::path::Path) -> Option<Vec<i32>> {
    use redb::ReadableTable;
    const HISTORY: redb::TableDefinition<i32, &str> = redb::TableDefinition::new("history");
    let db = redb::Database::open(file).unwrap();
    let tx = db.begin_read().unwrap();
    let table = match tx.open_table(HISTORY) {
        Ok(table) => table,
        Err(redb::TableError::TableDoesNotExist(_)) => return None,
        Err(error) => panic!("{error}"),
    };
    Some(table.iter().unwrap().map(|row| row.unwrap().0.value()).collect())
}

/// The app's own backup reads history through `GET /api/history` and puts
/// it back through `PUT /api/history/{id}`; both have to reach the history
/// file once the library has moved its rows there.
#[tokio::test]
async fn a_backup_after_the_history_moved_carries_it_and_a_restore_puts_it_back() {
    let old = tempfile::tempdir().unwrap();
    library_with_history_inside(&old, &[11, 12]);

    let (status, backup) = call(app_with_library(&old), "GET", "/api/history", None).await;
    assert_eq!(status, StatusCode::OK);
    let items = backup["items"].as_array().unwrap();
    let mut ids: Vec<i64> = items.iter().map(|item| item["id"].as_i64().unwrap()).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![11, 12], "the backup holds the moved history");
    assert_eq!(history_rows(&old.path().join("test.redb")), None);

    let new = tempfile::tempdir().unwrap();
    for item in items {
        let id = item["id"].as_i64().unwrap();
        let mut body = summary();
        body["title"] = item["title"].clone();
        body["page"] = item["last_page"].clone();
        let (status, _) =
            call(app_with_library(&new), "PUT", &format!("/api/history/{id}"), Some(body)).await;
        assert_eq!(status, StatusCode::OK);
    }

    let mut restored = history_rows(&new.path().join(tsuburu_store::HISTORY_FILE)).unwrap();
    restored.sort_unstable();
    assert_eq!(restored, vec![11, 12]);
    assert_eq!(history_rows(&new.path().join("test.redb")), None, "nothing lands in the library");
    let (_, listed) = call(app_with_library(&new), "GET", "/api/history", None).await;
    assert_eq!(listed["items"][0]["last_page"], 3);
}
