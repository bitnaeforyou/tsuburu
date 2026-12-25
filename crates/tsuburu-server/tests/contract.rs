//! The exact bodies the interface reads, for the routes that answer from the
//! stores alone.
//!
//! Every value compared literally is a fixed string or the data a test put
//! in; anything that depends on the platform, the build or the clock is
//! checked by its shape, or against the same source the server reads it
//! from, so these hold on every OS and across version bumps. No request here
//! reaches hitomi, the model, the updater, the corpus or the platform's
//! hand-over.

#[allow(dead_code, reason = "each test binary uses a different part of the fixture")]
mod support;

use axum::Router;
use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use support::{Fixture, app, send};
use tsuburu_dialogue::{PageText, Priority};
use tsuburu_store::Summary;

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let reply = send(app, Method::GET, uri).await;
    (reply.status, reply.json())
}

async fn assert_get(app: &Router, uri: &str, status: StatusCode, body: Value) {
    assert_eq!(get(app, uri).await, (status, body), "GET {uri}");
}

/// Checks that a taken-out value has the kind the field should hold.
type IsKind = fn(&Value) -> bool;

/// Takes out a field whose value is the clock's, the build's or a score's,
/// after checking it has the expected kind.
fn without(mut row: Value, field: &str, is_kind: IsKind) -> Value {
    let taken = row.as_object_mut().unwrap().remove(field);
    assert!(taken.as_ref().is_some_and(is_kind), "{field}: {taken:?}");
    row
}

/// Takes out the volatile fields of the first item of `list` in `body`.
fn without_in_first(mut body: Value, list: &str, fields: &[(&str, IsKind)]) -> Value {
    let mut item = body[list][0].take();
    for (field, is_kind) in fields {
        item = without(item, field, *is_kind);
    }
    body[list][0] = item;
    body
}

const SHARD: &str = "dialogue-1-2-0123456789abcdef.tsd";

#[tokio::test]
async fn without_a_library_its_routes_say_so() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    let no_library = json!({
        "error": "storage",
        "message": "the local library is unavailable, so favorites and history are disabled",
        "code": "no_library",
    });
    for uri in
        ["/api/favorites", "/api/folders", "/api/history", "/api/kept", "/api/hidden", "/api/home"]
    {
        assert_get(&app, uri, StatusCode::INTERNAL_SERVER_ERROR, no_library.clone()).await;
    }
    assert_get(&app, "/api/traces", StatusCode::INTERNAL_SERVER_ERROR, no_library).await;
    assert_get(
        &app,
        "/api/artists/following",
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "error": "storage",
            "message": "the local library is unavailable, so following is disabled",
            "code": "no_library",
        }),
    )
    .await;
}

#[tokio::test]
async fn without_a_dialogue_index_its_routes_say_so() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    let no_dialogue = json!({
        "error": "unsupported",
        "message": "the dialogue index could not be opened",
        "code": "no_dialogue",
    });
    for uri in [
        "/api/dialogue/search?q=word",
        "/api/dialogue/phrase?q=word",
        "/api/dialogue/stored",
        "/api/dialogue/pack",
        "/api/dialogue/pack/check",
    ] {
        assert_get(&app, uri, StatusCode::NOT_IMPLEMENTED, no_dialogue.clone()).await;
    }
    assert_get(
        &app,
        "/api/dialogue/status",
        StatusCode::OK,
        json!({ "supported": false, "recognition": false }),
    )
    .await;
    assert_get(
        &app,
        "/api/dialogue/corpus",
        StatusCode::OK,
        json!({ "available": false, "taken": 0, "state": "idle" }),
    )
    .await;
}

#[tokio::test]
async fn without_a_shard_directory_its_routes_say_so() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    let no_directory = json!({
        "error": "storage",
        "message": "no directory is configured for dialogue shards",
        "code": "index_storage",
    });
    for uri in ["/api/dialogue/shards".to_string(), format!("/api/dialogue/shards/{SHARD}")] {
        assert_get(&app, &uri, StatusCode::INTERNAL_SERVER_ERROR, no_directory.clone()).await;
    }
}

#[tokio::test]
async fn without_downloads_their_routes_say_so() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    let no_downloads = json!({
        "error": "storage",
        "message": "downloads are unavailable: the store could not be opened",
    });
    for uri in ["/api/downloads", "/api/downloads/search?q=word", "/api/downloads/1"] {
        assert_get(&app, uri, StatusCode::INTERNAL_SERVER_ERROR, no_downloads.clone()).await;
    }
}

