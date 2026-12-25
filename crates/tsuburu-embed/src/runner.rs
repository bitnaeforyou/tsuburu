//! Fetching the model that turns a phrase into a vector, and running it.
//!
//! The index was built with Qwen3-Embedding-4B, so nothing else can be asked
//! about it: a different model lands in a different space and the numbers mean
//! nothing. Several gigabytes of weights are not something to ship inside a
//! four megabyte program — but asking a reader to install a model server, find
//! a file of weights and paste an address is not something to ask either.
//!
//! So nothing is fetched until the feature is switched on, and then tsuburu
//! fetches both halves itself: the weights from the people who trained them,
//! and a server to run them from the people who wrote it. Switching it off
//! stops the server; the files stay, so switching it on again is immediate.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

/// The llama.cpp build to run. Pinned: a release that is known to work is
/// worth more here than the newest one, and it is what the download resumes
/// against.
const LLAMA: &str = "b10924";
/// Plain CPU builds. The others want a driver stack that may not be there,
/// and on Apple silicon this one uses the GPU anyway.
const LLAMA_URL: &str = "https://github.com/ggml-org/llama.cpp/releases/download";

/// Qwen's own publication of the weights, Apache-2.0, no sign-in.
///
/// By commit rather than by `main`: a branch moves, and what is fetched has
/// to be the file whose digest is pinned below.
const MODEL_URL: &str = "https://huggingface.co/Qwen/Qwen3-Embedding-4B-GGUF/resolve/f4602530db1d980e16da9d7d3a70294cf5c190be/Qwen3-Embedding-4B-Q4_K_M.gguf";
const MODEL_FILE: &str = "Qwen3-Embedding-4B-Q4_K_M.gguf";
/// What the weights weigh, as Hugging Face publishes it for the LFS object
/// at that commit. Also the hard limit of the download: a body that runs past
/// it is cut and deleted, so a value smaller than the real file would fail
/// the model for good.
const MODEL_BYTES: u64 = 2_496_703_776;
/// The SHA-256 of the weights, as Hugging Face publishes it for the LFS
/// object at that commit.
const MODEL_SHA256: &str = "2b0cf8f17b4c723c27303015383c27ec4bf2d8314bb677d05e920dd70bb0f16b";

/// Written beside a file, or inside the unpacked server, once its digest has
/// been checked. Files fetched before digests were pinned have none and are
/// checked once.
const VERIFIED: &str = "verified";

/// How long to wait for the server to load the weights and answer.
const READY_TRIES: usize = 600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Progress {
    /// Nothing fetched, nothing running.
    Off,
    /// Getting one of the two halves.
    Fetching {
        what: String,
        done: u64,
        total: u64,
    },
    /// Both are here; the weights are being read.
    Starting,
    Ready,
    Failed {
        error: String,
    },
}

/// Where the system's own `tar` is.
///
/// Named in full rather than looked up: on Windows the search for a bare
/// command includes the directory the program is in, so an install directory
/// somebody else can write to is a way to be handed a different `tar` - and
/// this one is run on bytes that have just been downloaded.
fn system_tar() -> &'static str {
    if cfg!(windows) { r"C:\Windows\System32\tar.exe" } else { "/usr/bin/tar" }
}

impl Progress {
    pub fn is_busy(&self) -> bool {
        matches!(self, Progress::Fetching { .. } | Progress::Starting)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("no llama.cpp build is published for this computer")]
    Unsupported,
    #[error("could not fetch {0}: {1}")]
    Fetch(String, String),
    #[error("{0} is not the file that was published")]
    Digest(String),
    #[error("could not unpack {0}: {1}")]
    Unpack(String, String),
    #[error("could not start the model: {0}")]
    Start(String),
    #[error("the model did not answer in time")]
    Silent,
    #[error("there is no data directory to keep the model in")]
    NoDataDir,
}

/// Owns the files, the child process and what to tell the interface.
pub struct Runner {
    /// `None` when there is no data directory. The feature is then off for
    /// good: the model server is only ever run from this program's own data
    /// directory, never from a shared one.
    dir: Option<PathBuf>,
    progress: Mutex<Progress>,
    child: Mutex<Option<Child>>,
    serving: Mutex<Option<Serving>>,
    /// The failure stays here rather than becoming reqwest's default client,
    /// which would follow any redirect and wait for ever.
    client: reqwest::Result<reqwest::Client>,
    /// The bring-up that is running, so switching the model off stops it.
    /// Without this, saying no left two and a half gigabytes still coming
    /// down and a server starting on top of it a few minutes later.
    rising: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// `MEANING_SEARCH_OFFERED`, held here so other crates' tests can stand
    /// in either value without a rebuild.
    offered: AtomicBool,
}

impl Runner {
    pub fn new(dir: Option<PathBuf>) -> Arc<Self> {
        Self::with_client(
            dir,
            reqwest::Client::builder()
                .user_agent(concat!("tsuburu/", env!("CARGO_PKG_VERSION")))
                // A stalled connection with no deadline left the fetch
                // showing as still running for ever, and there is no way to
                // ask for it again while it says that.
                .connect_timeout(Duration::from_secs(20))
                .read_timeout(Duration::from_secs(120))
                .redirect(tsuburu_net::redirect_policy())
                .build(),
        )
    }

