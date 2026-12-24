//! Finding downloaded works by tag, and reading the tags of older ones.
//!
//! hitomi is a mock server; nothing here reaches the network.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower::ServiceExt;
use tsuburu_downloads::{Download, DownloadStore, DownloadedPage, Tagged};
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};
use wiremock::matchers::{method, path as path_matcher};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HASH: &str = "5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed5eed53e2";

fn gallery_js(title: &str, tag: &str) -> String {
    format!(
        r#"var galleryinfo = {{"title":"{title}","type":"manga","language":"korean",
        "tags":[{{"tag":"{tag}","female":"1","male":""}}],
        "artists":[{{"artist":"pallomi"}}],
        "files":[{{"hash":"{HASH}","name":"001.jpg","width":100,"height":200,"hasavif":1}}]}};"#
    )
}

fn gg_js() -> &'static str {
    "gg = { m: function(g) { var o = 1; switch (g) { case 574: o = 0; break; } return o; }, \
     b: '999/' };"
}

fn hitomi_at(server: &MockServer) -> Config {
    let host = server.uri().trim_start_matches("http://").to_string();
    Config { scheme: "http".into(), ltn_domain: host, ..Config::default() }
}

fn unreachable() -> Config {
    Config { scheme: "http".into(), ltn_domain: "127.0.0.1:1".into(), ..Config::default() }
}

fn open_downloads(dir: &tempfile::TempDir) -> Arc<DownloadStore> {
    Arc::new(DownloadStore::open(dir.path().join("downloads")).unwrap())
}

fn app(
    cfg: Config,
    downloads: &Arc<DownloadStore>,
    meta: Option<tsuburu_meta::MetaStore>,
) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let mut state = AppState::full(fetcher, cfg, None, None).with_downloads(Arc::clone(downloads));
    if let Some(meta) = meta {
        state = state.with_meta(Arc::new(meta));
    }
    router(Arc::new(state), Reach::ThisMachine)
}

/// A record as one written before tags were kept.
fn older(id: i32, title: &str) -> Download {
    Download {
        id,
        title: Some(title.into()),
        language: Some("korean".into()),
        kind: Some("manga".into()),
        pages: vec![DownloadedPage {
            page: 0,
            hash: HASH.into(),
            ext: "avif".into(),
            width: 100,
            height: 200,
        }],
        added_at: 1,
        tagged: Tagged::Unread,
    }
}

