//! Which requests the server takes, judged by the headers a browser adds.
//!
//! Nothing here reaches hitomi: a stub that answers 404 to everything stands
//! in for it, so a request the guard lets through fails quickly further in,
//! and only whether it was turned away at the door (403) is asserted.

use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode, header};
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::{AllowedHosts, Reach};
use tsuburu_server::{AppState, router_with_allowed_hosts};
use wiremock::MockServer;

const HOST: &str = "127.0.0.1:8420";

/// The stub has to outlive the request, so it is handed back beside the app.
async fn app() -> (axum::Router, MockServer) {
    app_reached_by(Reach::ThisMachine).await
}

async fn app_reached_by(reach: Reach) -> (axum::Router, MockServer) {
    app_allowing(reach, &[]).await
}

async fn app_allowing(reach: Reach, names: &[&str]) -> (axum::Router, MockServer) {
    let hitomi = MockServer::start().await;
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg = Config {
        scheme: "http".into(),
        ltn_domain: hitomi.address().to_string(),
        // Image hosts are a subdomain of this, so it is named under
        // `localhost`. That stays on this machine only where the resolver
        // answers `*.localhost` itself.
        content_domain: format!("localhost:{}", hitomi.address().port()),
        ..Config::default()
    };
    let state = Arc::new(AppState::new(fetcher, cfg));
    (router_with_allowed_hosts(state, reach, AllowedHosts::parse(names).unwrap()), hitomi)
}

/// The response to a plain read of `path` under `host`, as a browser that
/// sends no Fetch Metadata would make it.
async fn read_as(app: &axum::Router, host: &str, path: &str) -> axum::response::Response {
    let request =
        Request::builder().uri(path).header(header::HOST, host).body(Body::empty()).unwrap();
    app.clone().oneshot(request).await.unwrap()
}

async fn respond(request: Request<Body>) -> axum::response::Response {
    let (app, _hitomi) = app().await;
    app.oneshot(request).await.unwrap()
}

async fn status(method: &str, uri: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::builder().method(method).uri(uri).header(header::HOST, HOST);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    respond(request.body(Body::empty()).unwrap()).await.status()
}