    fn with_client(dir: Option<PathBuf>, built: reqwest::Result<reqwest::Client>) -> Arc<Self> {
        Arc::new(Self {
            dir,
            progress: Mutex::new(Progress::Off),
            child: Mutex::new(None),
            serving: Mutex::new(None),
            client: built,
            rising: Mutex::new(None),
            offered: AtomicBool::new(crate::MEANING_SEARCH_OFFERED),
        })
    }

    /// The client every request goes through, or why there is none.
    fn client(&self, what: &str) -> Result<&reqwest::Client, RunError> {
        self.client.as_ref().map_err(|e| {
            RunError::Fetch(what.into(), format!("could not set up a connection: {e}"))
        })
    }

    /// Whether meaning search is offered, so whether a phrase may be sent to
    /// any embedder at all.
    pub fn meaning_search_offered(&self) -> bool {
        self.offered.load(Ordering::Relaxed)
    }

    /// Stands in `offered` for `MEANING_SEARCH_OFFERED` on this runner.
    #[cfg(any(test, feature = "fake"))]
    pub fn set_meaning_search_offered(&self, offered: bool) {
        self.offered.store(offered, Ordering::Relaxed);
    }

    /// A runner that reports the model up and answering on `port` with `key`,
    /// without fetching or starting anything.
    #[cfg(any(test, feature = "fake"))]
    pub fn serving_at(port: u16, key: &str) -> Arc<Self> {
        let runner = Self::new(None);
        runner.set(Progress::Ready);
        if let Ok(mut serving) = runner.serving.lock() {
            *serving = Some(Serving { port, key: key.to_string() });
        }
        runner
    }

    pub fn progress(&self) -> Progress {
        self.progress.lock().map(|p| p.clone()).unwrap_or(Progress::Off)
    }

    /// The endpoint to embed against, once there is one.
    pub fn url(&self) -> Option<String> {
        let port = self.serving.lock().ok()?.as_ref()?.port;
        matches!(self.progress(), Progress::Ready)
            .then(|| format!("http://127.0.0.1:{port}/v1/embeddings"))
    }

    /// The key to send with a request to `url`, if `url` is the model this
    /// program runs. Any other address is somebody else's server and is not
    /// handed the key.
    pub fn key_for(&self, url: &str) -> Option<String> {
        if self.url().as_deref() != Some(url) {
            return None;
        }
        self.serving.lock().ok()?.as_ref().map(|serving| serving.key.clone())
    }

    /// Whether the switch should be drawn at all: a build exists for this
    /// computer and there is somewhere of this program's own to keep it.
    pub fn available(&self) -> bool {
        supported() && self.dir.is_some()
    }

    /// Whether a reader has asked for this, which outlives the process: it was
    /// switched on, so it should be on again next time without being asked.
    pub fn wanted(&self) -> bool {
        self.dir.as_ref().is_some_and(|dir| dir.join("wanted").is_file())
    }

    /// Brings the model back up if it was left on and its files are here.
    /// Nothing is fetched: this is only for a switch that was already thrown,
    /// and only while meaning search is offered at all.
    pub fn resume(self: &Arc<Self>) {
        if crate::MEANING_SEARCH_OFFERED && self.wanted() && self.kept() {
            self.enable();
        }
    }

    /// Whether both halves are already on disk, so switching on costs nothing
    /// but the time to read the weights.
    pub fn kept(&self) -> bool {
        self.model_path().is_some_and(|p| p.is_file())
            && self.server_path().is_some_and(|p| p.is_file())
    }

