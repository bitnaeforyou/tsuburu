//! API 계약 테스트.
//!
//! 목 서버를 hitomi 자리에 세우고 라우터를 그대로 호출한다. 네트워크를 타지
//! 않으므로 기본 `cargo test`에서 돈다.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};
use wiremock::matchers::{method, path as path_matcher};
use wiremock::{Mock, MockServer, ResponseTemplate};

const HASH: &str = "637a35d9d5a892a8b86b97fe9b42e5cf49b8edd6685f7e1baf8f3b361f6cd3e2";
const VERSION: &str = "1788594832";

/// 검색어 하나만 담은 리프 노드. 포맷은 스펙 부록 A를 따른다.
fn leaf_index(key: [u8; 4], entry: (u64, i32)) -> Vec<u8> {
    let mut node = Vec::new();
    node.extend_from_slice(&1i32.to_be_bytes()); // number_of_keys
    node.extend_from_slice(&4i32.to_be_bytes()); // key_size
    node.extend_from_slice(&key);
    node.extend_from_slice(&1i32.to_be_bytes()); // number_of_datas
    node.extend_from_slice(&entry.0.to_be_bytes());
    node.extend_from_slice(&entry.1.to_be_bytes());
    node.extend_from_slice(&[0u8; 8 * 17]); // subnode addresses, all zero -> leaf
    node.resize(464, 0);
    node
}

fn id_block(ids: &[i32]) -> Vec<u8> {
    let mut out = (ids.len() as i32).to_be_bytes().to_vec();
    for id in ids {
        out.extend_from_slice(&id.to_be_bytes());
    }
    out
}

fn nozomi(ids: &[i32]) -> Vec<u8> {
    ids.iter().flat_map(|id| id.to_be_bytes()).collect()
}

fn gg_js() -> String {
    "gg = { m: function(g) { var o = 1; switch (g) { case 574: o = 0; break; } return o; }, \
     b: '999/' };"
        .into()
}

fn gallery_js() -> String {
    format!(
        r#"var galleryinfo = {{"title":"Test Gallery","type":"doujinshi","language":"japanese",
        "galleryurl":"/doujinshi/test-1.html","date":"2026-01-01",
        "tags":[{{"tag":"glasses","female":"","male":""}}],
        "files":[{{"hash":"{HASH}","name":"001.jpg","width":100,"height":200,"hasavif":1}}]}};"#
    )
}

async fn hitomi_stub() -> MockServer {
    let server = MockServer::start().await;
    let ids = id_block(&[300, 200, 100]);

    Mock::given(method("GET"))
        .and(path_matcher("/galleriesindex/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(VERSION))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path_matcher(format!("/galleriesindex/galleries.{VERSION}.index")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(leaf_index(tsuburu_hitomi::hash_term("naruto"), (0, 16))),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path_matcher(format!("/galleriesindex/galleries.{VERSION}.data")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(ids))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path_matcher("/gg.js"))
        .respond_with(ResponseTemplate::new(200).set_body_string(gg_js()))
        .mount(&server)
        .await;

    // 둘러보기와 정렬에 쓰이는 목록들
    for path in [
        "/index-all.nozomi",
        "/index-korean.nozomi",
        "/popular/week-all.nozomi",
        "/type/manga-all.nozomi",
    ] {
        // 인기순 목록은 날짜순과 다른 순서로 둔다. 정렬이 실제로 반영되는지
        // 확인하기 위해서다.
        let ids: Vec<i32> = if path.starts_with("/popular") {
            vec![100, 300, 200]
        } else if path.starts_with("/type") {
            vec![300, 100]
        } else {
            vec![300, 200, 100]
        };
        Mock::given(method("GET"))
            .and(path_matcher(path))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(nozomi(&ids)))
            .mount(&server)
            .await;
    }

    for id in [100, 200, 300] {
        Mock::given(method("GET"))
            .and(path_matcher(format!("/galleries/{id}.js")))
            .respond_with(ResponseTemplate::new(200).set_body_string(gallery_js()))
            .mount(&server)
            .await;
    }

    server
}

fn app(server: &MockServer) -> axum::Router {
    let host = server.uri().trim_start_matches("http://").to_string();
    let cfg = Config { scheme: "http".into(), ltn_domain: host, ..Config::default() };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    router(Arc::new(AppState::new(fetcher, cfg)), Reach::ThisMachine)
}

async fn get_json(app: axum::Router, uri: &str) -> (StatusCode, serde_json::Value) {
    let response =
        app.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

#[tokio::test]
async fn search_returns_ids_and_total() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=naruto").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3);
    assert_eq!(body["ids"], serde_json::json!([300, 200, 100]));
}

#[tokio::test]
async fn search_honours_offset_and_limit() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=naruto&offset=1&limit=1").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3, "total is the whole result set, not the page");
    assert_eq!(body["ids"], serde_json::json!([200]));
}

