//! 서버가 들고 있는 공유 상태.
//!
//! 인덱스 버전과 `gg.js`는 요청마다 받아오면 왕복이 두 배가 된다. 둘 다 자주
//! 바뀌지 않으므로 TTL을 두고 캐시한다.

use quick_cache::sync::Cache;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tsuburu_fetch::HttpFetcher;
use tsuburu_hitomi::{Config, GgMap};

use crate::api::Card;

const TTL: Duration = Duration::from_secs(60 * 60);

struct Cached<T> {
    value: T,
    fetched_at: Instant,
}

impl<T> Cached<T> {
    fn is_fresh(&self) -> bool {
        self.fetched_at.elapsed() < TTL
    }
}

/// A page waiting to be recognised, and what language to expect on it.
///
/// The work's own language, not the sweep's: reading a Japanese work should
/// be recognised as Japanese even while the background sweep is on Korean.
#[derive(Debug, Clone)]
pub struct UnreadPage {
    pub gallery: i32,
    pub page: u16,
    pub language: String,
}

pub struct AppState {
    pub fetcher: Arc<HttpFetcher>,
    pub cfg: Config,
    /// 라이브러리. 열지 못했으면 `None`이고, 그래도 검색은 동작한다.
    pub store: Option<tsuburu_store::Store>,
    /// The dialogue index. `None` only if it could not be opened.
    ///
    /// Held apart from the sweep because searching it needs no recognition:
    /// a phone can fetch the published corpus and read it, and simply never
    /// adds to it from pictures of its own.
    pub dialogue: Option<Arc<tsuburu_dialogue::DialogueStore>>,
    /// Dialogue indexing. `None` where the platform has no OCR.
    pub grinder: Option<Arc<crate::grinder::Grinder>>,
    /// Where exported dialogue shards are written.
    pub shards_dir: Option<std::path::PathBuf>,
    /// Local metadata snapshot. Cards for galleries it covers never touch
    /// the network.
    pub meta: Option<Arc<tsuburu_meta::MetaStore>>,
    /// Embedding search, opened on first use.
    pub similarity: crate::similar::LazySimilarity,
    /// Page hashes of works the reader has open whose text is missing, and
    /// where each belongs. The proxy is already carrying those bytes, so it
    /// can hand them to recognition instead of downloading them again.
    pub unread_pages: RwLock<HashMap<String, UnreadPage>>,
    /// What works are about, if a graph.csv was imported.
    pub keywords: Option<Arc<tsuburu_keywords::KeywordStore>>,
    /// Pages kept on disk. `None` if the store could not be opened.
    pub downloads: Option<Arc<tsuburu_downloads::DownloadStore>>,
    pub download_jobs: Arc<crate::downloads::Jobs>,
    /// The model that turns a phrase into a vector. Nothing is fetched and
    /// nothing runs until a reader asks for it.
    pub model: Arc<tsuburu_embed::runner::Runner>,
    /// Whether a newer tsuburu has been published, and becoming it.
    pub updater: Arc<tsuburu_update::Updater>,
    /// The published dialogue corpus, and fetching it.
    pub corpus: Arc<crate::corpus::Corpus>,
    /// Which works hitomi still lists. A work it has stopped listing keeps
    /// its pages, and is the kind worth keeping a copy of.
    pub listing: Arc<crate::listed::Listing>,
    /// Quitting from Settings. Not offered unless the program that started
    /// the server offers it.
    pub quit: crate::quit::Quit,
    /// The detached removal of withdrawn export files, one at a time.
    pub(crate) export_removals: Arc<crate::dialogue::Removals>,
    version: RwLock<Option<Cached<String>>>,
    gg: RwLock<Option<Cached<Arc<GgMap>>>>,
    /// 갤러리 메타 JSON은 최대 200 KB를 넘기도 한다. 카드 한 장으로 줄여
    /// 캐시해두면 같은 결과를 다시 그릴 때 네트워크를 타지 않는다.
    pub cards: Cache<i32, Card>,
    /// The works behind the reader's hidden tags, resolved once.
    ///
    /// Each tag costs the whole of its id list, which is why it is not
    /// resolved per request. Emptied when the list is changed.
    hidden: RwLock<Option<Cached<Arc<HashSet<i32>>>>>,
    /// The works behind the reader's first-screen tags, resolved the same way.
    home: RwLock<Option<Cached<Arc<HashSet<i32>>>>>,
}

impl AppState {
    pub fn new(fetcher: Arc<HttpFetcher>, cfg: Config) -> Self {
        Self::with_store(fetcher, cfg, None)
    }

    pub fn with_store(
        fetcher: Arc<HttpFetcher>,
        cfg: Config,
        store: Option<tsuburu_store::Store>,
    ) -> Self {
        Self::full(fetcher, cfg, store, None)
    }

