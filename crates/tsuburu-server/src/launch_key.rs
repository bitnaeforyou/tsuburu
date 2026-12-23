//! A key a shell makes at each start and requires of every request.
//!
//! A shell that shows the interface in a window of its own makes a key when
//! it starts and opens its window at an address that carries it. The server
//! then answers only requests that carry the key.
//!
//! The window shows the key once, in that first address, and trades it for a
//! cookie. A cookie, because the interface reaches the server in ways no
//! script can add a header to: the page's own script and stylesheet, every
//! `<img>`, and the meta refresh of the page shown while the stores open. All
//! of those carry the cookie on their own.

use std::fmt;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};
use subtle::ConstantTimeEq;

use crate::guard;

/// The one query parameter the entry address carries.
const QUERY_NAME: &str = "key";

const COOKIE_NAME: &str = "tsuburu_key";

/// A year. The key dies with the process anyway, so a long lifetime keeps
/// nothing alive. A cookie without one may live only in the webview's
/// memory, which the system can drop while the process and its key live on;
/// the window would then be refused until the app is started again.
const COOKIE_MAX_AGE_SECONDS: u32 = 31_536_000;

const KEY_BYTES: usize = 32;

const REFUSAL: &str = "this app's server answers only to the app's own window";

/// What a page load gets instead of [`REFUSAL`]: someone who opened the
/// address in a browser, or a window that lost its cookie, is told what helps.
const REFUSAL_PAGE: &str = r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>tsuburu</title>
<body style="font-family: system-ui, sans-serif; margin: 2rem; line-height: 1.5">
<p>This address works only inside the tsuburu app.</p>
<p>If you see this in the app, close it completely by swiping it away from recent apps, then open it again.</p>
</body>
</html>
"#;

/// The key of one launch.
///
/// Made once per process and kept for its life, never written anywhere. It
/// is not used up by the entry request: a webview may load the address it
/// was created with again in the same launch, as Android's does when it
/// rebuilds the activity, and that address has to keep working.
#[derive(Clone)]
pub struct LaunchKey(Arc<Secret>);

struct Secret {
    /// 64 lower-case hex characters.
    hex: String,
    set_cookie: HeaderValue,
}

impl LaunchKey {
    /// A fresh key, from the operating system's generator.
    ///
    /// # Errors
    ///
    /// When the operating system has no randomness to give.
    pub fn generate() -> std::io::Result<Self> {
        let mut bytes = [0u8; KEY_BYTES];
        getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let cookie = format!(
            "{COOKIE_NAME}={hex}; Path=/; HttpOnly; SameSite=Lax; Max-Age={COOKIE_MAX_AGE_SECONDS}"
        );
        let mut set_cookie = HeaderValue::from_str(&cookie).map_err(std::io::Error::other)?;
        set_cookie.set_sensitive(true);
        Ok(Self(Arc::new(Secret { hex, set_cookie })))
    }

    /// `/?key=<hex>`: what a shell appends to `http://<address>` for the
    /// window's first load.
    pub fn entry_path(&self) -> String {
        format!("/?{QUERY_NAME}={}", self.0.hex)
    }

    /// `router`, answering only requests that carry this key.
    ///
    /// The entry address is answered here, with a redirect that sets the
    /// cookie, so neither `router` nor anything it logs ever sees the key in
    /// an address. Every other request needs the cookie. One that has it goes
    /// on unchanged, and whatever `router` checks for itself it still checks.
    pub fn required_by(&self, router: Router) -> Router {
        router
            .layer(axum::middleware::from_fn_with_state(self.clone(), admit))
            .layer(axum::middleware::map_response(guard::forbid_framing))
    }

    fn matches(&self, candidate: &str) -> bool {
        self.0.hex.as_bytes().ct_eq(candidate.as_bytes()).into()
    }
}

impl fmt::Debug for LaunchKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LaunchKey(..)")
    }
}

async fn admit(State(key): State<LaunchKey>, request: Request, next: Next) -> Response {
    if is_entry(&key, &request) {
        return enter(&key);
    }
    if cookie_values(request.headers()).any(|value| key.matches(value)) {
        return next.run(request).await;
    }
    refuse(request.headers())
}

/// Only `GET /?key=<key>` exactly, so the redirect always goes to the same
/// place and no other address takes a key.
fn is_entry(key: &LaunchKey, request: &Request) -> bool {
    let uri = request.uri();
    if request.method() != Method::GET || uri.path() != "/" {
        return false;
    }
    let Some(candidate) =
        uri.query().and_then(|q| q.strip_prefix(QUERY_NAME)).and_then(|q| q.strip_prefix('='))
    else {
        return false;
    };
    key.matches(candidate)
}