#[tokio::test]
async fn no_terms_browses_the_sorted_list() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3);
    assert_eq!(body["ids"], serde_json::json!([300, 200, 100]));
}

#[tokio::test]
async fn exclusions_alone_are_a_bad_request() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=-yaoi").await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_request");
}

#[tokio::test]
async fn an_unknown_sort_is_rejected() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=naruto&sort=nonsense").await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().contains("nonsense"));
}

/// A language or a kind is a word hitomi uses in a file name, and nothing
/// that could make the file name a path.
#[tokio::test]
async fn a_filter_that_is_not_a_plain_word_is_rejected() {
    let server = hitomi_stub().await;
    for uri in [
        "/api/search?q=&kind=../galleriesindex/x",
        "/api/search?q=&language=..%2Fx",
        "/api/search?q=naruto&language=korean%3Fx",
        "/api/artists/someone?language=../x",
        "/api/series/something?language=a%2Fb",
    ] {
        let (status, _) = get_json(app(&server), uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
    }
    // Nothing was asked of hitomi on the way to those refusals.
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn language_filter_selects_a_different_list() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=&language=korean").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ids"], serde_json::json!([300, 200, 100]));
}

#[tokio::test]
async fn browsing_a_type_pages_that_list_directly() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=&kind=manga").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 2);
    assert_eq!(body["ids"], serde_json::json!([300, 100]));
}

#[tokio::test]
async fn popularity_sort_reorders_search_results() {
    let server = hitomi_stub().await;
    // 검색 결과는 날짜순으로 [300, 200, 100]이지만
    // 인기 목록은 [100, 300, 200] 순서다.
    let (status, body) = get_json(app(&server), "/api/search?q=naruto&sort=week").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 3);
    assert_eq!(body["ids"], serde_json::json!([100, 300, 200]));
}

