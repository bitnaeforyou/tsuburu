//! [`Fetcher`]의 실제 구현.
//!
//! 스펙 12절이 지목한 최적화가 여기 들어간다. 실측 결과 검색 비용의 대부분은
//! B-tree 하강에 쓰이는 직렬 왕복(깊이 6~7 × 약 200 ms)이고, 각 요청은 464
//! 바이트에 불과했다. 상위 노드는 모든 검색에서 동일하므로 캐시 적중률이
//! 높고, 캐싱만으로 왕복이 크게 준다.

use quick_cache::Weighter;
use quick_cache::sync::Cache;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tsuburu_hitomi::fetcher::BoxFuture;
use tsuburu_hitomi::{FetchError, Fetcher};

#[derive(Debug, Clone)]
pub struct FetchConfig {
    /// hitomi에 동시에 열어두는 요청 수. 상대 서버를 배려하는 상한이다.
    pub max_concurrent: usize,
    /// 캐시에 둘 range 응답의 총 바이트.
    ///
    /// Counted in bytes rather than in entries: a node is 464 bytes, but the
    /// same call fetches whole `.nozomi` lists, and `index-all` alone is
    /// 4.8 MB. A few hundred of those under a count-based ceiling is
    /// gigabytes nobody asked to keep.
    pub cache_bytes: u64,
    pub user_agent: String,
    pub referer: String,
    /// The hosts that are told where the request came from.
    ///
    /// hitomi refuses one that does not claim to come from its own pages, so
    /// it and the servers it keeps its images on are named here. Everything
    /// else is not: this fetcher also collects the published corpus from
    /// GitHub, and GitHub has no business being told, from the reader's own
    /// address, that they read hitomi.
    pub referer_for: Vec<String>,
    pub timeout: Duration,
    /// How long what was read from a list that changes is trusted.
    ///
    /// A `.nozomi` list is hitomi's newest-first order of everything, and
    /// works are added to its front all day: the bytes at offset zero are a
    /// different page an hour later. A B-tree file is named for the version
    /// it belongs to and never changes under its name, so it is kept until
    /// it falls out. Without this a program left running showed the first
    /// screen it had loaded for as long as it ran.
    pub lists_expire_after: Duration,
    /// Attempts per request, including the first.
    ///
    /// A long-lived client can keep a pooled connection that has gone bad,
    /// and every request routed onto it fails the same way. Retrying moves
    /// the request to another connection.
    pub attempts: usize,
    /// The most any one answer may be, where the call names no smaller
    /// limit. Holding whatever arrives is how a phone runs out of memory,
    /// which `panic = "abort"` turns into a kill.
    pub max_body: u64,
}

impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 8,
            cache_bytes: 64 * 1024 * 1024,
            user_agent: concat!("tsuburu/", env!("CARGO_PKG_VERSION")).into(),
            referer: "https://hitomi.la/".into(),
            referer_for: vec!["hitomi.la".into(), "gold-usergeneratedcontent.net".into()],
            timeout: Duration::from_secs(20),
            lists_expire_after: Duration::from_secs(10 * 60),
            attempts: 3,
            // The largest whole file read is a `.nozomi` list of about 5 MB.
            max_body: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub requests: u64,
    pub cache_hits: u64,
    pub bytes: u64,
}

#[derive(Default)]
struct Counters {
    requests: AtomicU64,
    cache_hits: AtomicU64,
    bytes: AtomicU64,
}

/// What a cached body costs: its own bytes.
#[derive(Clone)]
struct ByLength;

/// A byte range of one file: the URL, and where it starts and ends.
type RangeKey = (String, u64, u64);

/// The bytes of one range, shared rather than copied between the readers of it.
type Body = Kept<Arc<Vec<u8>>>;

impl Weighter<RangeKey, Body> for ByLength {
    fn weight(&self, _key: &RangeKey, kept: &Body) -> u64 {
        kept.value.len() as u64
    }
}

/// A cached answer and when it was read, for the ones that go stale.
#[derive(Clone)]
struct Kept<T> {
    value: T,
    at: Instant,
}

/// Whether `url` is one of hitomi's lists, whose contents change under the
/// same name. See [`FetchConfig::lists_expire_after`].
fn is_list(url: &str) -> bool {
    url.ends_with(".nozomi")
}

