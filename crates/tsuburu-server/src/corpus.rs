//! Fetching the published dialogue corpus.
//!
//! Recognising a hundred thousand works takes weeks of somebody's machine.
//! The text that comes out of it is small enough to hand over, so it is
//! published as shards beside the downloads and this fetches them: one
//! button, no directory to find and no file to put anywhere.
//!
//! Shards are the same format the Settings tab exports, so importing one is
//! the same merge - what a reader has already read of their own is kept.
//! The corpus is checked against a signed list, like release files: the
//! release carries a `SHA256SUMS` naming every shard and its digest, signed
//! with the key the update checks against, and only shards that list names
//! are fetched, each refused unless its bytes come to the listed digest.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tsuburu_dialogue::{DialogueStore, Shard};
use tsuburu_fetch::HttpFetcher;
use tsuburu_hitomi::{FetchError, Fetcher};
use tsuburu_update::signed::{self, NotSigned, SignedList};

/// Which release carries the corpus. A tag of its own, so publishing a new
/// program does not mean publishing four hundred megabytes with it.
const TAG: &str = "corpus";

/// The most the release listing may be. A listing of a hundred shards is a
/// few hundred kilobytes.
const LISTING_LIMIT: u64 = 8 * 1024 * 1024;

/// The signed list of shards and its signature, by the names a release uses.
const SUMS: &str = "SHA256SUMS";
const SIGNATURE: &str = "SHA256SUMS.sig";

/// The most the list may be: a line is about a hundred bytes, so this is
/// room for ten thousand shards.
const SUMS_LIMIT: u64 = 1024 * 1024;

/// An Ed25519 signature is exactly this long.
const SIGNATURE_LIMIT: u64 = 64;

const RELEASES: Option<&str> = option_env!("TSUBURU_RELEASES");

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Progress {
    Idle,
    /// `done` and `total` count shards. The bytes and the seconds are what
    /// the screen turns into a percentage and a time left: eighty shards
    /// over half an hour is too coarse to watch as a count. `works` is how
    /// many are searchable already, counting what an interrupted fetch
    /// brought in before - not only what this one has.
    Fetching {
        done: usize,
        total: usize,
        works: usize,
        bytes_done: u64,
        bytes_total: u64,
        seconds: u64,
    },
    Ready {
        works: usize,
    },
    /// `code` names a refusal the screen explains in the reader's language.
    Failed {
        error: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<&'static str>,
    },
}

/// Why the corpus was not fetched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum Refusal {
    /// The release has no signed list, or no signature beside it.
    #[error("the published corpus has no signed list yet; nothing was fetched")]
    NoList,
    /// The list, its signature or a shard is not what the publisher signed,
    /// or is not where releases are published.
    #[error("the published corpus does not match its signed list: {0}")]
    NotOurs(String),
    /// The list names a shard the release does not carry, as it does for a
    /// moment while the corpus is being updated.
    #[error("{0} is listed but not in the release yet; nothing was fetched")]
    Incomplete(String),
    /// Anything else: the network, the disk, a shard that does not decode.
    #[error("{0}")]
    Other(String),
}

impl Refusal {
    fn code(&self) -> Option<&'static str> {
        match self {
            Self::NoList => Some("corpus_no_list"),
            Self::NotOurs(_) => Some("corpus_not_ours"),
            Self::Incomplete(_) => Some("corpus_incomplete"),
            Self::Other(_) => None,
        }
    }
}

impl From<NotSigned> for Refusal {
    fn from(_: NotSigned) -> Self {
        Self::NotOurs("the list does not carry the publisher's signature".into())
    }
}

#[derive(Deserialize)]
struct Release {
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
}

/// Where the corpus is listed, and how what it lists is checked. Only
/// [`source_for`] makes the published one; tests make their own.
#[derive(Debug)]
struct Source {
    listing: String,
    verify: fn(&[u8], &[u8]) -> Result<SignedList, NotSigned>,
    published_at: fn(&str) -> bool,
}