/// hitomi lists by date added; a stub whose date order is not the order of
/// the numbers shows the ascending order is computed, not read off a list.
async fn glasses_stub() -> MockServer {
    let server = hitomi_stub().await;
    Mock::given(method("GET"))
        .and(path_matcher("/tag/female:glasses-all.nozomi"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(nozomi(&[200, 300, 100])))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn lowest_number_first_sorts_the_whole_result() {
    let server = glasses_stub().await;
    let (status, newest) = get_json(app(&server), "/api/search?q=female:glasses").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(newest["ids"], serde_json::json!([200, 300, 100]));
    let (_, explicit) = get_json(app(&server), "/api/search?q=female:glasses&order=default").await;
    assert_eq!(explicit["ids"], newest["ids"], "`default` is today's order");

    let (status, first) =
        get_json(app(&server), "/api/search?q=female:glasses&order=asc&limit=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["ids"], serde_json::json!([100, 200]));
    assert_eq!(first["total"], newest["total"]);
    let (_, second) =
        get_json(app(&server), "/api/search?q=female:glasses&order=asc&limit=2&offset=2").await;
    assert_eq!(second["ids"], serde_json::json!([300]));
}

#[tokio::test]
async fn lowest_number_first_is_refused_where_it_has_no_meaning() {
    let server = glasses_stub().await;
    for (uri, why) in [
        ("/api/search?q=female:glasses&sort=week&order=asc", "a popularity sort"),
        ("/api/search?q=&order=asc", "nothing searched for"),
        ("/api/search?q=female:glasses&order=desc", "an unknown order"),
    ] {
        let (status, body) = get_json(app(&server), uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
        assert!(body["message"].is_string(), "{why}");
    }
}

#[tokio::test]
async fn unknown_term_returns_an_empty_page() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=nothingmatchesthis").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 0);
    assert_eq!(body["ids"], serde_json::json!([]));
}

/// hitomi answers 404 for a tag it keeps no list for; the stub has none for
/// this one, and wiremock answers 404 for anything it was not given.
#[tokio::test]
async fn a_tag_hitomi_does_not_have_is_an_empty_page() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=female:zz_no_such_tag_qx").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0);
    assert_eq!(body["ids"], serde_json::json!([]));
}

/// Lists hitomi keeps for the did-you-mean tests: `female:glasses` and
/// `male:glasses` as tags, `naruto` only as a series.
async fn mount_name_lists(server: &MockServer) {
    for list in [
        "/tag/female:glasses-all.nozomi",
        "/tag/male:glasses-all.nozomi",
        "/series/naruto-all.nozomi",
    ] {
        Mock::given(method("GET"))
            .and(path_matcher(list))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(nozomi(&[300, 200])))
            .mount(server)
            .await;
    }
}

/// A tag one letter off a real one comes back with the real one offered,
/// once hitomi has said it keeps that tag, while what is searched is still
/// what was typed.
#[tokio::test]
async fn a_misspelt_tag_comes_back_with_the_one_it_likely_meant() {
    let server = hitomi_stub().await;
    mount_name_lists(&server).await;
    let (status, body) = get_json(app(&server), "/api/search?q=female:glases").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0);
    assert_eq!(body["terms"][0]["used"], "female:glases");
    assert_eq!(body["terms"][0]["meant"], "female:glasses");

    let (_, body) = get_json(app(&server), "/api/search?q=naruto").await;
    assert!(body["terms"][0].get("meant").is_none(), "{body}");
}

/// The dictionary knows words, not where hitomi keeps them. A word it has
/// that hitomi lists only as a series, or not under the namespace typed, is
/// no tag to offer: following it would be a second empty page.
#[tokio::test]
async fn a_candidate_hitomi_does_not_keep_under_that_namespace_is_not_offered() {
    let server = hitomi_stub().await;
    mount_name_lists(&server).await;

    for typed in ["female:narutp", "tag:glasbes"] {
        let (status, body) = get_json(app(&server), &format!("/api/search?q={typed}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["total"], 0, "{typed}");
        assert!(body["terms"][0].get("meant").is_none(), "{typed}: {body}");
    }
}

/// Nothing is offered while the search found something: the offer is for
/// an empty page, and asking hitomi about it costs requests.
#[tokio::test]
async fn a_search_that_found_works_is_offered_nothing() {
    let server = hitomi_stub().await;
    mount_name_lists(&server).await;
    let (status, body) = get_json(app(&server), "/api/search?q=naruto%20-female:glases").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 3, "{body}");
    assert!(body["terms"].as_array().unwrap().iter().all(|t| t.get("meant").is_none()), "{body}");
}

/// An unknown excluded tag excludes nothing, so excluding the one it likely
/// meant cannot fill an empty page; it is neither offered nor asked about.
#[tokio::test]
async fn an_excluded_misspelt_tag_is_offered_nothing() {
    let server = hitomi_stub().await;
    mount_name_lists(&server).await;
    let (status, body) =
        get_json(app(&server), "/api/search?q=female:zz_no_such_tag_qx%20-female:glases").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0, "{body}");
    assert!(body["terms"].as_array().unwrap().iter().all(|t| t.get("meant").is_none()), "{body}");
    assert_eq!(requests_about(&server, "glasses").await, 0);
}

/// How many requests hitomi got for a list whose name holds `word`.
async fn requests_about(server: &MockServer, word: &str) -> usize {
    server.received_requests().await.unwrap().iter().filter(|r| r.url.path().contains(word)).count()
}

fn state_over(server: &MockServer, dir: &tempfile::TempDir) -> Arc<AppState> {
    let store = tsuburu_store::Store::open(dir.path().join("test.redb")).unwrap();
    let host = server.uri().trim_start_matches("http://").to_string();
    let cfg = Config { scheme: "http".into(), ltn_domain: host, ..Config::default() };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    Arc::new(AppState::with_store(fetcher, cfg, Some(store)))
}