    /// A sweep carries the index it writes to, so one given here is the one
    /// searched. Where there is no sweep, [`Self::with_dialogue`] supplies it.
    pub fn full(
        fetcher: Arc<HttpFetcher>,
        cfg: Config,
        store: Option<tsuburu_store::Store>,
        grinder: Option<Arc<crate::grinder::Grinder>>,
    ) -> Self {
        Self {
            fetcher,
            cfg,
            store,
            dialogue: grinder.as_ref().map(|g| g.store_handle()),
            grinder,
            shards_dir: None,
            meta: None,
            similarity: Default::default(),
            unread_pages: RwLock::new(HashMap::new()),
            keywords: None,
            downloads: None,
            download_jobs: Default::default(),
            // No directory, so building the state touches no disk; boot hands
            // over the runner that keeps its files in the data directory.
            model: tsuburu_embed::runner::Runner::new(None),
            updater: tsuburu_update::Updater::new(),
            corpus: crate::corpus::Corpus::new(),
            listing: Default::default(),
            quit: Default::default(),
            export_removals: Default::default(),
            version: RwLock::new(None),
            gg: RwLock::new(None),
            cards: Cache::new(4096),
            hidden: RwLock::new(None),
            home: RwLock::new(None),
        }
    }

    pub fn with_dialogue(mut self, dialogue: Arc<tsuburu_dialogue::DialogueStore>) -> Self {
        self.dialogue = Some(dialogue);
        self
    }

    pub fn with_model(mut self, model: Arc<tsuburu_embed::runner::Runner>) -> Self {
        self.model = model;
        self
    }

    pub fn with_shards_dir(mut self, dir: std::path::PathBuf) -> Self {
        self.shards_dir = Some(dir);
        self
    }

    pub fn with_meta(mut self, meta: Arc<tsuburu_meta::MetaStore>) -> Self {
        self.meta = Some(meta);
        self
    }

    /// Remembers where a work's un-recognised pages belong.
    ///
    /// Bounded rather than evicted one by one: a few works' worth is all the
    /// reader can have open, and forgetting simply means a page is not read.
    pub async fn expect_pages(&self, pages: impl IntoIterator<Item = (String, UnreadPage)>) {
        let mut map = self.unread_pages.write().await;
        if map.len() > 4096 {
            map.clear();
        }
        map.extend(pages);
    }

    /// Where this page belongs, if it is one we are waiting to recognise.
    pub async fn page_to_read(&self, hash: &str) -> Option<UnreadPage> {
        self.unread_pages.read().await.get(hash).cloned()
    }

    /// Called once the page has been handed over, so it is not read twice.
    pub async fn page_read(&self, hash: &str) {
        self.unread_pages.write().await.remove(hash);
    }

    pub fn with_keywords(mut self, keywords: Arc<tsuburu_keywords::KeywordStore>) -> Self {
        self.keywords = Some(keywords);
        self
    }

    pub fn with_downloads(mut self, downloads: Arc<tsuburu_downloads::DownloadStore>) -> Self {
        self.downloads = Some(downloads);
        self
    }

    /// Forgets what hitomi has already answered, so the next question goes
    /// to hitomi.
    ///
    /// Everything here is cached because none of it changes while a reader
    /// looks at one answer - but hitomi is posted to continuously, and a
    /// reader who comes back an hour later is looking at the list as it was
    /// when they arrived. This is what the reload on the search screen does.
    pub async fn forget_fetched(&self) {
        self.fetcher.forget();
        *self.version.write().await = None;
        *self.gg.write().await = None;
        self.cards.clear();
        // Works posted since under one of the first screen's tags are what
        // the reload is for.
        *self.home.write().await = None;
    }

    pub async fn version(&self) -> Result<String, tsuburu_hitomi::SearchError> {
        if let Some(cached) = self.version.read().await.as_ref()
            && cached.is_fresh()
        {
            return Ok(cached.value.clone());
        }
        let fresh =
            tsuburu_hitomi::galleries_index_version(self.fetcher.as_ref(), &self.cfg).await?;
        *self.version.write().await =
            Some(Cached { value: fresh.clone(), fetched_at: Instant::now() });
        Ok(fresh)
    }

    /// The works the reader has hidden, as one set to check against.
    ///
    /// An empty list gives an empty set, which every search path treats as
    /// "nothing hidden" and takes its cheap route for.
    pub async fn hidden(&self) -> Arc<HashSet<i32>> {
        if let Some(cached) = self.hidden.read().await.as_ref()
            && cached.is_fresh()
        {
            return Arc::clone(&cached.value);
        }
        let tags = self.store.as_ref().and_then(|s| s.hidden_tags().ok()).unwrap_or_default();
        let fresh = Arc::new(self.works_under(&tags).await.unwrap_or_default());
        *self.hidden.write().await =
            Some(Cached { value: Arc::clone(&fresh), fetched_at: Instant::now() });
        fresh
    }

