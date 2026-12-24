//! The server the newer HTTP test files talk to: a state over a temporary
//! directory, with a stand-in for hitomi, so no test reaches the reader's data
//! or the network.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;
use tsuburu_dialogue::DialogueStore;
use tsuburu_downloads::DownloadStore;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::Reach;
use tsuburu_server::{AppState, router};
use tsuburu_store::Store;
use wiremock::MockServer;

/// A temporary directory and a hitomi stand-in that answers nothing unless a
/// test mounts something on it.
pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub hitomi: MockServer,
}

impl Fixture {
    pub async fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), hitomi: MockServer::start().await }
    }

    fn config(&self) -> Config {
        let host = self.hitomi.uri().trim_start_matches("http://").to_string();
        Config {
            scheme: "http".into(),
            ltn_domain: host.clone(),
            content_domain: host,
            ..Config::default()
        }
    }

    fn fetcher() -> Arc<HttpFetcher> {
        Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap())
    }

    /// No library, no dialogue index, no other store.
    pub fn bare(&self) -> AppState {
        AppState::new(Self::fetcher(), self.config())
    }

    /// The library, which [`AppState`] takes only when it is built.
    pub fn with_library(&self, library: Store) -> AppState {
        AppState::with_store(Self::fetcher(), self.config(), Some(library))
    }

    pub fn library(&self) -> Store {
        Store::open(self.dir.path().join("library.redb")).unwrap()
    }

    pub fn dialogue(&self) -> Arc<DialogueStore> {
        Arc::new(DialogueStore::open(self.dir.path().join("dialogue.redb")).unwrap())
    }

    pub fn downloads(&self) -> Arc<DownloadStore> {
        Arc::new(DownloadStore::open(self.dir.path()).unwrap())
    }

    pub fn shards_dir(&self) -> PathBuf {
        self.dir.path().join("shards")
    }
}

pub fn app(state: AppState) -> Router {
    router(Arc::new(state), Reach::ThisMachine)
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Reply {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|err| {
            panic!("{} is not JSON ({err}): {:?}", self.status, String::from_utf8_lossy(&self.body))
        })
    }
}

/// One request with no body and no browser headers, which the guard lets
/// through as it does any program on this machine.
pub async fn send(app: &Router, method: Method, uri: &str) -> Reply {
    let request = Request::builder().method(method).uri(uri).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Reply { status, headers, body }
}
