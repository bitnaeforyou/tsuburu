//! Dialogue pipeline and API with a mock OCR. No network, no Vision.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_dialogue::{DialogueStore, Priority};
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_ocr::MockOcr;
use tsuburu_server::grinder::Grinder;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

fn grinder(dir: &tempfile::TempDir, ocr: MockOcr) -> Arc<Grinder> {
    let store = DialogueStore::open(dir.path().join("dialogue.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    // Point at a dead address: nothing here should need the network.
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    Arc::new(Grinder::new(fetcher, cfg, Arc::new(store), Arc::new(ocr)))
}

fn app(grinder: Option<Arc<Grinder>>) -> axum::Router {
    app_with_shards(grinder, None)
}

/// A phone: an index to read, and no way to add to it.
fn app_without_ocr(store: Arc<DialogueStore>) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let state = AppState::full(fetcher, cfg, None, None).with_dialogue(store);
    router(Arc::new(state), Reach::ThisMachine)
}

fn app_with_shards(
    grinder: Option<Arc<Grinder>>,
    shards: Option<std::path::PathBuf>,
) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let mut state = AppState::full(fetcher, cfg, None, grinder);
    if let Some(dir) = shards {
        state = state.with_shards_dir(dir);
    }
    router(Arc::new(state), Reach::ThisMachine)
}

