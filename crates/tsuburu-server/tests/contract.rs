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
use tsuburu_dialogue::PageText;
use tsuburu_store::Summary;

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let reply = send(app, Method::GET, uri).await;
    (reply.status, reply.json())
}

async fn assert_get(app: &Router, uri: &str, status: StatusCode, body: Value) {
    assert_eq!(get(app, uri).await, (status, body), "GET {uri}");
}

/// Takes out a field whose value is the clock's, after checking it is a
/// number of seconds.
fn without_time(mut row: Value, field: &str) -> Value {
    let taken = row.as_object_mut().unwrap().remove(field);
    assert!(taken.as_ref().is_some_and(Value::is_u64), "{field}: {taken:?}");
    row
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
    assert_eq!(without_time(body["items"][0].clone(), "added_at"), row);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);

    let (status, body) = get(&app, "/api/history").await;
    assert_eq!(status, StatusCode::OK);
    let mut history = row.clone();
    history["last_page"] = json!(3);
    assert_eq!(without_time(body["items"][0].clone(), "last_seen_at"), history);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);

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
    dialogue
        .complete(
            5,
            &[PageText {
                page: 0, lines: vec!["구급차라도 부르는 게 좋겠어요".into()]
            }],
        )
        .unwrap();
    let app = app(fixture.bare().with_dialogue(dialogue));
    let counts = json!({ "pending": 0, "done": 1, "failed": 0 });

    let mut status_body = json!({ "supported": true, "recognition": false, "counts": counts });
    if let Some(note) = tsuburu_ocr::platform_note() {
        status_body["note"] = json!(note);
    }
    assert_get(&app, "/api/dialogue/status", StatusCode::OK, status_body).await;

    let (status, body) = get(&app, "/api/dialogue/search?q=구급차").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);
    assert_eq!(body["reachable"], 1);
    assert_eq!(body["counts"], counts);
    assert_eq!(body["narrowed"], false);
    let hit = &body["hits"][0];
    assert_eq!(
        (&hit["gallery_id"], &hit["page"], &hit["exact"]),
        (&json!(5), &json!(0), &json!(true))
    );
    assert_eq!(hit["snippet"], json!(["구급차라도 부르는 게 좋겠어요"]));
    assert!(hit["score"].is_number(), "{hit}");

    let (status, body) = get(&app, "/api/dialogue/stored?reading_only=false").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((&body["total"], &body["vectors"]), (&json!(1), &json!(0)));
    assert!(body["bytes"].is_u64(), "{body}");
    let item = &body["items"][0];
    assert_eq!(
        (&item["id"], &item["pages"], &item["lines"], &item["from_reading"], &item["imported"]),
        (&json!(5), &json!(1), &json!(1), &json!(false), &json!(false))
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

#[tokio::test]
async fn the_shard_directory_lists_and_serves_shard_files_only() {
    let fixture = Fixture::new().await;
    let shards = fixture.shards_dir();
    std::fs::create_dir(&shards).unwrap();
    std::fs::write(shards.join(SHARD), b"abc").unwrap();
    std::fs::write(shards.join("notes.txt"), b"not a shard").unwrap();
    let app = app(fixture.bare().with_shards_dir(shards.clone()));

    assert_get(
        &app,
        "/api/dialogue/shards",
        StatusCode::OK,
        json!({
            "directory": shards.display().to_string(),
            "files": [{ "name": SHARD, "bytes": 3, "galleries": 0 }],
        }),
    )
    .await;

    let reply = send(&app, Method::GET, &format!("/api/dialogue/shards/{SHARD}")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(&reply.body[..], b"abc");
    assert_eq!(reply.headers[header::CONTENT_TYPE], "application/octet-stream");
    assert_eq!(
        reply.headers[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"{SHARD}\"").as_str()
    );
}

#[tokio::test]
async fn downloads_answer_from_their_store() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare().with_downloads(fixture.downloads()));
    assert_get(&app, "/api/downloads", StatusCode::OK, json!({ "items": [], "bytes": 0 })).await;
    assert_get(
        &app,
        "/api/downloads/1",
        StatusCode::BAD_REQUEST,
        json!({ "error": "bad_request", "message": "that gallery has not been downloaded" }),
    )
    .await;
}

#[tokio::test]
async fn platform_and_build_answers_keep_their_shape() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());

    let (status, body) = get(&app, "/api/model").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["supported"], false);
    assert!(body["state"].is_string(), "{body}");
    assert!(body["kept"].is_boolean(), "{body}");
    assert!(body["bytes"].is_u64(), "{body}");

    let (status, body) = get(&app, "/api/update").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["here"], tsuburu_update::HERE);
    assert_eq!(body["platform"], std::env::consts::OS);
    assert!(body["published"].is_boolean(), "{body}");
    assert!(body["state"].is_string(), "{body}");

    let handoff = json!({ "handoff": serde_json::to_value(tsuburu_host::handoff()).unwrap() });
    assert_get(&app, "/api/handoff", StatusCode::OK, handoff).await;
}