    /// What is on disk, whether or not it is running.
    pub fn bytes_kept(&self) -> u64 {
        self.model_path().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len())
    }

    fn model_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join(MODEL_FILE))
    }

    /// Everything unpacked from one release, under one name.
    fn runtime_dir(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join(format!("llama-{LLAMA}")))
    }

    fn server_path(&self) -> Option<PathBuf> {
        find_server(&self.runtime_dir()?)
    }

    pub fn enable(self: &Arc<Self>) {
        if self.progress().is_busy() || self.progress() == Progress::Ready {
            return;
        }
        let Some(dir) = &self.dir else {
            self.set(Progress::Failed { error: RunError::NoDataDir.to_string() });
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join("wanted"), b"");
        let me = Arc::clone(self);
        let rising = tokio::spawn(async move {
            if let Err(error) = me.bring_up().await {
                tracing::warn!(%error, "the meaning model could not be brought up");
                me.set(Progress::Failed { error: error.to_string() });
            }
        });
        if let Ok(mut held) = self.rising.lock() {
            *held = Some(rising);
        }
    }

    pub fn disable(&self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join("wanted"));
        }
        if let Ok(mut held) = self.rising.lock()
            && let Some(rising) = held.take()
        {
            rising.abort();
        }
        if let Ok(mut held) = self.child.lock()
            && let Some(mut child) = held.take()
        {
            let _ = child.start_kill();
        }
        if let Ok(mut serving) = self.serving.lock() {
            *serving = None;
        }
        self.set(Progress::Off);
    }

    fn set(&self, next: Progress) {
        if let Ok(mut held) = self.progress.lock() {
            *held = next;
        }
    }

    async fn bring_up(self: &Arc<Self>) -> Result<(), RunError> {
        let dir = self.dir.clone().ok_or(RunError::NoDataDir)?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| RunError::Fetch(dir.display().to_string(), e.to_string()))?;

        let pinned = server_asset().ok_or(RunError::Unsupported)?;
        let server = match self.server_path() {
            Some(path) if path.is_file() && unpacked_from(&path, &dir, pinned.sha256) => path,
            _ => self.fetch_server(&dir, &pinned).await?,
        };
        let model = dir.join(MODEL_FILE);
        if model.is_file() && !self.still_as_published(&model).await? {
            tracing::warn!("the kept model is not the published file; fetching it again");
            let _ = std::fs::remove_file(&model);
        }
        if !model.is_file() {
            let weights = Pinned {
                name: MODEL_FILE.into(),
                url: MODEL_URL.into(),
                sha256: MODEL_SHA256,
                bytes: MODEL_BYTES,
            };
            self.fetch("model", &weights, &model).await?;
            mark_verified(&model, MODEL_SHA256);
        }

        self.set(Progress::Starting);
        self.start(&server, &model).await
    }

    /// Whether weights already on disk are the published file.
    ///
    /// Hashing two and a half gigabytes takes a while, so the answer is kept
    /// beside the file and only worked out again when the file changes.
    async fn still_as_published(&self, model: &Path) -> Result<bool, RunError> {
        if verified_before(model, MODEL_SHA256) {
            return Ok(true);
        }
        self.set(Progress::Starting);
        let path = model.to_path_buf();
        let digest = tokio::task::spawn_blocking(move || sha256_of(&path))
            .await
            .map_err(|e| RunError::Fetch("model".into(), e.to_string()))?
            .map_err(|e| RunError::Fetch("model".into(), e.to_string()))?;
        let same = digest == MODEL_SHA256;
        if same {
            mark_verified(model, MODEL_SHA256);
        }
        Ok(same)
    }

    /// The llama.cpp build for this computer, unpacked beside the weights.
    async fn fetch_server(
        self: &Arc<Self>,
        dir: &Path,
        pinned: &Pinned,
    ) -> Result<PathBuf, RunError> {
        let asset = pinned.name.clone();
        let archive = dir.join(&asset);
        self.fetch("server", pinned, &archive).await?;

        // Both tarballs and zips: every platform tsuburu runs on has a tar
        // that reads either, which is a great deal less than a decompressor
        // of our own for each.
        //
        // Into a directory of our own, because the archives do not agree on
        // whether they have one: the tarballs hold a llama-<tag>/ folder and
        // the Windows zip is flat, so unpacking where it stands would spray
        // thirty DLLs beside the weights.
        let into = dir.join(format!("llama-{LLAMA}"));
        // Whatever an earlier, unchecked unpack left is not mixed with this.
        let _ = std::fs::remove_dir_all(&into);
        std::fs::create_dir_all(&into)
            .map_err(|e| RunError::Unpack(asset.clone(), e.to_string()))?;
        let status = Command::new(system_tar())
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&into)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| RunError::Unpack(asset.clone(), e.to_string()))?;
        if !status.success() {
            return Err(RunError::Unpack(asset, format!("tar exited {status}")));
        }
        let _ = std::fs::remove_file(&archive);

        // Found rather than guessed at, for the same reason.
        let server = find_server(&into)
            .ok_or_else(|| RunError::Unpack(asset, "no llama-server inside".into()))?;
        make_runnable(&server);
        let _ = std::fs::write(into.join(VERIFIED), pinned.sha256);
        Ok(server)
    }

    /// Streams a file to disk, resuming whatever a previous attempt left, and
    /// puts it at `to` only if the whole of it hashes to the pinned digest.
    ///
    /// The check covers the resumed file as a whole, not only the part
    /// fetched this time. A mismatch deletes what arrived, so the next try
    /// starts clean rather than resuming onto the wrong bytes.
    ///
    /// A partial file already at the full size (left when the check before
    /// the rename was cut short) is checked rather than resumed, and so is
    /// one the server refuses to resume; either is kept on a match and
    /// otherwise fetched again from the start.
    async fn fetch(
        self: &Arc<Self>,
        what: &str,
        pinned: &Pinned,
        to: &Path,
    ) -> Result<(), RunError> {
        let part = to.with_extension("part");
        if part_len(&part) >= pinned.bytes && self.settle(what, pinned, &part, to).await? {
            return Ok(());
        }
        if self.download(what, pinned, &part).await? == Download::Refused {
            if self.settle(what, pinned, &part, to).await? {
                return Ok(());
            }
            if self.download(what, pinned, &part).await? == Download::Refused {
                return Err(RunError::Fetch(what.into(), "the server refused the range".into()));
            }
        }
        if self.settle(what, pinned, &part, to).await? {
            Ok(())
        } else {
            Err(RunError::Digest(pinned.name.clone()))
        }
    }

    /// Appends the rest of the file to `part`, or writes it afresh when the
    /// server sends the whole file.
    async fn download(
        self: &Arc<Self>,
        what: &str,
        pinned: &Pinned,
        part: &Path,
    ) -> Result<Download, RunError> {
        let have = part_len(part);
        let mut request = self.client(what)?.get(&pinned.url);
        if have > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let response =
            request.send().await.map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;
        if response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            return Ok(Download::Refused);
        }
        let resuming = response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if !response.status().is_success() {
            return Err(RunError::Fetch(what.into(), format!("answered {}", response.status())));
        }

        let total = pinned.bytes;
        let mut done = if resuming { have } else { 0 };
        self.set(Progress::Fetching { what: what.into(), done, total });

        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resuming)
            .truncate(!resuming)
            .open(part)
            .await
            .map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;

        let mut stream = response.bytes_stream();
        let mut since = 0u64;
        while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
            let chunk = chunk.map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;
            // The digest pins the length, so a body that runs past it is not
            // the file and is not written down past that point.
            if done + chunk.len() as u64 > total {
                drop(file);
                let _ = std::fs::remove_file(part);
                return Err(RunError::Digest(pinned.name.clone()));
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;
            done += chunk.len() as u64;
            since += chunk.len() as u64;
            // Telling the interface about every chunk of a 2 GB file is a lot
            // of locking for a bar that moves in pixels.
            if since > 4 << 20 {
                since = 0;
                self.set(Progress::Fetching { what: what.into(), done, total });
            }
        }
        file.flush().await.map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;
        Ok(Download::Whole)
    }

    /// Renames `part` to `to` when it hashes to the pinned digest and says
    /// so; deletes it otherwise.
    async fn settle(
        &self,
        what: &str,
        pinned: &Pinned,
        part: &Path,
        to: &Path,
    ) -> Result<bool, RunError> {
        let checking = part.to_path_buf();
        let digest = tokio::task::spawn_blocking(move || sha256_of(&checking))
            .await
            .map_err(|e| RunError::Fetch(what.into(), e.to_string()))?
            .map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;
        if digest != pinned.sha256 {
            let _ = std::fs::remove_file(part);
            return Ok(false);
        }
        std::fs::rename(part, to).map_err(|e| RunError::Fetch(what.into(), e.to_string()))?;
        Ok(true)
    }

    async fn start(self: &Arc<Self>, server: &Path, model: &Path) -> Result<(), RunError> {
        // Asked before the model server is started, so it is never left
        // running with no way to see that it answers.
        let client = self
            .client
            .as_ref()
            .map_err(|e| RunError::Start(format!("no connection: {e}")))?
            .clone();
        let port = free_port().ok_or_else(|| RunError::Start("no free port".into()))?;
        let key = fresh_key().map_err(|e| RunError::Start(e.to_string()))?;
        let mut command = Command::new(server);
        alone(&mut command);
        let child = command
            // In the environment rather than on the command line, where every
            // account on the machine can read it in the process list.
            .env(API_KEY_VARIABLE, &key)
            .arg("-m")
            .arg(model)
            .args(["--host", "127.0.0.1"])
            .args(["--port", &port.to_string()])
            // Embeddings only, and Qwen3 pools the last token rather than the
            // mean; the wrong pooling gives numbers that look fine and are not.
            .arg("--embeddings")
            .args(["--pooling", "last"])
            .args(["-c", "2048"])
            .args(["-ub", "2048"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| RunError::Start(e.to_string()))?;

        if let Ok(mut held) = self.child.lock()
            && let Some(mut old) = held.replace(child)
        {
            let _ = old.start_kill();
        }
        if let Ok(mut held) = self.serving.lock() {
            *held = Some(Serving { port, key });
        }

        // Reading four billion parameters off a disk takes a while, and how
        // long depends on the disk.
        let health = format!("http://127.0.0.1:{port}/health");
        for _ in 0..READY_TRIES {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if let Ok(mut held) = self.child.lock()
                && let Some(child) = held.as_mut()
                && matches!(child.try_wait(), Ok(Some(_)))
            {
                return Err(RunError::Start("the model server stopped".into()));
            }
            if client.get(&health).send().await.is_ok_and(|r| r.status().is_success()) {
                self.set(Progress::Ready);
                return Ok(());
            }
        }
        self.disable();
        Err(RunError::Silent)
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if let Ok(mut held) = self.child.lock()
            && let Some(mut child) = held.take()
        {
            let _ = child.start_kill();
        }
    }
}

