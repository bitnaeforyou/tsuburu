//! A server that answers only the window holding the key it was started with.
//!
//! Nothing here reaches hitomi: a stub that answers 404 to everything stands
//! in for it, and the library lives in a temporary directory.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, Uri, header};
use axum::response::Response;
use http_body_util::BodyExt;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::launch_key::LaunchKey;
use tsuburu_server::{AppState, router};
use wiremock::MockServer;

const HOST: &str = "127.0.0.1:8420";
const REFUSAL: &str = "this app's server answers only to the app's own window";

/// The stub and the library directory have to outlive the requests.
struct App {
    router: Router,
    _hitomi: MockServer,
    _dir: tempfile::TempDir,
}

async fn server() -> App {
    let hitomi = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let store = tsuburu_store::Store::open(dir.path().join("test.redb")).unwrap();
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg = Config {
        scheme: "http".into(),
        ltn_domain: hitomi.address().to_string(),
        content_domain: format!("localhost:{}", hitomi.address().port()),
        ..Config::default()
    };
    let state = Arc::new(AppState::with_store(fetcher, cfg, Some(store)));
    App { router: router(state, Reach::ThisMachine), _hitomi: hitomi, _dir: dir }
}

async fn keyed_server(key: &LaunchKey) -> App {
    let app = server().await;
    App { router: key.required_by(app.router), ..app }
}

fn request(method: &str, uri: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri).header(header::HOST, HOST);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(Body::empty()).unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> Response {
    app.clone().oneshot(request).await.unwrap()
}

async fn ask(app: &Router, method: &str, uri: &str, headers: &[(&str, &str)]) -> Response {
    send(app, request(method, uri, headers)).await
}

async fn text_of(response: Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn header_of(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers.get(name).map(|v| v.to_str().unwrap()).unwrap_or_default()
}

fn hex_of(key: &LaunchKey) -> String {
    key.entry_path().strip_prefix("/?key=").unwrap().to_string()
}

/// The `name=value` part of the cookie the entry request sets, as a webview
/// would send it back.
async fn cookie_for(app: &Router, key: &LaunchKey) -> String {
    let response = ask(app, "GET", &key.entry_path(), &[]).await;
    let set = header_of(response.headers(), header::SET_COOKIE);
    set.split(';').next().unwrap().to_string()
}

async fn assert_refused(response: Response, what: &str) {
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "{what}");
    assert!(response.headers().get(header::SET_COOKIE).is_none(), "{what} set a cookie");
    assert_eq!(text_of(response).await, REFUSAL, "{what}");
}

#[tokio::test]
async fn nothing_is_answered_without_the_key() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let asked = [
        ("GET", "/"),
        ("GET", "/index.html"),
        ("GET", "/api/history"),
        ("GET", "/api/favorites"),
        ("GET", "/api/hidden"),
        ("GET", "/img/a.avif"),
        ("GET", "/tn/a.avif"),
        ("GET", "/tn/wide/a.avif"),
        ("POST", "/api/refresh"),
        ("PUT", "/api/hidden"),
        ("DELETE", "/api/history"),
    ];
    for (method, uri) in asked {
        let response = ask(&app.router, method, uri, &[]).await;
        assert_refused(response, &format!("{method} {uri}")).await;
    }
}

#[tokio::test]
async fn a_wrong_key_is_refused() {
    let key = LaunchKey::generate().unwrap();
    let other = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let hex = hex_of(&key);
    let short = &hex[..hex.len() - 1];
    for cookie in [
        format!("tsuburu_key={}", hex_of(&other)),
        format!("tsuburu_key={short}"),
        "tsuburu_key=".to_string(),
    ] {
        let response = ask(&app.router, "GET", "/", &[("cookie", &cookie)]).await;
        assert_refused(response, &cookie).await;
    }
    let response = ask(&app.router, "GET", &other.entry_path(), &[]).await;
    assert_refused(response, "another key in the address").await;
}

#[tokio::test]
async fn the_key_in_the_address_is_traded_for_a_cookie() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let response = ask(&app.router, "GET", &key.entry_path(), &[]).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let headers = response.headers();
    assert_eq!(header_of(headers, header::LOCATION), "/");
    assert_eq!(header_of(headers, header::CACHE_CONTROL), "no-store");
    let set = header_of(headers, header::SET_COOKIE);
    assert!(set.starts_with(&format!("tsuburu_key={};", hex_of(&key))), "{set}");
    let attributes: Vec<&str> = set.split(';').skip(1).map(str::trim).collect();
    for wanted in ["Path=/", "HttpOnly", "SameSite=Lax", "Max-Age=31536000"] {
        assert!(attributes.contains(&wanted), "{wanted} missing from {set}");
    }
    assert!(text_of(response).await.is_empty());
}