    /// The works the first screen and the dialogue keep to.
    ///
    /// `None` when the reader has not chosen any, or when hitomi could not be
    /// asked which works they are: the dialogue is searched without it, and
    /// narrowing it to nothing would look like a search that finds nothing.
    /// An empty set when hitomi answered that the home tags have no works,
    /// including tags it keeps no list for; then the first screen and the
    /// dialogue are narrowed to nothing, because that is what was chosen.
    pub async fn home(&self) -> Option<Arc<HashSet<i32>>> {
        if let Some(cached) = self.home.read().await.as_ref()
            && cached.is_fresh()
        {
            return Some(Arc::clone(&cached.value));
        }
        let tags = self.store.as_ref().and_then(|s| s.home_tags().ok()).unwrap_or_default();
        if tags.is_empty() {
            return None;
        }
        // Not held when it could not be worked out, so the next search asks
        // again rather than going without for an hour.
        let fresh = Arc::new(self.works_under(&tags).await?);
        *self.home.write().await =
            Some(Cached { value: Arc::clone(&fresh), fetched_at: Instant::now() });
        Some(fresh)
    }

    /// Every work that carries at least one of `tags`, or `None` when hitomi
    /// answered for none of them.
    async fn works_under(&self, tags: &[String]) -> Option<HashSet<i32>> {
        let mut ids = HashSet::new();
        if tags.is_empty() {
            return Some(ids);
        }
        let version = self.version().await.ok()?;
        let mut answered = false;
        for tag in tags {
            match tsuburu_hitomi::search_term(self.fetcher.as_ref(), &self.cfg, &version, tag, None)
                .await
            {
                Ok(found) => {
                    answered = true;
                    ids.extend(found);
                }
                // A tag hitomi has no works for already came back as Ok and
                // empty; this is hitomi not answering (a 5xx, 403, timeout or
                // an index it could not read), which must not narrow the
                // search to nothing, so the tag is only skipped.
                Err(err) => tracing::debug!(%err, tag, "could not resolve a tag"),
            }
        }
        answered.then_some(ids)
    }

    /// Said when the list changes, so the next search resolves it again.
    pub async fn forget_hidden(&self) {
        *self.hidden.write().await = None;
    }

    /// Said when the first screen's tags change.
    pub async fn forget_home(&self) {
        *self.home.write().await = None;
    }

    /// 인덱스 상위 노드를 미리 받아 캐시에 얹는다.
    ///
    /// 검색은 노드를 직렬로 타고 내려가므로 왕복 지연이 그대로 누적된다.
    /// 상위 노드는 모든 검색이 공유하니, 서버가 뜰 때 배경에서 받아두면
    /// 첫 검색부터 짧아진다. 실패해도 검색은 그대로 동작한다.
    pub async fn warm(&self, levels: usize) {
        let Ok(version) = self.version().await else {
            tracing::debug!("skipping index warm-up: version unavailable");
            return;
        };
        let url = self.cfg.galleries_index_url(&version);
        match tsuburu_hitomi::warm_index(self.fetcher.as_ref(), &url, levels).await {
            Ok(nodes) => tracing::info!(nodes, "warmed the index"),
            Err(err) => tracing::debug!(%err, "index warm-up failed"),
        }
    }

    /// Shared rather than copied: the map holds a couple of thousand case
    /// labels in a set, and every image, every thumbnail and every card asked
    /// for its own copy - fifty of them for one page of results.
    pub async fn gg(&self) -> Result<Arc<GgMap>, tsuburu_hitomi::GalleryFetchError> {
        if let Some(cached) = self.gg.read().await.as_ref()
            && cached.is_fresh()
        {
            return Ok(Arc::clone(&cached.value));
        }
        self.refresh_gg().await
    }

    /// `gg.js`를 다시 받아 캐시를 갈아끼운다.
    ///
    /// 이미지 경로 접두사(`gg.b`)는 주기적으로 바뀐다. 낡은 값으로 만든 URL은
    /// 404가 나므로, 이미지 프록시가 404를 만나면 이것을 호출해 한 번 다시
    /// 시도한다. TTL만 믿으면 회전과 만료 사이의 구간에서 이미지가 전부
    /// 깨진 것처럼 보인다.
    pub async fn refresh_gg(&self) -> Result<Arc<GgMap>, tsuburu_hitomi::GalleryFetchError> {
        let fresh = Arc::new(tsuburu_hitomi::fetch_gg(self.fetcher.as_ref(), &self.cfg).await?);
        *self.gg.write().await =
            Some(Cached { value: Arc::clone(&fresh), fetched_at: Instant::now() });
        Ok(fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsuburu_fetch::FetchConfig;

    /// `available()` proves the runner has no folder only where a model
    /// server is published (macOS, Linux x86_64, Windows); elsewhere it is
    /// false anyway, and `wanted()` fails only if the data directory holds
    /// `model/wanted`. What catches a runner handed the data directory there
    /// is the guard that only `boot.rs` looks the data directory up.
    #[test]
    fn a_new_state_has_a_model_with_nowhere_to_keep_it() {
        let fetcher = Arc::new(HttpFetcher::new(FetchConfig::default()).unwrap());
        let state = AppState::new(fetcher, Config::default());
        assert!(!state.model.available());
        assert!(!state.model.wanted());
    }
}