async fn call(
    app: axum::Router,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let builder =
        Request::builder().method(method).uri(uri).header(header::CONTENT_TYPE, "application/json");
    let request = match body {
        Some(json) => builder.body(Body::from(json.to_string())).unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

#[tokio::test]
async fn recognised_pages_are_stored_in_reading_order() {
    let dir = tempfile::tempdir().unwrap();
    let g = grinder(&dir, MockOcr::saying(&["그럼", "자전거라도", "빌리는 게 낫겠어요"]));

    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    tx.send((1u16, b"page-one".to_vec())).await.unwrap();
    tx.send((0u16, b"page-zero".to_vec())).await.unwrap();
    drop(tx);

    let pages = g.recognise(&mut rx).await.unwrap();
    assert_eq!(pages.iter().map(|p| p.page).collect::<Vec<_>>(), vec![0, 1]);
    assert_eq!(pages[0].lines, vec!["그럼", "자전거라도", "빌리는 게 낫겠어요"]);

    g.store().enqueue(&[42], Priority::Background).unwrap();
    assert_eq!(g.store().complete(42, &pages).unwrap(), tsuburu_dialogue::Recorded::Stored);
    let hits = g.store().search("자전거라도 빌리는 게", 10).unwrap();
    assert_eq!(hits[0].gallery_id, 42);
    assert!(hits[0].exact);
}

#[tokio::test]
async fn a_gallery_whose_pages_all_fail_is_an_error_not_an_empty_success() {
    let dir = tempfile::tempdir().unwrap();
    let g = grinder(&dir, MockOcr { lines: vec![], fail: true });
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    tx.send((0u16, b"x".to_vec())).await.unwrap();
    drop(tx);
    assert!(g.recognise(&mut rx).await.is_err());
}

#[tokio::test]
async fn status_reports_unsupported_without_an_index() {
    let (status, body) = call(app(None), "GET", "/api/dialogue/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["supported"], false);

    let (status, body) = call(app(None), "GET", "/api/dialogue/search?q=x", None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(body["error"], "unsupported");
}

/// What a phone is: no recognition, and the index still searchable.
///
/// The two used to be one switch, and a platform that could not read pictures
/// was told it could not read text either - which is the whole of what the
/// published corpus is for.
#[tokio::test]
async fn a_platform_without_recognition_still_searches_what_is_in_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    store.enqueue(&[7], Priority::Background).unwrap();
    assert_eq!(
        store
            .complete(
                7,
                &[tsuburu_dialogue::PageText {
                    page: 1,
                    lines: vec!["자전거라도 빌리는 게 낫겠어요".into()],
                }],
            )
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );

    let (status, body) =
        call(app_without_ocr(Arc::clone(&store)), "GET", "/api/dialogue/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["supported"], true);
    assert_eq!(body["recognition"], false);
    // The sweep's panels have nothing to report, and the search screen reads
    // the counts to know the scope is worth offering.
    assert!(body["settings"].is_null());
    assert_eq!(body["counts"]["done"], 1);

    let (status, body) =
        call(app_without_ocr(Arc::clone(&store)), "GET", "/api/dialogue/search?q=자전거", None)
            .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["hits"][0]["gallery_id"], 7);

    // Adding to it from pictures is the one thing it cannot do, and says so.
    let (status, body) = call(
        app_without_ocr(store),
        "POST",
        "/api/dialogue/enqueue",
        Some(serde_json::json!({ "text": "7" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(body["code"], "no_recognition");
}

#[tokio::test]
async fn pasted_history_is_queued_ahead_of_everything() {
    let dir = tempfile::tempdir().unwrap();
    let g = grinder(&dir, MockOcr::default());
    g.store().enqueue(&[1], Priority::Background).unwrap();

    let body = serde_json::json!({
        "text": "https://hitomi.la/doujinshi/x-korean-777.html\n888",
    });
    let (status, response) =
        call(app(Some(Arc::clone(&g))), "POST", "/api/dialogue/enqueue", Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["found"], 2);
    assert_eq!(response["added"], 2);
    assert_eq!(g.store().next_pending().unwrap(), Some(777));
}

#[tokio::test]
async fn settings_round_trip_and_default_off() {
    let dir = tempfile::tempdir().unwrap();
    {
        let g = grinder(&dir, MockOcr::default());
        assert!(!g.settings().await.enabled);

        let body = serde_json::json!({
            "enabled": true, "language": "korean", "kinds": ["doujinshi"], "bytes_per_second": 1048576
        });
        let (status, _) =
            call(app(Some(Arc::clone(&g))), "PUT", "/api/dialogue/settings", Some(body)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(g.settings().await.enabled);
        assert_eq!(g.settings().await.kinds, vec!["doujinshi"]);
        // redb allows one open handle per file; release it before reopening.
    }

    // Persisted: a fresh grinder over the same store starts enabled.
    let store = DialogueStore::open(dir.path().join("dialogue.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let again =
        Grinder::new(fetcher, Config::default(), Arc::new(store), Arc::new(MockOcr::default()));
    assert!(again.settings().await.enabled);
}

#[tokio::test]
async fn search_api_returns_hits_with_counts() {
    let dir = tempfile::tempdir().unwrap();
    let g = grinder(&dir, MockOcr::default());
    g.store().enqueue(&[5], Priority::Background).unwrap();
    assert_eq!(
        g.store()
            .complete(
                5,
                &[tsuburu_dialogue::PageText {
                    page: 3,
                    lines: vec!["정말로".into(), "반갑습니다".into()],
                }],
            )
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );

    let (status, body) = call(
        app(Some(g)),
        "GET",
        "/api/dialogue/search?q=%EB%B0%98%EA%B0%91%EC%8A%B5%EB%8B%88%EB%8B%A4",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["hits"][0]["gallery_id"], 5);
    assert_eq!(body["hits"][0]["page"], 3);
    assert_eq!(body["counts"]["done"], 1);
}

#[tokio::test]
async fn dialogue_search_lists_lowest_number_first_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    store.enqueue(&[12, 40, 3], Priority::Background).unwrap();
    for id in [12, 40, 3] {
        // Distinct around the phrase, or they fold together as copies.
        let line = format!("반갑습니다 {id}번 고객님");
        assert_eq!(
            store
                .complete(id, &[tsuburu_dialogue::PageText { page: 0, lines: vec![line] }])
                .unwrap(),
            tsuburu_dialogue::Recorded::Stored
        );
    }
    let ids = |body: &serde_json::Value| -> Vec<i64> {
        body["hits"].as_array().unwrap().iter().map(|h| h["gallery_id"].as_i64().unwrap()).collect()
    };
    let asked = "/api/dialogue/search?q=%EB%B0%98%EA%B0%91%EC%8A%B5%EB%8B%88%EB%8B%A4";

    let (status, body) =
        call(app_without_ocr(Arc::clone(&store)), "GET", &format!("{asked}&order=asc"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ids(&body), vec![3, 12, 40]);
    assert_eq!((body["total"].as_u64(), body["reachable"].as_u64()), (Some(3), Some(3)));

    let (_, body) =
        call(app_without_ocr(Arc::clone(&store)), "GET", &format!("{asked}&order=default"), None)
            .await;
    assert_eq!(ids(&body), vec![40, 12, 3], "the default is best match, then newest");

    let (status, _) =
        call(app_without_ocr(store), "GET", &format!("{asked}&order=newest"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn shards_round_trip_between_two_machines_through_the_api() {
    let dir_a = tempfile::tempdir().unwrap();
    let a = grinder(&dir_a, MockOcr::default());
    a.store().enqueue(&[10, 20], Priority::Background).unwrap();
    assert_eq!(
        a.store()
            .complete(
                10,
                &[tsuburu_dialogue::PageText {
                    page: 0, lines: vec!["공유되는 대사".into()]
                }],
            )
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );
    assert_eq!(
        a.store()
            .complete(20, &[tsuburu_dialogue::PageText { page: 0, lines: vec!["또 하나".into()] }])
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );

    // Machine A exports.
    let shards_a = dir_a.path().join("shards");
    let (status, body) = call(
        app_with_shards(Some(Arc::clone(&a)), Some(shards_a.clone())),
        "POST",
        "/api/dialogue/export",
        Some(serde_json::json!({ "background_only": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let name = body["files"][0]["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("dialogue-0-99999-"), "{name}");
    assert_eq!(body["files"][0]["galleries"], 2);

    // The file can be downloaded...
    let response = app_with_shards(Some(Arc::clone(&a)), Some(shards_a.clone()))
        .oneshot(
            Request::builder()
                .uri(format!("/api/dialogue/shards/{name}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();

    // ...and imported on machine B, which already had one of the two.
    let dir_b = tempfile::tempdir().unwrap();
    let b = grinder(&dir_b, MockOcr::default());
    b.store().enqueue(&[20], Priority::Background).unwrap();
    assert_eq!(
        b.store()
            .complete(20, &[tsuburu_dialogue::PageText { page: 0, lines: vec!["B의 것".into()] }])
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );

    let response = app(Some(Arc::clone(&b)))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/dialogue/import?name={name}"))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(bytes.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let summary: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(summary["added"], 1);
    assert_eq!(summary["skipped"], 1);
    assert!(b.store().search("공유되는 대사", 5).unwrap().iter().any(|h| h.gallery_id == 10));
    assert_eq!(b.store().text(20).unwrap().unwrap()[0].lines, vec!["B의 것"]);

    // A tampered file is refused by its name's hash.
    let mut tampered = bytes.to_vec();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    let response = app(Some(b))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/dialogue/import?name={name}"))
                .body(Body::from(tampered))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// The file names in `dir`, sorted.
fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_unstable();
    names
}

/// A machine with one swept work (10) and one hunted work (20), and an app
/// over it that exports into `shards`.
fn exporting(dir: &tempfile::TempDir) -> (Arc<Grinder>, std::path::PathBuf) {
    let g = grinder(dir, MockOcr::default());
    g.store().enqueue(&[10], Priority::Background).unwrap();
    g.store().enqueue(&[20], Priority::Hunt).unwrap();
    for (id, line) in [(10, "배경에서 읽은 대사"), (20, "직접 고른 작품")] {
        assert_eq!(
            g.store()
                .complete(id, &[tsuburu_dialogue::PageText { page: 0, lines: vec![line.into()] }])
                .unwrap(),
            tsuburu_dialogue::Recorded::Stored
        );
    }
    (g, dir.path().join("shards"))
}

async fn export_into(
    g: &Arc<Grinder>,
    shards: &std::path::Path,
    background_only: bool,
) -> Vec<String> {
    let (status, body) = call(
        app_with_shards(Some(Arc::clone(g)), Some(shards.to_path_buf())),
        "POST",
        "/api/dialogue/export",
        Some(serde_json::json!({ "background_only": background_only })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().into()).collect()
}

async fn listed_shards(g: &Arc<Grinder>, shards: &std::path::Path) -> Vec<String> {
    let (status, body) = call(
        app_with_shards(Some(Arc::clone(g)), Some(shards.to_path_buf())),
        "GET",
        "/api/dialogue/shards",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().into()).collect()
}

/// A full export made once used to stay in the shard folder beside a later
/// background-only one, where it could be handed over with it. An export now
/// replaces the files tsuburu exported before, and "Delete all of it" removes
/// every one.
#[tokio::test]
async fn an_export_replaces_the_shards_tsuburu_exported_before_and_the_delete_removes_them() {
    let dir = tempfile::tempdir().unwrap();
    let (g, shards) = exporting(&dir);

    let full = export_into(&g, &shards, false).await;
    let swept = export_into(&g, &shards, true).await;

    assert_ne!(full, swept, "the two exports hold the same works");
    assert_eq!(listed_shards(&g, &shards).await, swept);
    assert_eq!(names_in(&shards), swept);

    let (status, _) = call(
        app_with_shards(Some(Arc::clone(&g)), Some(shards.clone())),
        "DELETE",
        "/api/dialogue/stored",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(names_in(&shards).is_empty(), "left behind: {:?}", names_in(&shards));
    assert!(listed_shards(&g, &shards).await.is_empty());
}

/// Only the files tsuburu wrote there, as it wrote them, are ever removed:
/// the reader's own file, a file named like a shard that is not one, a real
/// shard copied in from elsewhere, and an exported file the reader has since
/// replaced all survive an export and the delete, byte for byte.
#[tokio::test]
async fn nothing_but_what_tsuburu_exported_is_removed_from_the_shard_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (g, shards) = exporting(&dir);
    let replaced = export_into(&g, &shards, false).await.remove(0);
    std::fs::write(shards.join(&replaced), b"the reader's own bytes").unwrap();

    let elsewhere = tempfile::tempdir().unwrap();
    let other = grinder(&elsewhere, MockOcr::default());
    other.store().enqueue(&[30], Priority::Background).unwrap();
    assert_eq!(
        other
            .store()
            .complete(30, &[tsuburu_dialogue::PageText { page: 0, lines: vec!["남의 것".into()] }])
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );
    let copied = export_into(&other, &elsewhere.path().join("shards"), false).await.remove(0);
    std::fs::copy(elsewhere.path().join("shards").join(&copied), shards.join(&copied)).unwrap();
    let foreign = "notes.txt";
    let look_alike = "dialogue-0-99999-0123456789abcdef.tsd";
    std::fs::write(shards.join(foreign), b"mine").unwrap();
    std::fs::write(shards.join(look_alike), b"not a shard").unwrap();
    let before: Vec<(String, Vec<u8>)> = names_in(&shards)
        .into_iter()
        .map(|name| {
            let bytes = std::fs::read(shards.join(&name)).unwrap();
            (name, bytes)
        })
        .collect();

    export_into(&g, &shards, true).await;
    let (status, _) = call(
        app_with_shards(Some(Arc::clone(&g)), Some(shards.clone())),
        "DELETE",
        "/api/dialogue/stored",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    for (name, bytes) in &before {
        let now = std::fs::read(shards.join(name));
        assert_eq!(now.ok().as_ref(), Some(bytes), "{name} was removed or changed");
    }
    assert_eq!(names_in(&shards).len(), before.len(), "{:?}", names_in(&shards));
}

/// Copies a real shard another machine exported into `shards`, with no record
/// of it here, as an earlier version or a reader would have left it. That
/// machine read something this one did not, so the file is no export of
/// this one's under the same name.
async fn an_unrecorded_shard_in(shards: &std::path::Path) -> String {
    let elsewhere = tempfile::tempdir().unwrap();
    let other = grinder(&elsewhere, MockOcr::default());
    other.store().enqueue(&[777_000_301], Priority::Background).unwrap();
    let page = tsuburu_dialogue::PageText { page: 0, lines: vec!["남의 것".into()] };
    assert_eq!(
        other.store().complete(777_000_301, &[page]).unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );
    let old = export_into(&other, &elsewhere.path().join("shards"), false).await.remove(0);
    std::fs::create_dir_all(shards).unwrap();
    std::fs::copy(elsewhere.path().join("shards").join(&old), shards.join(&old)).unwrap();
    old
}

/// A real shard proves only that some tsuburu wrote it, not this one: with no
/// record, an export and "Delete all of it" remove nothing they did not
/// write, a real shard included.
#[tokio::test]
async fn with_no_record_an_export_and_the_delete_leave_every_file_they_did_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let (g, shards) = exporting(&dir);
    let old = an_unrecorded_shard_in(&shards).await;
    let look_alike = "dialogue-0-99999-0123456789abcdef.tsd";
    std::fs::write(shards.join("notes.txt"), b"mine").unwrap();
    std::fs::write(shards.join(look_alike), b"not a shard").unwrap();
    let mut before = vec![old.clone(), look_alike.to_string(), "notes.txt".to_string()];
    before.sort_unstable();
    let bytes = std::fs::read(shards.join(&old)).unwrap();

    let (status, _) = call(
        app_with_shards(Some(Arc::clone(&g)), Some(shards.clone())),
        "DELETE",
        "/api/dialogue/stored",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names_in(&shards), before, "the first delete removed a file");

    let swept = export_into(&g, &shards, true).await;
    let mut expected = before.clone();
    expected.extend(swept);
    expected.sort_unstable();
    assert_eq!(names_in(&shards), expected, "the first export removed a file");
    assert_eq!(std::fs::read(shards.join(&old)).unwrap(), bytes);
}

/// What tsuburu offers is what its exports wrote and nothing else: a shard
/// copied in is neither listed nor downloaded nor handed over, and a recorded
/// file the reader changed is no longer offered.
#[tokio::test]
async fn only_files_an_export_recorded_and_still_as_written_are_offered() {
    let dir = tempfile::tempdir().unwrap();
    let (g, shards) = exporting(&dir);
    let written = export_into(&g, &shards, false).await;
    let copied = an_unrecorded_shard_in(&shards).await;
    let changed = written[0].clone();
    std::fs::write(shards.join(&changed), b"the reader's own bytes").unwrap();

    let offered: Vec<String> = written.iter().filter(|name| **name != changed).cloned().collect();
    assert_eq!(listed_shards(&g, &shards).await, offered);
    for name in [&copied, &changed] {
        let (status, body) = call(
            app_with_shards(Some(Arc::clone(&g)), Some(shards.clone())),
            "GET",
            &format!("/api/dialogue/shards/{name}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
        let (status, body) = call(
            app_with_shards(Some(Arc::clone(&g)), Some(shards.clone())),
            "POST",
            "/api/dialogue/shards/hand-over",
            Some(serde_json::json!({ "names": [name] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
    }
}

/// The old files are counted, and removing them takes exactly the ones the
/// reader confirmed and still qualify.
#[tokio::test]
async fn old_shard_files_are_listed_and_only_the_confirmed_ones_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (g, shards) = exporting(&dir);
    let written = export_into(&g, &shards, false).await;
    let old = an_unrecorded_shard_in(&shards).await;
    let later = "dialogue-5-6-0123456789abcdef.tsd";
    std::fs::write(shards.join("notes.txt"), b"mine").unwrap();
    let app = || app_with_shards(Some(Arc::clone(&g)), Some(shards.clone()));

    let (status, body) = call(app(), "GET", "/api/dialogue/old-shards", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let counted = body["files"].as_array().unwrap().clone();
    let counted_names: Vec<&str> = counted.iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(counted_names, [old.as_str()]);
    assert_eq!(counted[0]["bytes"], std::fs::metadata(shards.join(&old)).unwrap().len());
    assert!(counted[0]["modified"].as_str().is_some_and(|at| !at.is_empty()), "{body}");

    std::fs::write(shards.join(later), b"arrived after the question").unwrap();
    let mut asked = counted.clone();
    for name in std::iter::once("notes.txt".to_string()).chain(written.iter().cloned()) {
        asked.push(serde_json::json!({ "name": name, "bytes": 0, "modified": "" }));
    }
    let (status, body) = call(
        app(),
        "POST",
        "/api/dialogue/old-shards/remove",
        Some(serde_json::json!({ "files": asked })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 1);

    let mut left = vec![later.to_string(), "notes.txt".to_string()];
    left.extend(written);
    left.sort_unstable();
    assert_eq!(names_in(&shards), left);
}

#[tokio::test]
async fn shard_download_rejects_names_that_are_not_shards() {
    let dir = tempfile::tempdir().unwrap();
    let g = grinder(&dir, MockOcr::default());
    let (status, _) = call(
        app_with_shards(Some(g), Some(dir.path().join("shards"))),
        "GET",
        // Escaped traversal, spelled without naming a real system file.
        "/api/dialogue/shards/..%2F..%2Felsewhere",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// --- downloads and offline reading ---

/// redb allows one handle per file, so tests open the store once and build
/// each router around that same handle.
fn app_over(downloads: &Arc<tsuburu_downloads::DownloadStore>) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    // A dead address: nothing here is allowed to reach the network.
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let state = AppState::full(fetcher, cfg, None, None).with_downloads(Arc::clone(downloads));
    router(Arc::new(state), Reach::ThisMachine)
}

fn open_downloads(dir: &tempfile::TempDir) -> Arc<tsuburu_downloads::DownloadStore> {
    Arc::new(tsuburu_downloads::DownloadStore::open(dir.path()).unwrap())
}

fn stored(id: i32, hash: &str) -> tsuburu_downloads::Download {
    tsuburu_downloads::Download {
        id,
        title: Some("Downloaded work".into()),
        language: Some("korean".into()),
        kind: Some("manga".into()),
        pages: vec![tsuburu_downloads::DownloadedPage {
            page: 0,
            hash: hash.to_string(),
            ext: "avif".into(),
            width: 100,
            height: 200,
        }],
        added_at: 1,
        tagged: tsuburu_downloads::Tagged::Unread,
    }
}

#[tokio::test]
async fn a_downloaded_work_opens_and_reads_with_hitomi_unreachable() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    let hash = "b".repeat(64);
    downloads.put(&stored(77, &hash)).unwrap();
    downloads.save_image(&hash, "avif", b"page-bytes").unwrap();

    let (status, body) = call(app_over(&downloads), "GET", "/api/gallery/77", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["title"], "Downloaded work");
    assert_eq!(body["pages"][0]["src"], format!("/img/{hash}.avif"));

    let response = app_over(&downloads)
        .oneshot(Request::builder().uri(format!("/img/{hash}.avif")).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..], b"page-bytes", "served from disk, not relayed");
}

#[tokio::test]
async fn a_gallery_that_was_never_downloaded_still_reports_the_network_failure() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    let (status, body) = call(app_over(&downloads), "GET", "/api/gallery/777000345", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "network");
}

#[tokio::test]
async fn downloads_are_listed_with_progress_and_can_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    let hash = "c".repeat(64);
    downloads.put(&stored(9, &hash)).unwrap();

    let (status, body) = call(app_over(&downloads), "GET", "/api/downloads", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["id"], 9);
    assert_eq!(body["items"][0]["have"], 0);
    assert_eq!(body["items"][0]["complete"], false);

    downloads.save_image(&hash, "avif", b"x").unwrap();
    let (_, body) = call(app_over(&downloads), "GET", "/api/downloads/9", None).await;
    assert_eq!(body["have"], 1);
    assert_eq!(body["complete"], true);

    let (status, body) = call(app_over(&downloads), "DELETE", "/api/downloads/9", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["removed"], true);
    assert!(!downloads.has_image(&hash, "avif"), "its only page goes with it");
}

// --- pages recognised because they were read ---

/// The factory is a plain fn pointer, so what it was asked for is recorded
/// here rather than captured.
static ASKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn recording_ocr(options: tsuburu_ocr::OcrOptions) -> Option<Box<dyn tsuburu_ocr::Ocr>> {
    ASKED.lock().unwrap().push(options.languages.join(","));
    Some(Box::new(MockOcr {
        lines: vec![tsuburu_ocr::Line {
            text: "読んだ".into(),
            confidence: 1.0,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.1,
        }],
        fail: false,
    }))
}

fn reading_grinder(dir: &tempfile::TempDir) -> (Arc<Grinder>, Arc<DialogueStore>) {
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let grinder = Arc::new(Grinder::with_factory(
        fetcher,
        cfg,
        Arc::clone(&store),
        // The engine the grinder starts with answers for its own language;
        // another language goes through the factory.
        Arc::new(MockOcr {
            lines: vec![tsuburu_ocr::Line {
                text: "읽은 줄".into(),
                confidence: 1.0,
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 0.1,
            }],
            fail: false,
        }),
        recording_ocr,
    ));
    (grinder, store)
}

#[tokio::test]
async fn a_page_that_was_read_is_recognised_in_the_works_own_language() {
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = reading_grinder(&dir);

    grinder.recognise_read_page(42, 3, vec![1, 2, 3].into(), "japanese").await;

    assert_eq!(ASKED.lock().unwrap().last().map(String::as_str), Some("ja-JP"));
    let text = store.text(42).unwrap().unwrap();
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].page, 3);
    assert_eq!(text[0].lines, ["読んだ"]);
    assert!(store.job(42).unwrap().unwrap().from_reading);
}

/// Reading is the only path most readers ever use, and a page that cannot be
/// recognised on it used to leave no trace anywhere: no text, no error, and a
/// dialogue search that said nothing had been read without saying why not.
#[tokio::test]
async fn a_page_that_cannot_be_read_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(MockOcr { lines: vec![], fail: true }),
    ));

    assert!(grinder.status().await.last_error.is_none());
    grinder.recognise_read_page(44, 0, vec![1, 2, 3].into(), "korean").await;

    let said = grinder.status().await.last_error.expect("the failure is recorded");
    assert!(said.contains("page 1 of 44"), "names the page: {said}");
    assert!(said.contains("mock failure"), "carries the reason: {said}");
    assert!(store.text(44).unwrap().is_none());
}

/// Recognition that has no data for the work's language, as a tesseract
/// without that language's package answers.
#[derive(Debug)]
struct NoSpanish;

impl tsuburu_ocr::Ocr for NoSpanish {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        Err(tsuburu_ocr::OcrError::MissingLanguage(vec!["spa".into()]))
    }

    fn unreadable(&self) -> Option<tsuburu_ocr::OcrError> {
        Some(tsuburu_ocr::OcrError::MissingLanguage(vec!["spa".into()]))
    }

    fn name(&self) -> &'static str {
        "no-spanish"
    }
}

/// A work in a language this system has no recognition data for says that,
/// in those words, rather than passing on the engine's load error.
#[tokio::test]
async fn a_work_in_a_language_with_no_recognition_data_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(NoSpanish),
    ));

    grinder.recognise_read_page(46, 0, vec![1, 2, 3].into(), "spanish").await;
    grinder.recognise_read_page(46, 1, vec![1, 2, 3].into(), "spanish").await;

    let said = grinder.status().await.last_error.expect("the failure is recorded");
    assert!(said.contains("page 2 of 46 (spanish)"), "names the page and language: {said}");
    assert!(said.contains("recognition data for spa is not installed"), "says why: {said}");
    assert!(store.text(46).unwrap().is_none());
}

/// Every page of such a work would fail the same way, so the sweep stops
/// taking pages at the first one instead of downloading the whole gallery.
#[tokio::test]
async fn the_sweep_stops_taking_pages_once_the_language_has_no_recognition_data() {
    const PAGES: u16 = 200;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        store,
        Arc::new(NoSpanish),
    );

    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let downloader = tokio::spawn(async move {
        let mut sent = 0u16;
        for page in 0..PAGES {
            if tx.send((page, vec![1, 2, 3])).await.is_err() {
                break;
            }
            sent += 1;
        }
        sent
    });

    let said = grinder.recognise(&mut rx).await.unwrap_err();
    // `rx` stays alive, as it does in the sweep while the downloader is
    // awaited, so only closing the channel can release the sender.
    let sent = tokio::time::timeout(std::time::Duration::from_secs(5), downloader)
        .await
        .expect("the sender is released while the receiver is still held")
        .unwrap();
    assert!(said.contains("recognition data for spa is not installed"), "says why: {said}");
    assert!(sent < PAGES / 4, "the stop came late: {sent} of {PAGES} pages taken");
    drop(rx);
}

/// A queued gallery in a language with no recognition data stays queued,
/// and finding that out costs no request: the grinder here points at a dead
/// address, so a fetch would fail the gallery instead.
#[tokio::test]
async fn a_sweep_gallery_waits_for_recognition_data_without_the_network() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(NoSpanish),
    );
    let settings = tsuburu_server::grinder::GrinderSettings {
        language: "spanish".into(),
        ..grinder.settings().await
    };
    grinder.update_settings(settings).await.unwrap();
    store.enqueue(&[46], Priority::Background).unwrap();

    let processed = grinder.process(46).await;

    assert_eq!(processed, tsuburu_server::grinder::Processed::Held);
    assert_eq!(store.next_pending().unwrap(), Some(46), "the gallery stays queued");
    let job = store.job(46).unwrap().expect("the job is still recorded");
    assert_eq!(job.status, tsuburu_dialogue::store::Status::Pending, "not marked failed");
    let said = grinder.status().await.last_error.expect("the reason is shown");
    assert!(said.contains("spanish"), "names the language: {said}");
    assert!(said.contains("recognition data for spa is not installed"), "says why: {said}");
    assert!(said.contains("install it"), "says what to do: {said}");
    assert!(said.contains("stop indexing"), "in the words of the Settings button: {said}");
    assert!(!said.contains("minutes"), "no countdown: {said}");
}

/// Has no Spanish data, and notes which gallery the grinder said it was
/// indexing at the moment it was asked.
struct WatchingNoSpanish {
    grinder: Arc<std::sync::OnceLock<std::sync::Weak<Grinder>>>,
    runtime: tokio::runtime::Handle,
    seen: Arc<std::sync::Mutex<Vec<Option<i32>>>>,
}

impl tsuburu_ocr::Ocr for WatchingNoSpanish {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        Err(tsuburu_ocr::OcrError::MissingLanguage(vec!["spa".into()]))
    }

    // Asked on a blocking thread, so waiting on the runtime here is allowed.
    fn unreadable(&self) -> Option<tsuburu_ocr::OcrError> {
        let grinder = self.grinder.get().and_then(std::sync::Weak::upgrade);
        let grinder = grinder.expect("the grinder is set before it is asked");
        let current = self.runtime.block_on(grinder.status()).current;
        self.seen.lock().expect("lock poisoned").push(current);
        Some(tsuburu_ocr::OcrError::MissingLanguage(vec!["spa".into()]))
    }

    fn name(&self) -> &'static str {
        "watching-no-spanish"
    }
}

/// The engine is asked before the gallery is shown as being indexed, so a
/// held gallery is never shown as the one in progress.
#[tokio::test]
async fn a_held_gallery_is_not_shown_as_being_indexed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let handle = Arc::new(std::sync::OnceLock::new());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let engine = WatchingNoSpanish {
        grinder: Arc::clone(&handle),
        runtime: tokio::runtime::Handle::current(),
        seen: Arc::clone(&seen),
    };
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(engine),
    ));
    handle.set(Arc::downgrade(&grinder)).expect("set once");
    let settings = tsuburu_server::grinder::GrinderSettings {
        language: "spanish".into(),
        ..grinder.settings().await
    };
    grinder.update_settings(settings).await.unwrap();
    store.enqueue(&[46], Priority::Background).unwrap();

    assert_eq!(grinder.process(46).await, tsuburu_server::grinder::Processed::Held);

    let seen = seen.lock().expect("lock poisoned").clone();
    assert_eq!(seen, vec![None], "no gallery is in progress while the engine is asked");
}

/// Unreadable for the first `readable_after` asks, as if the data were
/// installed while tsuburu runs.
struct SpanishLater {
    asked: Arc<std::sync::atomic::AtomicUsize>,
    readable_after: usize,
}

impl tsuburu_ocr::Ocr for SpanishLater {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        Ok(Vec::new())
    }

    fn unreadable(&self) -> Option<tsuburu_ocr::OcrError> {
        let asked = self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        (asked <= self.readable_after)
            .then(|| tsuburu_ocr::OcrError::MissingLanguage(vec!["spa".into()]))
    }

    fn name(&self) -> &'static str {
        "spanish-later"
    }
}

/// A sweeping grinder for Spanish at a dead address, and what its engine was asked.
async fn sweeping_spanish(
    dir: &tempfile::TempDir,
    readable_after: usize,
) -> (Arc<Grinder>, Arc<DialogueStore>, Arc<std::sync::atomic::AtomicUsize>) {
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(SpanishLater { asked: Arc::clone(&asked), readable_after }),
    ));
    let settings = tsuburu_server::grinder::GrinderSettings {
        enabled: true,
        language: "spanish".into(),
        ..grinder.settings().await
    };
    grinder.update_settings(settings).await.unwrap();
    (grinder, store, asked)
}

fn job_status(store: &DialogueStore, id: i32) -> tsuburu_dialogue::store::Status {
    store.job(id).unwrap().expect("the job is recorded").status
}

/// A held sweep asks the engine again every 30 s, not in a tight loop, and
/// takes the gallery up once the data is there. Taken up here means a fetch
/// from the dead address, which fails the gallery.
#[tokio::test(start_paused = true)]
async fn a_held_sweep_asks_again_now_and_then_and_goes_on_once_it_can_read() {
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store, asked) = sweeping_spanish(&dir, 3).await;
    store.enqueue(&[46], Priority::Background).unwrap();
    let sweep = tokio::spawn(Arc::clone(&grinder).run());

    tokio::time::sleep(std::time::Duration::from_secs(65)).await;
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 3, "asked at 0, 30 and 60 s");
    assert_eq!(job_status(&store, 46), tsuburu_dialogue::store::Status::Pending);

    let real = std::time::Instant::now();
    while job_status(&store, 46) == tsuburu_dialogue::store::Status::Pending {
        assert!(real.elapsed().as_secs() < 30, "the gallery was never taken up");
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    assert_eq!(job_status(&store, 46), tsuburu_dialogue::store::Status::Failed);

    grinder.shutdown();
    sweep.abort();
}

/// With nothing queued, a sweep that cannot read its language does not
/// fetch the popularity list to fill a queue it cannot work through.
#[tokio::test(start_paused = true)]
async fn a_held_sweep_with_an_empty_queue_does_not_refill_it() {
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store, _asked) = sweeping_spanish(&dir, usize::MAX).await;
    let sweep = tokio::spawn(Arc::clone(&grinder).run());

    tokio::time::sleep(std::time::Duration::from_secs(65)).await;

    let said = grinder.status().await.last_error.expect("the reason is shown");
    assert!(said.contains("recognition data for spa is not installed"), "the hold: {said}");
    assert!(!said.contains("refill"), "no refill was tried: {said}");
    assert_eq!(store.next_pending().unwrap(), None);

    grinder.shutdown();
    sweep.abort();
}

/// The hold message tells the reader to stop indexing; once they do, it goes.
#[tokio::test(start_paused = true)]
async fn the_hold_message_goes_once_indexing_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let (grinder, _store, _asked) = sweeping_spanish(&dir, usize::MAX).await;
    let sweep = tokio::spawn(Arc::clone(&grinder).run());
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert!(grinder.status().await.last_error.is_some(), "the hold is shown");

    let off =
        tsuburu_server::grinder::GrinderSettings { enabled: false, ..grinder.settings().await };
    grinder.update_settings(off).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_secs(35)).await;

    let status = grinder.status().await;
    assert!(!status.running);
    assert_eq!(status.last_error, None);

    grinder.shutdown();
    sweep.abort();
}