async fn call(app: &axum::Router, method: &str, uri: &str) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder().method(method).uri(uri);
    let body = if method == "POST" {
        request = request.header("content-type", "application/json");
        Body::from("{}")
    } else {
        Body::empty()
    };
    let response = app.clone().oneshot(request.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

fn ids(body: &serde_json::Value) -> Vec<i64> {
    let mut ids: Vec<i64> =
        body["ids"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
    ids.sort_unstable();
    ids
}

async fn until_filled(app: &axum::Router) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (_, body) = call(app, "GET", "/api/downloads/search?q=pallomi").await;
        if body["filling"] == false {
            return body;
        }
        assert!(Instant::now() < deadline, "the fill-in never finished");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_started_download_keeps_the_gallerys_tags() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_matcher("/galleries/100.js"))
        .respond_with(ResponseTemplate::new(200).set_body_string(gallery_js("Work", "glasses")))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_matcher("/gg.js"))
        .respond_with(ResponseTemplate::new(200).set_body_string(gg_js()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    // The page is already on disk, so starting fetches no image.
    downloads.save_image(HASH, "avif", b"x").unwrap();

    let (status, _) =
        call(&app(hitomi_at(&server), &downloads, None), "POST", "/api/downloads/100").await;
    assert_eq!(status, StatusCode::OK);

    let Tagged::Known(tags) = downloads.get(100).unwrap().unwrap().tagged else {
        panic!("the gallery's tags were not stored");
    };
    assert_eq!(tags.tags, vec!["female:glasses"]);
    assert_eq!(tags.artists, vec!["pallomi"]);
}

#[tokio::test]
async fn older_downloads_get_their_tags_from_the_snapshot_then_from_hitomi() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_matcher("/galleries/1.js"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(gallery_js("First", "glasses"))
                // Long enough that the first answer is given before it lands.
                .set_delay(Duration::from_millis(300)),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_matcher("/galleries/2.js"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_matcher("/galleries/3.js"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    for (id, title) in [(1, "First"), (2, "Second"), (3, "Third")] {
        downloads.put(&older(id, title)).unwrap();
    }
    let meta = tsuburu_meta::MetaStore::open(dir.path().join("meta.redb")).unwrap();
    meta.upsert(&tsuburu_meta::Work {
        id: 3,
        title: "Third".into(),
        artists: vec!["pallomi".into()],
        tags: vec!["female:glasses".into()],
        ..tsuburu_meta::Work::default()
    })
    .unwrap();
    let app = app(hitomi_at(&server), &downloads, Some(meta));

    let (status, body) = call(&app, "GET", "/api/downloads/search?q=female:glasses").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["filling"], true, "answered before hitomi did");
    assert_eq!(ids(&body), vec![3], "the snapshot's work is found at once");
    assert_eq!(body["untagged"], 2);
    // The request that started it has finished; the fill-in carries on and
    // lands gallery 1's tags after it.

    let body = until_filled(&app).await;
    assert_eq!(ids(&body), vec![1, 3]);
    assert_eq!(body["untagged"], 1, "the 404 is unavailable, and still untagged");
    assert_eq!(downloads.get(2).unwrap().unwrap().tagged, Tagged::Unavailable);

    let before = server.received_requests().await.unwrap().len();
    let (_, body) = call(&app, "GET", "/api/downloads/search?q=female:glasses").await;
    assert_eq!(ids(&body), vec![1, 3]);
    assert_eq!(body["filling"], false);
    assert_eq!(server.received_requests().await.unwrap().len(), before, "nothing is asked twice");
}

#[tokio::test]
async fn with_hitomi_unreachable_the_search_still_answers_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    downloads.put(&older(5, "안경 선배")).unwrap();
    let app = app(unreachable(), &downloads, None);

    let asked = Instant::now();
    let (status, body) = call(&app, "GET", "/api/downloads/search?q=%EC%95%88%EA%B2%BD").await;
    assert_eq!(status, StatusCode::OK);
    assert!(asked.elapsed() < Duration::from_secs(1));
    assert_eq!(ids(&body), vec![5], "found by its title");
    assert!(body["untagged"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn the_search_answers_in_its_documented_shape() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    let mut tagged = older(9, "Nine");
    tagged.tagged = Tagged::Known(tsuburu_downloads::Tags {
        tags: vec!["glasses".into()],
        ..Default::default()
    });
    downloads.put(&tagged).unwrap();
    let app = app(unreachable(), &downloads, None);

    let (status, body) = call(&app, "GET", "/api/downloads/search?q=-glasses").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, serde_json::json!({ "ids": [], "untagged": 0, "filling": false }));

    let (status, _) = call(&app, "GET", "/api/downloads/search?q=%20").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(&app, "GET", "/api/downloads/search").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(&app, "GET", "/api/downloads/9").await;
    assert_eq!(status, StatusCode::OK, "a work's own address still answers");
    assert_eq!(body["id"], 9);

    let (status, body) = call(&app, "GET", "/api/downloads/10").await;
    assert_eq!(status, StatusCode::OK, "a work never downloaded is not a bad request");
    assert_eq!(body, serde_json::Value::Null);
}

/// A failure that is not a 404 stops the run, leaves the works unread for a
/// later launch, and is not retried in this one.
async fn a_failure_stops_the_fill_in(failing: ResponseTemplate) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_matcher("/galleries/1.js"))
        .respond_with(failing)
        .mount(&server)
        .await;
    // Slow enough that their workers are still busy when gallery 1 fails,
    // so the galleries queued behind them are not started.
    for id in 2..=4 {
        Mock::given(method("GET"))
            .and(path_matcher(format!("/galleries/{id}.js")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(gallery_js("Busy", "glasses"))
                    .set_delay(Duration::from_millis(1500)),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    for id in 5..=8 {
        Mock::given(method("GET"))
            .and(path_matcher(format!("/galleries/{id}.js")))
            .respond_with(ResponseTemplate::new(200).set_body_string(gallery_js("Queued", "x")))
            .expect(0)
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    let downloads = open_downloads(&dir);
    for id in 1..=8 {
        downloads.put(&older(id, "Work")).unwrap();
    }
    let app = app(hitomi_at(&server), &downloads, None);

    let (_, body) = call(&app, "GET", "/api/downloads/search?q=pallomi").await;
    assert_eq!(body["filling"], true);
    let body = until_filled(&app).await;
    assert_eq!(body["untagged"], 5, "gallery 1 and the four queued behind it");
    for id in [1, 5, 6, 7, 8] {
        assert_eq!(downloads.get(id).unwrap().unwrap().tagged, Tagged::Unread, "gallery {id}");
    }

    let before = server.received_requests().await.unwrap().len();
    let (_, body) = call(&app, "GET", "/api/downloads/search?q=pallomi").await;
    assert_eq!(body["filling"], false);
    assert_eq!(server.received_requests().await.unwrap().len(), before, "not run twice");
}

#[tokio::test]
async fn a_server_error_stops_the_fill_in() {
    a_failure_stops_the_fill_in(ResponseTemplate::new(500)).await;
}

#[tokio::test]
async fn an_unreadable_gallery_stops_the_fill_in_rather_than_marking_it_gone() {
    a_failure_stops_the_fill_in(ResponseTemplate::new(200).set_body_string("<html>sign in</html>"))
        .await;
}

/// Takes out of `dir` what a phone's system backup leaves out, as a restore
/// from that backup would find it.
fn restore_from_system_backup(dir: &std::path::Path) {
    for name in tsuburu_store::KEPT_OUT_OF_SYSTEM_BACKUP {
        let path = dir.join(name);
        if path.is_dir() {
            std::fs::remove_dir_all(&path).unwrap();
        } else if path.exists() {
            std::fs::remove_file(&path).unwrap();
        }
    }
}

#[tokio::test]
async fn after_a_restore_from_the_system_backup_downloads_are_empty_and_favorites_stay() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("library.redb");
    {
        let store = tsuburu_store::Store::open(&library).unwrap();
        store
            .add_favorite(tsuburu_store::Summary {
                id: 7,
                title: Some("starred".into()),
                language: None,
                kind: None,
                pages: 1,
                thumbnail_hash: None,
                wide: false,
            })
            .unwrap();
        let downloads = DownloadStore::open(dir.path()).unwrap();
        downloads.put(&older(5, "downloaded")).unwrap();
        downloads.save_image(HASH, "avif", b"page").unwrap();
    }

    restore_from_system_backup(dir.path());

    let store = tsuburu_store::Store::open(&library).unwrap();
    let downloads = Arc::new(DownloadStore::open(dir.path()).unwrap());
    assert_eq!(downloads.read_image(HASH, "avif").unwrap(), None);
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let state = AppState::full(fetcher, unreachable(), Some(store), None).with_downloads(downloads);
    let app = router(Arc::new(state), Reach::ThisMachine);

    let (status, body) = call(&app, "GET", "/api/downloads").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"], serde_json::json!([]), "{body}");
    assert_eq!(body["bytes"], 0, "{body}");
    let (status, body) = call(&app, "GET", "/api/favorites").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().map(Vec::len), Some(1), "{body}");
}