#[tokio::test]
async fn without_a_metadata_snapshot_or_keywords_their_routes_say_so() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    assert_get(&app, "/api/meta/status", StatusCode::OK, json!({ "available": false })).await;
    assert_get(
        &app,
        "/api/meta/search?q=word",
        StatusCode::NOT_IMPLEMENTED,
        json!({
            "error": "unsupported",
            "message": "no metadata snapshot has been imported (tsuburu import-meta <data.db>)",
            "code": "import_meta",
        }),
    )
    .await;
    assert_get(
        &app,
        "/api/keywords/search?q=word",
        StatusCode::NOT_IMPLEMENTED,
        json!({
            "error": "unsupported",
            "message": "no keywords have been imported (tsuburu import-keywords <graph.csv>)",
            "code": "import_keywords",
        }),
    )
    .await;
    assert_get(&app, "/api/keywords/1", StatusCode::OK, json!({ "id": 1, "words": [] })).await;
    assert_get(&app, "/api/keywords/1/near", StatusCode::OK, json!([])).await;
}

#[tokio::test]
async fn the_library_answers_with_what_was_put_in_it() {
    let fixture = Fixture::new().await;
    let library = fixture.library();
    let summary = Summary {
        id: 7,
        title: Some("A title".into()),
        language: Some("korean".into()),
        kind: Some("manga".into()),
        pages: 12,
        thumbnail_hash: None,
        wide: false,
    };
    library.add_favorite(summary.clone()).unwrap();
    library.record_progress(summary, 3).unwrap();
    library.add_folder("shelf").unwrap();
    library.set_hidden_tags(&["female:glasses".into()]).unwrap();
    library.set_home_tags(&["language:korean".into()]).unwrap();
    library.remember_search("glasses").unwrap();
    library.mark_scroll("home", 120).unwrap();
    library.follow_artist("someone").unwrap();
    library.remember_cards([(7, "{}")]).unwrap();
    let app = app(fixture.with_library(library));

    let row = json!({
        "id": 7,
        "title": "A title",
        "language": "korean",
        "kind": "manga",
        "pages": 12,
        "thumbnail_hash": null,
        "wide": false,
    });
    let (status, body) = get(&app, "/api/favorites").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        without_in_first(body, "items", &[("added_at", Value::is_u64)]),
        json!({ "items": [row] })
    );

    let (status, body) = get(&app, "/api/history").await;
    assert_eq!(status, StatusCode::OK);
    let mut history = row.clone();
    history["last_page"] = json!(3);
    assert_eq!(
        without_in_first(body, "items", &[("last_seen_at", Value::is_u64)]),
        json!({ "items": [history] })
    );

    assert_get(&app, "/api/folders", StatusCode::OK, json!([{ "name": "shelf", "works": 0 }]))
        .await;
    assert_get(&app, "/api/hidden", StatusCode::OK, json!({ "tags": ["female:glasses"] })).await;
    assert_get(&app, "/api/home", StatusCode::OK, json!({ "tags": ["language:korean"] })).await;
    assert_get(&app, "/api/kept", StatusCode::OK, json!({ "cards": 1 })).await;
    assert_get(
        &app,
        "/api/traces",
        StatusCode::OK,
        json!({ "searches": ["glasses"], "results": [], "scroll": [["home", 120]] }),
    )
    .await;
    assert_get(
        &app,
        "/api/artists/following",
        StatusCode::OK,
        json!([{ "name": "someone", "works": 0, "recent": [] }]),
    )
    .await;
}

#[tokio::test]
async fn the_dialogue_index_answers_with_what_was_put_in_it() {
    let fixture = Fixture::new().await;
    let dialogue = fixture.dialogue();
    dialogue.enqueue(&[5], Priority::Background).unwrap();
    assert_eq!(
        dialogue
            .complete(
                5,
                &[PageText {
                    page: 0, lines: vec!["자전거라도 빌리는 게 낫겠어요".into()]
                }],
            )
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );
    let app = app(fixture.bare().with_dialogue(dialogue));
    let counts = json!({ "pending": 0, "done": 1, "failed": 0 });

    let mut status_body = json!({ "supported": true, "recognition": false, "counts": counts });
    if let Some(note) = tsuburu_ocr::platform_note() {
        status_body["note"] = json!(note);
    }
    assert_get(&app, "/api/dialogue/status", StatusCode::OK, status_body).await;

    // "자전거", percent-encoded as the interface sends it.
    let (status, body) = get(&app, "/api/dialogue/search?q=%EC%9E%90%EC%A0%84%EA%B1%B0").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        without_in_first(body, "hits", &[("score", Value::is_number)]),
        json!({
            "hits": [{
                "gallery_id": 5,
                "page": 0,
                "exact": true,
                "snippet": ["자전거라도 빌리는 게 낫겠어요"],
            }],
            "total": 1,
            "reachable": 1,
            "counts": counts,
            "narrowed": false,
        })
    );

    let (status, body) = get(&app, "/api/dialogue/stored?reading_only=false").await;
    assert_eq!(status, StatusCode::OK);
    let body = without(
        without_in_first(
            body,
            "items",
            &[("bytes", Value::is_u64), ("finished_at", Value::is_u64)],
        ),
        "bytes",
        Value::is_u64,
    );
    assert_eq!(
        body,
        json!({
            "items": [{
                "id": 5,
                "pages": 1,
                "lines": 1,
                "from_reading": false,
                "imported": false,
            }],
            "total": 1,
            "vectors": 0,
            "unlisted": 0,
            "withheld": 0,
        })
    );

    assert_get(
        &app,
        "/api/dialogue/pack",
        StatusCode::OK,
        json!({ "url": "", "model": tsuburu_embed::embedder::INDEX_MODEL }),
    )
    .await;

    let (status, body) = get(&app, "/api/dialogue/corpus").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["available"].is_boolean(), "{body}");
    assert_eq!((&body["taken"], &body["state"]), (&json!(0), &json!("idle")));
}

