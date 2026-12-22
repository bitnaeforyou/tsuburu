//! Which requests the server takes, judged by the headers a browser adds.
//!
//! Nothing here reaches hitomi: the configured address refuses connections,
//! so a request the guard lets through fails further in, and only whether it
//! was turned away at the door (403) is asserted.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use std::sync::Arc;
use tower::ServiceExt;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};

const HOST: &str = "127.0.0.1:8420";

fn app() -> axum::Router {
    let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
    let cfg =
        Config { scheme: "http".into(), ltn_domain: "127.0.0.1:9".into(), ..Config::default() };
    router(Arc::new(AppState::new(fetcher, cfg)), Reach::ThisMachine)
}

async fn status(method: &str, uri: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::builder().method(method).uri(uri).header(header::HOST, HOST);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    app().oneshot(request.body(Body::empty()).unwrap()).await.unwrap().status()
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