pub struct HttpFetcher {
    client: reqwest::Client,
    cache: Cache<RangeKey, Body, ByLength>,
    /// `.nozomi` 목록의 길이. 목록이 바뀔 때까지는 한 번만 물으면 된다.
    lengths: Cache<String, Kept<u64>>,
    limiter: Semaphore,
    counters: Counters,
    referer: String,
    referer_for: Vec<String>,
    attempts: usize,
    lists_expire_after: Duration,
    max_body: u64,
}

/// Whether a referer belongs on a request to `url`.
fn host_of(url: &str) -> String {
    url.split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn told_where_from(url: &str, hosts: &[String]) -> bool {
    let asking = host_of(url);
    hosts.iter().any(|host| asking == *host || asking.ends_with(&format!(".{host}")))
}

impl HttpFetcher {
    pub fn new(cfg: FetchConfig) -> Result<Self, FetchError> {
        let client = reqwest::Client::builder()
            .user_agent(cfg.user_agent.clone())
            .timeout(cfg.timeout)
            .pool_idle_timeout(Duration::from_secs(90))
            .redirect(tsuburu_net::redirect_policy())
            .build()
            .map_err(|e| FetchError::Network(e.to_string()))?;

        Ok(Self {
            client,
            cache: Cache::with_weighter(
                // The estimate quick_cache sizes its tables from. A B-tree
                // node is the common case; the whole lists are the rare one.
                (cfg.cache_bytes / 464).max(16) as usize,
                cfg.cache_bytes,
                ByLength,
            ),
            lengths: Cache::new(256),
            limiter: Semaphore::new(cfg.max_concurrent),
            counters: Counters::default(),
            referer: cfg.referer,
            referer_for: cfg.referer_for,
            attempts: cfg.attempts.max(1),
            lists_expire_after: cfg.lists_expire_after,
            max_body: cfg.max_body,
        })
    }

    /// Whether a cached answer for `url` read at `at` can still be used.
    fn still_good(&self, url: &str, at: Instant) -> bool {
        !is_list(url) || at.elapsed() < self.lists_expire_after
    }

    /// Throws away everything read so far, so the next read asks hitomi.
    ///
    /// The byte ranges of a `.nozomi` list are re-read on their own once
    /// they are [`FetchConfig::lists_expire_after`] old; this is for a reader
    /// who wants what has been posted since right now.
    pub fn forget(&self) {
        self.cache.clear();
        self.lengths.clear();
    }

    /// A request for `url`, saying where it came from only where that is
    /// something the host it is going to has any business knowing.
    fn asking(&self, url: &str) -> reqwest::RequestBuilder {
        let request = self.client.get(url);
        if told_where_from(url, &self.referer_for) {
            request.header(reqwest::header::REFERER, &self.referer)
        } else {
            request
        }
    }

    pub fn stats(&self) -> Stats {
        Stats {
            requests: self.counters.requests.load(Ordering::Relaxed),
            cache_hits: self.counters.cache_hits.load(Ordering::Relaxed),
            bytes: self.counters.bytes.load(Ordering::Relaxed),
        }
    }

    /// Posts JSON and returns the body. Used for the embedding endpoint,
    /// which is the user's own server rather than hitomi. `bearer` is the
    /// key the model server this program runs asks for.
    pub async fn post_json(
        &self,
        url: &str,
        body: &str,
        bearer: Option<&str>,
    ) -> Result<String, FetchError> {
        let mut request = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
        if let Some(key) = bearer {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.map_err(|e| sent_error(&e))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(FetchError::Status(status));
        }
        let body = read_at_most(response, POST_REPLY_LIMIT).await?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    /// 이미지처럼 캐시하지 않고 그대로 흘려보낼 응답. 서버의 프록시가 쓴다.
    pub async fn stream(&self, url: &str) -> Result<reqwest::Response, FetchError> {
        let response =
            self.asking(url).send().await.map_err(|e| FetchError::Network(e.to_string()))?;
        check_status(response.status().as_u16())?;
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        Ok(response)
    }

    /// Retries transient failures. A refusal from the server is final; a
    /// broken connection is not.
    async fn send(
        &self,
        url: &str,
        range: Option<Range<u64>>,
        limit: u64,
    ) -> Result<Vec<u8>, FetchError> {
        let _permit =
            self.limiter.acquire().await.map_err(|e| FetchError::Network(e.to_string()))?;

        let mut last = None;
        for attempt in 0..self.attempts {
            match self.attempt(url, range.clone(), limit).await {
                Ok(body) => return Ok(body),
                Err(err) if !is_retryable(&err) => return Err(err),
                Err(err) => {
                    tracing::debug!(%err, attempt, url, "retrying");
                    last = Some(err);
                    tokio::time::sleep(backoff(attempt)).await;
                }
            }
        }
        Err(last.unwrap_or_else(|| FetchError::Network("no attempts were made".into())))
    }

    async fn attempt(
        &self,
        url: &str,
        range: Option<Range<u64>>,
        limit: u64,
    ) -> Result<Vec<u8>, FetchError> {
        let mut request = self.asking(url);
        if let Some(r) = &range {
            // Range 헤더의 끝은 포함이다. 호출 쪽은 반열린 구간을 쓴다.
            request = request.header(
                reqwest::header::RANGE,
                format!("bytes={}-{}", r.start, r.end.saturating_sub(1)),
            );
        }

        let response = request.send().await.map_err(|e| FetchError::Network(e.to_string()))?;
        let whole_file = response.status().as_u16() != 206;
        check_status(response.status().as_u16())?;

        let bytes = match &range {
            // Only the bytes up to the end of the range are of any use.
            Some(asked) if whole_file && asked.end <= limit => {
                read_prefix(response, asked.end).await?
            }
            Some(_) if whole_file => return Err(FetchError::TooLarge(limit)),
            Some(asked) => {
                read_at_most(response, asked.end.saturating_sub(asked.start).min(limit)).await?
            }
            None => read_at_most(response, limit).await?,
        };

        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        self.counters.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);

        // A range that was answered with the whole file has to be cut here.
        // Not doing so was not an error either: the caller asked for a window
        // into a B-tree and got bytes from offset zero, which descends into
        // the wrong node, answers wrongly, and caches that.
        let Some(asked) = range.filter(|_| whole_file) else {
            return Ok(bytes.to_vec());
        };
        let start = (asked.start as usize).min(bytes.len());
        let end = (asked.end as usize).clamp(start, bytes.len());
        Ok(bytes[start..end].to_vec())
    }
}

/// The most a JSON answer to [`HttpFetcher::post_json`] may be. An embedding
/// reply is tens of kilobytes; the endpoint is whatever the user typed in.
const POST_REPLY_LIMIT: u64 = 4 * 1024 * 1024;

/// The body, refused as soon as it is longer than `limit`.
async fn read_at_most(response: reqwest::Response, limit: u64) -> Result<Vec<u8>, FetchError> {
    if response.content_length().is_some_and(|said| said > limit) {
        return Err(FetchError::TooLarge(limit));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|e| FetchError::Network(e.to_string()))?;
        if (body.len() + chunk.len()) as u64 > limit {
            return Err(FetchError::TooLarge(limit));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The first `len` bytes of the body; the rest is not read.
async fn read_prefix(response: reqwest::Response, len: u64) -> Result<Vec<u8>, FetchError> {
    let len = len as usize;
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while body.len() < len {
        let Some(chunk) = futures_util::StreamExt::next(&mut stream).await else { break };
        let chunk = chunk.map_err(|e| FetchError::Network(e.to_string()))?;
        let room = len - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    Ok(body)
}

/// Server refusals are final; transport failures are worth another try.
fn is_retryable(err: &FetchError) -> bool {
    match err {
        FetchError::Network(_) => true,
        FetchError::Status(code) => (500..600).contains(code),
        FetchError::TooLarge(_) | FetchError::Redirect(_) => false,
    }
}

/// Whether [`HttpFetcher::post_json`] can send to `url` at all: an `http`
/// or `https` address with a host. Anything else fails before a request
/// leaves, which reqwest reports the same way as no answer.
pub fn is_sendable_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some_and(|h| !h.is_empty())
    })
}

/// Tells a redirect the policy refused apart from no answer at all: reqwest
/// reports both from `send`.
///
/// reqwest's own message names only the URL, so a refused redirect also
/// carries the policy's reason (say, a redirect onto plain http), which is
/// what a reader whose own server redirects needs to see.
fn sent_error(err: &reqwest::Error) -> FetchError {
    if !err.is_redirect() {
        return FetchError::Network(err.to_string());
    }
    let mut message = err.to_string();
    let mut cause = std::error::Error::source(err);
    while let Some(reason) = cause {
        message = format!("{message}: {reason}");
        cause = reason.source();
    }
    FetchError::Redirect(message)
}

fn backoff(attempt: usize) -> Duration {
    Duration::from_millis(100 << attempt.min(4))
}

/// Extracts `12345` from `bytes 0-0/12345`. An unknown total (`*`) is ignored.
fn total_from_content_range(value: &str) -> Option<u64> {
    value.rsplit_once('/').and_then(|(_, total)| total.trim().parse().ok())
}

/// 206은 Range 응답, 200은 서버가 Range를 무시하고 전체를 준 경우다.
fn check_status(status: u16) -> Result<(), FetchError> {
    if status == 200 || status == 206 { Ok(()) } else { Err(FetchError::Status(status)) }
}

impl Fetcher for HttpFetcher {
    fn get_range<'a>(
        &'a self,
        url: &'a str,
        range: Range<u64>,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
        Box::pin(async move {
            let key = (url.to_string(), range.start, range.end);
            if let Some(hit) = self.cache.get(&key)
                && self.still_good(url, hit.at)
            {
                self.counters.cache_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(hit.value.as_ref().clone());
            }

            let body = self.send(url, Some(range), self.max_body).await?;
            self.cache.insert(key, Kept { value: Arc::new(body.clone()), at: Instant::now() });
            Ok(body)
        })
    }

    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
        Box::pin(async move { self.send(url, None, self.max_body).await })
    }

    fn get_at_most<'a>(
        &'a self,
        url: &'a str,
        limit: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
        Box::pin(async move { self.send(url, None, limit).await })
    }

    fn length<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<u64, FetchError>> {
        Box::pin(async move {
            if let Some(cached) = self.lengths.get(&url.to_string())
                && self.still_good(url, cached.at)
            {
                return Ok(cached.value);
            }

            // HEAD 대신 첫 1바이트를 Range로 요청한다. 206 응답의
            // `Content-Range: bytes 0-0/12345` 마지막 숫자가 전체 길이다.
            // Range를 무시하고 200으로 전부 주는 서버에서는 Content-Length가
            // 곧 전체 길이이므로 양쪽 모두 처리된다.
            let _permit =
                self.limiter.acquire().await.map_err(|e| FetchError::Network(e.to_string()))?;
            let response = self
                .asking(url)
                .header(reqwest::header::RANGE, "bytes=0-0")
                .send()
                .await
                .map_err(|e| FetchError::Network(e.to_string()))?;
            check_status(response.status().as_u16())?;
            self.counters.requests.fetch_add(1, Ordering::Relaxed);

            let length = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(total_from_content_range)
                .or_else(|| response.content_length())
                .ok_or_else(|| FetchError::Network("server did not report a length".into()))?;

            self.lengths.insert(url.to_string(), Kept { value: length, at: Instant::now() });
            Ok(length)
        })
    }
}