/// The model server, wherever this platform's archive happened to put it.
///
/// The tarballs unpack into a folder named for the release and the Windows zip
/// unpacks flat, so the only thing worth relying on is the name of the file.
fn find_server(dir: &Path) -> Option<PathBuf> {
    let wanted = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
    let mut look = vec![dir.to_path_buf()];
    while let Some(at) = look.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                look.push(path);
            } else if path.file_name().is_some_and(|name| name == wanted) {
                return Some(path);
            }
        }
    }
    None
}

/// A file to fetch, the SHA-256 its bytes must come to and how many there are.
#[derive(Debug, Clone, PartialEq)]
struct Pinned {
    name: String,
    url: String,
    sha256: &'static str,
    bytes: u64,
}

/// Which published build belongs to a computer. Plain CPU builds throughout:
/// the others want a driver stack that may not be there, and on Apple silicon
/// this one uses the GPU anyway.
///
/// The digests and sizes are the ones GitHub reports for the assets of the
/// pinned release. A release asset can be replaced under the same tag, so the name
/// alone does not say what will arrive.
fn asset_for(os: &str, arch: &str) -> Option<Pinned> {
    let (platform, sha256, bytes) = match (os, arch) {
        ("macos", "aarch64") => (
            "macos-arm64.tar.gz",
            "8a73ca6eea9cd609dbe837b80bda422d12567db121474945b6153ef95e00deba",
            11_153_526,
        ),
        ("macos", "x86_64") => (
            "macos-x64.tar.gz",
            "228ec29867b5d05e36bba321c50b0391cf4523cde99e5c68676f7077c0ff3683",
            11_199_683,
        ),
        ("linux", "x86_64") => (
            "ubuntu-x64.tar.gz",
            "c65a5c1894f290290e92ffdc557c69796c563617568de10922a038f1d4454b87",
            16_815_332,
        ),
        ("linux", "aarch64") => (
            "ubuntu-arm64.tar.gz",
            "fae241805bea4303b5eb934d772e062e819899fe4a8e53d928cefefaceaee811",
            13_440_595,
        ),
        ("windows", "x86_64") => (
            "win-cpu-x64.zip",
            "a264c8480a16a1578d2e3abc8319d1741760dc22d29759594582bcdc01532c6e",
            18_429_013,
        ),
        ("windows", "aarch64") => (
            "win-cpu-arm64.zip",
            "b6405a3cc2c332948c9af3fd47242f188890bbb67e036d9d691684005dfcf6aa",
            11_995_334,
        ),
        _ => return None,
    };
    let name = format!("llama-{LLAMA}-bin-{platform}");
    Some(Pinned { url: format!("{LLAMA_URL}/{LLAMA}/{name}"), name, sha256, bytes })
}