/// The source a copy published from `releases` fetches from: GitHub's
/// listing, the publisher's key, and GitHub's hosts.
fn source_for(releases: Option<&str>) -> Option<Source> {
    releases.map(|repo| Source {
        listing: format!("https://api.github.com/repos/{repo}/releases/tags/{TAG}"),
        verify: SignedList::verify,
        published_at: signed::is_published_at,
    })
}

#[derive(Debug)]
pub struct Corpus {
    progress: RwLock<Progress>,
    source: Option<Source>,
}

impl Default for Corpus {
    fn default() -> Self {
        Self::with_source(source_for(RELEASES))
    }
}

impl Corpus {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn with_source(source: Option<Source>) -> Self {
        Self { progress: RwLock::new(Progress::Idle), source }
    }

    /// Whether there is anywhere to fetch from. A build that was not
    /// published does not know where it came from.
    pub fn publishable(&self) -> bool {
        self.source.is_some()
    }

    pub fn progress(&self) -> Progress {
        self.progress.read().map(|p| p.clone()).unwrap_or(Progress::Idle)
    }

    fn set(&self, next: Progress) {
        if let Ok(mut held) = self.progress.write() {
            *held = next;
        }
    }

    /// Downloads every shard of the corpus and merges it in.
    ///
    /// Each shard is imported as it arrives rather than after all of them
    /// have: four hundred megabytes held in memory to be written at the end
    /// is four hundred megabytes that a closed lid loses.
    pub fn fetch(self: &Arc<Self>, store: Arc<DialogueStore>, fetcher: Arc<HttpFetcher>) {
        if matches!(self.progress(), Progress::Fetching { .. }) {
            return;
        }
        self.set(Progress::Fetching {
            done: 0,
            total: 0,
            works: 0,
            bytes_done: 0,
            bytes_total: 0,
            seconds: 0,
        });
        let me = Arc::clone(self);
        tokio::spawn(async move {
            match me.run(store, fetcher).await {
                Ok(works) => me.set(Progress::Ready { works }),
                Err(refusal) => {
                    tracing::warn!(error = %refusal, "the corpus could not be fetched");
                    me.set(Progress::Failed { error: refusal.to_string(), code: refusal.code() })
                }
            }
        });
    }