/// While meaning search is hidden, no page text leaves for a pack server a
/// reader saved before it was hidden.
#[tokio::test]
async fn a_read_page_is_not_sent_to_a_saved_pack_while_meaning_search_is_hidden() {
    let embedder = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "data": [{ "embedding": vec![0.1f32; 1024] }] }),
            ),
        )
        .expect(0)
        .mount(&embedder)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = reading_grinder(&dir);
    let saved = serde_json::json!({
        "url": format!("{}/v1/embeddings", embedder.uri()),
        "model": "Qwen3-Embedding-4B",
    });
    store.set_embedder(&saved.to_string()).unwrap();

    grinder.recognise_read_page(45, 0, vec![1, 2, 3].into(), "korean").await;

    assert!(store.text(45).unwrap().is_some(), "the page itself is still filed");
    assert!(store.vector(45, 0).unwrap().is_none());
    embedder.verify().await;
}

#[tokio::test]
async fn reading_the_same_page_again_does_not_double_it() {
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = reading_grinder(&dir);

    grinder.recognise_read_page(43, 0, vec![1].into(), "korean").await;
    grinder.recognise_read_page(43, 0, vec![1].into(), "korean").await;
    grinder.recognise_read_page(43, 1, vec![1].into(), "korean").await;

    let text = store.text(43).unwrap().unwrap();
    assert_eq!(text.iter().map(|p| p.page).collect::<Vec<_>>(), [0, 1]);
}

#[tokio::test]
async fn a_hunt_narrowed_by_something_that_is_not_a_plain_word_is_rejected() {
    for body in [
        serde_json::json!({ "q": "glasses", "kind": "../galleriesindex/x" }),
        serde_json::json!({ "q": "glasses", "language": "korean/x" }),
    ] {
        let (status, _) = call(app(None), "POST", "/api/dialogue/hunt", Some(body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
}

/// A dialogue store with one read page's vector in it, so phrase search gets
/// as far as asking for the phrase's vector.
fn store_with_a_vector(dir: &tempfile::TempDir) -> Arc<DialogueStore> {
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    store.put_vector(7, 0, &[0.1f32; 1024]).unwrap();
    store
}

fn app_with_model(
    store: Arc<DialogueStore>,
    model: Arc<tsuburu_embed::runner::Runner>,
) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let state = AppState::full(fetcher, cfg, None, None).with_dialogue(store).with_model(model);
    router(Arc::new(state), Reach::ThisMachine)
}

async fn embedding_server(expected: u64) -> wiremock::MockServer {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/v1/embeddings"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "data": [{ "embedding": vec![0.1f32; 1024] }] }),
            ),
        )
        .expect(expected)
        .mount(&server)
        .await;
    server
}

/// `runner` with meaning search offered, whatever this build's flag says.
fn offering(runner: Arc<tsuburu_embed::runner::Runner>) -> Arc<tsuburu_embed::runner::Runner> {
    runner.set_meaning_search_offered(true);
    runner
}

/// With the model off and no server saved there is nowhere to send a phrase,
/// and none is assumed: the reader is told, and nothing leaves.
#[tokio::test]
async fn phrase_search_with_no_model_and_no_saved_server_sends_nothing() {
    let unrelated = embedding_server(0).await;
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_model(
        store_with_a_vector(&dir),
        offering(tsuburu_embed::runner::Runner::new(None)),
    );

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
    assert_eq!(body["code"], "no_embedder", "{body}");
    unrelated.verify().await;
}

#[tokio::test]
async fn the_saved_page_shows_an_empty_address_when_nothing_was_saved() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_model(store_with_a_vector(&dir), tsuburu_embed::runner::Runner::new(None));

    let (status, body) = call(app, "GET", "/api/dialogue/pack", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["url"], "", "{body}");
}

/// Fails the test if any request to `server` carries an Authorization header.
async fn refuse_any_key(server: &wiremock::MockServer) {
    wiremock::Mock::given(wiremock::matchers::header_exists("authorization"))
        .respond_with(wiremock::ResponseTemplate::new(500))
        .with_priority(1)
        .expect(0)
        .mount(server)
        .await;
}

#[tokio::test]
async fn phrase_search_asks_the_saved_server() {
    let saved = embedding_server(1).await;
    refuse_any_key(&saved).await;
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let settings = serde_json::json!({
        "url": format!("{}/v1/embeddings", saved.uri()),
        "model": "Qwen3-Embedding-4B",
    });
    store.set_embedder(&settings.to_string()).unwrap();
    let app = app_with_model(store, offering(tsuburu_embed::runner::Runner::new(None)));

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    saved.verify().await;
}

#[tokio::test]
async fn phrase_search_asks_the_running_model_with_its_key() {
    let model = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/v1/embeddings"))
        .and(wiremock::matchers::header("authorization", "Bearer fake-key"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "data": [{ "embedding": vec![0.1f32; 1024] }] }),
            ),
        )
        .expect(1)
        .mount(&model)
        .await;
    let port = model.address().port();
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_model(
        store_with_a_vector(&dir),
        offering(tsuburu_embed::runner::Runner::serving_at(port, "fake-key")),
    );

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    model.verify().await;
}

/// The running model answers ahead of a saved server, and its key goes to it
/// alone: the saved server is not asked at all.
#[tokio::test]
async fn phrase_search_prefers_the_running_model_over_a_saved_server() {
    let model = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/v1/embeddings"))
        .and(wiremock::matchers::header("authorization", "Bearer fake-key"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "data": [{ "embedding": vec![0.1f32; 1024] }] }),
            ),
        )
        .expect(1)
        .mount(&model)
        .await;
    let saved = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(wiremock::ResponseTemplate::new(500))
        .expect(0)
        .mount(&saved)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let settings = serde_json::json!({
        "url": format!("{}/v1/embeddings", saved.uri()),
        "model": "Qwen3-Embedding-4B",
    });
    store.set_embedder(&settings.to_string()).unwrap();
    let app = app_with_model(
        store,
        offering(tsuburu_embed::runner::Runner::serving_at(model.address().port(), "fake-key")),
    );

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    model.verify().await;
    saved.verify().await;
}

/// While meaning search is hidden, a phrase leaves for neither a pack a reader
/// saved before it was hidden nor a model still running, the same as the
/// sweep.
#[tokio::test]
async fn phrase_search_sends_nothing_while_meaning_search_is_hidden() {
    let model = wiremock::MockServer::start().await;
    let saved = wiremock::MockServer::start().await;
    for server in [&model, &saved] {
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(500))
            .expect(0)
            .mount(server)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let settings = serde_json::json!({
        "url": format!("{}/v1/embeddings", saved.uri()),
        "model": "Qwen3-Embedding-4B",
    });
    store.set_embedder(&settings.to_string()).unwrap();
    let runner = tsuburu_embed::runner::Runner::serving_at(model.address().port(), "fake-key");
    runner.set_meaning_search_offered(false);
    let app = app_with_model(store, runner);

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
    assert_eq!(body["code"], "no_embedder", "{body}");
    model.verify().await;
    saved.verify().await;
}

/// A saved setting that cannot be read is a fault in the library, not a
/// reader who never saved a server.
#[tokio::test]
async fn an_unreadable_saved_server_is_a_storage_error() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    store.set_embedder("not json").unwrap();
    let runner = offering(tsuburu_embed::runner::Runner::new(None));

    for uri in ["/api/dialogue/pack", "/api/dialogue/phrase?q=hello"] {
        let app = app_with_model(Arc::clone(&store), Arc::clone(&runner));
        let (status, body) = call(app, "GET", uri, None).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{uri}: {body}");
        assert_eq!(body["error"], "storage", "{uri}: {body}");
        // The dialogue store's own sentence, not the main store's, which
        // would say favorites, history and downloads are off.
        assert_eq!(body["code"], "index_storage", "{uri}: {body}");
    }
}

/// Storage that takes writes until it is told to refuse them, like a disk
/// that fills up while tsuburu runs.
#[derive(Debug)]
struct FillingDisk {
    inner: redb::backends::InMemoryBackend,
    full: Arc<std::sync::atomic::AtomicBool>,
}