/// What hitomi said about a candidate is written down, so the same empty
/// search on a later run asks it nothing at all.
#[tokio::test]
async fn a_repeated_empty_search_asks_hitomi_nothing_the_second_time() {
    let server = hitomi_stub().await;
    mount_name_lists(&server).await;
    let dir = tempfile::tempdir().unwrap();

    let state = state_over(&server, &dir);
    let (_, body) =
        get_json(router(Arc::clone(&state), Reach::ThisMachine), "/api/search?q=female:glases")
            .await;
    assert_eq!(body["terms"][0]["meant"], "female:glasses", "{body}");
    let first = requests_about(&server, "glasses").await;
    assert!((1..=3).contains(&first), "one word under three namespaces at most, got {first}");
    drop(state);

    // A fresh state: nothing is left in the fetcher's memory, only the store.
    let state = state_over(&server, &dir);
    let (_, body) =
        get_json(router(state, Reach::ThisMachine), "/api/search?q=female:glases").await;
    assert_eq!(body["terms"][0]["meant"], "female:glasses", "{body}");
    assert_eq!(requests_about(&server, "glasses").await, first);
}

/// A stalled hitomi does not hold the empty page: past a few seconds it
/// comes back with no offer, and nothing half-answered is written down.
#[tokio::test]
async fn a_stalled_confirmation_offers_nothing_and_writes_nothing_down() {
    let server = hitomi_stub().await;
    for list in [
        "/tag/female:glasses-all.nozomi",
        "/tag/male:glasses-all.nozomi",
        "/tag/glasses-all.nozomi",
    ] {
        Mock::given(path_matcher(list))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_bytes(nozomi(&[300, 200]))
                    .set_delay(std::time::Duration::from_secs(60)),
            )
            .mount(&server)
            .await;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = state_over(&server, &dir);

    let started = std::time::Instant::now();
    let (status, body) =
        get_json(router(Arc::clone(&state), Reach::ThisMachine), "/api/search?q=female:glases")
            .await;
    let waited = started.elapsed();

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0, "{body}");
    assert!(body["terms"][0].get("meant").is_none(), "{body}");
    assert!(waited < std::time::Duration::from_secs(10), "waited {waited:?}");
    let written = state.store.as_ref().unwrap().known_words(&["glasses".to_string()]).unwrap();
    assert!(written.is_empty(), "{written:?}");
}

/// The cheap path learns from the count alone that the list is not there,
/// so it does not ask hitomi a second time for a page of it.
#[tokio::test]
async fn a_missing_tag_costs_one_list_request() {
    let server = hitomi_stub().await;
    let (status, _) = get_json(app(&server), "/api/search?q=female:zz_no_such_tag_qx").await;
    assert_eq!(status, StatusCode::OK);

    let list_requests = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().starts_with("/tag/female:zz"))
        .count();
    assert_eq!(list_requests, 1);
}

#[tokio::test]
async fn a_missing_tag_is_empty_in_every_order_and_language() {
    let server = glasses_stub().await;
    for query in [
        "q=female:zz_no_such_tag_qx",
        "q=female:zz_no_such_tag_qx&order=asc",
        "q=female:zz_no_such_tag_qx&language=korean",
        "q=female:zz_no_such_tag_qx&language=korean&order=asc",
        "q=female:glasses+female:zz_no_such_tag_qx",
        "q=female:glasses+female:zz_no_such_tag_qx&order=asc",
    ] {
        let (status, body) = get_json(app(&server), &format!("/api/search?{query}")).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        assert_eq!(body["total"], 0, "{query}");
        assert_eq!(body["ids"], serde_json::json!([]), "{query}");
    }
}