#[tokio::test]
async fn a_page_on_another_port_of_this_machine_cannot_change_anything() {
    let said = status(
        "POST",
        "/api/refresh",
        &[("sec-fetch-site", "same-site"), ("origin", "http://127.0.0.1:5173")],
    )
    .await;
    assert_eq!(said, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_programs_own_page_still_can() {
    let said = status(
        "POST",
        "/api/refresh",
        &[("sec-fetch-site", "same-origin"), ("origin", "http://127.0.0.1:8420")],
    )
    .await;
    assert_eq!(said, StatusCode::NO_CONTENT);
    // A client that is not a browser says neither, and is not a page at all.
    assert_eq!(status("POST", "/api/refresh", &[]).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_page_that_hides_where_it_is_cannot_change_anything() {
    let said = status("POST", "/api/refresh", &[("origin", "null")]).await;
    assert_eq!(said, StatusCode::FORBIDDEN);
    let said =
        status("POST", "/api/refresh", &[("origin", "null"), ("content-type", "text/plain")]).await;
    assert_eq!(said, StatusCode::FORBIDDEN);
}

/// A `null` origin is taken for a JSON body only because no other page can
/// send one without asking first, so that question must never be answered yes.
#[tokio::test]
async fn a_preflight_is_never_approved() {
    let asked = [
        ("access-control-request-method", "POST"),
        ("access-control-request-headers", "content-type"),
    ];
    for extra in [
        &[("origin", "null")][..],
        &[("origin", "http://evil.example")],
        &[("origin", "http://127.0.0.1:8420"), ("sec-fetch-site", "same-origin")],
        &[],
    ] {
        for uri in ["/api/refresh", "/api/favorites/1", "/"] {
            let headers = [&asked[..], extra].concat();
            let said = headers_of_method("OPTIONS", uri, &headers).await;
            let approved: Vec<_> = said
                .keys()
                .filter(|name| name.as_str().starts_with("access-control-allow-"))
                .collect();
            assert!(approved.is_empty(), "OPTIONS {uri} with {extra:?} answered {approved:?}");
        }
    }
}

const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The reads that make the server fetch, write or recognise something. A page
/// elsewhere cannot read the answers, but it could still cause the work.
fn reads_that_cause_work() -> Vec<String> {
    vec![
        "/api/search?q=x".into(),
        "/api/cards?ids=1".into(),
        "/api/words?q=x".into(),
        "/api/gallery/1".into(),
        "/api/artists/someone".into(),
        "/api/series/something".into(),
        "/api/dialogue/status".into(),
        "/api/dialogue/phrase?q=x".into(),
        "/api/dialogue/pack/check".into(),
        "/api/downloads/search?q=x".into(),
        "/api/downloads/1".into(),
        format!("/img/{HASH}.avif"),
        format!("/tn/{HASH}.avif"),
        format!("/tn/wide/{HASH}.avif"),
    ]
}

#[tokio::test]
async fn a_page_elsewhere_cannot_make_the_server_do_work_by_reading() {
    for uri in reads_that_cause_work() {
        for site in ["cross-site", "same-site"] {
            for method in ["GET", "HEAD"] {
                let said = status(method, &uri, &[("sec-fetch-site", site)]).await;
                assert_eq!(said, StatusCode::FORBIDDEN, "{method} {uri} from {site}");
            }
        }
    }
}

/// The interface's own fetches and images are same-origin; an image opened in
/// a tab of its own is `none`; a client that is not a browser says nothing.
#[tokio::test]
async fn the_interface_and_the_reader_still_get_them() {
    for uri in reads_that_cause_work() {
        for headers in [&[("sec-fetch-site", "same-origin")][..], &[]] {
            let said = status("GET", &uri, headers).await;
            assert_ne!(said, StatusCode::FORBIDDEN, "GET {uri} with {headers:?}");
        }
    }
    for uri in [format!("/img/{HASH}.avif"), format!("/tn/{HASH}.avif")] {
        let said = status("GET", &uri, &[("sec-fetch-site", "none")]).await;
        assert_ne!(said, StatusCode::FORBIDDEN, "GET {uri} opened on its own");
    }
}

/// The interface reaches its API only by fetch, which is always same-origin,
/// so every request there from anywhere else is refused, whatever it asks for.
#[tokio::test]
async fn the_api_answers_only_its_own_pages() {
    for uri in [
        "/api/history",
        "/api/favorites",
        "/api/update",
        "/api/model",
        "/api/meta/search",
        "/api/traces",
        "/api/traces/import",
    ] {
        for site in ["cross-site", "same-site", "none"] {
            for method in ["GET", "HEAD", "OPTIONS", "POST"] {
                let said = status(method, uri, &[("sec-fetch-site", site)]).await;
                assert_eq!(said, StatusCode::FORBIDDEN, "{method} {uri} from {site}");
            }
        }
    }
}

/// A value the browser did not write is not taken as no value at all.
#[tokio::test]
async fn a_fetch_site_that_cannot_be_read_is_refused() {
    for site in ["somewhere-else", "same-origin, cross-site"] {
        let said = status("GET", "/api/history", &[("sec-fetch-site", site)]).await;
        assert_eq!(said, StatusCode::FORBIDDEN, "{site}");
    }
    let request = Request::builder()
        .uri("/api/history")
        .header(header::HOST, HOST)
        .header("sec-fetch-site", axum::http::HeaderValue::from_bytes(b"same-origin\xff").unwrap())
        .body(Body::empty())
        .unwrap();
    assert_eq!(respond(request).await.status(), StatusCode::FORBIDDEN);
}

/// A link from somewhere else still opens the program and loads its files.
#[tokio::test]
async fn other_reads_are_left_alone() {
    for uri in ["/", "/index.html"] {
        let said = status("GET", uri, &[("sec-fetch-site", "cross-site")]).await;
        assert_ne!(said, StatusCode::FORBIDDEN, "GET {uri}");
    }
    let said = status("GET", "/api/history", &[("sec-fetch-site", "cross-site")]).await;
    assert_eq!(said, StatusCode::FORBIDDEN);
}

async fn headers_of(uri: &str, headers: &[(&str, &str)]) -> axum::http::HeaderMap {
    headers_of_method("GET", uri, headers).await
}

async fn headers_of_method(
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
) -> axum::http::HeaderMap {
    let mut request = Request::builder().method(method).uri(uri).header(header::HOST, HOST);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    respond(request.body(Body::empty()).unwrap()).await.headers().clone()
}

/// Nothing may show this program inside a frame of its own: a click there
/// would be the program's own request, which the guard lets through.
#[tokio::test]
async fn no_page_may_frame_the_program() {
    let refused = [("sec-fetch-site", "cross-site")];
    for (uri, headers) in
        [("/", &[][..]), ("/api/update", &[]), ("/api/model", &[]), ("/api/cards?ids=1", &refused)]
    {
        let said = headers_of(uri, headers).await;
        assert_eq!(said.get("x-frame-options").unwrap(), "DENY", "{uri}");
        assert_eq!(said.get("content-security-policy").unwrap(), "frame-ancestors 'none'", "{uri}");
        assert_eq!(said.get("x-content-type-options").unwrap(), "nosniff", "{uri}");
    }
}

/// The interface is served from one origin and asks nothing of any other, so
/// no answer is lent to another page and no request says where it came from.
#[tokio::test]
async fn every_answer_stays_on_this_origin() {
    let refused = [("sec-fetch-site", "cross-site")];
    for (uri, headers) in [
        ("/", &[][..]),
        ("/api/update", &[]),
        (&format!("/tn/{HASH}.avif"), &[]),
        ("/api/cards?ids=1", &refused),
    ] {
        let said = headers_of(uri, headers).await;
        assert_eq!(said.get("cross-origin-resource-policy").unwrap(), "same-origin", "{uri}");
        assert_eq!(said.get("referrer-policy").unwrap(), "no-referrer", "{uri}");
    }
}

/// The proxies take hitomi's own spelling of a hash and nothing else.
#[tokio::test]
async fn an_image_is_asked_for_by_its_hash_alone() {
    let upper = HASH.to_ascii_uppercase();
    for uri in [format!("/img/{upper}.avif"), format!("/tn/{upper}.avif"), "/tn/x.avif".into()] {
        assert_eq!(status("GET", &uri, &[]).await, StatusCode::BAD_REQUEST, "{uri}");
    }
}

async fn status_for_host(host: &str) -> StatusCode {
    let request = Request::builder()
        .uri("/api/history")
        .header(header::HOST, host)
        .body(Body::empty())
        .unwrap();
    respond(request).await.status()
}

/// A browser sends no Fetch Metadata to `0.0.0.0` or `[::]`, which still reach
/// a server bound to loopback, so only loopback addresses are taken here.
#[tokio::test]
async fn a_server_on_this_machine_answers_only_to_loopback() {
    for host in ["0.0.0.0:8420", "[::]:8420", "192.168.1.5:8420"] {
        assert_eq!(status_for_host(host).await, StatusCode::FORBIDDEN, "{host}");
    }
    for host in ["127.0.0.1:8420", "127.1.2.3:8420", "[::1]:8420", "localhost:8420", "localhost"] {
        assert_ne!(status_for_host(host).await, StatusCode::FORBIDDEN, "{host}");
    }
}

/// The refusal says what the server does answer to, which is true whether the
/// `Host` it turned away was a name or an address.
#[tokio::test]
async fn a_refused_host_is_told_what_this_server_answers_to() {
    for host in ["0.0.0.0:8420", "192.168.1.5:8420", "evil.example"] {
        let request = Request::builder()
            .uri("/api/history")
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap();
        let response = respond(request).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{host}");
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("loopback address or localhost"), "{host}: {text}");
        assert!(!text.contains("not to a name"), "{host}: {text}");
    }
}

/// Whoever typed `0.0.0.0` usually copied it from a listing of the bound
/// port, so the refusal names what to open instead, on the port they used.
#[tokio::test]
async fn an_unspecified_address_is_told_what_to_open_instead() {
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    for (host, open) in [
        ("0.0.0.0:8420", "http://localhost:8420/"),
        ("[::]:9000", "http://localhost:9000/"),
        ("0.0.0.0", "http://localhost/"),
        ("0.0.0.0:99999999999999999999", "http://localhost/"),
    ] {
        let request = Request::builder()
            .uri("/api/history")
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{host}");
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains(open), "{host}: {text}");
        assert!(text.find("localhost") < text.find("127.0.0.1"), "{host}: {text}");
        assert!(text.contains("LAN address"), "{host}: {text}");
    }
}

/// Nobody can open a page at `0.0.0.0` or `[::]` on purpose, yet a connection
/// there reaches a listener on loopback, and browsers send no Fetch Metadata
/// to it. A server put on a network keeps every other address.
#[tokio::test]
async fn a_server_on_a_network_refuses_an_unspecified_address() {
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    let paths = ["/api/history", "/api/cards?ids=1", &format!("/tn/{HASH}.avif"), "/"];
    for host in ["0.0.0.0", "0.0.0.0:8420", "[::]", "[::]:8420"] {
        for path in paths {
            let request = Request::builder()
                .uri(path)
                .header(header::HOST, host)
                .body(Body::empty())
                .unwrap();
            let said = app.clone().oneshot(request).await.unwrap().status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{host} {path}");
        }
    }
    for host in ["192.168.1.5:8420", "127.0.0.1:8420"] {
        let request = Request::builder()
            .uri("/api/history")
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap();
        let said = app.clone().oneshot(request).await.unwrap().status();
        assert_ne!(said, StatusCode::FORBIDDEN, "{host}");
    }
}

/// A rebinding page reaches a server on a network as easily as one on
/// loopback: its name is pointed at the LAN address instead. An address
/// cannot be rebound, so a server on a network answers to addresses and
/// `localhost`, and to a name only when it was told that name.
#[tokio::test]
async fn a_server_on_a_network_refuses_a_name_it_was_not_given() {
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    let paths = ["/", "/api/history", &format!("/img/{HASH}.avif"), &format!("/tn/{HASH}.avif")];
    for (host, name) in [
        ("rebind.example", "rebind.example"),
        ("rebind.example:8420", "rebind.example"),
        ("tsuburu.example.com", "tsuburu.example.com"),
    ] {
        for path in paths {
            let response = read_as(&app, host, path).await;
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{host} {path}");
            let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
            let text = String::from_utf8(body.to_vec()).unwrap();
            assert!(text.starts_with(&format!("refused the name {name}: ")), "{host}: {text}");
            assert!(text.contains("--allow-host <name>"), "{host}: {text}");
            assert!(text.contains("TSUBURU_ALLOW_HOSTS"), "{host}: {text}");
        }
    }
}

#[tokio::test]
async fn a_server_on_a_network_answers_to_any_address_and_localhost() {
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    for host in [
        "192.168.1.5:8420",
        "192.168.1.5",
        "[fe80::1]:8420",
        "[fe80::1]",
        "10.0.0.2",
        "localhost:8420",
        "LOCALHOST",
        "127.0.0.1:8420",
    ] {
        let said = read_as(&app, host, "/api/history").await.status();
        assert_ne!(said, StatusCode::FORBIDDEN, "{host}");
    }
}

#[tokio::test]
async fn a_server_on_a_network_answers_to_a_name_it_was_given() {
    let (app, _hitomi) = app_allowing(Reach::Network, &["tsuburu.lan"]).await;
    for host in ["tsuburu.lan", "TSUBURU.LAN:8420", "tsuburu.lan:443"] {
        let said = read_as(&app, host, "/api/history").await.status();
        assert_ne!(said, StatusCode::FORBIDDEN, "{host}");
    }
    for host in ["other.lan", "tsuburu.lan.rebind.example", "0.0.0.0:8420"] {
        let said = read_as(&app, host, "/api/history").await.status();
        assert_eq!(said, StatusCode::FORBIDDEN, "{host}");
    }
}

/// The existing loopback rule does not strip a trailing dot (`localhost.` is
/// refused there), and neither does this one: a name is allowed as written.
#[tokio::test]
async fn a_trailing_dot_makes_a_different_name() {
    let (app, _hitomi) = app_allowing(Reach::Network, &["tsuburu.lan"]).await;
    for host in ["tsuburu.lan.", "localhost.:8420"] {
        let said = read_as(&app, host, "/api/history").await.status();
        assert_eq!(said, StatusCode::FORBIDDEN, "{host}");
    }
}

/// Allowing a name is for a server put on a network; one on loopback keeps
/// answering to loopback addresses and `localhost` only.
#[tokio::test]
async fn an_allowed_name_does_not_open_a_server_on_this_machine() {
    let (app, _hitomi) = app_allowing(Reach::ThisMachine, &["tsuburu.lan"]).await;
    for host in ["tsuburu.lan", "tsuburu.lan:8420", "192.168.1.5:8420"] {
        let said = read_as(&app, host, "/api/history").await.status();
        assert_eq!(said, StatusCode::FORBIDDEN, "{host}");
    }
    let said = read_as(&app, HOST, "/api/history").await.status();
    assert_ne!(said, StatusCode::FORBIDDEN);
}

/// `null` names nobody only as an `Origin`. As a `Host` it is a name nobody
/// gave, and a `Host` that is there but says nothing readable names no host
/// this server answers to; a browser always writes the one it is opening.
#[tokio::test]
async fn a_host_that_is_null_empty_or_unreadable_is_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for host in ["null", "NULL", "", "   "] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host:?}");
        }
        let request = Request::builder()
            .uri("/api/history")
            .header(header::HOST, HeaderValue::from_bytes(b"127.0.0.1\xff").unwrap())
            .body(Body::empty())
            .unwrap();
        let said = app.clone().oneshot(request).await.unwrap().status();
        assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} unreadable");
    }
}

