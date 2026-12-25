//! Times "Kept from reading" and "Delete all of it" over a large synthetic
//! store: after the read-mark repair the list can hold every work swept
//! before the upgrade. Ignored, as it writes a few hundred megabytes; run it
//! with `cargo test -p tsuburu-server --test kept_list_timing -- --ignored
//! --nocapture` and read the timings it prints.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::sync::Arc;
use std::time::Instant;
use tower::ServiceExt;
use tsuburu_dialogue::{DialogueStore, PageText};
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

const WORKS: i32 = 20_000;

/// Invented Hangul text of about the size a swept work holds: 20 to 29
/// pages of 6 to 13 lines, each 6 to 23 syllables. Random syllables barely
/// compress, so the stored values are no smaller than real text.
fn invented_work(seed: &mut u64) -> Vec<PageText> {
    let mut next = |below: u64| {
        *seed =
            seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (*seed >> 33) % below
    };
    let pages = 20 + next(10) as u16;
    (0..pages)
        .map(|page| PageText {
            page,
            lines: (0..6 + next(8))
                .map(|_| {
                    (0..6 + next(18))
                        .map(|at| {
                            if at % 5 == 4 {
                                ' '
                            } else {
                                char::from_u32(0xAC00 + next(11_172) as u32)
                                    .expect("a Hangul syllable")
                            }
                        })
                        .collect()
                })
                .collect(),
        })
        .collect()
}

fn app(store: Arc<DialogueStore>) -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    let state = AppState::full(fetcher, cfg, None, None).with_dialogue(store);
    router(Arc::new(state), Reach::ThisMachine)
}

async fn call(app: axum::Router, method: &str, uri: &str) -> (StatusCode, serde_json::Value) {
    let request = Request::builder().method(method).uri(uri).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "writes a few hundred megabytes; run on the build server"]
async fn the_kept_list_and_its_delete_over_twenty_thousand_works() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dialogue.redb");
    {
        let store = DialogueStore::open(&path).unwrap();
        let started = Instant::now();
        let mut seed = 7;
        // A read page on a work with no record files the whole work as read
        // with no source: the shape the repair leaves a swept work in.
        for id in 1..=WORKS {
            store.merge_pages(id, &invented_work(&mut seed), true).unwrap();
        }
        eprintln!("built {WORKS} works in {:?}", started.elapsed());
    }
    eprintln!("file: {} MB", std::fs::metadata(&path).unwrap().len() / 1_048_576);

    // Opened again so the store's own cache starts empty.
    let store = Arc::new(DialogueStore::open(&path).unwrap());

    let started = Instant::now();
    let listed = store.stored(true, usize::MAX).unwrap();
    eprintln!("stored(true, MAX), first: {:?}", started.elapsed());
    assert_eq!(listed.len(), WORKS as usize);
    let bytes: u64 = listed.iter().map(|s| s.bytes).sum();
    eprintln!("listed size: {} MB", bytes / 1_048_576);

    let started = Instant::now();
    store.stored(true, usize::MAX).unwrap();
    eprintln!("stored(true, MAX), again: {:?}", started.elapsed());

    let router = app(Arc::clone(&store));
    let started = Instant::now();
    let (status, body) =
        call(router, "GET", "/api/dialogue/stored?reading_only=true&limit=24").await;
    eprintln!("GET /api/dialogue/stored: {:?}", started.elapsed());
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], WORKS);

    let router = app(Arc::clone(&store));
    let started = Instant::now();
    let (status, body) = call(router, "DELETE", "/api/dialogue/stored").await;
    eprintln!("DELETE /api/dialogue/stored: {:?}", started.elapsed());
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["removed"], WORKS);

    let router = app(Arc::clone(&store));
    let started = Instant::now();
    let (_, body) = call(router, "GET", "/api/dialogue/stored?reading_only=true&limit=24").await;
    eprintln!("GET /api/dialogue/stored after the delete: {:?}", started.elapsed());
    assert_eq!(body["total"], 0);
}