/// A 303 replaces the first load, so neither the history nor the address the
/// window shows keeps the key.
fn enter(key: &LaunchKey) -> Response {
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, HeaderValue::from_static("/")),
            (header::SET_COOKIE, key.0.set_cookie.clone()),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
    )
        .into_response()
}

fn refuse(headers: &HeaderMap) -> Response {
    let no_store = [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];
    if is_page_load(headers) {
        return (StatusCode::FORBIDDEN, no_store, Html(REFUSAL_PAGE)).into_response();
    }
    (StatusCode::FORBIDDEN, no_store, REFUSAL).into_response()
}

/// `Sec-Fetch-Mode` where the webview sends it, `Accept` where it does not:
/// WebKit before 16.4 sends no Fetch Metadata.
fn is_page_load(headers: &HeaderMap) -> bool {
    let says = |name: header::HeaderName, wanted: &str| {
        headers
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.to_ascii_lowercase().contains(wanted))
    };
    says(header::HeaderName::from_static("sec-fetch-mode"), "navigate")
        || says(header::ACCEPT, "text/html")
}

/// Every value sent under [`COOKIE_NAME`], across all `Cookie` headers. A
/// header that is not text is passed over: it cannot hold the key.
fn cookie_values(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .filter(|(name, _)| name.trim() == COOKIE_NAME)
        .map(|(_, value)| value.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values_of(cookies: &[&[u8]]) -> Vec<String> {
        let mut headers = HeaderMap::new();
        for cookie in cookies {
            headers.append(header::COOKIE, HeaderValue::from_bytes(cookie).unwrap());
        }
        cookie_values(&headers).map(str::to_string).collect()
    }

    #[test]
    fn two_keys_differ() {
        let first = LaunchKey::generate().unwrap();
        let second = LaunchKey::generate().unwrap();
        assert_ne!(first.0.hex, second.0.hex);
    }

    #[test]
    fn a_key_is_64_lower_case_hex_characters() {
        let key = LaunchKey::generate().unwrap();
        assert_eq!(key.0.hex.len(), 2 * KEY_BYTES);
        assert!(key.0.hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    }

    #[test]
    fn debug_never_shows_the_key() {
        let key = LaunchKey::generate().unwrap();
        let shown = format!("{key:?}");
        assert!(!shown.contains(&key.0.hex));
        assert!(!shown.contains(&key.0.hex[..8]));
    }

    #[test]
    fn the_entry_path_carries_the_key() {
        let key = LaunchKey::generate().unwrap();
        assert_eq!(key.entry_path(), format!("/?key={}", key.0.hex));
    }

    #[test]
    fn no_cookie_header_holds_no_key() {
        assert!(values_of(&[]).is_empty());
    }

    #[test]
    fn an_empty_cookie_header_holds_no_key() {
        assert!(values_of(&[b""]).is_empty());
    }

    #[test]
    fn a_name_without_a_value_holds_no_key() {
        assert!(values_of(&[b"tsuburu_key"]).is_empty());
        assert!(values_of(&[b"a=b; tsuburu_key"]).is_empty());
    }

    #[test]
    fn spaces_around_pairs_are_ignored() {
        assert_eq!(values_of(&[b"  tsuburu_key = abc  ;x=y"]), ["abc"]);
        assert_eq!(values_of(&[b"x=y;tsuburu_key=abc"]), ["abc"]);
    }

    #[test]
    fn every_cookie_header_is_read() {
        assert_eq!(values_of(&[b"tsuburu_key=one", b"a=b; tsuburu_key=two"]), ["one", "two"]);
    }

    #[test]
    fn a_header_that_is_not_text_is_passed_over() {
        assert_eq!(values_of(&[b"tsuburu_key=\xff", b"tsuburu_key=abc"]), ["abc"]);
    }

    #[test]
    fn only_the_exact_name_counts() {
        assert!(values_of(&[b"xtsuburu_key=abc; tsuburu_keys=abc"]).is_empty());
    }

    #[test]
    fn a_wrong_or_partial_key_does_not_match() {
        let key = LaunchKey::generate().unwrap();
        assert!(key.matches(&key.0.hex.clone()));
        assert!(!key.matches(&key.0.hex[..key.0.hex.len() - 1]));
        assert!(!key.matches(""));
        assert!(!key.matches(&key.0.hex.to_ascii_uppercase()));
    }
}