/// A client that sends no `Host` and no authority in the request line is not
/// a browser, so no page could have sent it; the host is not checked then.
#[tokio::test]
async fn a_request_that_names_no_host_at_all_is_not_judged_by_host() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        let request = Request::builder().uri("/api/history").body(Body::empty()).unwrap();
        let said = app.clone().oneshot(request).await.unwrap().status();
        assert_ne!(said, StatusCode::FORBIDDEN, "{reach:?}");
        let request =
            Request::builder().uri("http://evil.example/api/history").body(Body::empty()).unwrap();
        let said = app.clone().oneshot(request).await.unwrap().status();
        assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} absolute URI");
    }
}

/// An IPv6 address in brackets ends at the bracket; anything after it but a
/// port makes the host something other than that address.
#[tokio::test]
async fn text_after_a_bracketed_address_is_not_ignored() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for host in [
            "[::1]evil.example",
            "[::1]evil.example:8420",
            "[::1]:8420x",
            "[::1]]",
            "[::1",
            "[::1]:",
        ] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host}");
        }
        for host in ["[::1]:8420", "[::1]"] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_ne!(said, StatusCode::FORBIDDEN, "{reach:?} {host}");
        }
    }
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    for host in ["[fe80::1]rebind.example", "[fe80::1]:8420.rebind.example"] {
        let said = read_as(&app, host, "/api/history").await.status();
        assert_eq!(said, StatusCode::FORBIDDEN, "{host}");
    }
}