/// `Secure` is not kept over plain HTTP by every webview, and a cookie for an
/// address is only ever for that address.
#[tokio::test]
async fn the_cookie_is_neither_secure_nor_for_a_domain() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let response = ask(&app.router, "GET", &key.entry_path(), &[]).await;
    let set = header_of(response.headers(), header::SET_COOKIE).to_ascii_lowercase();
    let attributes: Vec<&str> = set.split(';').skip(1).map(str::trim).collect();
    assert!(!attributes.contains(&"secure"), "{set}");
    assert!(!attributes.iter().any(|a| a.starts_with("domain=")), "{set}");
    assert!(attributes.contains(&"samesite=lax"), "{set}");
    assert!(!set.starts_with("__host-"), "{set}");
}

#[tokio::test]
async fn the_cookie_opens_what_the_interface_asks_for() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let cookie = cookie_for(&app.router, &key).await;

    let page = ask(&app.router, "GET", "/", &[("cookie", &cookie)]).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert!(header_of(page.headers(), header::CONTENT_TYPE).starts_with("text/html"));

    let same_origin = ("sec-fetch-site", "same-origin");
    let history =
        ask(&app.router, "GET", "/api/history", &[("cookie", &cookie), same_origin]).await;
    assert_eq!(history.status(), StatusCode::OK);

    let put = Request::builder()
        .method("PUT")
        .uri("/api/hidden")
        .header(header::HOST, HOST)
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(r#"{"tags":["language:english"]}"#))
        .unwrap();
    assert_eq!(send(&app.router, put).await.status(), StatusCode::OK);
    let hidden = ask(&app.router, "GET", "/api/hidden", &[("cookie", &cookie), same_origin]).await;
    assert_eq!(hidden.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&text_of(hidden).await).unwrap();
    assert_eq!(body, serde_json::json!({ "tags": ["language:english"] }));

    let thumbnail = ask(&app.router, "GET", "/tn/a.avif", &[("cookie", &cookie)]).await;
    assert_ne!(text_of(thumbnail).await, REFUSAL);
}

#[tokio::test]
async fn the_entry_works_again_in_the_same_launch() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let cookie = cookie_for(&app.router, &key).await;
    let with_cookie = ask(&app.router, "GET", &key.entry_path(), &[("cookie", &cookie)]).await;
    assert_eq!(with_cookie.status(), StatusCode::SEE_OTHER);
    let without = ask(&app.router, "GET", &key.entry_path(), &[]).await;
    assert_eq!(without.status(), StatusCode::SEE_OTHER);
}

/// The cookie outlives the process, so every launch after the first sends the
/// previous launch's key along with the new entry address.
#[tokio::test]
async fn a_cookie_from_an_earlier_launch_does_not_block_the_entry() {
    let earlier = LaunchKey::generate().unwrap();
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let stale = format!("tsuburu_key={}", hex_of(&earlier));
    let entered = ask(&app.router, "GET", &key.entry_path(), &[("cookie", &stale)]).await;
    assert_eq!(entered.status(), StatusCode::SEE_OTHER);
    let set = header_of(entered.headers(), header::SET_COOKIE);
    assert!(set.starts_with(&format!("tsuburu_key={};", hex_of(&key))), "{set}");
    let response = ask(&app.router, "GET", "/", &[("cookie", &stale)]).await;
    assert_refused(response, "the earlier launch's cookie alone").await;
}

#[tokio::test]
async fn the_key_is_taken_only_at_the_front_door() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let hex = hex_of(&key);
    let asked = [
        ("GET", format!("/api/history?key={hex}")),
        ("POST", format!("/?key={hex}")),
        ("HEAD", format!("/?key={hex}")),
        ("GET", format!("/?key={hex}&x=1")),
        ("GET", format!("/?x=1&key={hex}")),
        ("GET", format!("/index.html?key={hex}")),
    ];
    for (method, uri) in asked {
        let response = ask(&app.router, method, &uri, &[]).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        assert!(response.headers().get(header::SET_COOKIE).is_none(), "{method} {uri}");
    }
}

#[tokio::test]
async fn the_cookie_is_found_among_others() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let hex = hex_of(&key);

    let among = format!("a=b; tsuburu_key={hex}; c=d");
    let response = ask(&app.router, "GET", "/", &[("cookie", &among)]).await;
    assert_eq!(response.status(), StatusCode::OK);

    let second = format!("tsuburu_key={hex}");
    let response = ask(&app.router, "GET", "/", &[("cookie", "a=b"), ("cookie", &second)]).await;
    assert_eq!(response.status(), StatusCode::OK);

    let spaced = format!("a=b;   tsuburu_key={hex}  ;c=d");
    let response = ask(&app.router, "GET", "/", &[("cookie", &spaced)]).await;
    assert_eq!(response.status(), StatusCode::OK);

    let longer_name = format!("xtsuburu_key={hex}");
    let response = ask(&app.router, "GET", "/", &[("cookie", &longer_name)]).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_guard_still_judges_a_request_that_carries_the_key() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let cookie = cookie_for(&app.router, &key).await;

    let cross_site = [("cookie", cookie.as_str()), ("sec-fetch-site", "cross-site")];
    let response = ask(&app.router, "GET", "/api/history", &cross_site).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_ne!(text_of(response).await, REFUSAL);

    let elsewhere = Request::builder()
        .uri("/api/history")
        .header(header::HOST, "evil.example")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    let response = send(&app.router, elsewhere).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_ne!(text_of(response).await, REFUSAL);
}

