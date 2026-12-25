//! Every path listed here, and the methods the router takes on each.
//!
//! axum cannot list its routes at run time, so a route added to the router
//! but not to this table goes unnoticed here; the per-step diff of `lib.rs`
//! is the guard for additions.
//!
//! Only PATCH is sent. No route registers it, so the router answers it with
//! 405 before any handler runs, even if this table goes stale; nothing here
//! downloads, hands over or deletes anything. The `Allow` header of that
//! answer names the methods that are taken, which pins them without sending
//! one.

#[allow(dead_code, reason = "each test binary uses a different part of the fixture")]
mod support;

use std::collections::BTreeSet;

use axum::http::{Method, StatusCode, header};
use support::{Fixture, app, send};

/// One concrete path per route, with the methods registered on it.
const ROUTES: &[(&str, &[&str])] = &[
    ("/api/search", &["GET"]),
    ("/api/cards", &["GET"]),
    ("/api/words", &["GET"]),
    ("/api/refresh", &["POST"]),
    ("/api/gallery/1", &["GET"]),
    ("/api/favorites", &["GET"]),
    ("/api/favorites/1", &["PUT", "DELETE"]),
    ("/api/folders", &["GET", "POST"]),
    ("/api/folders/name/shelf", &["DELETE"]),
    ("/api/folders/1", &["PUT"]),
    ("/api/history", &["GET", "DELETE"]),
    ("/api/kept", &["GET", "DELETE"]),
    ("/api/hidden", &["GET", "PUT"]),
    ("/api/home", &["GET", "PUT"]),
    ("/api/history/1", &["PUT"]),
    ("/api/traces", &["GET"]),
    ("/api/traces/searches", &["POST", "DELETE"]),
    ("/api/traces/results", &["PUT"]),
    ("/api/traces/scroll", &["PUT"]),
    ("/api/traces/import", &["POST"]),
    ("/api/artists/following", &["GET"]),
    ("/api/artists/someone", &["GET"]),
    ("/api/series/something", &["GET"]),
    ("/api/artists/someone/follow", &["PUT", "DELETE"]),
    ("/api/keywords/search", &["GET"]),
    ("/api/keywords/1", &["GET"]),
    ("/api/keywords/1/near", &["GET"]),
    ("/api/meta/status", &["GET"]),
    ("/api/meta/search", &["GET"]),
    ("/api/dialogue/status", &["GET"]),
    ("/api/dialogue/corpus", &["GET", "POST"]),
    ("/api/dialogue/settings", &["PUT"]),
    ("/api/dialogue/search", &["GET"]),
    ("/api/dialogue/phrase", &["GET"]),
    ("/api/dialogue/pack", &["GET", "PUT"]),
    ("/api/dialogue/pack/check", &["GET"]),
    ("/api/update", &["GET"]),
    ("/api/update/check", &["POST"]),
    ("/api/update/apply", &["POST"]),
    ("/api/update/allow", &["POST"]),
    ("/api/update/settings", &["PUT"]),
    ("/api/quit", &["GET", "POST"]),
    ("/api/model", &["GET"]),
    ("/api/model/enable", &["POST"]),
    ("/api/model/disable", &["POST"]),
    ("/api/dialogue/stored", &["GET", "DELETE"]),
    ("/api/dialogue/stored/1", &["DELETE"]),
    ("/api/dialogue/enqueue", &["POST"]),
    ("/api/dialogue/hunt", &["POST"]),
    ("/api/dialogue/import-artifact", &["POST"]),
    ("/api/dialogue/export", &["POST"]),
    ("/api/dialogue/shards", &["GET"]),
    ("/api/dialogue/shards/some-file", &["GET"]),
    ("/api/dialogue/shards/hand-over", &["POST"]),
    ("/api/dialogue/old-shards", &["GET"]),
    ("/api/dialogue/old-shards/remove", &["POST"]),
    ("/api/handoff", &["GET", "POST"]),
    ("/api/dialogue/import", &["POST"]),
    ("/api/downloads", &["GET"]),
    ("/api/downloads/search", &["GET"]),
    ("/api/downloads/1", &["GET", "POST", "DELETE"]),
    ("/img/abc.webp", &["GET"]),
    ("/tn/abc.webp", &["GET"]),
    ("/tn/wide/abc.webp", &["GET"]),
];

/// No route registers it: `lib.rs` builds routes from get, post, put and
/// delete alone.
const PROBE: Method = Method::PATCH;

/// What a 405 says is allowed. axum answers HEAD wherever it answers GET.
fn allowed(methods: &[&str]) -> BTreeSet<String> {
    let mut set: BTreeSet<String> = methods.iter().map(|m| m.to_string()).collect();
    if set.contains("GET") {
        set.insert("HEAD".into());
    }
    set
}

#[tokio::test]
async fn every_route_refuses_patch_and_names_the_methods_it_takes() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    assert_eq!(ROUTES.len(), 64);
    for (path, methods) in ROUTES {
        let reply = send(&app, PROBE, path).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{path}");
        let allow: BTreeSet<String> = reply
            .headers
            .get(header::ALLOW)
            .unwrap_or_else(|| panic!("{path}: no Allow header"))
            .to_str()
            .unwrap()
            .split(',')
            .map(|m| m.trim().to_string())
            .collect();
        assert_eq!(allow, allowed(methods), "{path}");
    }
}

#[tokio::test]
async fn a_path_that_is_not_routed_is_not_refused_by_method() {
    let fixture = Fixture::new().await;
    let app = app(fixture.bare());
    for method in [PROBE, Method::GET] {
        let reply = send(&app, method.clone(), "/api/no-such-route").await;
        assert_ne!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert!(reply.headers.get(header::ALLOW).is_none(), "{method}");
    }
}