    async fn run(
        &self,
        store: Arc<DialogueStore>,
        fetcher: Arc<HttpFetcher>,
    ) -> Result<usize, Refusal> {
        let source = self.source.as_ref().ok_or_else(|| {
            Refusal::Other("this build does not say where it was published from".into())
        })?;
        let body = fetcher
            .get_at_most(&source.listing, LISTING_LIMIT)
            .await
            .map_err(|e| Refusal::Other(format!("could not reach the corpus: {e}")))?;
        let release: Release = serde_json::from_slice(&body).map_err(|e| {
            Refusal::Other(format!("the corpus listing is not what was expected: {e}"))
        })?;

        let list = signed_list(source, &release, &fetcher).await?;
        let listed = listed_shards(&list)?;
        let assets: HashMap<&str, &Asset> =
            release.assets.iter().map(|a| (a.name.as_str(), a)).collect();
        let named: HashSet<&str> = listed.iter().map(|l| l.name.as_str()).collect();
        let unlisted =
            assets.keys().filter(|name| name.ends_with(".tsd") && !named.contains(*name)).count();
        if unlisted > 0 {
            tracing::info!(unlisted, "the corpus release carries shards its list does not name");
        }

        // A name carries the hash of the bytes under it, so one already taken
        // in names a file already on the disk. Coming back for a corpus that
        // has grown costs the part that is new and not the rest of it again.
        let taken = store.taken_shards().unwrap_or_default();
        let wanted: Vec<(&Listed, &Asset)> = listed
            .iter()
            .filter(|l| !taken.contains(&l.name))
            .map(|l| {
                let asset = assets
                    .get(l.name.as_str())
                    .ok_or_else(|| Refusal::Incomplete(l.name.clone()))?;
                if !(source.published_at)(&asset.browser_download_url) {
                    return Err(Refusal::NotOurs(format!(
                        "{} points at {}, which is not where it is published",
                        l.name, asset.browser_download_url
                    )));
                }
                Ok((l, *asset))
            })
            .collect::<Result<_, _>>()?;
        let total = wanted.len();
        // `size` is the listing's word for it and only drives the progress
        // bar; the digest is what decides.
        let bytes_total: u64 = wanted.iter().map(|(_, a)| a.size).sum();
        if total == 0 {
            tracing::info!(listed = listed.len(), "the corpus is already here");
            return Ok(0);
        }
        tracing::info!(total, bytes = bytes_total, "fetching the corpus");

        let started = std::time::Instant::now();
        let mut works = 0usize;
        let mut bytes_done = 0u64;
        let fetching = |done, bytes_done| Progress::Fetching {
            done,
            total,
            works: store.counts().map(|c| c.done).unwrap_or(0),
            bytes_done,
            bytes_total,
            seconds: started.elapsed().as_secs(),
        };
        for (done, (listed, asset)) in wanted.into_iter().enumerate() {
            self.set(fetching(done, bytes_done));
            // No more than the listing says the file is, and never more than
            // a shard may unpack to.
            let limit = asset.size.min(tsuburu_dialogue::shard::UNPACKED_LIMIT);
            let bytes = fetcher
                .get_at_most(&asset.browser_download_url, limit)
                .await
                .map_err(|e| Refusal::Other(format!("{}: {e}", listed.name)))?;
            if hex_sha256(&bytes) != listed.digest {
                return Err(Refusal::NotOurs(format!(
                    "{} is not the shard the list names",
                    listed.name
                )));
            }
            // The full digest is checked above, and the list ties it to the
            // name, so the shorter check `decode_named` makes adds nothing.
            let shard = Shard::decode(&bytes)
                .map_err(|e| Refusal::Other(format!("{}: {e}", listed.name)))?;
            let merging = Arc::clone(&store);
            let summary = tokio::task::spawn_blocking(move || merging.import_shard(shard))
                .await
                .map_err(|e| Refusal::Other(e.to_string()))?
                .map_err(|e| Refusal::Other(format!("{}: {e}", listed.name)))?;
            works += summary.added;
            // Noted after it is in, never before: a shard that failed to
            // merge has to be fetched again.
            if let Err(err) = store.note_shard(&listed.name) {
                tracing::debug!(%err, "could not note a shard as taken");
            }
            bytes_done += asset.size;
            self.set(fetching(done + 1, bytes_done));
        }
        tracing::info!(works, "the corpus is in");
        Ok(works)
    }
}

/// Fetches the release's list and signature and checks one against the
/// other. Nothing else is fetched until this has passed.
async fn signed_list(
    source: &Source,
    release: &Release,
    fetcher: &HttpFetcher,
) -> Result<SignedList, Refusal> {
    let find = |name: &str| release.assets.iter().find(|a| a.name == name);
    let (Some(sums), Some(signature)) = (find(SUMS), find(SIGNATURE)) else {
        return Err(Refusal::NoList);
    };
    for asset in [sums, signature] {
        if !(source.published_at)(&asset.browser_download_url) {
            return Err(Refusal::NotOurs(format!(
                "{} points at {}, which is not where it is published",
                asset.name, asset.browser_download_url
            )));
        }
    }
    let list = small_file(fetcher, sums, SUMS_LIMIT).await?;
    let signature = small_file(fetcher, signature, SIGNATURE_LIMIT).await?;
    Ok((source.verify)(&list, &signature)?)
}

/// The list or the signature. Either one larger than it can be is not the
/// one the publisher made.
async fn small_file(fetcher: &HttpFetcher, asset: &Asset, limit: u64) -> Result<Vec<u8>, Refusal> {
    fetcher.get_at_most(&asset.browser_download_url, limit).await.map_err(|e| match e {
        FetchError::TooLarge(_) => {
            Refusal::NotOurs(format!("{} is larger than it can be", asset.name))
        }
        other => Refusal::Other(format!("could not reach the corpus: {other}")),
    })
}

/// One line of the signed list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    name: String,
    digest: String,
}