impl FillingDisk {
    fn refuse_if_full(&self) -> Result<(), std::io::Error> {
        if self.full.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(std::io::Error::other("no space left on device"));
        }
        Ok(())
    }
}

impl redb::StorageBackend for FillingDisk {
    fn len(&self) -> Result<u64, std::io::Error> {
        self.inner.len()
    }

    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, std::io::Error> {
        self.inner.read(offset, len)
    }

    fn set_len(&self, len: u64) -> Result<(), std::io::Error> {
        self.refuse_if_full()?;
        self.inner.set_len(len)
    }

    fn sync_data(&self, eventual: bool) -> Result<(), std::io::Error> {
        self.inner.sync_data(eventual)
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), std::io::Error> {
        self.refuse_if_full()?;
        self.inner.write(offset, data)
    }
}

/// Storage that counts its syncs and refuses every write from a set sync
/// on, like a disk that fills up between two commits.
#[derive(Debug)]
struct FillingAfterSyncs {
    inner: redb::backends::InMemoryBackend,
    syncs: Arc<std::sync::atomic::AtomicUsize>,
    /// The sync count from which writes are refused.
    full_at: Arc<std::sync::atomic::AtomicUsize>,
}

impl FillingAfterSyncs {
    fn refuse_if_full(&self) -> Result<(), std::io::Error> {
        let ordering = std::sync::atomic::Ordering::SeqCst;
        if self.syncs.load(ordering) >= self.full_at.load(ordering) {
            return Err(std::io::Error::other("no space left on device"));
        }
        Ok(())
    }
}

impl redb::StorageBackend for FillingAfterSyncs {
    fn len(&self) -> Result<u64, std::io::Error> {
        self.inner.len()
    }

    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, std::io::Error> {
        self.inner.read(offset, len)
    }

    fn set_len(&self, len: u64) -> Result<(), std::io::Error> {
        self.refuse_if_full()?;
        self.inner.set_len(len)
    }

    fn sync_data(&self, eventual: bool) -> Result<(), std::io::Error> {
        self.refuse_if_full()?;
        self.inner.sync_data(eventual)?;
        self.syncs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), std::io::Error> {
        self.refuse_if_full()?;
        self.inner.write(offset, data)
    }
}

/// Always readable, and counts how often it was asked.
struct CountingReader(Arc<std::sync::atomic::AtomicUsize>);

impl tsuburu_ocr::Ocr for CountingReader {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        Ok(Vec::new())
    }

    fn unreadable(&self) -> Option<tsuburu_ocr::OcrError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    }

    fn name(&self) -> &'static str {
        "counting"
    }
}

/// A store that could not record a gallery's result stops the sweep, and
/// Settings is told to start tsuburu again. redb refuses every write after
/// an I/O error until the database is reopened, so going round again on the
/// same handle would download the same gallery for nothing. The engine is
/// asked twice per gallery taken (once by the sweep, once for the gallery)
/// and once more each time round, so its count shows whether the sweep went
/// round again.
#[tokio::test(start_paused = true)]
async fn the_sweep_stops_after_the_store_failed_to_record_a_gallery() {
    let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let disk =
        FillingDisk { inner: redb::backends::InMemoryBackend::new(), full: Arc::clone(&full) };
    let store = Arc::new(DialogueStore::open_on("filling.redb", disk).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // A scheme no client speaks fails the gallery before any I/O, so the
    // paused clock moves only by the sweep's own waits and the fetch retries.
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "nope".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(CountingReader(Arc::clone(&asked))),
    ));
    let on = tsuburu_server::grinder::GrinderSettings { enabled: true, ..grinder.settings().await };
    grinder.update_settings(on).await.unwrap();
    store.enqueue(&[46], Priority::Background).unwrap();
    full.store(true, std::sync::atomic::Ordering::SeqCst);
    let sweep = tokio::spawn(Arc::clone(&grinder).run());

    // The gallery fails at once, and recording that fails.
    let real = std::time::Instant::now();
    while asked.load(std::sync::atomic::Ordering::SeqCst) < 2 {
        assert!(real.elapsed().as_secs() < 30, "the gallery was never taken up");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
    let status = grinder.status().await;
    let said = status.last_error.expect("the store failure is shown");
    assert!(said.contains("could not record failure for 46"), "{said}");
    assert!(said.contains("restart tsuburu"), "{said}");
    assert!(status.needs_restart, "Settings is not told to restart");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2, "went round again");

    grinder.shutdown();
    sweep.abort();
}

/// A grinder over `disk` that reads every page as one line and counts how
/// often it read one.
fn grinder_on(disk: FillingDisk, cfg: Config) -> (Arc<Grinder>, Arc<DialogueStore>, Reads) {
    let store = Arc::new(DialogueStore::open_on("filling.redb", disk).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let reads = Reads::default();
    let grinder = Arc::new(Grinder::new(fetcher, cfg, Arc::clone(&store), Arc::new(reads.clone())));
    (grinder, store, reads)
}

fn filling_disk() -> (FillingDisk, Arc<std::sync::atomic::AtomicBool>) {
    let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let disk =
        FillingDisk { inner: redb::backends::InMemoryBackend::new(), full: Arc::clone(&full) };
    (disk, full)
}

/// Reads every page as one line, and counts the pages it read.
#[derive(Debug, Default, Clone)]
struct Reads(Arc<std::sync::atomic::AtomicUsize>);

impl Reads {
    fn count(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl tsuburu_ocr::Ocr for Reads {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(vec![tsuburu_ocr::Line {
            text: "읽은 줄".into(),
            confidence: 1.0,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.1,
        }])
    }

    fn name(&self) -> &'static str {
        "reads"
    }
}

/// Waits, in real time, until the grinder says to restart.
async fn until_restart_is_asked(grinder: &Grinder) -> tsuburu_server::grinder::GrinderStatus {
    let real = std::time::Instant::now();
    loop {
        let status = grinder.status().await;
        if status.needs_restart {
            return status;
        }
        assert!(real.elapsed().as_secs() < 20, "never asked to restart: {status:?}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// An empty queue is refilled from hitomi's lists, and storing the refill is
/// a write like any other. Refused, it used to be retried every 30 seconds
/// for good, asking hitomi for the lists each time.
#[tokio::test]
async fn the_sweep_stops_after_the_store_refused_a_refill() {
    let server = wiremock::MockServer::start().await;
    let ids: Vec<u8> = [501i32, 502].iter().flat_map(|id| id.to_be_bytes()).collect();
    for list in [
        "/popular/year-korean.nozomi",
        "/type/doujinshi-korean.nozomi",
        "/type/manga-korean.nozomi",
    ] {
        wiremock::Mock::given(wiremock::matchers::path(list))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(ids.clone()))
            .mount(&server)
            .await;
    }
    let host = server.uri().trim_start_matches("http://").to_string();
    let (disk, full) = filling_disk();
    let cfg = Config { scheme: "http".into(), ltn_domain: host, ..Config::default() };
    let (grinder, store, _) = grinder_on(disk, cfg);
    let on = tsuburu_server::grinder::GrinderSettings { enabled: true, ..grinder.settings().await };
    grinder.update_settings(on).await.unwrap();
    full.store(true, std::sync::atomic::Ordering::SeqCst);
    let sweep = tokio::spawn(Arc::clone(&grinder).run());

    let status = until_restart_is_asked(&grinder).await;

    let said = status.last_error.expect("the store failure is shown");
    assert!(said.contains("could not refill the queue"), "{said}");
    assert!(said.contains("restart tsuburu"), "{said}");
    let asked = server.received_requests().await.expect("requests are recorded");
    assert!(!asked.is_empty(), "the refill never reached the store");
    // Past one idle round of the stopped sweep, which is 2 seconds.
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let later = server.received_requests().await.expect("requests are recorded");
    assert_eq!(later.len(), asked.len(), "hitomi was asked again after the stop");
    grinder.shutdown();
    sweep.abort();
    drop(store);
}

/// The refill queues works again at the sweep's priority: one that failed,
/// and with "re-index imported" one whose text came from a corpus. A work
/// the reader hunted stays theirs through both, so the share leaves it out.
#[tokio::test]
async fn the_refill_keeps_a_reader_priority_on_what_it_queues_again() {
    for reindex_imported in [false, true] {
        let server = wiremock::MockServer::start().await;
        let ids: Vec<u8> = 501i32.to_be_bytes().to_vec();
        for list in [
            "/popular/year-korean.nozomi",
            "/type/doujinshi-korean.nozomi",
            "/type/manga-korean.nozomi",
        ] {
            wiremock::Mock::given(wiremock::matchers::path(list))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(ids.clone()))
                .mount(&server)
                .await;
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
        store.enqueue(&[501], Priority::Hunt).unwrap();
        if reindex_imported {
            let pages =
                vec![tsuburu_dialogue::PageText { page: 0, lines: vec!["가져온 줄".into()] }];
            store.import_works(vec![(501, pages)], "corpus", 10, |_| {}).unwrap();
        } else {
            assert_eq!(
                store.fail(501, "the network went away").unwrap(),
                tsuburu_dialogue::Recorded::Stored
            );
        }
        let before = store.job(501).unwrap().unwrap().added_at;

        let host = server.uri().trim_start_matches("http://").to_string();
        let cfg = Config { scheme: "http".into(), ltn_domain: host, ..Config::default() };
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let grinder =
            Arc::new(Grinder::new(fetcher, cfg, Arc::clone(&store), Arc::new(Reads::default())));
        let on = tsuburu_server::grinder::GrinderSettings {
            enabled: true,
            reindex_imported,
            ..grinder.settings().await
        };
        grinder.update_settings(on).await.unwrap();
        // `added_at` is when the work was last queued, so a new one says the
        // refill took it.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let sweep = tokio::spawn(Arc::clone(&grinder).run());

        let real = std::time::Instant::now();
        let job = loop {
            let job = store.job(501).unwrap().unwrap();
            if job.added_at != before {
                break job;
            }
            assert!(
                real.elapsed().as_secs() < 20,
                "reindex={reindex_imported}: never queued again"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        assert_eq!(job.priority, Priority::Hunt, "reindex={reindex_imported}: {job:?}");
        grinder.shutdown();
        sweep.abort();
    }
}

/// A store that refuses reads cannot take a refill either, so asking hitomi
/// for the lists would be a request for nothing.
#[tokio::test]
async fn a_store_that_refuses_reads_costs_no_hitomi_request() {
    let server = wiremock::MockServer::start().await;
    let ids: Vec<u8> = [501i32, 502].iter().flat_map(|id| id.to_be_bytes()).collect();
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(ids))
        .mount(&server)
        .await;
    let host = server.uri().trim_start_matches("http://").to_string();
    let (disk, full) = filling_disk();
    let cfg = Config { scheme: "http".into(), ltn_domain: host, ..Config::default() };
    let (grinder, store, _) = grinder_on(disk, cfg);
    let on = tsuburu_server::grinder::GrinderSettings { enabled: true, ..grinder.settings().await };
    grinder.update_settings(on).await.unwrap();
    full.store(true, std::sync::atomic::Ordering::SeqCst);
    // Too big for the file as it is, so the write has to grow it first.
    let wide: Vec<f32> = (0..2_000_000u32).map(|n| n as f32).collect();
    assert!(store.put_vector(1, 0, &wide).is_err(), "the disk took the write");
    assert!(store.done_ids().is_err(), "the store can still be read");
    let sweep = tokio::spawn(Arc::clone(&grinder).run());

    until_restart_is_asked(&grinder).await;
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;

    let asked = server.received_requests().await.expect("requests are recorded");
    assert!(asked.is_empty(), "hitomi was asked {} times", asked.len());
    grinder.shutdown();
    sweep.abort();
}

/// Once the store refuses writes, Settings says to restart. A change shown
/// as saved then would be undone by that restart: the sweep downloading
/// again, or read pages indexed again, against what the reader chose.
#[tokio::test]
async fn a_settings_change_the_store_refused_is_not_kept() {
    let (disk, full) = filling_disk();
    let cfg = Config { scheme: "nope".into(), ..Config::default() };
    let (grinder, _store, _) = grinder_on(disk, cfg);
    let before = grinder.settings().await;
    full.store(true, std::sync::atomic::Ordering::SeqCst);
    let changed = tsuburu_server::grinder::GrinderSettings {
        read_indexing: !before.read_indexing,
        ..before.clone()
    };

    let (status, body) = call(
        app(Some(Arc::clone(&grinder))),
        "PUT",
        "/api/dialogue/settings",
        Some(serde_json::to_value(&changed).unwrap()),
    )
    .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["error"], "storage", "{body}");
    // Not the main store's sentence: favorites, history and downloads are fine.
    assert_eq!(body["code"], "index_storage", "{body}");
    assert_eq!(grinder.settings().await, before, "the refused change is in use");
    assert!(grinder.status().await.needs_restart, "Settings is not told to restart");
}

/// Once a write failed and redb dropped its cache, a read of the queue is
/// refused too. That used to be retried every 10 seconds for good, with
/// Settings showing only the English line.
#[tokio::test(start_paused = true)]
async fn the_sweep_stops_when_the_queue_cannot_be_read() {
    let (disk, full) = filling_disk();
    let cfg = Config { scheme: "nope".into(), ..Config::default() };
    let (grinder, store, _) = grinder_on(disk, cfg);
    let on = tsuburu_server::grinder::GrinderSettings { enabled: true, ..grinder.settings().await };
    grinder.update_settings(on).await.unwrap();
    store.enqueue(&[46], Priority::Background).unwrap();
    full.store(true, std::sync::atomic::Ordering::SeqCst);
    // Too big for the file as it is, so the write has to grow it first.
    let wide: Vec<f32> = (0..2_000_000u32).map(|n| n as f32).collect();
    assert!(store.put_vector(1, 0, &wide).is_err(), "the disk took the write");
    assert!(store.next_pending().is_err(), "the queue can still be read");
    let sweep = tokio::spawn(Arc::clone(&grinder).run());

    let status = until_restart_is_asked(&grinder).await;

    let said = status.last_error.expect("the store failure is shown");
    assert!(said.contains("queue unavailable"), "{said}");
    grinder.shutdown();
    sweep.abort();
}

/// Pages the reader opens are filed through the same store. Once it refused
/// one, every later page was still recognised and then refused, and Settings
/// never said to restart.
#[tokio::test]
async fn reading_stops_after_the_store_refused_a_read_page() {
    let (disk, full) = filling_disk();
    let cfg = Config { scheme: "nope".into(), ..Config::default() };
    let (grinder, _store, reads) = grinder_on(disk, cfg);
    full.store(true, std::sync::atomic::Ordering::SeqCst);

    grinder.recognise_read_page(46, 0, vec![1, 2, 3].into(), "korean").await;

    let status = grinder.status().await;
    assert!(status.needs_restart, "Settings is not told to restart: {status:?}");
    let said = status.last_error.expect("the store failure is shown");
    assert!(said.contains("page 1 of 46"), "{said}");
    assert!(said.contains("restart tsuburu"), "{said}");

    grinder.recognise_read_page(46, 1, vec![1, 2, 3].into(), "korean").await;
    assert_eq!(reads.count(), 1, "a page was recognised only to be refused");
}

/// One gallery's damaged record is that gallery's problem: it is replaced, the
/// gallery's own result is recorded, and the sweep goes on with the next. The
/// gallery fails here only because its scheme cannot be fetched.
#[tokio::test(start_paused = true)]
async fn a_damaged_record_fails_its_gallery_without_stopping_the_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dialogue.redb");
    DialogueStore::open(&path).unwrap().enqueue(&[46, 47], Priority::Background).unwrap();
    {
        let db = redb::Database::create(&path).unwrap();
        let tx = db.begin_write().unwrap();
        let jobs: redb::TableDefinition<i32, &str> = redb::TableDefinition::new("jobs");
        tx.open_table(jobs).unwrap().insert(46, "{not a record").unwrap();
        tx.commit().unwrap();
    }
    let store = Arc::new(DialogueStore::open(&path).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    // A scheme no client speaks fails the gallery before any I/O.
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "nope".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(Reads::default()),
    ));

    let processed = grinder.process(46).await;

    assert_eq!(processed, tsuburu_server::grinder::Processed::Failed);
    let status = grinder.status().await;
    assert!(!status.needs_restart, "one record stopped the sweep: {status:?}");
    assert_eq!(store.next_pending().unwrap(), Some(47), "the gallery is still queued");
}

/// The pack form's own mistakes carry codes, so the reader is told in their
/// language what to fill in or import.
#[tokio::test]
async fn the_pack_messages_are_named() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let runner = offering(tsuburu_embed::runner::Runner::new(None));

    let empty = serde_json::json!({ "url": "  ", "model": "Qwen3-Embedding-4B" });
    let app = app_with_model(Arc::clone(&store), Arc::clone(&runner));
    let (status, body) = call(app, "PUT", "/api/dialogue/pack", Some(empty)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "no_embedder_url", "{body}");

    let app = app_with_model(store, runner);
    let (status, body) = call(app, "GET", "/api/dialogue/pack/check", None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
    assert_eq!(body["code"], "no_embeddings", "{body}");
}

/// A saved server that does not answer is the reader's own to start; turning
/// the built-in model off and on would not help, so it has a code of its own.
#[tokio::test]
async fn a_saved_server_that_does_not_answer_is_named_apart_from_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let dead = serde_json::json!({
        "url": "http://127.0.0.1:9/v1/embeddings",
        "model": "Qwen3-Embedding-4B",
    });
    store.set_embedder(&dead.to_string()).unwrap();
    let app = app_with_model(store, offering(tsuburu_embed::runner::Runner::new(None)));

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "saved_embedder_unreachable", "{body}");
}