#[tokio::test]
async fn excluding_a_missing_tag_leaves_the_rest_as_it_was() {
    let server = glasses_stub().await;
    for order in ["", "&order=asc"] {
        let (_, plain) =
            get_json(app(&server), &format!("/api/search?q=female:glasses{order}")).await;
        let (status, without) = get_json(
            app(&server),
            &format!("/api/search?q=female:glasses+-female:zz_no_such_tag_qx{order}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{without}");
        assert_eq!(without["ids"], plain["ids"], "order {order:?}");
        assert_eq!(without["total"], plain["total"], "order {order:?}");
    }
}

/// Only a 404 means hitomi has no such list; a server error is hitomi not
/// answering, and saying "nothing found" then would be a lie.
#[tokio::test]
async fn a_failing_tag_list_is_still_a_network_error() {
    let server = hitomi_stub().await;
    Mock::given(method("GET"))
        .and(path_matcher("/tag/female:broken-all.nozomi"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    for query in ["q=female:broken", "q=female:broken&order=asc"] {
        let (status, body) = get_json(app(&server), &format!("/api/search?{query}")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{query}: {body}");
        assert_eq!(body["error"], "network", "{query}");
    }
}

fn app_with_home(server: &MockServer, dir: &tempfile::TempDir, tags: &[&str]) -> axum::Router {
    let store = tsuburu_store::Store::open(dir.path().join("test.redb")).unwrap();
    let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
    store.set_home_tags(&tags).unwrap();
    let host = server.uri().trim_start_matches("http://").to_string();
    let cfg = Config { scheme: "http".into(), ltn_domain: host, ..Config::default() };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    router(Arc::new(AppState::with_store(fetcher, cfg, Some(store))), Reach::ThisMachine)
}

/// hitomi answering that the home tags have no works is an answer: the first
/// screen keeps to them and so shows nothing, as a bare word would.
#[tokio::test]
async fn home_tags_hitomi_has_no_list_for_narrow_the_first_screen_to_nothing() {
    let server = hitomi_stub().await;
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_home(&server, &dir, &["female:zz_no_such_tag_qx", "artist:zz_nobody_qx"]);

    let (status, body) = get_json(app, "/api/search").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["narrowed"], true);
    assert_eq!(body["total"], 0);
    assert_eq!(body["ids"], serde_json::json!([]));
}

/// hitomi not answering for the home tag says nothing about its works, so the
/// first screen is left as it would be with no home tags at all.
#[tokio::test]
async fn a_home_tag_hitomi_fails_to_answer_for_leaves_the_first_screen_alone() {
    let server = hitomi_stub().await;
    Mock::given(method("GET"))
        .and(path_matcher("/tag/female:broken-all.nozomi"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let app = app_with_home(&server, &dir, &["female:broken"]);

    let (status, body) = get_json(app, "/api/search").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["narrowed"], false);
    assert_eq!(body["total"], 3);
    assert_eq!(body["ids"], serde_json::json!([300, 200, 100]));
}

#[tokio::test]
async fn cards_summarise_galleries_without_exposing_hitomi() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/cards?ids=300,200").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 2);
    assert_eq!(body[0]["title"], "Test Gallery");
    assert_eq!(body[0]["pages"], 1);
    assert_eq!(body[0]["tags"], serde_json::json!(["glasses"]));
    assert_eq!(body[0]["thumbnail"], format!("/tn/{HASH}.avif"));
}

#[tokio::test]
async fn gallery_returns_proxied_page_urls() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/gallery/300").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], 300);
    assert_eq!(body["pages"][0]["src"], format!("/img/{HASH}.avif"));
    assert_eq!(body["pages"][0]["width"], 100);
    assert!(
        !body.to_string().contains("gold-usergeneratedcontent"),
        "the browser must never be handed a hitomi URL"
    );
}

#[tokio::test]
async fn format_changes_are_reported_as_such() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_matcher("/galleriesindex/version"))
        .respond_with(ResponseTemplate::new(200).set_body_string(VERSION))
        .mount(&server)
        .await;
    // 노드 자리에 쓰레기를 돌려준다 — 사이트가 포맷을 바꾼 상황이다.
    Mock::given(method("GET"))
        .and(path_matcher(format!("/galleriesindex/galleries.{VERSION}.index")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0xffu8; 464]))
        .mount(&server)
        .await;

    let (status, body) = get_json(app(&server), "/api/search?q=naruto").await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"], "format_changed");
    assert!(
        body["message"].as_str().unwrap().contains("needs an update"),
        "the message must tell the user what to do: {body}"
    );
}