/// A request names one host. With more than one `Host` there is no telling
/// which one a proxy in front routed by, so it is refused like an unreadable
/// one, even when they agree.
#[tokio::test]
async fn a_request_with_more_than_one_host_is_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for second in ["rebind.example", HOST] {
            let request = Request::builder()
                .uri("/api/history")
                .header(header::HOST, HOST)
                .header(header::HOST, second)
                .body(Body::empty())
                .unwrap();
            let said = app.clone().oneshot(request).await.unwrap().status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {second}");
        }
    }
}

/// A scheme belongs in an `Origin`, never in a `Host`; a `Host` carrying one
/// names no host this server answers to.
#[tokio::test]
async fn a_host_with_a_scheme_is_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for host in ["http://127.0.0.1:8420", "x://localhost"] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host}");
        }
    }
}

/// Brackets hold an IPv6 address and nothing else.
#[tokio::test]
async fn brackets_around_anything_but_an_ipv6_address_are_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_allowing(reach, &["tsuburu.lan"]).await;
        for host in ["[localhost]", "[127.0.0.1]:8420", "[tsuburu.lan]", "[tsuburu.lan]:8420"] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host}");
        }
    }
}

/// A colon is followed by a port, with or without brackets.
#[tokio::test]
async fn a_colon_with_no_port_after_it_is_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for host in ["127.0.0.1:", "localhost:", "[::1]:"] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host}");
        }
    }
}