/// A saved server that answered is running, so it is not called silent. It
/// has its own code, so neither Settings nor the Search screen falls back to
/// a sentence about something else: on the Search screen that would be
/// hitomi, which was never asked.
#[tokio::test]
async fn a_saved_server_that_refuses_is_not_called_silent() {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .respond_with(wiremock::ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let (status, body) = phrase_through_a_saved(&server.uri()).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "saved_embedder_refused", "{body}");
    server.verify().await;
}

/// An answer with no usable vector in it is as good as a refusal.
#[tokio::test]
async fn a_saved_server_that_answers_without_a_vector_is_named() {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount(&server)
        .await;

    let (status, body) = phrase_through_a_saved(&server.uri()).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "saved_embedder_refused", "{body}");
}

/// A redirect the fetcher will not follow is an answer too: the server is
/// running and said to go elsewhere.
#[tokio::test]
async fn a_saved_server_whose_redirect_is_refused_is_not_called_silent() {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .respond_with(
            wiremock::ResponseTemplate::new(307)
                .insert_header("location", "http://127.0.0.1:9/v1/embeddings"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let (status, body) = phrase_through_a_saved(&server.uri()).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "saved_embedder_refused", "{body}");
}

/// An address saved before addresses were checked, with no scheme, is never
/// sent at all, so it is named as the address and not as a silent server.
#[tokio::test]
async fn a_saved_address_without_a_scheme_is_named_as_the_address() {
    let (status, body) = phrase_through_a_saved("127.0.0.1:11434/v1/embeddings").await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "bad_embedder_url", "{body}");
}

/// Sends a phrase to the server saved at `url`, with the built-in model off.
async fn phrase_through_a_saved(url: &str) -> (StatusCode, serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let saved = serde_json::json!({ "url": url, "model": "Qwen3-Embedding-4B" });
    store.set_embedder(&saved.to_string()).unwrap();
    let app = app_with_model(store, offering(tsuburu_embed::runner::Runner::new(None)));
    call(app, "GET", "/api/dialogue/phrase?q=hello", None).await
}

/// Only an address the fetcher can send to is saved: one with no scheme, a
/// scheme other than http or https, or no host is refused with a code, so
/// it is not called a silent server later.
#[tokio::test]
async fn the_pack_form_refuses_an_address_that_cannot_be_sent_to() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with_a_vector(&dir);
    let runner = offering(tsuburu_embed::runner::Runner::new(None));
    for url in
        ["127.0.0.1:11434/v1/embeddings", "localhost:11434", "ftp://example.com/v1", "http://"]
    {
        let pack = serde_json::json!({ "url": url, "model": "Qwen3-Embedding-4B" });
        let app = app_with_model(Arc::clone(&store), Arc::clone(&runner));
        let (status, body) = call(app, "PUT", "/api/dialogue/pack", Some(pack)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{url}: {body}");
        assert_eq!(body["code"], "bad_embedder_url", "{url}: {body}");
    }
    let good = serde_json::json!({ "url": "https://example.com/v1/embeddings", "model": "m" });
    let app = app_with_model(store, runner);
    let (status, body) = call(app, "PUT", "/api/dialogue/pack", Some(good)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// The model this program runs giving no usable vector is fixed the same way
/// as it not answering, so it says the same.
#[tokio::test]
async fn the_running_model_answering_without_a_vector_says_to_turn_it_off_and_on() {
    let model = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&model)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_model(
        store_with_a_vector(&dir),
        offering(tsuburu_embed::runner::Runner::serving_at(model.address().port(), "fake-key")),
    );

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "embedder_unreachable", "{body}");
}

/// The model this program runs not answering keeps its own code, which says
/// to turn it off and on.
#[tokio::test]
async fn the_running_model_not_answering_says_to_turn_it_off_and_on() {
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_model(
        store_with_a_vector(&dir),
        offering(tsuburu_embed::runner::Runner::serving_at(9, "fake-key")),
    );

    let (status, body) = call(app, "GET", "/api/dialogue/phrase?q=hello", None).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "embedder_unreachable", "{body}");
}

/// Reads Korean pages only with the reader's profile language, as Windows
/// does when it has no Korean recognizer but has an English one.
#[derive(Debug)]
struct ProfileOnly;

impl tsuburu_ocr::Ocr for ProfileOnly {
    fn recognize(&self, _encoded: &[u8]) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        Ok(vec![tsuburu_ocr::Line {
            text: "read in English".into(),
            confidence: 1.0,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.1,
        }])
    }

    fn recognize_exact(
        &self,
        _encoded: &[u8],
    ) -> Result<Vec<tsuburu_ocr::Line>, tsuburu_ocr::OcrError> {
        Err(tsuburu_ocr::OcrError::MissingLanguage(vec!["ko-KR".into()]))
    }

    fn name(&self) -> &'static str {
        "profile-only"
    }
}

/// The sweep stores a page as text in the work's language, so it never
/// stores what another language's recognizer made of it. A page the reader
/// opens still gets the fallback, since some text beats none there.
#[tokio::test]
async fn the_sweep_never_stores_text_read_in_a_fallback_language() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Arc::new(Grinder::new(
        fetcher,
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() },
        Arc::clone(&store),
        Arc::new(ProfileOnly),
    ));

    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    tx.send((0, vec![1, 2, 3])).await.unwrap();
    drop(tx);
    let said = grinder.recognise(&mut rx).await.expect_err("the sweep read with the fallback");
    assert!(said.contains("ko-KR"), "names the missing language: {said}");

    grinder.recognise_read_page(48, 0, vec![1, 2, 3].into(), "korean").await;
    assert_eq!(
        store.text(48).unwrap().expect("the read page is kept")[0].lines,
        ["read in English"]
    );
}

/// The ids a background-only share would hold.
fn background_only_share(store: &DialogueStore) -> Vec<i32> {
    store
        .export_shards(tsuburu_dialogue::SHARD_RANGE, true)
        .unwrap()
        .iter()
        .flat_map(|shard| shard.entries.iter().map(|entry| entry.gallery_id))
        .collect()
}

/// A work the reader hunts for after the sweep finished it is theirs from
/// then on, through the route the Settings hunt form calls.
#[tokio::test]
async fn a_work_hunted_through_the_route_after_the_sweep_leaves_the_background_only_share() {
    const HUNTED: i32 = 777_000_101;
    const SWEPT: i32 = 777_000_102;
    let hitomi = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/galleriesindex/version"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("1788594832"))
        .mount(&hitomi)
        .await;
    wiremock::Mock::given(wiremock::matchers::path("/tag/female:glasses-all.nozomi"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(HUNTED.to_be_bytes()))
        .mount(&hitomi)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    for id in [HUNTED, SWEPT] {
        store.enqueue(&[id], Priority::Background).unwrap();
        assert_eq!(
            store
                .complete(
                    id,
                    &[tsuburu_dialogue::PageText { page: 0, lines: vec![format!("{id}")] }]
                )
                .unwrap(),
            tsuburu_dialogue::Recorded::Stored
        );
    }
    assert_eq!(background_only_share(&store), [HUNTED, SWEPT]);
    let cfg = Config {
        scheme: "http".into(),
        ltn_domain: hitomi.uri().trim_start_matches("http://").into(),
        ..Config::default()
    };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Arc::new(Grinder::new(
        Arc::clone(&fetcher),
        cfg.clone(),
        Arc::clone(&store),
        Arc::new(MockOcr::default()),
    ));
    let app =
        router(Arc::new(AppState::full(fetcher, cfg, None, Some(grinder))), Reach::ThisMachine);

    let (status, body) =
        call(app, "POST", "/api/dialogue/hunt", Some(serde_json::json!({ "q": "female:glasses" })))
            .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["found"], 1);
    assert_eq!(background_only_share(&store), [SWEPT]);
    assert_eq!(store.job(HUNTED).unwrap().unwrap().priority, Priority::Hunt);
}

/// Opening a work the sweep already finished, with every page already
/// stored, still makes it the reader's: it leaves the background-only share.
#[tokio::test]
async fn reading_a_page_the_sweep_already_stored_makes_the_work_the_reader_s() {
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = reading_grinder(&dir);
    for id in [43, 44] {
        store.enqueue(&[id], Priority::Background).unwrap();
        assert_eq!(
            store
                .complete(
                    id,
                    &[tsuburu_dialogue::PageText { page: 0, lines: vec!["쓸어 둔 줄".into()] }]
                )
                .unwrap(),
            tsuburu_dialogue::Recorded::Stored
        );
    }

    grinder.recognise_read_page(43, 0, vec![1].into(), "korean").await;

    assert!(store.job(43).unwrap().unwrap().from_reading);
    assert_eq!(background_only_share(&store), [44]);
    let text = store.text(43).unwrap().unwrap();
    assert_eq!(text.len(), 1, "a page already stored was stored again");
}

/// Two works the sweep finished, every page stored, and a grinder over them
/// with read indexing as given. Nothing is registered for recognition, so
/// recognition cannot be what marks either.
async fn two_swept_works(
    dir: &tempfile::TempDir,
    ids: [i32; 2],
    read_indexing: bool,
) -> (Arc<Grinder>, Arc<DialogueStore>) {
    let (grinder, store) = grinder_reading_as(dir, read_indexing).await;
    for id in ids {
        store.enqueue(&[id], Priority::Background).unwrap();
        finish_sweeping(&store, id);
    }
    (grinder, store)
}

async fn grinder_reading_as(
    dir: &tempfile::TempDir,
    read_indexing: bool,
) -> (Arc<Grinder>, Arc<DialogueStore>) {
    let (grinder, store) = reading_grinder(dir);
    let settings = grinder.settings().await;
    grinder
        .update_settings(tsuburu_server::grinder::GrinderSettings { read_indexing, ..settings })
        .await
        .unwrap();
    (grinder, store)
}

/// What the sweep stores once it has recognised a queued work.
fn finish_sweeping(store: &DialogueStore, id: i32) {
    assert_eq!(
        store
            .complete(
                id,
                &[tsuburu_dialogue::PageText { page: 0, lines: vec!["쓸어 둔 줄".into()] }]
            )
            .unwrap(),
        tsuburu_dialogue::Recorded::Stored
    );
}

/// The reader's page with a library to keep history in and the dialogue
/// index behind `grinder`, as a desktop runs it.
fn reading_app(dir: &tempfile::TempDir, grinder: Arc<Grinder>) -> axum::Router {
    let library = tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::full(fetcher, Config::default(), Some(library), Some(grinder));
    router(Arc::new(state), Reach::ThisMachine)
}

/// What the reader's page sends once a page has been on screen for a moment.
fn reader_progress(page: u32) -> serde_json::Value {
    serde_json::json!({
        "page": page,
        "title": "Test Gallery",
        "language": "korean",
        "kind": "doujinshi",
        "pages": 1,
        "thumbnail_hash": "a".repeat(64),
    })
}

