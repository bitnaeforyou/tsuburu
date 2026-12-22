//! Fetching the published dialogue corpus.
//!
//! Recognising a hundred thousand works takes weeks of somebody's machine.
//! The text that comes out of it is small enough to hand over, so it is
//! published as shards beside the downloads and this fetches them: one
//! button, no directory to find and no file to put anywhere.
//!
//! Shards are the same format the Settings tab exports, so importing one is
//! the same merge - what a reader has already read of their own is kept, and
//! the hash in each name is checked before any of it is believed.

use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use tsuburu_dialogue::{DialogueStore, Shard};
use tsuburu_fetch::HttpFetcher;
use tsuburu_hitomi::Fetcher;

/// Which release carries the corpus. A tag of its own, so publishing a new
/// program does not mean publishing four hundred megabytes with it.
const TAG: &str = "corpus";

/// The most the release listing may be. A listing of a hundred shards is a
/// few hundred kilobytes.
const LISTING_LIMIT: u64 = 8 * 1024 * 1024;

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
    Failed {
        error: String,
    },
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

#[derive(Debug)]
pub struct Corpus {
    progress: RwLock<Progress>,
}

impl Default for Corpus {
    fn default() -> Self {
        Self { progress: RwLock::new(Progress::Idle) }
    }
}

impl Corpus {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Whether there is anywhere to fetch from. A build that was not
    /// published does not know where it came from.
    pub fn publishable(&self) -> bool {
        RELEASES.is_some()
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
                Err(error) => {
                    tracing::warn!(%error, "the corpus could not be fetched");
                    me.set(Progress::Failed { error })
                }
            }
        });
    }

    async fn run(
        &self,
        store: Arc<DialogueStore>,
        fetcher: Arc<HttpFetcher>,
    ) -> Result<usize, String> {
        let repo = RELEASES.ok_or("this build does not say where it was published from")?;
        let url = format!("https://api.github.com/repos/{repo}/releases/tags/{TAG}");
        let body = fetcher
            .get_at_most(&url, LISTING_LIMIT)
            .await
            .map_err(|e| format!("could not reach the corpus: {e}"))?;
        let release: Release = serde_json::from_slice(&body)
            .map_err(|e| format!("the corpus listing is not what was expected: {e}"))?;

        let mut shards: Vec<Asset> =
            release.assets.into_iter().filter(|a| a.name.ends_with(".tsd")).collect();
        if shards.is_empty() {
            return Err("the corpus release carries no shards".into());
        }
        // A name carries the hash of the bytes under it, so one already taken
        // in names a file already on the disk. Coming back for a corpus that
        // has grown costs the part that is new and not the rest of it again.
        let taken = store.taken_shards().unwrap_or_default();
        let published = shards.len();
        shards.retain(|a| !taken.contains(&a.name));
        let total = shards.len();
        let bytes_total: u64 = shards.iter().map(|a| a.size).sum();
        if total == 0 {
            tracing::info!(published, "the corpus is already here");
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
        for (done, asset) in shards.into_iter().enumerate() {
            self.set(fetching(done, bytes_done));
            // No more than the listing says the file is, and never more than
            // a shard may unpack to.
            let limit = asset.size.min(tsuburu_dialogue::shard::UNPACKED_LIMIT);
            let bytes = fetcher
                .get_at_most(&asset.browser_download_url, limit)
                .await
                .map_err(|e| format!("{}: {e}", asset.name))?;
            // The hash is in the name; a shard that does not match it is not
            // the shard that was published.
            let shard = Shard::decode_named(&asset.name, &bytes)
                .map_err(|e| format!("{}: {e}", asset.name))?;
            let merging = Arc::clone(&store);
            let summary = tokio::task::spawn_blocking(move || merging.import_shard(&shard))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("{}: {e}", asset.name))?;
            works += summary.added;
            // Noted after it is in, never before: a shard that failed to
            // merge has to be fetched again.
            if let Err(err) = store.note_shard(&asset.name) {
                tracing::debug!(%err, "could not note a shard as taken");
            }
            bytes_done += asset.size;
            self.set(fetching(done + 1, bytes_done));
        }
        tracing::info!(works, "the corpus is in");
        Ok(works)
    }
}