#[cfg(test)]
mod tests {

    /// A CDN edge that ignores Range answers 200 with the whole file. The
    /// caller asked for a window into a B-tree, so handing it offset zero
    /// does not fail - it descends into the wrong node and caches that.
    #[tokio::test]
    async fn a_whole_file_answered_to_a_range_is_cut_to_the_range() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_bytes(b"0123456789".to_vec()),
            )
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let got = fetcher.get_range(&format!("{}/x", server.uri()), 3..7).await.unwrap();
        assert_eq!(got, b"3456");
    }

    // The mock answers on plain http, so the scheme rule is what refuses
    // this; it proves the client carries the redirect policy (the default
    // one would follow). The host rules are covered by the table tests in
    // tsuburu-net.
    #[tokio::test]
    async fn the_client_refuses_a_redirect_onto_plain_http() {
        let inside = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200))
            .mount(&inside)
            .await;
        let upstream = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(
                wiremock::ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/api/gallery/1", inside.uri())),
            )
            .mount(&upstream)
            .await;

        let answer = HttpFetcher::new(FetchConfig::default())
            .unwrap()
            .client
            .get(upstream.uri())
            .send()
            .await;
        assert!(answer.is_err(), "followed: {answer:?}");
        assert!(inside.received_requests().await.unwrap().is_empty());
    }

    async fn serving(body: Vec<u8>, status: u16) -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(status).set_body_bytes(body))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_body_larger_than_the_call_allows_is_refused() {
        let server = serving(vec![b'x'; 100], 200).await;
        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/gallery.js", server.uri());

        assert!(matches!(fetcher.get_at_most(&url, 10).await, Err(FetchError::TooLarge(10))));
        assert_eq!(fetcher.get_at_most(&url, 100).await.unwrap().len(), 100);
    }

    #[tokio::test]
    async fn every_body_has_a_ceiling_even_where_the_call_names_none() {
        let server = serving(vec![b'x'; 100], 200).await;
        let fetcher =
            HttpFetcher::new(FetchConfig { max_body: 50, ..FetchConfig::default() }).unwrap();
        let url = format!("{}/big", server.uri());

        assert!(matches!(fetcher.get(&url).await, Err(FetchError::TooLarge(50))));
        assert!(matches!(fetcher.get_range(&url, 0..80).await, Err(FetchError::TooLarge(50))));
        // A whole file answered to a small range is read only as far as the
        // range, so its size does not matter.
        assert_eq!(fetcher.get_range(&url, 2..6).await.unwrap(), b"xxxx");
    }

    /// A partial answer is kept in the range cache, so it is held to the
    /// length that was asked for.
    #[tokio::test]
    async fn a_partial_answer_longer_than_the_range_is_refused() {
        let server = serving(vec![b'x'; 100], 206).await;
        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/idx", server.uri());

        assert!(matches!(fetcher.get_range(&url, 0..10).await, Err(FetchError::TooLarge(10))));
        assert_eq!(fetcher.get_range(&url, 0..100).await.unwrap().len(), 100);
    }

    #[tokio::test]
    async fn a_post_carries_the_key_it_is_given_and_none_otherwise() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::header("authorization", "Bearer k"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(wiremock::ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/v1/embeddings", server.uri());
        assert_eq!(fetcher.post_json(&url, "{}", Some("k")).await.unwrap(), "ok");
        assert!(matches!(fetcher.post_json(&url, "{}", None).await, Err(FetchError::Status(401))));
    }

    #[test]
    fn only_an_http_address_with_a_host_is_sendable() {
        for good in ["http://127.0.0.1:11434/v1/embeddings", "https://example.com/v1", " http://a "]
        {
            assert!(is_sendable_url(good), "{good}");
        }
        for bad in [
            "127.0.0.1:11434/v1",
            "localhost:11434",
            "ftp://example.com/v1",
            "http://",
            "",
            "file:///etc",
        ] {
            assert!(!is_sendable_url(bad), "{bad}");
        }
    }

    /// A redirect the policy will not follow is the server answering, not
    /// silence, and asking again would only be told the same.
    #[tokio::test]
    async fn a_post_redirected_onto_plain_http_is_a_refused_redirect() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(
                wiremock::ResponseTemplate::new(307)
                    .insert_header("location", "http://127.0.0.1:9/v1/embeddings"),
            )
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/v1/embeddings", server.uri());
        let answer = fetcher.post_json(&url, "{}", None).await;
        let Err(FetchError::Redirect(said)) = answer else {
            panic!("expected a refused redirect, got {answer:?}");
        };
        assert!(said.contains("redirect to a scheme other than https"), "says why: {said}");
    }

    #[tokio::test]
    async fn a_post_answer_longer_than_an_embedding_reply_is_refused() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![
                b' ';
                POST_REPLY_LIMIT
                    as usize
                    + 1
            ]))
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/v1/embeddings", server.uri());
        assert!(matches!(
            fetcher.post_json(&url, "{}", None).await,
            Err(FetchError::TooLarge(POST_REPLY_LIMIT))
        ));
    }

    #[test]
    fn where_we_came_from_is_said_only_to_hitomi() {
        let hosts = FetchConfig::default().referer_for;
        // hitomi refuses a request that does not claim to come from its
        // pages, and its images are on another name under one registration.
        assert!(told_where_from("https://hitomi.la/galleries/1.js", &hosts));
        assert!(told_where_from("https://ltn.gold-usergeneratedcontent.net/x", &hosts));
        assert!(told_where_from("https://a1.gold-usergeneratedcontent.net/x.avif", &hosts));
        // The corpus comes from GitHub through this same fetcher.
        assert!(!told_where_from("https://api.github.com/repos/x/y/releases", &hosts));
        assert!(!told_where_from("https://objects.githubusercontent.com/x", &hosts));
        assert!(!told_where_from("https://gold-usergeneratedcontent.net.evil.example/x", &hosts));
    }
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn repeated_node_request_hits_cache() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/idx"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![7u8; 464]))
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/idx", server.uri());

        let first = fetcher.get_range(&url, 0..464).await.unwrap();
        let second = fetcher.get_range(&url, 0..464).await.unwrap();
        assert_eq!(first, second);

        let stats = fetcher.stats();
        assert_eq!(stats.requests, 1, "second call must come from cache");
        assert_eq!(stats.cache_hits, 1);
        // expect(1)이 drop 시점에 검증된다
    }

    /// A list gains works at its front all day, so a page of it read a
    /// while ago is read again; an index file named for its version is not.
    #[tokio::test]
    async fn a_list_is_read_again_once_it_is_old_and_an_index_is_not() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/index-korean.nozomi"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![1u8; 8]))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/galleries.1.index"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![2u8; 8]))
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig {
            lists_expire_after: Duration::ZERO,
            ..FetchConfig::default()
        })
        .unwrap();
        for _ in 0..2 {
            fetcher
                .get_range(&format!("{}/index-korean.nozomi", server.uri()), 0..8)
                .await
                .unwrap();
            fetcher.get_range(&format!("{}/galleries.1.index", server.uri()), 0..8).await.unwrap();
        }
        // expect() is checked as the server drops.
    }

    #[tokio::test]
    async fn a_list_is_answered_from_memory_while_it_is_fresh() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/index-all.nozomi"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![1u8; 8]))
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/index-all.nozomi", server.uri());
        fetcher.get_range(&url, 0..8).await.unwrap();
        fetcher.get_range(&url, 0..8).await.unwrap();
    }

    #[tokio::test]
    async fn different_ranges_are_cached_separately() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/idx"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![1u8; 8]))
            .expect(2)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/idx", server.uri());
        fetcher.get_range(&url, 0..8).await.unwrap();
        fetcher.get_range(&url, 8..16).await.unwrap();
        assert_eq!(fetcher.stats().requests, 2);
    }

    #[tokio::test]
    async fn range_header_uses_inclusive_end() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/idx"))
            .and(wiremock::matchers::header("range", "bytes=0-463"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(vec![0u8; 464]))
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        fetcher.get_range(&format!("{}/idx", server.uri()), 0..464).await.unwrap();
    }

    #[test]
    fn parses_the_total_from_content_range() {
        assert_eq!(total_from_content_range("bytes 0-0/397352"), Some(397352));
        assert_eq!(total_from_content_range("bytes 0-0/*"), None);
        assert_eq!(total_from_content_range("nonsense"), None);
    }

    #[tokio::test]
    async fn length_reads_the_total_from_a_range_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/list"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 0-0/4815272")
                    .set_body_bytes(vec![0u8]),
            )
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let url = format!("{}/list", server.uri());
        assert_eq!(fetcher.length(&url).await.unwrap(), 4815272);
        // 두 번째 호출은 캐시에서 온다
        assert_eq!(fetcher.length(&url).await.unwrap(), 4815272);
        assert_eq!(fetcher.stats().requests, 1);
    }

    #[tokio::test]
    async fn length_falls_back_to_content_length_when_range_is_ignored() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/list"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![7u8; 40]))
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        assert_eq!(fetcher.length(&format!("{}/list", server.uri())).await.unwrap(), 40);
    }

    #[test]
    fn only_transport_failures_are_retried() {
        assert!(is_retryable(&FetchError::Network("reset".into())));
        assert!(is_retryable(&FetchError::Status(503)));
        assert!(!is_retryable(&FetchError::Status(404)));
        assert!(!is_retryable(&FetchError::Status(206)));
    }

    #[tokio::test]
    async fn a_failed_attempt_is_retried() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![9u8; 4]))
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let body = fetcher.get(&format!("{}/flaky", server.uri())).await.unwrap();
        assert_eq!(body, vec![9u8; 4]);
    }

    #[tokio::test]
    async fn a_refusal_is_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/gone"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let err = fetcher.get(&format!("{}/gone", server.uri())).await.unwrap_err();
        assert!(matches!(err, FetchError::Status(404)));
        // expect(1) fails on drop if we retried a refusal.
    }

    #[tokio::test]
    async fn error_status_is_reported() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/missing"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let fetcher = HttpFetcher::new(FetchConfig::default()).unwrap();
        let err = fetcher.get(&format!("{}/missing", server.uri())).await.unwrap_err();
        assert!(matches!(err, FetchError::Status(404)));
    }
}