async fn kept_from_reading(app: axum::Router) -> Vec<i64> {
    let (status, listed) = call(app, "GET", "/api/dialogue/stored", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    listed["items"].as_array().unwrap().iter().map(|item| item["id"].as_i64().unwrap()).collect()
}

/// The reader resting on a page saves its progress: the one request made
/// only while a page is being read, not for the cover, a search result or a
/// page decoded ahead. With read indexing on, that makes a fully swept work
/// the reader's, as reading it page by page would have.
#[tokio::test]
async fn a_page_read_with_read_indexing_on_makes_a_fully_swept_work_the_reader_s() {
    const READ: i32 = 777_000_201;
    const SWEPT: i32 = 777_000_202;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = two_swept_works(&dir, [READ, SWEPT], true).await;
    let app = reading_app(&dir, grinder);

    let (status, saved) =
        call(app.clone(), "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;

    assert_eq!(status, StatusCode::OK, "{saved}");
    let job = store.job(READ).unwrap().unwrap();
    assert!(job.from_reading, "{job:?}");
    assert_eq!(job.source, None, "{job:?}");
    assert_eq!(kept_from_reading(app).await, [i64::from(READ)]);
    assert_eq!(background_only_share(&store), [SWEPT]);
    assert_eq!(store.text(READ).unwrap().unwrap().len(), 1, "the text is left as it was");
}

/// With read indexing off the reader asked for no trace of reading, so the
/// work is not marked read. Its source becomes unknown instead: it leaves
/// the background-only share, is not listed as kept from reading, and stays
/// when everything reading kept is deleted.
#[tokio::test]
async fn a_page_read_with_read_indexing_off_takes_a_swept_work_out_of_the_share_unmarked() {
    const READ: i32 = 777_000_203;
    const SWEPT: i32 = 777_000_204;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = two_swept_works(&dir, [READ, SWEPT], false).await;
    let app = reading_app(&dir, grinder);

    let (status, saved) =
        call(app.clone(), "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;

    assert_eq!(status, StatusCode::OK, "{saved}");
    let job = store.job(READ).unwrap().unwrap();
    assert!(!job.from_reading, "{job:?}");
    assert_eq!(job.source.as_deref(), Some("unknown"), "{job:?}");
    assert!(kept_from_reading(app.clone()).await.is_empty());
    assert_eq!(background_only_share(&store), [SWEPT]);

    let (status, _) = call(app, "DELETE", "/api/dialogue/stored", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(store.text(READ).unwrap().unwrap().len(), 1, "deleting what was read kept it");
}

/// With read indexing off, a work the sweep has queued but not finished is
/// taken out of the share when a page of it is read, and the sweep finishing
/// it afterwards only fills in the text: it does not bring the work back.
#[tokio::test]
async fn a_work_read_with_read_indexing_off_stays_out_once_the_sweep_finishes_it() {
    const READ: i32 = 777_000_209;
    const SWEPT: i32 = 777_000_210;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = grinder_reading_as(&dir, false).await;
    store.enqueue(&[READ, SWEPT], Priority::Background).unwrap();
    let app = reading_app(&dir, grinder);

    let (status, saved) =
        call(app.clone(), "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(store.job(READ).unwrap().unwrap().source.as_deref(), Some("unknown"));
    finish_sweeping(&store, READ);
    finish_sweeping(&store, SWEPT);

    let job = store.job(READ).unwrap().unwrap();
    assert!(!job.from_reading, "{job:?}");
    assert_eq!(job.source.as_deref(), Some("unknown"), "{job:?}");
    assert_eq!(background_only_share(&store), [SWEPT]);
    assert!(kept_from_reading(app).await.is_empty());
}

/// The same with read indexing on: the read mark a page gave a queued work
/// survives the sweep finishing it.
#[tokio::test]
async fn a_work_read_with_read_indexing_on_stays_read_once_the_sweep_finishes_it() {
    const READ: i32 = 777_000_211;
    const SWEPT: i32 = 777_000_212;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = grinder_reading_as(&dir, true).await;
    store.enqueue(&[READ, SWEPT], Priority::Background).unwrap();
    let app = reading_app(&dir, grinder);

    let (status, saved) =
        call(app.clone(), "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    finish_sweeping(&store, READ);
    finish_sweeping(&store, SWEPT);

    let job = store.job(READ).unwrap().unwrap();
    assert!(job.from_reading, "{job:?}");
    assert_eq!(background_only_share(&store), [SWEPT]);
    assert_eq!(kept_from_reading(app).await, [i64::from(READ)]);
}

/// Without the library the progress is not kept, but the work still leaves
/// the share: what is shared must not hang on whether history was saved.
#[tokio::test]
async fn a_page_read_takes_the_work_out_of_the_share_even_without_the_library() {
    const READ: i32 = 777_000_205;
    const SWEPT: i32 = 777_000_206;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = two_swept_works(&dir, [READ, SWEPT], true).await;
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::full(fetcher, Config::default(), None, Some(grinder));
    let app = router(Arc::new(state), Reach::ThisMachine);

    let (status, _) =
        call(app, "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "no library, no history");
    assert!(store.job(READ).unwrap().unwrap().from_reading);
    assert_eq!(background_only_share(&store), [SWEPT]);
}

/// A phone has no recognition, so nothing it shows can be read indexing:
/// the work leaves the share as it does with read indexing off.
#[tokio::test]
async fn a_page_read_where_there_is_no_recognition_leaves_no_read_mark() {
    const READ: i32 = 777_000_207;
    const SWEPT: i32 = 777_000_208;
    let dir = tempfile::tempdir().unwrap();
    let (_grinder, store) = two_swept_works(&dir, [READ, SWEPT], true).await;
    let library = tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::with_store(fetcher, Config::default(), Some(library))
        .with_dialogue(Arc::clone(&store));
    let app = router(Arc::new(state), Reach::ThisMachine);

    let (status, _) =
        call(app, "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;

    assert_eq!(status, StatusCode::OK);
    let job = store.job(READ).unwrap().unwrap();
    assert!(!job.from_reading, "{job:?}");
    assert_eq!(job.source.as_deref(), Some("unknown"), "{job:?}");
    assert_eq!(background_only_share(&store), [SWEPT]);
}

/// The ids in the files `POST /api/dialogue/export` writes, read back off the
/// disk.
async fn exported_ids(
    grinder: &Arc<Grinder>,
    shards: &std::path::Path,
    background_only: bool,
) -> Vec<i32> {
    let names = export_into(grinder, shards, background_only).await;
    let mut ids: Vec<i32> = names
        .iter()
        .flat_map(|name| {
            let bytes = std::fs::read(shards.join(name)).unwrap();
            tsuburu_dialogue::Shard::decode(&bytes).unwrap().entries
        })
        .map(|entry| entry.gallery_id)
        .collect();
    ids.sort_unstable();
    ids
}

/// The ids `tsuburu export-corpus` would publish.
fn published_ids(store: &DialogueStore, out: &std::path::Path, background_only: bool) -> Vec<i32> {
    std::fs::create_dir_all(out).unwrap();
    tsuburu_server::corpus::export_published(store, out, background_only).unwrap();
    let mut ids: Vec<i32> = std::fs::read_dir(out)
        .unwrap()
        .flat_map(|entry| {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            tsuburu_dialogue::Shard::decode(&bytes).unwrap().entries
        })
        .map(|entry| entry.gallery_id)
        .collect();
    ids.sort_unstable();
    ids
}

/// An imported work read with read indexing off is withheld, and stays so
/// through "Re-read imported galleries": the refill passes it by, and a
/// local pass over it, were one made, keeps it withheld. Neither the Settings
/// share nor the published corpus passes it on.
#[tokio::test]
async fn an_import_read_with_read_indexing_off_stays_out_of_every_share_through_a_re_index() {
    const READ: i32 = 777_000_501;
    const UNREAD: i32 = 777_000_502;
    let hitomi = wiremock::MockServer::start().await;
    let listed: Vec<u8> = [READ, UNREAD].iter().flat_map(|id| id.to_be_bytes()).collect();
    for list in [
        "/popular/year-korean.nozomi",
        "/type/doujinshi-korean.nozomi",
        "/type/manga-korean.nozomi",
    ] {
        wiremock::Mock::given(wiremock::matchers::path(list))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(listed.clone()))
            .mount(&hitomi)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    let cfg = Config {
        scheme: "http".into(),
        ltn_domain: hitomi.uri().trim_start_matches("http://").into(),
        ..Config::default()
    };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder =
        Arc::new(Grinder::new(fetcher, cfg, Arc::clone(&store), Arc::new(MockOcr::default())));
    let off = tsuburu_server::grinder::GrinderSettings {
        read_indexing: false,
        ..grinder.settings().await
    };
    grinder.update_settings(off.clone()).await.unwrap();

    let shard = tsuburu_dialogue::Shard {
        first_id: 777_000_000,
        last_id: 777_099_999,
        entries: [READ, UNREAD]
            .map(|id| tsuburu_dialogue::ShardEntry {
                gallery_id: id,
                pages: vec![tsuburu_dialogue::PageText { page: 0, lines: vec![format!("{id}")] }],
            })
            .to_vec(),
    };
    let encoded = shard.encode().unwrap();
    let name = shard.file_name(&encoded);
    let response = app(Some(Arc::clone(&grinder)))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/dialogue/import?name={name}"))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(encoded))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let (status, saved) = call(
        reading_app(&dir, Arc::clone(&grinder)),
        "PUT",
        &format!("/api/history/{READ}"),
        Some(reader_progress(0)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let job = store.job(READ).unwrap().unwrap();
    assert_eq!(job.source.as_deref(), Some("unknown"), "{job:?}");
    assert!(!job.from_reading, "{job:?}");

    // The refill with re-indexing on takes the unread import and passes the
    // read one by.
    let reindex =
        tsuburu_server::grinder::GrinderSettings { enabled: true, reindex_imported: true, ..off };
    grinder.update_settings(reindex).await.unwrap();
    let sweep = tokio::spawn(Arc::clone(&grinder).run());
    let real = std::time::Instant::now();
    while store.job(UNREAD).unwrap().unwrap().status == tsuburu_dialogue::Status::Done {
        assert!(real.elapsed().as_secs() < 20, "the refill never took the unread import");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    grinder.shutdown();
    sweep.abort();
    let job = store.job(READ).unwrap().unwrap();
    assert_eq!(job.status, tsuburu_dialogue::Status::Done, "taken up again: {job:?}");
    assert_eq!(job.source.as_deref(), Some("unknown"), "{job:?}");

    // A local pass over it, forced, writes this machine's text and keeps it
    // withheld.
    store.enqueue_with(&[READ], Priority::Background, true).unwrap();
    finish_sweeping(&store, READ);
    let job = store.job(READ).unwrap().unwrap();
    assert_eq!(job.source.as_deref(), Some("unknown"), "{job:?}");

    let shards = dir.path().join("shards");
    assert!(exported_ids(&grinder, &shards, true).await.is_empty());
    assert!(exported_ids(&grinder, &shards, false).await.is_empty());
    let published = dir.path().join("published");
    assert_eq!(published_ids(&store, &published.join("bg"), true), [UNREAD]);
    assert_eq!(published_ids(&store, &published.join("full"), false), [UNREAD]);
}

/// A work read before the sweep or an import stored anything gets a record
/// that carries only the mark: read with read indexing on, withheld with it
/// off. Reading queues nothing; when the sweep later takes the work from the
/// popular list on its own and finishes it, the mark keeps it out of the
/// background-only share, as the files the export writes show.
#[tokio::test]
async fn a_work_read_with_no_record_is_kept_out_once_the_sweep_takes_it_up() {
    for (read_indexing, id) in [(true, 777_000_601), (false, 777_000_602)] {
        const SWEPT: i32 = 777_000_603;
        let dir = tempfile::tempdir().unwrap();
        let (grinder, store) = grinder_reading_as(&dir, read_indexing).await;
        store.enqueue(&[SWEPT], Priority::Background).unwrap();
        finish_sweeping(&store, SWEPT);
        let app = reading_app(&dir, Arc::clone(&grinder));

        let (status, saved) =
            call(app.clone(), "PUT", &format!("/api/history/{id}"), Some(reader_progress(0))).await;

        assert_eq!(status, StatusCode::OK, "{saved}");
        let job = store.job(id).unwrap().expect("a marker is written");
        assert_eq!(job.status, tsuburu_dialogue::Status::Marked, "{job:?}");
        assert_eq!(job.from_reading, read_indexing, "{job:?}");
        assert_eq!(job.source.as_deref() == Some("unknown"), !read_indexing, "{job:?}");
        assert_eq!(store.next_pending().unwrap(), None, "reading queued it");
        assert_eq!(store.counts().unwrap().done, 1, "counted as done");
        assert!(kept_from_reading(app.clone()).await.is_empty(), "listed with nothing stored");

        store.enqueue(&[id], Priority::Background).unwrap();
        finish_sweeping(&store, id);

        let shards = dir.path().join("shards");
        assert_eq!(exported_ids(&grinder, &shards, true).await, [SWEPT], "{read_indexing}");
        let listed = kept_from_reading(app).await;
        if read_indexing {
            assert_eq!(listed, [i64::from(id)]);
        } else {
            assert!(listed.is_empty());
        }
    }
}

/// Restoring a backup sends the history request for every work in its
/// history, as `restore` in `web/src/lib/backup.ts` does, so each one is
/// marked as read: history means read. A swept work, an imported one and one
/// with no record, with read indexing on and off.
#[tokio::test]
async fn restoring_a_backup_keeps_every_work_in_its_history_out_of_the_share() {
    for read_indexing in [true, false] {
        const SWEPT: i32 = 777_000_701;
        const IMPORTED: i32 = 777_000_702;
        const UNKNOWN: i32 = 777_000_703;
        const NOT_IN_HISTORY: i32 = 777_000_704;
        let dir = tempfile::tempdir().unwrap();
        let (grinder, store) = grinder_reading_as(&dir, read_indexing).await;
        store.enqueue(&[SWEPT, NOT_IN_HISTORY], Priority::Background).unwrap();
        finish_sweeping(&store, SWEPT);
        finish_sweeping(&store, NOT_IN_HISTORY);
        let pages =
            vec![tsuburu_dialogue::PageText { page: 0, lines: vec!["가져온 줄".into()] }];
        store.import_works(vec![(IMPORTED, pages)], "corpus", 10, |_| {}).unwrap();
        let app = reading_app(&dir, Arc::clone(&grinder));

        for id in [SWEPT, IMPORTED, UNKNOWN] {
            let (status, saved) =
                call(app.clone(), "PUT", &format!("/api/history/{id}"), Some(reader_progress(0)))
                    .await;
            assert_eq!(status, StatusCode::OK, "{saved}");
        }

        for id in [SWEPT, IMPORTED, UNKNOWN] {
            let job = store.job(id).unwrap().unwrap();
            let marked = if read_indexing { job.from_reading } else { job.is_withheld() };
            assert!(marked, "read_indexing={read_indexing}: {job:?}");
        }
        assert_eq!(background_only_share(&store), [NOT_IN_HISTORY]);
        let published = dir.path().join("published");
        assert_eq!(published_ids(&store, &published, true), [NOT_IN_HISTORY], "{read_indexing}");
    }
}

/// With read indexing off nothing is listed under "Kept from reading", yet
/// the list says how many works the reader opened are kept out, so "Delete
/// all of it" is offered for the markers; it removes them and leaves the
/// withheld work with sweep text.
#[tokio::test]
async fn the_kept_from_reading_list_counts_the_works_it_does_not_list() {
    const SWEPT: i32 = 777_000_901;
    const NO_RECORD: i32 = 777_000_902;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = grinder_reading_as(&dir, false).await;
    store.enqueue(&[SWEPT], Priority::Background).unwrap();
    finish_sweeping(&store, SWEPT);
    let app = reading_app(&dir, Arc::clone(&grinder));
    let (_, before) = call(app.clone(), "GET", "/api/dialogue/stored", None).await;
    assert_eq!((before["unlisted"].as_u64(), before["withheld"].as_u64()), (Some(0), Some(0)));

    for id in [SWEPT, NO_RECORD] {
        let (status, saved) =
            call(app.clone(), "PUT", &format!("/api/history/{id}"), Some(reader_progress(0))).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
    }

    let (status, listed) = call(app.clone(), "GET", "/api/dialogue/stored", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["total"], 0, "{listed}");
    assert_eq!(listed["unlisted"], 1, "the marker: {listed}");
    assert_eq!(listed["withheld"], 1, "the swept work: {listed}");

    let (status, gone) = call(app.clone(), "DELETE", "/api/dialogue/stored", None).await;
    assert_eq!(status, StatusCode::OK, "{gone}");
    let (_, after) = call(app, "GET", "/api/dialogue/stored", None).await;
    assert_eq!(after["unlisted"], 0, "{after}");
    assert_eq!(after["withheld"], 1, "{after}");
    assert!(store.job(NO_RECORD).unwrap().is_none());
    assert!(store.job(SWEPT).unwrap().unwrap().is_withheld());
}

/// With read indexing off, a work opened with no record gets a marker; the
/// sweep then takes it up, queued and later failed. It still holds no text,
/// so it is counted with the traces "Delete all of it" removes, and the
/// delete removes it like the marker it came from. A work the sweep had
/// queued before the reader opened it (no text yet) is the same.
#[tokio::test]
async fn a_withheld_marker_the_sweep_took_up_and_failed_is_still_deleted() {
    const TAKEN_UP: i32 = 777_000_903;
    const QUEUED_FIRST: i32 = 777_000_904;
    for failed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (grinder, store) = grinder_reading_as(&dir, false).await;
        let app = reading_app(&dir, Arc::clone(&grinder));
        let (status, saved) =
            call(app.clone(), "PUT", &format!("/api/history/{TAKEN_UP}"), Some(reader_progress(0)))
                .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        store.enqueue(&[TAKEN_UP, QUEUED_FIRST], Priority::Background).unwrap();
        if failed {
            assert_eq!(store.fail(TAKEN_UP, "gone").unwrap(), tsuburu_dialogue::Recorded::Stored);
        }
        let (status, saved) = call(
            app.clone(),
            "PUT",
            &format!("/api/history/{QUEUED_FIRST}"),
            Some(reader_progress(0)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        for id in [TAKEN_UP, QUEUED_FIRST] {
            assert!(store.job(id).unwrap().unwrap().is_withheld(), "{failed}: {id}");
        }

        let (status, listed) = call(app.clone(), "GET", "/api/dialogue/stored", None).await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let counted = (listed["unlisted"].as_u64(), listed["withheld"].as_u64());
        assert_eq!(counted, (Some(2), Some(0)), "{failed}: {listed}");

        let (status, gone) = call(app.clone(), "DELETE", "/api/dialogue/stored", None).await;
        assert_eq!(status, StatusCode::OK, "{gone}");
        for id in [TAKEN_UP, QUEUED_FIRST] {
            assert!(store.job(id).unwrap().is_none(), "{failed}: the delete left {id}");
        }
        assert_eq!(store.next_pending().unwrap(), None, "{failed}: still queued");
    }
}

/// A work read at a start whose dialogue index did not open gets no mark
/// then. The next start with the index writes it, though the reconcile ran
/// long before, so from then on the background-only share leaves it out; a
/// start in between whose library does not open cannot tell and refuses
/// background-only exports.
#[tokio::test]
async fn a_work_read_without_the_dialogue_index_is_kept_out_at_the_next_start() {
    const READ: i32 = 777_000_911;
    const SWEPT: i32 = 777_000_912;
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("library.redb");
    let dialogue_path = dir.path().join("dialogue.redb");
    let open_index = |library: Option<&tsuburu_store::Store>| {
        tsuburu_server::boot::open_dialogue_at(&dialogue_path, library, true).unwrap()
    };
    {
        let library = tsuburu_store::Store::open(&library_path).unwrap();
        let store = open_index(Some(&library));
        for id in [READ, SWEPT] {
            store.enqueue(&[id], Priority::Background).unwrap();
            finish_sweeping(&store, id);
        }
        assert_eq!(background_only_share(&store), [READ, SWEPT]);
    }
    let library = tsuburu_store::Store::open(&library_path).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::full(fetcher, Config::default(), Some(library), None);
    let app = router(Arc::new(state), Reach::ThisMachine);

    let (status, saved) =
        call(app, "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;

    assert_eq!(status, StatusCode::OK, "{saved}");
    let store = open_index(None);
    let refused = store.export_shards(tsuburu_dialogue::SHARD_RANGE, true).unwrap_err();
    assert!(matches!(refused, tsuburu_dialogue::DialogueError::HistoryUnread), "{refused}");
    drop(store);
    let library = tsuburu_store::Store::open(&library_path).unwrap();
    let store = open_index(Some(&library));
    assert!(store.job(READ).unwrap().unwrap().from_reading);
    assert_eq!(background_only_share(&store), [SWEPT]);
    assert!(library.reading_marks_owed().unwrap().is_empty(), "the owed mark was not settled");
}

/// A mark the dialogue index failed to write is owed in the library, so the
/// next open writes it; until then the session refuses every export, which
/// could still hold the work: a full one too, since the work it would
/// withhold is not known either.
#[tokio::test]
async fn a_mark_the_index_failed_to_write_is_owed_to_the_next_start() {
    const READ: i32 = 777_000_913;
    let dir = tempfile::tempdir().unwrap();
    let library_path = dir.path().join("library.redb");
    let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let disk =
        FillingDisk { inner: redb::backends::InMemoryBackend::new(), full: Arc::clone(&full) };
    let store = Arc::new(DialogueStore::open_on("filling.redb", disk).unwrap());
    store.enqueue(&[READ], Priority::Background).unwrap();
    finish_sweeping(&store, READ);
    let library = tsuburu_store::Store::open(&library_path).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::full(fetcher, Config::default(), Some(library), None)
        .with_dialogue(store)
        .with_shards_dir(dir.path().join("shards"));
    let app = router(Arc::new(state), Reach::ThisMachine);
    full.store(true, std::sync::atomic::Ordering::SeqCst);

    let (status, _) =
        call(app.clone(), "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0))).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    full.store(false, std::sync::atomic::Ordering::SeqCst);
    let background_only = serde_json::json!({ "background_only": true });
    let (status, refused) =
        call(app.clone(), "POST", "/api/dialogue/export", Some(background_only)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["code"], "history_unread", "{refused}");
    let everything = serde_json::json!({ "background_only": false });
    let (status, refused) = call(app, "POST", "/api/dialogue/export", Some(everything)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(refused["code"], "history_unread", "{refused}");
    let library = tsuburu_store::Store::open(&library_path).unwrap();
    assert_eq!(library.reading_marks_owed().unwrap(), [READ]);
}

/// The refusal while the reading history cannot be read is not a server
/// failure: the router answers 503 with the code Settings explains, for a
/// full export as for a background-only one.
#[tokio::test]
async fn an_export_asked_for_while_the_reading_history_is_unread_answers_503() {
    let dir = tempfile::tempdir().unwrap();
    let unreadable = tsuburu_dialogue::ReadingHistory {
        works: Err("history.redb: locked".into()),
        unmarked: Ok(Vec::new()),
        setting: "grinder",
        mark: |_| tsuburu_dialogue::ReadingMark::Read,
    };
    let store = Arc::new(
        DialogueStore::open_with_history(dir.path().join("dialogue.redb"), unreadable).unwrap(),
    );
    store.enqueue(&[777_000_914], Priority::Background).unwrap();
    finish_sweeping(&store, 777_000_914);
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::new(fetcher, Config::default())
        .with_dialogue(store)
        .with_shards_dir(dir.path().join("shards"));
    let app = router(Arc::new(state), Reach::ThisMachine);

    for background_only in [true, false] {
        let body = serde_json::json!({ "background_only": background_only });
        let (status, refused) = call(app.clone(), "POST", "/api/dialogue/export", Some(body)).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{background_only}: {refused}");
        assert_eq!(refused["code"], "history_unread", "{refused}");
        assert!(refused["message"].as_str().unwrap().contains("start tsuburu again"), "{refused}");
    }
    assert_eq!(listing(&app).await, (Vec::new(), 0, 0));
}

/// A work queued from history after the sweep finished it is the reader's,
/// through the route the history import calls.
#[tokio::test]
async fn a_work_queued_from_history_after_the_sweep_leaves_the_background_only_share() {
    const QUEUED: i32 = 777_000_801;
    const SWEPT: i32 = 777_000_802;
    let dir = tempfile::tempdir().unwrap();
    let g = grinder(&dir, MockOcr::default());
    g.store().enqueue(&[QUEUED, SWEPT], Priority::Background).unwrap();
    finish_sweeping(g.store(), QUEUED);
    finish_sweeping(g.store(), SWEPT);

    let body = serde_json::json!({ "text": format!("{QUEUED}") });
    let (status, response) =
        call(app(Some(Arc::clone(&g))), "POST", "/api/dialogue/enqueue", Some(body)).await;

    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(background_only_share(g.store()), [SWEPT]);
    let shards = dir.path().join("shards");
    assert_eq!(exported_ids(&g, &shards, true).await, [SWEPT]);
}

/// The reader's page and the Settings share over one machine: a library for
/// the history, the dialogue index behind `grinder`, and a shard folder.
fn sharing_app(
    dir: &tempfile::TempDir,
    grinder: Arc<Grinder>,
) -> (axum::Router, std::path::PathBuf) {
    let library = tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let shards = dir.path().join("shards");
    let state = AppState::full(fetcher, Config::default(), Some(library), Some(grinder))
        .with_shards_dir(shards.clone());
    (router(Arc::new(state), Reach::ThisMachine), shards)
}

/// Exports through the Settings route and returns the names written.
async fn export_through(app: &axum::Router, background_only: bool) -> Vec<String> {
    let body = serde_json::json!({ "background_only": background_only });
    let (status, written) = call(app.clone(), "POST", "/api/dialogue/export", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{written}");
    assert_eq!((&written["removed"], &written["withdrawn"]), (&0.into(), &0.into()), "{written}");
    written["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap().into())
        .collect()
}

/// What Settings is told about the shard folder: the names offered, how
/// many withdrawn files were removed since the last export, and how many
/// withdrawn ones are still there because they could not be removed.
async fn listing(app: &axum::Router) -> (Vec<String>, u64, u64) {
    let (status, listed) = call(app.clone(), "GET", "/api/dialogue/shards", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let names =
        listed["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().into());
    (names.collect(), listed["removed"].as_u64().unwrap(), listed["withdrawn"].as_u64().unwrap())
}

/// Asserts that no route hands `names` out (not the list, not a download,
/// not a hand-over, refused before the platform is asked) and that they are
/// gone from the folder once the list has been drawn.
async fn handed_out_by_no_route(app: &axum::Router, shards: &std::path::Path, names: &[String]) {
    let (offered, _, stuck) = listing(app).await;
    assert!(offered.is_empty(), "still offered: {offered:?}");
    assert_eq!(stuck, 0);
    let there = names_in(shards);
    assert!(names.iter().all(|name| !there.contains(name)), "still in the folder: {there:?}");
    for name in names {
        let (status, _) =
            call(app.clone(), "GET", &format!("/api/dialogue/shards/{name}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name} was downloaded");
    }
    let body = serde_json::json!({ "names": names });
    let (status, refused) =
        call(app.clone(), "POST", "/api/dialogue/shards/hand-over", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
}

/// Waits for the removal a mark starts without waiting on it to take
/// `names` out of the folder, without drawing the list, which would remove
/// them as well. Fails after a while.
async fn removed_in_the_background(shards: &std::path::Path, names: &[String]) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let there = names_in(shards);
        if names.iter().all(|name| !there.contains(name)) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "still in the folder: {there:?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// As [`handed_out_by_no_route`], and Settings says that many were removed.
async fn removed_and_counted(app: &axum::Router, shards: &std::path::Path, names: &[String]) {
    handed_out_by_no_route(app, shards, names).await;
    assert_eq!(listing(app).await.1, names.len() as u64, "the count Settings shows");
}

/// The owner's rule: once a work becomes the reader's, every earlier export
/// holding it is withdrawn and removed at once. Reading it (the page's
/// history request, with read indexing on or off) is one way; a full export
/// is withdrawn only when the work also leaves the full share.
#[tokio::test]
async fn an_earlier_export_holding_a_work_read_since_is_removed() {
    const READ: i32 = 777_000_951;
    const SWEPT: i32 = 777_000_952;
    for read_indexing in [true, false] {
        for background_only in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (grinder, _store) = two_swept_works(&dir, [READ, SWEPT], read_indexing).await;
            let (app, shards) = sharing_app(&dir, grinder);
            let names = export_through(&app, background_only).await;
            assert_eq!(listing(&app).await, (names.clone(), 0, 0));

            let page = Some(reader_progress(0));
            let (status, saved) =
                call(app.clone(), "PUT", &format!("/api/history/{READ}"), page).await;
            assert_eq!(status, StatusCode::OK, "{saved}");

            let case = format!("read_indexing={read_indexing} background_only={background_only}");
            // A withheld work leaves the full share too; a read one stays in it.
            if background_only || !read_indexing {
                removed_in_the_background(&shards, &names).await;
                removed_and_counted(&app, &shards, &names).await;
                let again = export_through(&app, background_only).await;
                assert_eq!(listing(&app).await, (again, 0, 0), "{case}");
            } else {
                assert_eq!(listing(&app).await, (names, 0, 0), "{case}");
            }
        }
    }
}

/// A backup restore sends the history request for each restored work, so an
/// export made before the restore is removed as soon as it holds one.
#[tokio::test]
async fn restoring_a_backup_removes_the_earlier_exports_holding_its_works() {
    const RESTORED: i32 = 777_000_953;
    const SWEPT: i32 = 777_000_954;
    let dir = tempfile::tempdir().unwrap();
    let (grinder, _store) = two_swept_works(&dir, [RESTORED, SWEPT], true).await;
    let (app, shards) = sharing_app(&dir, grinder);
    let names = export_through(&app, true).await;

    for id in [RESTORED, 777_000_955] {
        let (status, saved) =
            call(app.clone(), "PUT", &format!("/api/history/{id}"), Some(reader_progress(0))).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
    }

    removed_and_counted(&app, &shards, &names).await;
}

/// Choosing a work the sweep finished (a hunt, or a queue from the reading
/// history) makes it the reader's: the background-only export holding it is
/// removed, and a full one, which passes chosen works on, stays.
#[tokio::test]
async fn an_earlier_background_only_export_holding_a_work_chosen_since_is_removed() {
    const CHOSEN: i32 = 777_000_956;
    const SWEPT: i32 = 777_000_957;
    for background_only in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (grinder, _store) = two_swept_works(&dir, [CHOSEN, SWEPT], true).await;
        let (app, shards) = sharing_app(&dir, grinder);
        let names = export_through(&app, background_only).await;

        let body = serde_json::json!({ "text": format!("{CHOSEN}") });
        let (status, queued) = call(app.clone(), "POST", "/api/dialogue/enqueue", Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{queued}");

        if background_only {
            removed_in_the_background(&shards, &names).await;
            removed_and_counted(&app, &shards, &names).await;
        } else {
            assert_eq!(listing(&app).await, (names, 0, 0));
        }
    }
}

/// The hunt route is the other way to choose a work; it reaches the same
/// store write as the queue from history, and the same removal.
#[tokio::test]
async fn an_earlier_background_only_export_holding_a_work_hunted_since_is_removed() {
    const HUNTED: i32 = 777_000_958;
    const SWEPT: i32 = 777_000_959;
    let hitomi = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/galleriesindex/version"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("1788594832"))
        .mount(&hitomi)
        .await;
    wiremock::Mock::given(wiremock::matchers::path("/tag/female:glasses-all.nozomi"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(HUNTED.to_be_bytes()))
        .mount(&hitomi)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
    store.enqueue(&[HUNTED, SWEPT], Priority::Background).unwrap();
    finish_sweeping(&store, HUNTED);
    finish_sweeping(&store, SWEPT);
    let cfg = Config {
        scheme: "http".into(),
        ltn_domain: hitomi.uri().trim_start_matches("http://").into(),
        ..Config::default()
    };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let grinder = Arc::new(Grinder::new(
        Arc::clone(&fetcher),
        cfg.clone(),
        Arc::clone(&store),
        Arc::new(MockOcr::default()),
    ));
    let shards = dir.path().join("shards");
    let state = AppState::full(fetcher, cfg, None, Some(grinder)).with_shards_dir(shards.clone());
    let app = router(Arc::new(state), Reach::ThisMachine);
    let names = export_through(&app, true).await;

    let hunt = serde_json::json!({ "q": "female:glasses" });
    let (status, body) = call(app.clone(), "POST", "/api/dialogue/hunt", Some(hunt)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    removed_in_the_background(&shards, &names).await;
    removed_and_counted(&app, &shards, &names).await;
}

/// Deleting one work leaves no record that says it was the reader's, and
/// the sweep may store it again later. Every earlier export holding it is
/// withdrawn first, full or not, and removed; the sweep storing the work
/// again brings nothing back.
#[tokio::test]
async fn an_earlier_export_holding_a_work_deleted_since_is_removed() {
    const DELETED: i32 = 777_000_960;
    const SWEPT: i32 = 777_000_961;
    for background_only in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (grinder, store) = two_swept_works(&dir, [DELETED, SWEPT], true).await;
        let (app, shards) = sharing_app(&dir, grinder);
        let names = export_through(&app, background_only).await;

        let (status, deleted) =
            call(app.clone(), "DELETE", &format!("/api/dialogue/stored/{DELETED}"), None).await;
        assert_eq!(status, StatusCode::OK, "{deleted}");
        assert_eq!(deleted["removed"], true);
        assert!(names_in(&shards).is_empty(), "not removed by the delete");
        let record = store.setting("exported_shards").unwrap().unwrap_or_default();
        assert!(!record.contains(&DELETED.to_string()), "the record names it: {record}");
        removed_and_counted(&app, &shards, &names).await;

        store.enqueue(&[DELETED], Priority::Background).unwrap();
        finish_sweeping(&store, DELETED);
        removed_and_counted(&app, &shards, &names).await;

        let again = export_through(&app, background_only).await;
        assert_eq!(listing(&app).await, (again, 0, 0));
    }
}

/// A single delete that cannot withdraw the files holding the work deletes
/// nothing, so the work is still there to delete again.
#[tokio::test]
async fn a_single_delete_that_cannot_withdraw_the_files_leaves_the_work() {
    const KEPT: i32 = 777_000_965;
    let dir = tempfile::tempdir().unwrap();
    let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let disk =
        FillingDisk { inner: redb::backends::InMemoryBackend::new(), full: Arc::clone(&full) };
    let store = Arc::new(DialogueStore::open_on("filling.redb", disk).unwrap());
    store.enqueue(&[KEPT], Priority::Background).unwrap();
    finish_sweeping(&store, KEPT);
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::new(fetcher, Config::default())
        .with_dialogue(Arc::clone(&store))
        .with_shards_dir(dir.path().join("shards"));
    let app = router(Arc::new(state), Reach::ThisMachine);
    let names = export_through(&app, true).await;
    full.store(true, std::sync::atomic::Ordering::SeqCst);

    let (status, failed) =
        call(app.clone(), "DELETE", &format!("/api/dialogue/stored/{KEPT}"), None).await;

    full.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");
    assert!(store.text(KEPT).unwrap().is_some(), "deleted without withdrawing its files");
    assert_eq!(listing(&app).await, (names, 0, 0), "the work is there, so its file is current");
}

/// "Delete all of it" withdraws every export file in one write before it
/// deletes anything: a store that then refuses the delete keeps the works,
/// and the files stay withdrawn, naming none of them, and are never offered.
#[tokio::test]
async fn delete_all_withdraws_the_files_before_a_delete_the_store_refuses() {
    const KEPT: [i32; 2] = [777_000_972, 777_000_973];
    let dir = tempfile::tempdir().unwrap();
    let syncs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let full_at = Arc::new(std::sync::atomic::AtomicUsize::new(usize::MAX));
    let disk = FillingAfterSyncs {
        inner: redb::backends::InMemoryBackend::new(),
        syncs: Arc::clone(&syncs),
        full_at: Arc::clone(&full_at),
    };
    let store = Arc::new(DialogueStore::open_on("filling.redb", disk).unwrap());
    for id in KEPT {
        store.enqueue(&[id], Priority::Background).unwrap();
        finish_sweeping(&store, id);
    }
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let shards = dir.path().join("shards");
    let state = AppState::new(fetcher, Config::default())
        .with_dialogue(Arc::clone(&store))
        .with_shards_dir(shards.clone());
    let app = router(Arc::new(state), Reach::ThisMachine);
    let names = export_through(&app, false).await;
    // One settings write is one commit, as the withdrawal is: the store takes
    // that many syncs more, so the withdrawal lands and the delete after it
    // is refused.
    let ordering = std::sync::atomic::Ordering::SeqCst;
    let before = syncs.load(ordering);
    store.set_setting("sync_probe", "1").unwrap();
    let per_commit = syncs.load(ordering) - before;
    assert!(per_commit > 0, "a commit that never syncs cannot be counted");
    full_at.store(syncs.load(ordering) + per_commit, ordering);

    let (status, failed) = call(app.clone(), "DELETE", "/api/dialogue/stored", None).await;

    full_at.store(usize::MAX, ordering);
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");
    for id in KEPT {
        assert!(store.text(id).unwrap().is_some(), "{id} deleted although the store refused");
    }
    let raw = store.setting("exported_shards").unwrap().unwrap();
    let record: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
    assert_eq!(record.len(), names.len(), "{raw}");
    for entry in &record {
        assert_eq!(entry["withdrawn"], true, "{raw}");
        assert!(entry.get("galleries").is_none(), "names its works: {raw}");
    }
    handed_out_by_no_route(&app, &shards, &names).await;
}

/// "Delete all of it" that cannot remove a file keeps it recorded as
/// withdrawn: the sweep storing its works again does not bring it back, and
/// the next list that can remove it does.
#[cfg(unix)]
#[tokio::test]
async fn a_file_delete_all_could_not_remove_is_never_offered_again() {
    use std::os::unix::fs::PermissionsExt;
    const SWEPT: [i32; 2] = [777_000_966, 777_000_967];
    let dir = tempfile::tempdir().unwrap();
    let (grinder, store) = two_swept_works(&dir, SWEPT, true).await;
    let (app, shards) = sharing_app(&dir, grinder);
    let names = export_through(&app, false).await;
    std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::File::create(shards.join("probe")).is_ok() {
        // Running as root, which writes anywhere: nothing to test here.
        std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let (status, failed) = call(app.clone(), "DELETE", "/api/dialogue/stored", None).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");
    assert_eq!(failed["code"], "exports_left", "{failed}");
    for id in SWEPT {
        if store.text(id).unwrap().is_none() {
            store.enqueue(&[id], Priority::Background).unwrap();
            finish_sweeping(&store, id);
        }
    }
    assert_eq!(listing(&app).await, (Vec::new(), 0, names.len() as u64));
    for name in &names {
        let (status, _) =
            call(app.clone(), "GET", &format!("/api/dialogue/shards/{name}"), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name} was downloaded");
    }
    std::fs::set_permissions(&shards, std::fs::Permissions::from_mode(0o755)).unwrap();
    handed_out_by_no_route(&app, &shards, &names).await;
}

/// Export files 0.6.23 recorded say neither which share wrote them nor what
/// they hold, so after the upgrade each is withdrawn and removed once,
/// through every route, without being read for its works; one export makes
/// new ones.
#[tokio::test]
async fn export_files_recorded_by_0_6_23_are_removed_once_after_the_upgrade() {
    const SWEPT: [i32; 2] = [777_000_968, 777_000_969];
    for background_only in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (grinder, store) = two_swept_works(&dir, SWEPT, true).await;
        let (app, shards) = sharing_app(&dir, grinder);
        let names = export_through(&app, background_only).await;
        let raw = store.setting("exported_shards").unwrap().unwrap();
        let mut record: Vec<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_str(&raw).unwrap();
        for entry in &mut record {
            entry.retain(|key, _| ["name", "sha256", "bytes"].contains(&key.as_str()));
        }
        store.set_setting("exported_shards", &serde_json::to_string(&record).unwrap()).unwrap();

        let name = &names[0];
        let (status, _) =
            call(app.clone(), "GET", &format!("/api/dialogue/shards/{name}"), None).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{background_only}: downloaded");
        assert!(names_in(&shards).is_empty(), "{background_only}: not removed");
        removed_and_counted(&app, &shards, &names).await;
        let again = export_through(&app, background_only).await;
        assert_eq!(listing(&app).await, (again, 0, 0), "{background_only}");
    }
}

/// The first start of this version keeps works in the reading history out,
/// and every start marks the works owed a mark; either way the export made
/// before that start, holding such a work, is removed after it.
#[tokio::test]
async fn an_earlier_export_holding_a_work_marked_at_the_next_start_is_removed() {
    const READ: i32 = 777_000_962;
    const SWEPT: i32 = 777_000_963;
    for owed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dialogue.redb");
        let shards = dir.path().join("shards");
        let app_over = |store: DialogueStore| {
            let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
            let state = AppState::new(fetcher, Config::default())
                .with_dialogue(Arc::new(store))
                .with_shards_dir(shards.clone());
            router(Arc::new(state), Reach::ThisMachine)
        };
        let history = |works: Vec<i32>, unmarked: Vec<i32>| tsuburu_dialogue::ReadingHistory {
            works: Ok(works),
            unmarked: Ok(unmarked),
            setting: "grinder",
            mark: |_| tsuburu_dialogue::ReadingMark::Read,
        };
        let store = if owed {
            // Reconciled at an earlier start, with nothing read then.
            DialogueStore::open_with_history(&path, history(Vec::new(), Vec::new())).unwrap()
        } else {
            DialogueStore::open(&path).unwrap()
        };
        store.enqueue(&[READ, SWEPT], Priority::Background).unwrap();
        finish_sweeping(&store, READ);
        finish_sweeping(&store, SWEPT);
        let app = app_over(store);
        let names = export_through(&app, true).await;
        drop(app);

        let next =
            if owed { history(Vec::new(), vec![READ]) } else { history(vec![READ], Vec::new()) };
        let store = DialogueStore::open_with_history(&path, next).unwrap();
        assert!(store.job(READ).unwrap().unwrap().from_reading, "owed={owed}");

        let app = app_over(store);
        removed_and_counted(&app, &shards, &names).await;
    }
}

/// A mark that could not be written leaves the session unsure which works
/// the reader made theirs, so every earlier export file is removed, a full
/// one too, and a new export of either share is refused: a full one would
/// carry the same gap.
#[tokio::test]
async fn a_mark_that_failed_to_write_removes_every_earlier_export_and_refuses_new_ones() {
    const READ: i32 = 777_000_964;
    for background_only in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let full = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let disk =
            FillingDisk { inner: redb::backends::InMemoryBackend::new(), full: Arc::clone(&full) };
        let store = Arc::new(DialogueStore::open_on("filling.redb", disk).unwrap());
        store.enqueue(&[READ], Priority::Background).unwrap();
        finish_sweeping(&store, READ);
        let library = tsuburu_store::Store::open(dir.path().join("library.redb")).unwrap();
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let shards = dir.path().join("shards");
        let state = AppState::full(fetcher, Config::default(), Some(library), None)
            .with_dialogue(store)
            .with_shards_dir(shards.clone());
        let app = router(Arc::new(state), Reach::ThisMachine);
        let names = export_through(&app, background_only).await;
        full.store(true, std::sync::atomic::Ordering::SeqCst);

        let (status, _) =
            call(app.clone(), "PUT", &format!("/api/history/{READ}"), Some(reader_progress(0)))
                .await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        full.store(false, std::sync::atomic::Ordering::SeqCst);
        removed_in_the_background(&shards, &names).await;
        // The store refuses writes after the failed one until it is opened
        // again, so the count of removed files is not kept here.
        handed_out_by_no_route(&app, &shards, &names).await;
        for share in [true, false] {
            let body = serde_json::json!({ "background_only": share });
            let (status, refused) =
                call(app.clone(), "POST", "/api/dialogue/export", Some(body)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{share}: {refused}");
            assert_eq!(refused["code"], "history_unread", "{refused}");
        }
    }
}