/// Every shard the list names, in its order.
///
/// Read from the exact text that was signed rather than through
/// [`SignedList::entries`], which skips what it cannot split: here any line
/// that is not `<64 lowercase hex digits><two spaces><shard name>`, a digest
/// that does not start with the hash in its name, a name listed twice, or a
/// list with no lines refuses the whole list. A program release's list
/// names no shards, so it can never pass for the corpus.
fn listed_shards(list: &SignedList) -> Result<Vec<Listed>, Refusal> {
    let refused = Refusal::NotOurs;
    let text = list.as_str();
    let body =
        text.strip_suffix('\n').ok_or_else(|| refused("the list does not end a line".into()))?;
    if body.is_empty() {
        return Err(refused("the list names no shards".into()));
    }
    let mut seen = HashSet::new();
    body.split('\n')
        .map(|line| {
            let malformed =
                || refused(format!("the list has a line that is not a shard: {line:?}"));
            let (digest, name) = line.split_at_checked(64).ok_or_else(malformed)?;
            let name = name.strip_prefix("  ").ok_or_else(malformed)?;
            let is_digest = digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            let parsed = Shard::parse_file_name(name).ok_or_else(malformed)?;
            if !is_digest || !digest.starts_with(parsed.hash) {
                return Err(malformed());
            }
            if !seen.insert(name) {
                return Err(refused(format!("the list names {name} twice")));
            }
            Ok(Listed { name: name.to_owned(), digest: digest.to_owned() })
        })
        .collect()
}

/// What [`export_published`] wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Published {
    pub shards: usize,
    pub works: usize,
    pub bytes: usize,
}