#[tokio::test]
async fn unreachable_hitomi_is_reported_as_a_network_error() {
    let cfg = Config {
        scheme: "http".into(),
        // 예약된 포트. 연결이 즉시 실패한다.
        ltn_domain: "127.0.0.1:9".into(),
        ..Config::default()
    };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let app = router(Arc::new(AppState::new(fetcher, cfg)), Reach::ThisMachine);

    let (status, body) = get_json(app, "/api/search?q=naruto").await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "network");
}

#[tokio::test]
async fn image_proxy_rejects_a_malformed_hash() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/img/notahash.avif").await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_request");
}

#[tokio::test]
async fn image_proxy_rejects_unsupported_extensions() {
    let server = hitomi_stub().await;
    let (status, _) = get_json(app(&server), &format!("/img/{HASH}.png")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn korean_terms_are_translated_and_reported() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=%EA%B1%B0%EC%9C%A0").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["terms"][0]["input"], "거유");
    assert_eq!(body["terms"][0]["used"], "big breasts");
    assert_eq!(body["terms"][0]["translated"], true);
}

#[tokio::test]
async fn untranslatable_terms_are_reported_as_such() {
    // 작가 이름은 사전에 거의 없다. 사용자가 그 사실을 알 수 있어야 한다.
    let server = hitomi_stub().await;
    let (status, body) = get_json(
        app(&server),
        "/api/search?q=%EC%8B%9C%EC%99%80%EC%8A%A4%EB%85%B8%EC%98%A4%ED%82%A4%EB%82%98",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["terms"][0]["translated"], false);
    assert_eq!(body["terms"][0]["used"], "시와스노오키나");
}

#[tokio::test]
async fn english_search_still_reports_its_terms() {
    let server = hitomi_stub().await;
    let (status, body) = get_json(app(&server), "/api/search?q=naruto").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["terms"][0]["used"], "naruto");
    assert_eq!(body["terms"][0]["translated"], false);
    assert_eq!(body["ids"], serde_json::json!([300, 200, 100]));
}

#[tokio::test]
async fn image_proxy_refreshes_gg_after_a_404() {
    // gg.js의 경로 접두사는 주기적으로 회전한다. 낡은 값으로 만든 URL은 404가
    // 나므로, 한 번 다시 받아 재시도해야 한다. 그러지 않으면 TTL이 만료될
    // 때까지 모든 이미지가 깨진 것처럼 보인다.
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path_matcher("/gg.js"))
        .respond_with(ResponseTemplate::new(200).set_body_string(gg_js()))
        .expect(2..)
        .mount(&server)
        .await;

    let (status, body) = get_json(app(&server), &format!("/img/{HASH}.avif")).await;

    // 목에는 실제 이미지가 없으므로 최종적으로는 실패한다. 확인하려는 것은
    // gg.js를 두 번 이상 받았는지, 즉 재시도가 일어났는지다.
    assert_ne!(status, StatusCode::OK);
    assert_eq!(body["error"], "network");
}

/// hitomi not answering is not hitomi saying no.
///
/// Suggestions are only offered for words hitomi confirms it has a list for,
/// which is what keeps a bare `blowjob` - a word its index holds no key for -
/// out of the box. A request that fails arrives at the same place as a 404,
/// and reading it as one empties the suggestion box the moment the network
/// falters, and then remembers that emptiness for good.
#[tokio::test]
async fn a_word_is_still_offered_when_hitomi_cannot_be_reached() {
    // No mock server at all: every probe fails to connect.
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:1".into(), ..Config::default() };
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let app = router(Arc::new(AppState::new(fetcher, cfg)), Reach::ThisMachine);

    let response = app
        .oneshot(
            Request::builder().uri("/api/words?q=blowjob&limit=5").body(Body::empty()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let words: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let words = words.as_array().expect("an array of words");
    assert!(!words.is_empty(), "the box went empty because hitomi could not be reached: {words:?}");
    // And without a count, because none was learned.
    assert!(
        words.iter().all(|w| w.get("works").is_none()),
        "a count was invented for a word nobody could ask about: {words:?}"
    );
}