#[derive(Debug, PartialEq)]
enum Download {
    Whole,
    /// The server answered 416 to the resume range.
    Refused,
}

fn part_len(part: &Path) -> u64 {
    std::fs::metadata(part).map(|m| m.len()).unwrap_or(0)
}

fn server_asset() -> Option<Pinned> {
    asset_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What the note beside a checked file says: the digest, and the size and
/// modification time it had, so a file changed since is checked again.
fn verified_note(path: &Path, sha256: &str) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{sha256} {} {}", meta.len(), modified.as_nanos()))
}

fn note_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{VERIFIED}"));
    path.with_file_name(name)
}

fn mark_verified(path: &Path, sha256: &str) {
    if let Some(note) = verified_note(path, sha256) {
        let _ = std::fs::write(note_path(path), note);
    }
}

fn verified_before(path: &Path, sha256: &str) -> bool {
    let Some(expected) = verified_note(path, sha256) else { return false };
    std::fs::read_to_string(note_path(path)).is_ok_and(|said| said == expected)
}

/// Whether the server at `server` was unpacked from the archive with this
/// digest. One unpacked before digests were pinned carries no note, and is
/// fetched again rather than run.
fn unpacked_from(server: &Path, dir: &Path, sha256: &str) -> bool {
    let runtime = dir.join(format!("llama-{LLAMA}"));
    server.starts_with(&runtime)
        && std::fs::read_to_string(runtime.join(VERIFIED)).is_ok_and(|said| said == sha256)
}

/// Whether a model server is published for this computer at all.
///
/// Nobody builds llama.cpp for a phone, so there is nothing to fetch and
/// nothing that would run if there were. Asked before the switch is drawn: a
/// switch that can only fail is worse than no switch, and this one failed
/// after the reader had decided they wanted it.
fn supported() -> bool {
    server_asset().is_some()
}

/// Where the running model server answers, and the key it asks for.
///
/// The server answers only requests that carry a key made for each run and
/// known only to this program, so being on loopback is not what keeps it
/// to this program. `/health` stays open, which is what the start-up wait
/// polls.
struct Serving {
    port: u16,
    key: String,
}

/// llama.cpp's server reads `--api-key` from this variable as well.
const API_KEY_VARIABLE: &str = "LLAMA_API_KEY";

fn fresh_key() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn free_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok().map(|a| a.port())
}

#[cfg(unix)]
fn make_runnable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn make_runnable(_path: &Path) {}