#[tokio::test]
async fn phrase_search_says_when_meaning_search_is_not_offered() {
    let fixture = Fixture::new().await;
    let state = fixture.bare().with_dialogue(fixture.dialogue());
    state.model.set_meaning_search_offered(false);
    assert_get(
        &app(state),
        "/api/dialogue/phrase?q=word",
        StatusCode::NOT_IMPLEMENTED,
        json!({
            "error": "unsupported",
            "message": "meaning search is not offered in this version",
            "code": "no_embedder",
        }),
    )
    .await;
}

/// Only a file an export recorded is listed and served; a file named like a
/// shard that no export wrote, and anything else in the folder, is neither.
#[tokio::test]
async fn the_shard_directory_lists_and_serves_only_what_an_export_wrote() {
    let fixture = Fixture::new().await;
    let dialogue = fixture.dialogue();
    dialogue.enqueue(&[777_000_401], Priority::Background).unwrap();
    let page = PageText { page: 0, lines: vec!["내보낸 줄".into()] };
    assert_eq!(
        dialogue.complete(777_000_401, &[page]).unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );
    let shards = fixture.shards_dir();
    std::fs::create_dir(&shards).unwrap();
    std::fs::write(shards.join(SHARD), b"abc").unwrap();
    std::fs::write(shards.join("notes.txt"), b"not a shard").unwrap();
    let app = app(fixture.bare().with_dialogue(dialogue).with_shards_dir(shards.clone()));
    let directory = shards.display().to_string();

    assert_get(
        &app,
        "/api/dialogue/shards",
        StatusCode::OK,
        json!({ "directory": directory, "files": [], "removed": 0, "withdrawn": 0 }),
    )
    .await;
    let reply = send(&app, Method::GET, &format!("/api/dialogue/shards/{SHARD}")).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    let (status, old) = get(&app, "/api/dialogue/old-shards").await;
    assert_eq!(status, StatusCode::OK);
    let counted = without(old["files"][0].clone(), "modified", Value::is_string);
    assert_eq!(counted, json!({ "name": SHARD, "bytes": 3 }));
    assert_eq!(old["files"].as_array().map(Vec::len), Some(1), "{old}");

    let request = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/api/dialogue/export")
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(r#"{"background_only":false}"#))
        .unwrap();
    let exported = tower::ServiceExt::oneshot(app.clone(), request).await.unwrap();
    assert_eq!(exported.status(), StatusCode::OK);
    let (status, listed) = get(&app, "/api/dialogue/shards").await;
    assert_eq!(status, StatusCode::OK);
    let file = &listed["files"][0];
    let name = file["name"].as_str().unwrap().to_string();
    let bytes = std::fs::read(shards.join(&name)).unwrap();
    assert_eq!(
        listed,
        json!({
            "directory": directory,
            "files": [{ "name": name, "bytes": bytes.len(), "galleries": 0 }],
            "removed": 0,
            "withdrawn": 0,
        })
    );

    let reply = send(&app, Method::GET, &format!("/api/dialogue/shards/{name}")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(&reply.body[..], &bytes[..]);
    assert_eq!(reply.headers[header::CONTENT_TYPE], "application/octet-stream");
    assert_eq!(
        reply.headers[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"{name}\"").as_str()
    );
}

#[tokio::test]
async fn downloads_answer_from_their_store() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare().with_downloads(fixture.downloads()));
    assert_get(&app, "/api/downloads", StatusCode::OK, json!({ "items": [], "bytes": 0 })).await;
    // Not downloaded is an answer, not a mistake in the request: every work
    // page asks, and a 400 for each one filled the console with errors.
    assert_get(&app, "/api/downloads/1", StatusCode::OK, json!(null)).await;
}

#[tokio::test]
async fn platform_and_build_answers_keep_their_shape() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());

    assert_get(
        &app,
        "/api/model",
        StatusCode::OK,
        json!({ "state": "off", "kept": false, "bytes": 0, "supported": false }),
    )
    .await;

    let (status, body) = get(&app, "/api/update").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["here"], tsuburu_update::HERE);
    // The container image reports itself instead of the system it runs on;
    // which one this run is depends on where the tests run.
    let platform = body["platform"].as_str().unwrap_or_default();
    assert!(platform == std::env::consts::OS || platform == "container", "{body}");
    assert!(body["published"].is_boolean(), "{body}");
    assert!(body["state"].is_string(), "{body}");

    let handoff = json!({ "handoff": serde_json::to_value(tsuburu_host::handoff()).unwrap() });
    assert_get(&app, "/api/handoff", StatusCode::OK, handoff).await;
}