/// Why [`export_published`] stopped.
#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error(transparent)]
    Store(#[from] tsuburu_dialogue::DialogueError),
    #[error(transparent)]
    Shard(#[from] tsuburu_dialogue::ShardError),
    #[error("could not write {name}: {source}")]
    Write { name: String, source: std::io::Error },
}

/// Writes the corpus this project publishes into `dir` as shard files: what
/// `tsuburu export-corpus` runs.
///
/// Imported text goes in, unlike the Settings share; which works go in is
/// otherwise the same rule every export uses, so `background_only` leaves out
/// whatever the reader chose, read or had withheld.
///
/// # Errors
///
/// [`PublishError`] when the store cannot be read, a shard cannot be packed or
/// a file cannot be written; files written before that stay.
pub fn export_published(
    store: &DialogueStore,
    dir: &std::path::Path,
    background_only: bool,
) -> Result<Published, PublishError> {
    let shards = store.export_shards_with(tsuburu_dialogue::SHARD_RANGE, background_only, true)?;
    let mut published = Published { shards: shards.len(), works: 0, bytes: 0 };
    for shard in &shards {
        let encoded = shard.encode()?;
        let name = shard.file_name(&encoded);
        std::fs::write(dir.join(&name), &encoded)
            .map_err(|source| PublishError::Write { name, source })?;
        published.works += shard.entries.len();
        published.bytes += encoded.len();
    }
    Ok(published)
}

pub(crate) fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use tsuburu_dialogue::ShardEntry;
    use tsuburu_dialogue::store::PageText;
    use tsuburu_fetch::FetchConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// A key only these tests know: nothing signed with it is a list any
    /// installed copy takes.
    fn test_key() -> SigningKey {
        SigningKey::from_bytes(&[11u8; 32])
    }

    fn verify_with_test_key(list: &[u8], signature: &[u8]) -> Result<SignedList, NotSigned> {
        SignedList::verify_with(&test_key().verifying_key().to_bytes(), list, signature)
    }

    fn on_loopback(url: &str) -> bool {
        url.starts_with("http://127.0.0.1:")
    }

    const LISTING: &str = "/repos/o/r/releases/tags/corpus";

    fn corpus_at(server: &MockServer) -> Corpus {
        Corpus::with_source(Some(Source {
            listing: format!("{}{LISTING}", server.uri()),
            verify: verify_with_test_key,
            published_at: on_loopback,
        }))
    }

    fn shard(first_id: i32, gallery_id: i32) -> (String, Vec<u8>) {
        let shard = Shard {
            first_id,
            last_id: first_id + 99_999,
            entries: vec![ShardEntry {
                gallery_id,
                pages: vec![PageText { page: 0, lines: vec![format!("line of {gallery_id}")] }],
            }],
        };
        let bytes = shard.encode().unwrap();
        (shard.file_name(&bytes), bytes)
    }

    fn list_of(shards: &[(String, Vec<u8>)]) -> String {
        shards.iter().map(|(name, bytes)| format!("{}  {name}\n", hex_sha256(bytes))).collect()
    }

    fn signed(list: &[u8]) -> Vec<u8> {
        test_key().sign(list).to_bytes().to_vec()
    }

    /// A release on `server`: each asset by name, served at `/dl/<name>`.
    async fn publish(server: &MockServer, assets: &[(&str, Vec<u8>)]) {
        let listed: Vec<serde_json::Value> = assets
            .iter()
            .map(|(name, bytes)| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": format!("{}/dl/{name}", server.uri()),
                    "size": bytes.len(),
                })
            })
            .collect();
        Mock::given(method("GET"))
            .and(path(LISTING))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "assets": listed })),
            )
            .mount(server)
            .await;
        for (name, bytes) in assets {
            Mock::given(method("GET"))
                .and(path(format!("/dl/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
                .named(*name)
                .mount(server)
                .await;
        }
    }

    /// A release whose list and signature name `shards`, carrying them.
    fn signed_release(shards: &[(String, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
        let list = list_of(shards).into_bytes();
        let mut assets =
            vec![(SUMS.to_string(), list.clone()), (SIGNATURE.to_string(), signed(&list))];
        assets.extend(shards.iter().cloned());
        assets
    }

    async fn publish_owned(server: &MockServer, assets: &[(String, Vec<u8>)]) {
        let borrowed: Vec<(&str, Vec<u8>)> =
            assets.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
        publish(server, &borrowed).await;
    }

    struct World {
        _dir: tempfile::TempDir,
        store: Arc<DialogueStore>,
        fetcher: Arc<HttpFetcher>,
    }

    fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(DialogueStore::open(dir.path().join("dialogue.redb")).unwrap());
        let fetcher = Arc::new(
            HttpFetcher::new(FetchConfig { attempts: 1, ..FetchConfig::default() }).unwrap(),
        );
        World { _dir: dir, store, fetcher }
    }

    impl World {
        async fn run(&self, corpus: &Corpus) -> Result<usize, Refusal> {
            corpus.run(Arc::clone(&self.store), Arc::clone(&self.fetcher)).await
        }

        fn works(&self) -> usize {
            self.store.counts().unwrap().done
        }

        fn taken(&self) -> HashSet<String> {
            self.store.taken_shards().unwrap()
        }
    }

    /// Requests the server saw for `/dl/<name>`.
    async fn fetched(server: &MockServer, name: &str) -> usize {
        let wanted = format!("/dl/{name}");
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.path() == wanted)
            .count()
    }

    async fn shards_fetched(server: &MockServer) -> usize {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.path().ends_with(".tsd"))
            .count()
    }

    #[tokio::test]
    async fn shards_the_signed_list_names_are_imported_and_noted() {
        let server = MockServer::start().await;
        let shards = [shard(0, 7), shard(100_000, 100_007)];
        publish_owned(&server, &signed_release(&shards)).await;
        let world = world();

        assert_eq!(world.run(&corpus_at(&server)).await, Ok(2));
        assert_eq!(world.works(), 2);
        assert_eq!(world.taken(), shards.iter().map(|(n, _)| n.clone()).collect());
    }

    #[tokio::test]
    async fn a_release_without_a_list_or_its_signature_fetches_nothing() {
        let shards = [shard(0, 7)];
        let full = signed_release(&shards);
        for missing in [SUMS, SIGNATURE] {
            let server = MockServer::start().await;
            let partial: Vec<_> = full.iter().filter(|(n, _)| n != missing).cloned().collect();
            publish_owned(&server, &partial).await;
            let world = world();

            let got = world.run(&corpus_at(&server)).await;
            assert_eq!(got, Err(Refusal::NoList), "without {missing}");
            assert_eq!(got.unwrap_err().code(), Some("corpus_no_list"));
            assert_eq!(shards_fetched(&server).await, 0, "without {missing}");
            assert_eq!(world.works(), 0);
        }
    }

    /// Runs against a release made of `assets` and expects it refused as
    /// not the publisher's, with no shard fetched, imported or noted.
    async fn refused_as_not_ours(assets: &[(String, Vec<u8>)]) -> String {
        let server = MockServer::start().await;
        publish_owned(&server, assets).await;
        let world = world();
        let got = world.run(&corpus_at(&server)).await;
        let Err(refusal @ Refusal::NotOurs(_)) = got else {
            panic!("not refused as not ours: {got:?}")
        };
        assert_eq!(refusal.code(), Some("corpus_not_ours"));
        assert_eq!(shards_fetched(&server).await, 0, "{refusal}");
        assert_eq!(world.works(), 0, "{refusal}");
        assert!(world.taken().is_empty(), "{refusal}");
        refusal.to_string()
    }

    fn with_list(
        shards: &[(String, Vec<u8>)],
        list: &[u8],
        signature: Vec<u8>,
    ) -> Vec<(String, Vec<u8>)> {
        let mut assets =
            vec![(SUMS.to_string(), list.to_vec()), (SIGNATURE.to_string(), signature)];
        assets.extend(shards.iter().cloned());
        assets
    }

    #[tokio::test]
    async fn a_list_whose_signature_does_not_verify_is_refused() {
        let shards = [shard(0, 7)];
        let list = list_of(&shards).into_bytes();

        let mut changed = signed(&list);
        changed[0] ^= 1;
        refused_as_not_ours(&with_list(&shards, &list, changed)).await;

        let other = SigningKey::from_bytes(&[12u8; 32]).sign(&list).to_bytes().to_vec();
        refused_as_not_ours(&with_list(&shards, &list, other)).await;
    }

    #[tokio::test]
    async fn a_signature_or_list_larger_than_it_can_be_is_refused() {
        let shards = [shard(0, 7)];
        let list = list_of(&shards).into_bytes();
        let mut long = signed(&list);
        long.push(0);
        let said = refused_as_not_ours(&with_list(&shards, &list, long)).await;
        assert!(said.contains(SIGNATURE), "{said}");

        let huge = vec![b'0'; SUMS_LIMIT as usize + 1];
        let said = refused_as_not_ours(&with_list(&shards, &huge, signed(&huge))).await;
        assert!(said.contains(SUMS), "{said}");
    }

    #[tokio::test]
    async fn a_list_that_breaks_the_grammar_is_refused_whole() {
        let good = shard(0, 7);
        let other = shard(100_000, 100_007);
        let digest = hex_sha256(&good.1);
        let lines = [
            // Nothing listed.
            String::new(),
            // No newline at the end.
            format!("{digest}  {}", good.0),
            // One space, a tab, upper case, a short digest.
            format!("{digest} {}\n", good.0),
            format!("{digest}\t{}\n", good.0),
            format!("{}  {}\n", digest.to_ascii_uppercase(), good.0),
            format!("{}  {}\n", &digest[..63], good.0),
            // A digest that does not start with the hash in the name.
            format!("{}  {}\n", hex_sha256(&other.1), good.0),
            // The same name twice.
            format!("{digest}  {0}\n{digest}  {0}\n", good.0),
            // Valid shards plus one program file.
            format!("{digest}  {}\n{digest}  tsuburu-9.9.9.apk\n", good.0),
            // A blank line, a carriage return.
            format!("{digest}  {}\n\n", good.0),
            format!("{digest}  {}\r\n", good.0),
        ];
        for list in lines {
            let list = list.into_bytes();
            refused_as_not_ours(&with_list(&[good.clone(), other.clone()], &list, signed(&list)))
                .await;
        }

        // Signed, but not text.
        let mut list = format!("{digest}  {}\n", good.0).into_bytes();
        list.insert(0, 0xff);
        refused_as_not_ours(&with_list(std::slice::from_ref(&good), &list, signed(&list))).await;
    }

    #[tokio::test]
    async fn a_program_release_list_is_no_corpus() {
        let list = b"aaaa  tsuburu-x86_64-unknown-linux-gnu.tar.gz\n".to_vec();
        refused_as_not_ours(&with_list(&[shard(0, 7)], &list, signed(&list))).await;
    }

    #[tokio::test]
    async fn a_list_or_shard_away_from_where_releases_are_is_refused() {
        let shards = [shard(0, 7)];
        let server = MockServer::start().await;
        let list = list_of(&shards);
        let listing = serde_json::json!({ "assets": [
            { "name": SUMS, "browser_download_url": "https://elsewhere.example/SHA256SUMS", "size": list.len() },
            { "name": SIGNATURE, "browser_download_url": format!("{}/dl/{SIGNATURE}", server.uri()), "size": 64 },
        ]});
        Mock::given(method("GET"))
            .and(path(LISTING))
            .respond_with(ResponseTemplate::new(200).set_body_json(listing))
            .mount(&server)
            .await;
        let copy = world();
        let got = copy.run(&corpus_at(&server)).await;
        assert!(matches!(got, Err(Refusal::NotOurs(_))), "{got:?}");
        assert_eq!(fetched(&server, SIGNATURE).await, 0);
        assert_eq!(shards_fetched(&server).await, 0);
        assert_eq!(copy.works(), 0);

        // The list is fine; the shard it names is somewhere else.
        let server = MockServer::start().await;
        let sums = list.clone().into_bytes();
        let listing = serde_json::json!({ "assets": [
            { "name": SUMS, "browser_download_url": format!("{}/dl/{SUMS}", server.uri()), "size": sums.len() },
            { "name": SIGNATURE, "browser_download_url": format!("{}/dl/{SIGNATURE}", server.uri()), "size": 64 },
            { "name": shards[0].0, "browser_download_url": format!("http://localhost:{}/dl/{}", server.address().port(), shards[0].0), "size": shards[0].1.len() },
        ]});
        Mock::given(method("GET"))
            .and(path(LISTING))
            .respond_with(ResponseTemplate::new(200).set_body_json(listing))
            .mount(&server)
            .await;
        for (name, bytes) in [(SUMS, sums.clone()), (SIGNATURE, signed(&sums))] {
            Mock::given(method("GET"))
                .and(path(format!("/dl/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
                .mount(&server)
                .await;
        }
        let world = world();
        let got = world.run(&corpus_at(&server)).await;
        assert!(matches!(got, Err(Refusal::NotOurs(_))), "{got:?}");
        assert_eq!(shards_fetched(&server).await, 0);
        assert_eq!(world.works(), 0);
    }

    /// The bytes come to the 16 digits in their own name, so `decode_named`
    /// alone would take them; the list's full digest does not.
    #[tokio::test]
    async fn a_shard_whose_bytes_are_not_the_listed_ones_is_neither_imported_nor_noted() {
        let server = MockServer::start().await;
        let first = shard(0, 7);
        let listed = shard(100_000, 100_007);
        let list = list_of(&[first.clone(), listed.clone()]).into_bytes();
        // Bytes other than the listed ones under a name that still matches
        // them: the list's digest keeps the name's 16 digits and differs in
        // the last one, so only the full digest tells them apart.
        let digest = hex_sha256(&listed.1);
        let mut changed = digest.clone().into_bytes();
        changed[63] = if changed[63] == b'0' { b'1' } else { b'0' };
        let changed = String::from_utf8(changed).unwrap();
        let list = String::from_utf8(list).unwrap().replace(&digest, &changed).into_bytes();
        publish_owned(&server, &with_list(&[first.clone(), listed.clone()], &list, signed(&list)))
            .await;
        let world = world();

        let got = world.run(&corpus_at(&server)).await;
        assert!(matches!(&got, Err(Refusal::NotOurs(why)) if why.contains(&listed.0)), "{got:?}");
        // The shard before it stays in; the refused one is not imported or
        // noted, so the next run asks for it again.
        assert_eq!(world.works(), 1);
        assert_eq!(world.taken(), HashSet::from([first.0.clone()]));
    }

    #[tokio::test]
    async fn a_listed_shard_the_release_lacks_fails_before_anything_is_fetched() {
        let server = MockServer::start().await;
        let shards = [shard(0, 7), shard(100_000, 100_007)];
        let mut assets = signed_release(&shards);
        assets.retain(|(name, _)| *name != shards[1].0);
        publish_owned(&server, &assets).await;
        let world = world();

        let got = world.run(&corpus_at(&server)).await;
        assert_eq!(got, Err(Refusal::Incomplete(shards[1].0.clone())));
        assert_eq!(got.unwrap_err().code(), Some("corpus_incomplete"));
        assert_eq!(shards_fetched(&server).await, 0);
        assert_eq!(world.works(), 0);
    }

    #[tokio::test]
    async fn a_shard_the_list_does_not_name_is_never_fetched() {
        let server = MockServer::start().await;
        let listed = [shard(0, 7)];
        let stray = shard(100_000, 100_007);
        let mut assets = signed_release(&listed);
        assets.push(stray.clone());
        publish_owned(&server, &assets).await;
        let world = world();

        assert_eq!(world.run(&corpus_at(&server)).await, Ok(1));
        assert_eq!(fetched(&server, &stray.0).await, 0);
        assert!(!world.taken().contains(&stray.0));
    }

    #[tokio::test]
    async fn a_shard_already_taken_is_not_fetched_again() {
        let server = MockServer::start().await;
        let shards = [shard(0, 7), shard(100_000, 100_007)];
        publish_owned(&server, &signed_release(&shards)).await;
        let world = world();
        world.store.note_shard(&shards[0].0).unwrap();

        assert_eq!(world.run(&corpus_at(&server)).await, Ok(1));
        assert_eq!(fetched(&server, &shards[0].0).await, 0);
        assert_eq!(fetched(&server, &shards[1].0).await, 1);
    }

    #[tokio::test]
    async fn a_refusal_is_not_stuck_once_the_release_is_signed() {
        let shards = [shard(0, 7)];
        let world = world();

        let without_list = MockServer::start().await;
        publish_owned(&without_list, &shards).await;
        assert_eq!(world.run(&corpus_at(&without_list)).await, Err(Refusal::NoList));

        let signed = MockServer::start().await;
        publish_owned(&signed, &signed_release(&shards)).await;
        assert_eq!(world.run(&corpus_at(&signed)).await, Ok(1));
    }

    /// The published copy checks with the publisher's key and GitHub's hosts,
    /// whatever the tests above swap in.
    #[test]
    fn a_published_copy_checks_with_the_publisher_key_and_github() {
        assert!(source_for(None).is_none());
        let source = source_for(Some("o/r")).unwrap();
        assert_eq!(source.listing, "https://api.github.com/repos/o/r/releases/tags/corpus");

        // A list the publisher signed (the one tsuburu-update's tests carry)
        // verifies; the same list under a test signature does not.
        use tsuburu_update::signed::vectors::{REAL_SIGNATURE, SIGNED_LISTING};
        assert!((source.verify)(SIGNED_LISTING, &REAL_SIGNATURE).is_ok());
        assert!((source.verify)(SIGNED_LISTING, &signed(SIGNED_LISTING)).is_err());

        assert!((source.published_at)("https://github.com/o/r/releases/download/corpus/x.tsd"));
        assert!(!(source.published_at)("https://elsewhere.example/x.tsd"));
        assert!(!(source.published_at)("http://github.com/x.tsd"));
        assert!(!(source.published_at)("http://127.0.0.1:8080/x.tsd"));
    }

    /// The screen reads `state`, `error` and, when there is one, `code`.
    #[test]
    fn a_failure_keeps_the_shape_the_screen_reads() {
        let coded = serde_json::to_value(Progress::Failed {
            error: "no list".into(),
            code: Some("corpus_no_list"),
        })
        .unwrap();
        assert_eq!(
            coded,
            serde_json::json!({ "state": "failed", "error": "no list", "code": "corpus_no_list" })
        );
        let plain =
            serde_json::to_value(Progress::Failed { error: "offline".into(), code: None }).unwrap();
        assert_eq!(plain, serde_json::json!({ "state": "failed", "error": "offline" }));
    }
}