/// Hands the model server nothing of this program's but the model.
///
/// A child keeps every descriptor open at the moment it is started, and the
/// one that matters here is the port tsuburu answers on: switch the model on
/// from the settings screen and the server is already listening, so the
/// model server inherits that socket and holds it open. Kill tsuburu without
/// giving it time to tidy up - which is what a crash, or a `kill -9`, or a
/// phone reclaiming memory does - and the port stays taken by a process that
/// never wanted it, and the next start cannot bind.
///
/// Measured: with tsuburu on 8450 at descriptor 14, the model server came up
/// holding 8450 at descriptor 14 as well, and went on listening after
/// tsuburu was gone.
#[cfg(unix)]
fn alone(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // Runs in the child between fork and exec, so it may only call what is
    // safe there; `close` is.
    unsafe {
        command.as_std_mut().pre_exec(|| {
            let most = libc::sysconf(libc::_SC_OPEN_MAX);
            let most = if most > 0 { (most as i64).min(4096) as i32 } else { 1024 };
            // From the first one that is ours rather than the three every
            // program is given.
            for fd in 3..most {
                libc::close(fd);
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn alone(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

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

        let answer = Runner::new(None).client("test").unwrap().get(upstream.uri()).send().await;
        assert!(answer.is_err(), "followed: {answer:?}");
        assert!(inside.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn every_platform_the_release_builds_for_has_a_model_server() {
        // The four targets the release workflow produces, by name, so a
        // rename upstream is caught here rather than by a reader.
        assert_eq!(
            asset_for("macos", "aarch64").unwrap().name,
            format!("llama-{LLAMA}-bin-macos-arm64.tar.gz")
        );
        assert_eq!(
            asset_for("macos", "x86_64").unwrap().name,
            format!("llama-{LLAMA}-bin-macos-x64.tar.gz")
        );
        assert_eq!(
            asset_for("linux", "x86_64").unwrap().name,
            format!("llama-{LLAMA}-bin-ubuntu-x64.tar.gz")
        );
        assert_eq!(
            asset_for("windows", "x86_64").unwrap().name,
            format!("llama-{LLAMA}-bin-win-cpu-x64.zip")
        );
        assert!(server_asset().is_some(), "no build for this computer");
    }

    #[test]
    fn a_computer_nobody_publishes_for_is_said_so_rather_than_guessed_at() {
        assert!(asset_for("freebsd", "x86_64").is_none());
        assert!(asset_for("linux", "mips").is_none());
    }

    /// A phone is the case this is actually for: neither Android nor iOS has a
    /// build, and the switch has to know before it is drawn.
    #[test]
    fn a_phone_has_no_model_server() {
        assert!(asset_for("android", "aarch64").is_none());
        assert!(asset_for("ios", "aarch64").is_none());
        assert_eq!(supported(), server_asset().is_some());
    }

    #[test]
    fn nothing_is_running_before_it_is_switched_on() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        assert_eq!(runner.progress(), Progress::Off);
        assert!(runner.url().is_none());
        assert!(!runner.kept());
        assert_eq!(runner.bytes_kept(), 0);
    }

    /// With no data directory there is no place of this program's own to
    /// keep a model server in, and a shared one is a place somebody else
    /// may have put one.
    #[test]
    fn without_a_data_directory_the_model_is_not_offered() {
        let runner = Runner::new(None);
        assert!(!runner.available());
        assert!(!runner.wanted());
        assert!(!runner.kept());
        runner.resume();
        assert_eq!(runner.progress(), Progress::Off);

        runner.enable();
        assert!(matches!(runner.progress(), Progress::Failed { .. }));
        assert!(runner.url().is_none());
    }

    #[test]
    fn being_switched_on_outlives_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        assert!(!runner.wanted());

        std::fs::write(dir.path().join("wanted"), b"").unwrap();
        assert!(runner.wanted());
        // But not enough on its own: without the files there is nothing to
        // bring up, and resuming must not start a download nobody asked for.
        assert!(!runner.kept());
        runner.resume();
        assert_eq!(runner.progress(), Progress::Off);

        runner.disable();
        assert!(!runner.wanted());
    }

    /// While meaning search is hidden, a model a reader once switched on must
    /// not come back at launch, even with every file it needs on disk.
    #[tokio::test]
    async fn a_hidden_feature_does_not_resume_a_wanted_model() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(Runner::new(Some(dir.path().to_path_buf())));
        std::fs::write(dir.path().join("wanted"), b"").unwrap();
        std::fs::write(dir.path().join(MODEL_FILE), b"weights").unwrap();
        let runtime = dir.path().join(format!("llama-{LLAMA}"));
        std::fs::create_dir_all(&runtime).unwrap();
        let exe = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
        std::fs::write(runtime.join(exe), b"").unwrap();
        assert!(runner.wanted());
        assert!(runner.kept());

        runner.resume();

        assert_eq!(runner.progress(), Progress::Off);
        assert!(runner.url().is_none());
        assert!(runner.wanted(), "the marker is kept for when the feature returns");
        assert!(runner.kept(), "nothing downloaded is deleted");
    }

    /// The three archives do not agree on where they put it, and the reader
    /// on the platform whose archive is flat is the one who found out.
    #[test]
    fn the_server_is_found_whether_the_archive_had_a_folder_or_not() {
        let exe = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };

        // The Windows zip: everything at the top, no folder at all.
        let flat = tempfile::tempdir().unwrap();
        std::fs::write(flat.path().join("ggml-base.dll"), b"").unwrap();
        std::fs::write(flat.path().join(exe), b"").unwrap();
        assert_eq!(find_server(flat.path()), Some(flat.path().join(exe)));

        // The tarballs: one folder named for the release.
        let nested = tempfile::tempdir().unwrap();
        let inside = nested.path().join("llama-b10924");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("libggml.dylib"), b"").unwrap();
        std::fs::write(inside.join(exe), b"").unwrap();
        assert_eq!(find_server(nested.path()), Some(inside.join(exe)));
    }

    #[test]
    fn an_archive_without_one_is_not_mistaken_for_one_with() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("llama-cli"), b"").unwrap();
        std::fs::write(dir.path().join("llama-server-impl.dll"), b"").unwrap();
        assert_eq!(find_server(dir.path()), None);
    }

    /// The SHA-256 of `hello`.
    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    async fn serving(body: &'static [u8]) -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
        server
    }

    fn pinned_at(server: &wiremock::MockServer) -> Pinned {
        Pinned {
            name: "archive".into(),
            url: format!("{}/a", server.uri()),
            sha256: HELLO,
            bytes: 5,
        }
    }

    #[tokio::test]
    async fn a_download_that_is_not_the_pinned_file_is_deleted_rather_than_kept() {
        let server = serving(b"something else").await;
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let pinned = pinned_at(&server);
        let to = dir.path().join("archive.tar.gz");

        let got = runner.fetch("server", &pinned, &to).await;
        assert!(matches!(got, Err(RunError::Digest(_))), "{got:?}");
        assert!(!to.exists());
        assert!(!to.with_extension("part").exists(), "nothing is left to resume onto");
    }

    // reqwest's default client follows any redirect and never times out, so a
    // build failure must stop every request rather than fall back to it.
    #[tokio::test]
    async fn a_runner_whose_client_failed_to_build_sends_nothing() {
        let server = serving(b"hello").await;
        let dir = tempfile::tempdir().unwrap();
        let built = reqwest::Client::builder().user_agent("not\na header").build();
        assert!(built.is_err(), "the builder took a broken header");
        let runner = Runner::with_client(Some(dir.path().to_path_buf()), built);
        let to = dir.path().join("archive.tar.gz");

        let got = runner.fetch("server", &pinned_at(&server), &to).await;

        assert!(matches!(got, Err(RunError::Fetch(..))), "{got:?}");
        assert!(!to.exists());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_download_that_is_the_pinned_file_is_kept() {
        let server = serving(b"hello").await;
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let pinned = pinned_at(&server);
        let to = dir.path().join("archive.tar.gz");

        runner.fetch("server", &pinned, &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"hello");
    }

    /// Promises a large body, sends `sent`, then holds the connection open.
    async fn sending_then_stalling(sent: &'static [u8]) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).await;
            let head = "HTTP/1.1 200 OK\r\ncontent-length: 1000000\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(sent).await;
            let _ = socket.flush().await;
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        });
        format!("http://{address}/a")
    }

    /// Stops at the pinned size instead of reading on: the rest of this body
    /// never arrives, so only a download that stops early returns at all.
    #[tokio::test]
    async fn a_body_longer_than_the_pinned_file_is_cut_at_its_size() {
        let url = sending_then_stalling(b"hello and a great deal more").await;
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let pinned = Pinned { name: "archive".into(), url, sha256: HELLO, bytes: 5 };
        let to = dir.path().join("archive.tar.gz");

        let got = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            runner.fetch("server", &pinned, &to),
        )
        .await
        .expect("the download stopped at the pinned size");
        assert!(matches!(got, Err(RunError::Digest(_))), "{got:?}");
        assert!(!to.exists());
        assert!(!to.with_extension("part").exists());
    }

    #[tokio::test]
    async fn a_whole_partial_file_that_is_the_pinned_file_is_kept_without_fetching() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(416))
            .expect(0)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let pinned = pinned_at(&server);
        let to = dir.path().join("archive.tar.gz");
        std::fs::write(to.with_extension("part"), b"hello").unwrap();

        runner.fetch("server", &pinned, &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"hello");
    }

    /// Checked before any range is asked for: resuming past the pinned size
    /// could only be refused.
    #[tokio::test]
    async fn a_whole_partial_file_that_is_not_the_pinned_file_is_fetched_again_without_a_range() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::header_exists("range"))
            .respond_with(wiremock::ResponseTemplate::new(416))
            .with_priority(1)
            .expect(0)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(b"hello"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let pinned = pinned_at(&server);
        let to = dir.path().join("archive.tar.gz");
        std::fs::write(to.with_extension("part"), b"jello, and more").unwrap();

        runner.fetch("server", &pinned, &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn a_partial_file_the_server_will_not_resume_is_fetched_again() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::header_exists("range"))
            .respond_with(wiremock::ResponseTemplate::new(416))
            .with_priority(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(b"hello"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let pinned = pinned_at(&server);
        let to = dir.path().join("archive.tar.gz");
        std::fs::write(to.with_extension("part"), b"jel").unwrap();

        runner.fetch("server", &pinned, &to).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"hello");
    }

    #[test]
    fn every_published_build_has_a_digest() {
        for (os, arch) in [
            ("macos", "aarch64"),
            ("macos", "x86_64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("windows", "x86_64"),
            ("windows", "aarch64"),
        ] {
            let pinned = asset_for(os, arch).unwrap();
            assert_eq!(pinned.sha256.len(), 64, "{os} {arch}");
            assert!(pinned.url.ends_with(&pinned.name));
        }
        assert_eq!(MODEL_SHA256.len(), 64);
        assert!(!MODEL_URL.contains("/resolve/main/"), "the weights are fetched by commit");
    }

    /// A server unpacked before digests were pinned was never checked, so it
    /// is fetched again rather than run.
    #[test]
    fn a_kept_server_without_a_note_of_its_digest_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join(format!("llama-{LLAMA}"));
        std::fs::create_dir_all(&runtime).unwrap();
        let server = runtime.join("llama-server");
        std::fs::write(&server, b"").unwrap();
        assert!(!unpacked_from(&server, dir.path(), HELLO));

        std::fs::write(runtime.join(VERIFIED), HELLO).unwrap();
        assert!(unpacked_from(&server, dir.path(), HELLO));
        assert!(!unpacked_from(&server, dir.path(), MODEL_SHA256));
    }

    #[test]
    fn a_checked_file_is_checked_again_once_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("weights.gguf");
        std::fs::write(&file, b"hello").unwrap();
        assert_eq!(sha256_of(&file).unwrap(), HELLO);
        assert!(!verified_before(&file, HELLO));

        mark_verified(&file, HELLO);
        assert!(verified_before(&file, HELLO));
        assert!(!verified_before(&file, MODEL_SHA256));

        std::fs::write(&file, b"hello, again").unwrap();
        assert!(!verified_before(&file, HELLO));
    }

    /// The model server is told its key through the environment, where only
    /// the owner of the process can read it, and never on its command line.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_model_server_is_started_with_a_key_of_its_own() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let said = dir.path().join("said");
        let server = dir.path().join("llama-server");
        std::fs::write(
            &server,
            format!(
                "#!/bin/sh\nprintf '%s\\n%s\\n' \"${API_KEY_VARIABLE}\" \"$*\" > '{}'\n",
                said.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();

        let runner = Runner::new(Some(dir.path().to_path_buf()));
        let stopped = runner.start(&server, &dir.path().join("weights.gguf")).await;
        assert!(matches!(stopped, Err(RunError::Start(_))), "{stopped:?}");

        let said = std::fs::read_to_string(&said).unwrap();
        let (key, args) = said.split_once('\n').unwrap();
        let held = runner.serving.lock().unwrap().as_ref().map(|s| s.key.clone()).unwrap();
        assert_eq!(key, held);
        assert_eq!(key.len(), 64);
        assert!(!args.contains(key));
        assert!(args.contains("--host 127.0.0.1"), "{args}");
    }

    /// With no client there is no way to ask the model server whether it
    /// answers, so it is never started.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_runner_whose_client_failed_to_build_starts_no_model_server() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("started");
        let server = dir.path().join("llama-server");
        std::fs::write(&server, format!("#!/bin/sh\ntouch '{}'\n", started.display())).unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        let built = reqwest::Client::builder().user_agent("not\na header").build();
        assert!(built.is_err(), "the builder took a broken header");
        let runner = Runner::with_client(Some(dir.path().to_path_buf()), built);

        let refused = runner.start(&server, &dir.path().join("weights.gguf")).await;

        assert!(matches!(refused, Err(RunError::Start(_))), "{refused:?}");
        // Long enough for a started script to have run.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!started.exists(), "the model server was started");
        assert!(runner.serving.lock().unwrap().is_none());
    }

    #[test]
    fn the_key_goes_only_to_the_model_this_program_runs() {
        let runner = Runner::new(None);
        *runner.serving.lock().unwrap() = Some(Serving { port: 4321, key: "k".into() });
        runner.set(Progress::Ready);

        assert_eq!(runner.key_for("http://127.0.0.1:4321/v1/embeddings").as_deref(), Some("k"));
        assert_eq!(runner.key_for("http://127.0.0.1:8080/v1/embeddings"), None);
        assert_eq!(runner.key_for("https://example.com/v1/embeddings"), None);

        runner.disable();
        assert_eq!(runner.key_for("http://127.0.0.1:4321/v1/embeddings"), None);
    }

    #[test]
    fn each_run_has_a_different_key() {
        assert_ne!(fresh_key().unwrap(), fresh_key().unwrap());
    }

    #[test]
    fn a_free_port_is_free() {
        let port = free_port().unwrap();
        assert!(port > 0);
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
}