/// What the phone answers before its stores are open.
#[tokio::test]
async fn it_guards_whatever_router_it_is_given() {
    let key = LaunchKey::generate().unwrap();
    let opening = Router::new().fallback(|| async { StatusCode::SERVICE_UNAVAILABLE });
    let app = key.required_by(opening);

    let response = ask(&app, "GET", "/", &[]).await;
    assert_refused(response, "no key").await;
    assert_eq!(ask(&app, "GET", &key.entry_path(), &[]).await.status(), StatusCode::SEE_OTHER);
    let cookie = cookie_for(&app, &key).await;
    let response = ask(&app, "GET", "/", &[("cookie", &cookie)]).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

/// The key is answered at the door, so nothing behind it, the request trace
/// included, ever sees an address that holds it.
#[tokio::test]
async fn the_key_never_reaches_the_router_behind_the_gate() {
    let key = LaunchKey::generate().unwrap();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let inner = Router::new().fallback({
        let seen = Arc::clone(&seen);
        move |uri: Uri| {
            let seen = Arc::clone(&seen);
            async move {
                seen.lock().unwrap().push(uri.to_string());
                StatusCode::OK
            }
        }
    });
    let app = key.required_by(inner);

    let response = ask(&app, "GET", &key.entry_path(), &[]).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(seen.lock().unwrap().is_empty(), "{:?}", seen.lock().unwrap());

    let cookie = cookie_for(&app, &key).await;
    assert_eq!(ask(&app, "GET", "/", &[("cookie", &cookie)]).await.status(), StatusCode::OK);
    let seen = seen.lock().unwrap();
    assert_eq!(*seen, vec!["/".to_string()]);
    assert!(seen.iter().all(|uri| !uri.contains("key=")));
}

#[tokio::test]
async fn the_gates_own_answers_carry_the_framing_headers() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    let refused = ask(&app.router, "GET", "/", &[]).await;
    let entered = ask(&app.router, "GET", &key.entry_path(), &[]).await;
    for (what, response) in [("403", refused), ("303", entered)] {
        let headers = response.headers();
        assert_eq!(header_of(headers, header::X_FRAME_OPTIONS), "DENY", "{what}");
        assert_eq!(header_of(headers, header::X_CONTENT_TYPE_OPTIONS), "nosniff", "{what}");
    }
}

/// Someone who opened the address in a browser, or a window that lost its
/// cookie, is told what to do rather than shown a bare line.
#[tokio::test]
async fn a_refused_page_load_is_told_to_reopen_the_app() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    for headers in [
        &[("sec-fetch-mode", "navigate")][..],
        &[("accept", "text/html,application/xhtml+xml,*/*;q=0.8")],
    ] {
        let response = ask(&app.router, "GET", "/", headers).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{headers:?}");
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        assert_eq!(header_of(response.headers(), header::CACHE_CONTROL), "no-store");
        assert!(header_of(response.headers(), header::CONTENT_TYPE).starts_with("text/html"));
        let page = text_of(response).await;
        assert!(page.contains("<html"), "{page}");
        assert!(page.contains("works only inside the tsuburu app"), "{page}");
        assert!(page.contains("recent apps"), "{page}");
        assert!(page.contains("open it again"), "{page}");
    }
}

#[tokio::test]
async fn a_refused_request_that_is_not_a_page_load_gets_the_plain_line() {
    let key = LaunchKey::generate().unwrap();
    let app = keyed_server(&key).await;
    for headers in [
        &[][..],
        &[("sec-fetch-mode", "cors"), ("accept", "application/json")],
        &[("sec-fetch-mode", "no-cors"), ("accept", "image/avif,image/*")],
    ] {
        let response = ask(&app.router, "GET", "/api/history", headers).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{headers:?}");
        assert!(header_of(response.headers(), header::CONTENT_TYPE).starts_with("text/plain"));
        assert_eq!(text_of(response).await, REFUSAL, "{headers:?}");
    }
}

#[tokio::test]
async fn a_server_without_a_key_answers_as_before() {
    let app = server().await;
    for uri in ["/", "/api/history"] {
        let response = ask(&app.router, "GET", uri, &[]).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert!(response.headers().get(header::SET_COOKIE).is_none(), "{uri}");
    }
}