/// With no `Host`, the request line's authority is judged like one, so a
/// request naming this machine there gets through.
#[tokio::test]
async fn a_request_line_naming_this_machine_is_taken_without_a_host() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for uri in ["http://127.0.0.1:8420/api/history", "http://[::1]:8420/api/history"] {
            let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
            let said = app.clone().oneshot(request).await.unwrap().status();
            assert_ne!(said, StatusCode::FORBIDDEN, "{reach:?} {uri}");
        }
    }
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    let request =
        Request::builder().uri("http://192.168.1.5:8420/api/history").body(Body::empty()).unwrap();
    let said = app.oneshot(request).await.unwrap().status();
    assert_ne!(said, StatusCode::FORBIDDEN);
}

async fn status_with_host_and_target(app: &axum::Router, host: &str, uri: &str) -> StatusCode {
    let request =
        Request::builder().uri(uri).header(header::HOST, host).body(Body::empty()).unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

/// A request names one host. When the request line (or HTTP/2
/// `:authority`) names one beside the `Host`, a proxy in front may route by
/// either, so the two have to name the same host and port.
///
/// These tests build the request shape only (an absolute URI beside a
/// `Host`); they do not go through a connection, so they say nothing about
/// what an HTTP/1.1 or HTTP/2 connection hands the guard.
#[tokio::test]
async fn a_host_that_differs_from_the_request_line_is_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for (host, uri) in [
            (HOST, "http://rebind.example/api/history"),
            ("rebind.example", "http://127.0.0.1:8420/api/history"),
            (HOST, "http://127.0.0.1:9000/api/history"),
            ("127.0.0.1", "http://127.0.0.1:8420/api/history"),
            (HOST, "http://127.0.0.1/api/history"),
            ("[::1]:8420", "http://127.0.0.1:8420/api/history"),
            ("localhost:8420", "http://127.0.0.1:8420/api/history"),
        ] {
            let said = status_with_host_and_target(&app, host, uri).await;
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host} {uri}");
        }
    }
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    let said = status_with_host_and_target(
        &app,
        "192.168.1.5:8420",
        "http://192.168.1.6:8420/api/history",
    )
    .await;
    assert_eq!(said, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_host_that_matches_the_request_line_is_taken() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for (host, uri) in [
            (HOST, "http://127.0.0.1:8420/api/history"),
            ("[::1]:8420", "http://[::1]:8420/api/history"),
            ("LocalHost:8420", "http://localhost:8420/api/history"),
            ("localhost", "http://LOCALHOST/api/history"),
        ] {
            let said = status_with_host_and_target(&app, host, uri).await;
            assert_ne!(said, StatusCode::FORBIDDEN, "{reach:?} {host} {uri}");
        }
    }
    let (app, _hitomi) = app_reached_by(Reach::Network).await;
    let said = status_with_host_and_target(
        &app,
        "192.168.1.5:8420",
        "http://192.168.1.5:8420/api/history",
    )
    .await;
    assert_ne!(said, StatusCode::FORBIDDEN);
}

/// IPv6 in a host is written in brackets; outside them it is no address,
/// whatever it ends in, and no name either.
#[tokio::test]
async fn an_ipv6_address_without_brackets_is_refused() {
    for reach in [Reach::ThisMachine, Reach::Network] {
        let (app, _hitomi) = app_reached_by(reach).await;
        for host in ["fe80::", "fe80::a", "fe80::1", "::1", "::"] {
            let said = read_as(&app, host, "/api/history").await.status();
            assert_eq!(said, StatusCode::FORBIDDEN, "{reach:?} {host}");
        }
    }
}
