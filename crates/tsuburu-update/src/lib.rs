//! Noticing that a newer tsuburu exists, and becoming it.
//!
//! The program is one file that somebody downloaded, so the only way it ever
//! gets fixed is if it says so and then does it. It asks where it came from -
//! not where this source was written, which is a different place and none of
//! a reader's business - because the release that built it is the release that
//! will have the next one.
//!
//! Nothing is checked, downloaded or replaced unless the reader says so; the
//! only thing that happens on its own is the asking, and that can be turned
//! off.

#[cfg(target_os = "android")]
mod android;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

/// Where the binary that is running was published. Baked in by the workflow
/// that built it; a build from a checkout has none and never offers updates.
const RELEASES: Option<&str> = option_env!("TSUBURU_RELEASES");

pub const HERE: &str = env!("CARGO_PKG_VERSION");

/// Where the newest release is listed, if this copy was published at all.
fn listing_url() -> Option<String> {
    RELEASES.map(|repo| format!("https://api.github.com/repos/{repo}/releases/latest"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Progress {
    /// Nothing asked yet.
    Idle,
    Checking,
    /// Asked, and nothing newer than this has been published.
    Current,
    /// Asked, and no answer came back. Not the same as [`Progress::Current`]:
    /// the screen once said "this is the newest one" for a phone that had no
    /// network yet, which nobody had checked.
    #[serde(rename = "check_failed")]
    CheckFailed {
        reason: CheckFailure,
    },
    /// There is a newer one, and this is what it is called.
    Found {
        version: String,
        notes: String,
    },
    Fetching {
        done: u64,
        total: u64,
    },
    /// Replaced. The reader has to start it again.
    Ready {
        version: String,
    },
    /// Only a phone: the reader has not allowed this app to install
    /// applications, which is a permission no dialogue may ask for. Not a
    /// failure - nothing has gone wrong and nothing has been fetched yet -
    /// so the screen says what the one remaining step is instead.
    Blocked {
        version: String,
        notes: String,
    },
    Failed {
        error: String,
    },
}

/// Why a check got no answer, as far as the screen needs to tell them apart.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheckFailure {
    /// The releases could not be reached at all: no network, or too slow.
    Network,
    /// They answered, with an error status (a rate limit, or no release).
    Refused,
    /// They answered with something that is not a release listing.
    Unreadable,
}

impl CheckFailure {
    fn of(error: &UpdateError) -> Self {
        match error {
            UpdateError::Unreachable(_) => Self::Network,
            UpdateError::Refused(_) => Self::Refused,
            UpdateError::Unreadable(_) | UpdateError::TooLarge(_) => Self::Unreadable,
            // Reading the listing never gives these; only fetching or putting
            // a release in place does. Named, so a new error has to be placed.
            UpdateError::Unpublished
            | UpdateError::NoAsset(_)
            | UpdateError::Unpack(_)
            | UpdateError::Replace(_)
            | UpdateError::Install(_)
            | UpdateError::NotAsPublished(_)
            | UpdateError::NotSigned
            | UpdateError::NotFromGitHub(_)
            | UpdateError::NotThisVersion(_)
            | UpdateError::NotNewer(_) => Self::Unreadable,
        }
    }
}

/// How long the check at start waits before its one more try. A phone opened
/// cold often has no network for the first few seconds.
const RETRY_AT_START: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("this copy was not published, so there is nothing to update from")]
    Unpublished,
    #[error("no build of {0} for this computer")]
    NoAsset(String),
    #[error("could not reach the releases: {0}")]
    Unreachable(String),
    #[error("the releases refused: {0}")]
    Refused(String),
    #[error("the release listing could not be read: {0}")]
    Unreadable(String),
    #[error("could not unpack it: {0}")]
    Unpack(String),
    #[error("could not put it in place: {0}")]
    Replace(String),
    #[error("could not open the installer: {0}")]
    Install(String),
    #[error("{0} is not what the release says it is")]
    NotAsPublished(String),
    #[error("this release was not signed by whoever publishes tsuburu")]
    NotSigned,
    #[error("the release points at {0}, which is not where it is published")]
    NotFromGitHub(String),
    #[error("the signed list of files is not the one for version {0}")]
    NotThisVersion(String),
    #[error("version {0} is not newer than this copy")]
    NotNewer(String),
    #[error("{0} is larger than any release file should be")]
    TooLarge(String),
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The file every release carries, naming what each of the others should
/// come to.
const SUMS: &str = "SHA256SUMS";

/// The signature over that file.
const SIGNATURE: &str = "SHA256SUMS.sig";

/// The most the list of digests or its signature may be.
const SMALL_FILE_LIMIT: u64 = 1024 * 1024;

/// The most the release listing from GitHub's API may be.
const LISTING_LIMIT: u64 = 8 * 1024 * 1024;

/// The most a release archive or package may be. The phone package, the
/// largest, is under a hundred megabytes.
const PACKAGE_LIMIT: u64 = 512 * 1024 * 1024;

/// How slowly a release file may arrive before it is given up.
///
/// The read timeout only bounds the gap between bytes, so a byte a minute
/// would keep the update fetching for ever. A fixed deadline would also cut
/// an honest slow link, and the next try would start again from zero. So the
/// rule is a minimum rate, which a trickle cannot keep up and a slow link
/// can, plus a ceiling for a transfer that only just keeps it up.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// The span over which the rate is judged.
    window: Duration,
    /// What has to arrive within every window.
    at_least: u64,
    /// How long one file, from request to last byte, may take in all.
    ceiling: Duration,
}

/// About 4 KiB a second judged over two minutes, so a stalled transfer is
/// cut within two minutes. The ceiling lets the largest package (under a
/// hundred megabytes) finish at about 7 KiB a second on average. A link
/// between the two keeps the rate in every window, runs the whole four hours,
/// is cut at the ceiling, and its partial file is discarded: nothing resumes
/// it, so the next try starts again from zero.
const PACE: Pace = Pace {
    window: Duration::from_secs(2 * 60),
    at_least: 512 * 1024,
    ceiling: Duration::from_secs(4 * 60 * 60),
};

/// Hands out a response's chunks, giving up once a window of [`Pace`]
/// passes with too little.
struct Meter {
    pace: Pace,
    window_ends: tokio::time::Instant,
    in_window: u64,
}

impl Meter {
    fn start(pace: Pace) -> Self {
        Self { pace, window_ends: tokio::time::Instant::now() + pace.window, in_window: 0 }
    }

    async fn next<B: AsRef<[u8]>>(
        &mut self,
        stream: &mut (impl futures_util::Stream<Item = reqwest::Result<B>> + Unpin),
        what: &str,
    ) -> Result<Option<B>, UpdateError> {
        let next = tokio::time::timeout_at(self.window_ends, futures_util::StreamExt::next(stream))
            .await
            .map_err(|_| UpdateError::Unreachable(format!("{what} arrived too slowly")))?;
        let Some(chunk) = next else { return Ok(None) };
        let chunk = chunk.map_err(|e| UpdateError::Unreachable(e.to_string()))?;
        self.in_window += chunk.as_ref().len() as u64;
        if self.in_window >= self.pace.at_least {
            self.in_window = 0;
            self.window_ends = tokio::time::Instant::now() + self.pace.window;
        }
        Ok(Some(chunk))
    }
}

/// The key that says a release is ours.
///
/// Public, so it belongs in the source: this is the half that checks, and
/// the half that signs has never been on GitHub and never will be. It lives
/// on one machine beside the key that signs the Android package, which is
/// what makes this worth more than the digests alone - whoever takes the
/// account that publishes cannot sign with it.
///
/// Changing this abandons everyone running an older copy: their update will
/// refuse a release they cannot verify, which is the right answer and also a
/// dead end. Losing the other half means the same thing.
const PUBLISHER: [u8; 32] = [
    0x7e, 0xf5, 0x29, 0xbf, 0x94, 0x5a, 0xe8, 0x73, 0x23, 0x1c, 0x5d, 0xe6, 0x2a, 0xdc, 0x58, 0xc3,
    0xed, 0xc3, 0x8d, 0x2c, 0xd9, 0xe8, 0xf3, 0xc2, 0x46, 0xdd, 0xea, 0x86, 0x7a, 0x0d, 0x12, 0x54,
];

/// Hosts a release may be fetched from.
///
/// Each file's address comes out of the release listing rather than being
/// built here, so it is a value from the network saying where the next
/// version of this program should be downloaded from.
const PUBLISHERS: &[&str] =
    &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

fn is_published_at(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .map(|host| host.split(':').next().unwrap_or(host))
        .unwrap_or_default();
    PUBLISHERS.contains(&host)
}

/// The digest for one file. `sha256sum` writes two spaces between the digest
/// and the name, and the name may contain one.
fn published_digest(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (digest, said) = line.split_once("  ")?;
        (said.trim() == name).then(|| digest.trim().to_ascii_lowercase())
    })
}

/// Whether the publisher signed this listing.
///
/// `verify_strict` rather than `verify`: it refuses the small-order keys and
/// signatures that make a plain check accept one thing as two.
#[cfg(test)]
fn signed_by_publisher(listing: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
    signed_by(&PUBLISHER, listing, signature)
}

fn signed_by(key: &[u8; 32], listing: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
    use ed25519_dalek::{Signature, VerifyingKey};

    let key = VerifyingKey::from_bytes(key).map_err(|_| UpdateError::NotSigned)?;
    let signature: [u8; 64] = signature.try_into().map_err(|_| UpdateError::NotSigned)?;
    key.verify_strict(listing, &Signature::from_bytes(&signature))
        .map_err(|_| UpdateError::NotSigned)
}

/// Hashed as it is read, so a package near [`PACKAGE_LIMIT`] is never held
/// in memory whole.
fn digest_of(path: &Path) -> Result<String, UpdateError> {
    use sha2::{Digest, Sha256};

    let failed = |e: std::io::Error| UpdateError::Replace(e.to_string());
    let mut file = std::fs::File::open(path).map_err(failed)?;
    // sha2 0.11 no longer implements `io::Write`; `io::copy` brings its own
    // buffer and retries an interrupted read.
    struct Hashing(Sha256);
    impl std::io::Write for Hashing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut hashing = Hashing(Sha256::new());
    std::io::copy(&mut file, &mut hashing).map_err(failed)?;
    Ok(hashing.0.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether `there` is a later version than `here`.
///
/// Only the three numbers are compared. A tag that is not three numbers is
/// not something to act on, so it is not newer.
pub fn newer(here: &str, there: &str) -> bool {
    match (numbers(here), numbers(there)) {
        (Some(a), Some(b)) => b > a,
        _ => false,
    }
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let mut out = [0u32; 3];
    for slot in &mut out {
        *slot = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// The name of the phone package a release of `version` publishes.
///
/// Unlike the desktop archives, its name carries the version.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn package_name(version: &str) -> String {
    format!("tsuburu-{version}.apk")
}

/// Which of the system apps that open a package is the installer.
///
/// A vendor can ship more than one system handler for the package type (a
/// file manager or store beside the installer), and the order they come back
/// in is the resolver's, which nothing promises. The installer's package name
/// ends the same way on AOSP, Google, Samsung and Xiaomi builds, so it is
/// picked by that; failing it, the first system handler.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn system_installer_among(packages: &[String]) -> Option<&str> {
    packages
        .iter()
        .find(|name| name.ends_with("packageinstaller"))
        .or_else(|| packages.first())
        .map(String::as_str)
}

/// The version a release's file names carry, if `name` is one that does:
/// the phone packages, `tsuburu-<version>.apk` and
/// `tsuburu-<version>-unsigned.ipa`.
fn version_in_name(name: &str) -> Option<[u32; 3]> {
    let rest = name.strip_prefix("tsuburu-")?;
    let version = rest.strip_suffix(".apk").or_else(|| rest.strip_suffix("-unsigned.ipa"))?;
    numbers(version)
}

/// Which version a signed list belongs to, and that it is the one offered.
///
/// The signature covers the list rather than the release it was uploaded to,
/// so the list itself has to say which version it is for. The phone packages
/// it names carry the version in their names and every release script lists
/// them. Exactly one version must appear, it must be the tag's, and it must
/// be newer than `here`.
fn belongs_to(listing: &str, tag: &str, here: &str) -> Result<String, UpdateError> {
    let refused = || UpdateError::NotThisVersion(tag.trim_start_matches('v').to_string());
    let mut named = listing
        .lines()
        .filter_map(|line| line.split_once("  "))
        .filter_map(|(_, name)| version_in_name(name.trim()));
    let signed = named.next().ok_or_else(refused)?;
    if named.any(|other| other != signed) || numbers(tag) != Some(signed) {
        return Err(refused());
    }
    let version = format!("{}.{}.{}", signed[0], signed[1], signed[2]);
    if !newer(here, &version) {
        return Err(UpdateError::NotNewer(version));
    }
    Ok(version)
}

/// Where a release's signed list and its signature are, checked before
/// either is fetched: both and `asset` must be published where releases are.
fn signed_list_of<'release>(
    release: &'release Release,
    asset: &Asset,
) -> Result<(&'release str, &'release str), UpdateError> {
    let sums = release
        .assets
        .iter()
        .find(|a| a.name == SUMS)
        .ok_or_else(|| UpdateError::NotAsPublished(SUMS.to_string()))?;
    for url in [&sums.browser_download_url, &asset.browser_download_url] {
        if !is_published_at(url) {
            return Err(UpdateError::NotFromGitHub(url.clone()));
        }
    }

    let signature =
        release.assets.iter().find(|a| a.name == SIGNATURE).ok_or(UpdateError::NotSigned)?;
    if !is_published_at(&signature.browser_download_url) {
        return Err(UpdateError::NotFromGitHub(signature.browser_download_url.clone()));
    }
    Ok((&sums.browser_download_url, &signature.browser_download_url))
}

/// The digest `asset` must come to, once the list it is read from has been
/// shown to be signed by `key` and to belong to `tag`.
fn digest_to_fetch(
    key: &[u8; 32],
    listing: &[u8],
    signature: &[u8],
    tag: &str,
    here: &str,
    asset: &str,
) -> Result<String, UpdateError> {
    signed_by(key, listing, signature)?;
    let listing = std::str::from_utf8(listing).map_err(|_| UpdateError::NotSigned)?;
    belongs_to(listing, tag, here)?;
    published_digest(listing, asset).ok_or_else(|| UpdateError::NotAsPublished(asset.to_string()))
}

/// The published file for this computer, by the name the workflow gives it.
pub fn asset_for(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("macos", "aarch64") => "tsuburu-aarch64-apple-darwin.zip",
        ("macos", "x86_64") => "tsuburu-x86_64-apple-darwin.zip",
        ("linux", "x86_64") => "tsuburu-x86_64-unknown-linux-gnu.tar.gz",
        ("windows", "x86_64") => "tsuburu-x86_64-pc-windows-msvc.zip",
        _ => return None,
    })
}

/// What applying an update came to.
///
/// A phone can end up neither finished nor broken: the package installer is
/// behind a permission, and until the reader grants it there is nothing to
/// hand the package to.
enum Applied {
    Done(String),
    /// Nowhere but a phone has a permission like this to be without. It
    /// carries what the offer said, so granting the permission puts the
    /// offer back rather than sending the reader to look for it again.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    NotAllowed {
        version: String,
        notes: String,
    },
}

pub struct Updater {
    progress: Mutex<Progress>,
    client: reqwest::Client,
    pace: Pace,
}

impl Updater {
    pub fn new() -> Arc<Self> {
        Self::with_pace(PACE)
    }

    fn with_pace(pace: Pace) -> Arc<Self> {
        Arc::new(Self {
            progress: Mutex::new(Progress::Idle),
            pace,
            client: reqwest::Client::builder()
                .user_agent(concat!("tsuburu/", env!("CARGO_PKG_VERSION")))
                // A stalled transfer with no deadline left the update showing
                // as fetching for ever, and it cannot be asked for again
                // while it says that.
                .connect_timeout(Duration::from_secs(20))
                .read_timeout(Duration::from_secs(120))
                .redirect(tsuburu_net::redirect_policy())
                .build()
                .unwrap_or_default(),
        })
    }

    /// Whether this copy knows where it was published from at all.
    pub fn publishable(&self) -> bool {
        RELEASES.is_some()
    }

    /// Puts the offer back once the permission that stopped it is given.
    ///
    /// The reader grants it in the system settings, outside this app and
    /// without telling it, so looking again whenever the screen refreshes is
    /// the only way the panel ever stops saying it is stuck.
    pub fn reconsider(&self) {
        #[cfg(target_os = "android")]
        if let Progress::Blocked { version, notes } = self.progress()
            && android::allowed().unwrap_or(false)
        {
            self.set(Progress::Found { version, notes });
        }
    }

    pub fn progress(&self) -> Progress {
        self.progress.lock().map(|p| p.clone()).unwrap_or(Progress::Idle)
    }

    fn set(&self, next: Progress) {
        if let Ok(mut held) = self.progress.lock() {
            *held = next;
        }
    }

    /// Asks once whether there is a newer one.
    pub fn check(self: &Arc<Self>) {
        if let Some(listing) = listing_url() {
            self.check_listing(listing, None);
        }
    }

    /// The check a program makes as it starts, which may run before the
    /// network is up, so it tries once more a little later if it got no
    /// answer. Only once: the screen's "Check now" is there after that.
    pub fn check_at_start(self: &Arc<Self>) {
        if let Some(listing) = listing_url() {
            self.check_listing(listing, Some(RETRY_AT_START));
        }
    }

    /// Moves to `Checking` if `may_start` allows what is there now. The test
    /// and the change are one hold of the lock, so two callers landing
    /// together cannot both start a check.
    fn begin_check(&self, may_start: impl Fn(&Progress) -> bool) -> bool {
        let Ok(mut held) = self.progress.lock() else { return false };
        if !may_start(&held) {
            return false;
        }
        *held = Progress::Checking;
        true
    }

    fn check_listing(self: &Arc<Self>, listing: String, retry: Option<Duration>) {
        // Before the task starts, so the answer to the request that asked
        // already says it is being looked at.
        if !self.begin_check(|p| !matches!(p, Progress::Checking | Progress::Fetching { .. })) {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.ask(&listing).await;
            let Some(delay) = retry else { return };
            if !matches!(me.progress(), Progress::CheckFailed { .. }) {
                return;
            }
            tokio::time::sleep(delay).await;
            // A "Check now" pressed meanwhile that got an answer, or is still
            // waiting for one, makes this try unneeded. One that failed too
            // leaves the state failed, so this still asks its one more time.
            if me.begin_check(|p| matches!(p, Progress::CheckFailed { .. })) {
                me.ask(&listing).await;
            }
        });
    }

    async fn ask(&self, listing: &str) {
        let next = match self.latest_at(listing).await {
            Ok(Some(release)) => Progress::Found {
                version: release.tag_name.trim_start_matches('v').to_string(),
                notes: first_lines(&release.body),
            },
            Ok(None) => Progress::Current,
            Err(error) => {
                tracing::info!(%error, "could not look for an update");
                Progress::CheckFailed { reason: CheckFailure::of(&error) }
            }
        };
        self.set(next);
    }

    async fn latest(&self) -> Result<Option<Release>, UpdateError> {
        let url = listing_url().ok_or(UpdateError::Unpublished)?;
        self.latest_at(&url).await
    }

    async fn latest_at(&self, url: &str) -> Result<Option<Release>, UpdateError> {
        let listing = self
            .within("the release listing", async {
                let response = self
                    .client
                    .get(url)
                    .header("Accept", "application/vnd.github+json")
                    .send()
                    .await
                    .map_err(|e| UpdateError::Unreachable(e.to_string()))?
                    .error_for_status()
                    .map_err(|e| UpdateError::Refused(e.to_string()))?;
                read_at_most(
                    response,
                    LISTING_LIMIT,
                    Meter::start(self.pace),
                    "the release listing",
                )
                .await
            })
            .await?;
        let release: Release =
            serde_json::from_slice(&listing).map_err(|e| UpdateError::Unreadable(e.to_string()))?;

        Ok(newer(HERE, &release.tag_name).then_some(release))
    }

    /// Fetches the newer one and puts it where this one is.
    ///
    /// The running program is not overwritten in place: it is moved aside
    /// first, which every platform allows and which leaves something to go
    /// back to if the write fails halfway.
    pub fn apply(self: &Arc<Self>) {
        if matches!(self.progress(), Progress::Fetching { .. } | Progress::Ready { .. }) {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            match me.become_newer().await {
                Ok(Applied::Done(version)) => me.set(Progress::Ready { version }),
                Ok(Applied::NotAllowed { version, notes }) => {
                    me.set(Progress::Blocked { version, notes })
                }
                Err(error) => {
                    tracing::warn!(%error, "the update could not be applied");
                    me.set(Progress::Failed { error: error.to_string() })
                }
            }
        });
    }

    /// Opens the settings screen that allows this app to install
    /// applications, which is the only place that permission can be given.
    ///
    /// Does nothing anywhere but a phone, where nothing else is gated on it.
    pub fn allow(&self) {
        #[cfg(target_os = "android")]
        if let Err(error) = android::ask_to_allow() {
            tracing::warn!(%error, "could not open the screen that allows installing");
            self.set(Progress::Failed { error });
        }
    }

    /// Whatever this platform means by becoming the newer version.
    ///
    /// A computer writes the new program over the old one and is restarted; a
    /// phone cannot, and hands the package to the system installer instead.
    async fn become_newer(self: &Arc<Self>) -> Result<Applied, UpdateError> {
        #[cfg(target_os = "android")]
        return self.hand_to_installer().await;
        #[cfg(not(target_os = "android"))]
        return self.replace_self().await;
    }

    /// Fetches the phone package and opens the installer on it.
    ///
    /// It goes in `update` under the cache directory because that is one of
    /// the two places the `FileProvider` in the Android project may share
    /// from, and because a package that has been installed is rubbish.
    #[cfg(target_os = "android")]
    async fn hand_to_installer(self: &Arc<Self>) -> Result<Applied, UpdateError> {
        let release = self.latest().await?.ok_or(UpdateError::Unpublished)?;
        let version = release.tag_name.trim_start_matches('v').to_string();
        let blocked =
            || Applied::NotAllowed { version: version.clone(), notes: first_lines(&release.body) };

        // Before the download rather than after it: the permission is not
        // something eighty megabytes can change, and a reader who sits
        // through the fetch only to be sent to a settings screen waited for
        // nothing.
        if !android::allowed().map_err(UpdateError::Install)? {
            return Ok(blocked());
        }

        let package = package_name(&version);
        let asset = release
            .assets
            .iter()
            .find(|a| a.name == package)
            .ok_or_else(|| UpdateError::NoAsset(release.tag_name.clone()))?
            .clone();

        let work = cache_dir()?.join("update");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| UpdateError::Replace(e.to_string()))?;
        let apk = work.join(&asset.name);
        self.fetch_as_published(&release, &asset, &apk).await?;

        // Asked again rather than assumed: the reader may have taken it
        // away while the package was coming down.
        if !android::install(&apk).map_err(UpdateError::Install)? {
            return Ok(blocked());
        }
        Ok(Applied::Done(version))
    }

    #[cfg_attr(target_os = "android", allow(dead_code))]
    async fn replace_self(self: &Arc<Self>) -> Result<Applied, UpdateError> {
        let release = self.latest().await?.ok_or(UpdateError::Unpublished)?;
        let want = asset_for(std::env::consts::OS, std::env::consts::ARCH)
            .ok_or_else(|| UpdateError::NoAsset(release.tag_name.clone()))?;
        let asset = release
            .assets
            .iter()
            .find(|a| a.name == want)
            .ok_or_else(|| UpdateError::NoAsset(want.to_string()))?
            .clone();

        let here = std::env::current_exe().map_err(|e| UpdateError::Replace(e.to_string()))?;
        let work = here
            .parent()
            .ok_or_else(|| UpdateError::Replace("nowhere to write".into()))?
            .join(".tsuburu-update");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| UpdateError::Replace(e.to_string()))?;

        let archive = work.join(&asset.name);
        self.fetch_as_published(&release, &asset, &archive).await?;

        let status = tokio::process::Command::new(system_tar())
            .arg("-xf")
            .arg(&archive)
            .current_dir(&work)
            .status()
            .await
            .map_err(|e| UpdateError::Unpack(e.to_string()))?;
        if !status.success() {
            return Err(UpdateError::Unpack(format!("tar exited {status}")));
        }

        let fresh =
            find_binary(&work).ok_or_else(|| UpdateError::Unpack("no tsuburu inside".into()))?;
        swap(&here, &fresh)?;
        let _ = std::fs::remove_dir_all(&work);
        Ok(Applied::Done(release.tag_name.trim_start_matches('v').to_string()))
    }

    /// Fetches one of a release's files, having checked it is the file the
    /// release says it is.
    ///
    /// The list of digests must carry the publisher's signature and belong
    /// to the version being installed (see [`belongs_to`]), so a tampered
    /// transfer, a redirect onto another host, a truncated download and an
    /// older release's files under a newer tag all refuse rather than become
    /// the running program.
    async fn fetch_as_published(
        self: &Arc<Self>,
        release: &Release,
        asset: &Asset,
        to: &Path,
    ) -> Result<(), UpdateError> {
        let (sums, signature) = signed_list_of(release, asset)?;
        let listing = self.body(sums).await?;
        let signed = self.body(signature).await?;
        let want =
            digest_to_fetch(&PUBLISHER, &listing, &signed, &release.tag_name, HERE, &asset.name)?;

        self.fetch_at_most(&asset.browser_download_url, to, PACKAGE_LIMIT).await?;
        if digest_of(to)? != want {
            let _ = std::fs::remove_file(to);
            return Err(UpdateError::NotAsPublished(asset.name.clone()));
        }
        Ok(())
    }

    /// One of the two small files that say what a release is.
    async fn body(self: &Arc<Self>, url: &str) -> Result<Vec<u8>, UpdateError> {
        self.within(url, async {
            let response = self
                .client
                .get(url)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| UpdateError::Unreachable(e.to_string()))?;
            read_at_most(response, SMALL_FILE_LIMIT, Meter::start(self.pace), url).await
        })
        .await
    }

    /// Gives up on `work` once it passes the ceiling for one file.
    async fn within<T>(
        &self,
        what: &str,
        work: impl Future<Output = Result<T, UpdateError>>,
    ) -> Result<T, UpdateError> {
        tokio::time::timeout(self.pace.ceiling, work)
            .await
            .map_err(|_| UpdateError::Unreachable(format!("{what} took too long")))?
    }

    /// Streams a file to `to`, refusing and removing it once it passes
    /// `limit` bytes, falls below the minimum rate or passes the ceiling.
    async fn fetch_at_most(
        self: &Arc<Self>,
        url: &str,
        to: &Path,
        limit: u64,
    ) -> Result<(), UpdateError> {
        let fetched = self.within(url, self.stream_at_most(url, to, limit)).await;
        if fetched.is_err() {
            let _ = std::fs::remove_file(to);
        }
        fetched
    }

    async fn stream_at_most(
        self: &Arc<Self>,
        url: &str,
        to: &Path,
        limit: u64,
    ) -> Result<(), UpdateError> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| UpdateError::Unreachable(e.to_string()))?
            .error_for_status()
            .map_err(|e| UpdateError::Unreachable(e.to_string()))?;

        let total = response.content_length().unwrap_or(0);
        if total > limit {
            return Err(UpdateError::TooLarge(url.to_string()));
        }
        let mut done = 0u64;
        self.set(Progress::Fetching { done, total });

        let mut file =
            tokio::fs::File::create(to).await.map_err(|e| UpdateError::Replace(e.to_string()))?;
        let mut stream = response.bytes_stream();
        let mut meter = Meter::start(self.pace);
        while let Some(chunk) = meter.next(&mut stream, url).await? {
            done += chunk.len() as u64;
            if done > limit {
                return Err(UpdateError::TooLarge(url.to_string()));
            }
            file.write_all(&chunk).await.map_err(|e| UpdateError::Replace(e.to_string()))?;
            self.set(Progress::Fetching { done, total: total.max(done) });
        }
        file.flush().await.map_err(|e| UpdateError::Replace(e.to_string()))?;
        Ok(())
    }
}

/// A response body, refused once it passes `limit` bytes.
async fn read_at_most(
    response: reqwest::Response,
    limit: u64,
    mut meter: Meter,
    what: &str,
) -> Result<Vec<u8>, UpdateError> {
    let too_large = || UpdateError::TooLarge(what.to_string());
    if response.content_length().is_some_and(|said| said > limit) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = meter.next(&mut stream, what).await? {
        if (body.len() + chunk.len()) as u64 > limit {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Where the phone lets this app keep things it may throw away.
///
/// Passed in rather than worked out: an Android app has no home directory to
/// derive one from, and only the framework knows the path.
#[cfg(target_os = "android")]
fn cache_dir() -> Result<PathBuf, UpdateError> {
    tsuburu_host::cache_dir()
        .ok_or_else(|| UpdateError::Replace("nowhere to keep the package".into()))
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

/// The one file in the unpacked archive that is the program.
fn find_binary(dir: &Path) -> Option<PathBuf> {
    let wanted = if cfg!(windows) { "tsuburu.exe" } else { "tsuburu" };
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == wanted) {
                return Some(path);
            }
        }
    }
    None
}

/// Puts `fresh` where `here` is, keeping the old one until the new one lands.
fn swap(here: &Path, fresh: &Path) -> Result<(), UpdateError> {
    let aside = here.with_extension("old");
    let _ = std::fs::remove_file(&aside);
    // Renaming a running program is allowed everywhere; overwriting one is
    // not allowed on Windows at all.
    std::fs::rename(here, &aside).map_err(|e| UpdateError::Replace(e.to_string()))?;
    if let Err(error) = std::fs::copy(fresh, here) {
        let _ = std::fs::rename(&aside, here);
        return Err(UpdateError::Replace(error.to_string()));
    }
    runnable(here);
    // On Unix the old one goes now; on Windows it is still open, and is swept
    // up the next time the program starts.
    #[cfg(unix)]
    let _ = std::fs::remove_file(&aside);
    Ok(())
}

/// Removes what a previous update left behind, if anything did.
pub fn sweep() {
    if let Ok(here) = std::env::current_exe() {
        let _ = std::fs::remove_file(here.with_extension("old"));
    }
}

#[cfg(unix)]
fn runnable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn runnable(_path: &Path) {}

fn first_lines(body: &str) -> String {
    let said = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('|') && !line.starts_with('<'))
        .take(3)
        .map(plain)
        .collect::<Vec<_>>()
        .join(" ");
    // Counted after the markup is gone, so the limit is characters a reader
    // sees rather than characters the notes happened to be written with.
    said.chars().take(240).collect()
}

/// A line of release notes as a sentence rather than as markdown.
///
/// The notes are written for a release page, which renders them; this ends up
/// in a line of the settings screen, which does not. So a reader being offered
/// v0.6.0 was told `**Exporting a file works on a phone.**`, asterisks and
/// all. Only the few things the notes actually use are undone - guessing at
/// single asterisks and underscores would eat them out of ordinary prose.
fn plain(line: &str) -> String {
    inline(line.trim_start_matches(['#', '>', ' ']))
}

/// The markup that can appear anywhere in a line, as opposed to the markers
/// that only mean anything at the start of one.
fn inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("**").or_else(|| rest.strip_prefix('`')) {
            rest = after;
            continue;
        }
        // A link reads as its label; the address is no use in a line nobody
        // can click. An unclosed bracket is prose and is left alone.
        if let Some(after) = rest.strip_prefix('[')
            && let Some((label, tail)) = after.split_once("](")
            && let Some((_, left)) = tail.split_once(')')
        {
            out.push_str(&inline(label));
            rest = left;
            continue;
        }
        let c = rest.chars().next().expect("not empty");
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made with the key that is kept off this machine's repository, by
    /// `openssl pkeyutl -sign -rawin`, which is what the release script runs.
    const SIGNED_LISTING: &[u8] = b"aaaa  tsuburu-x86_64-unknown-linux-gnu.tar.gz\n";
    const REAL_SIGNATURE: [u8; 64] = [
        0xdf, 0x82, 0x2a, 0x2a, 0x1b, 0xb5, 0x36, 0x68, 0x83, 0x26, 0xc4, 0x36, 0x2d, 0xa9, 0xfd,
        0xd3, 0x7e, 0x03, 0x07, 0x99, 0xdb, 0x55, 0xcf, 0xa2, 0x09, 0x88, 0xed, 0x02, 0x2a, 0x7f,
        0x5a, 0x6d, 0x19, 0xe8, 0x30, 0x1d, 0x53, 0x82, 0xef, 0x88, 0xbe, 0x60, 0x66, 0x69, 0xe3,
        0x65, 0x80, 0x19, 0x88, 0xe0, 0xad, 0x35, 0x48, 0x70, 0x56, 0x65, 0x8a, 0xb9, 0x7f, 0x3c,
        0x83, 0x20, 0xbb, 0x0f,
    ];

    #[test]
    fn a_listing_the_publisher_signed_is_accepted() {
        assert!(signed_by_publisher(SIGNED_LISTING, &REAL_SIGNATURE).is_ok());
    }

    #[test]
    fn a_listing_that_was_changed_after_signing_is_refused() {
        let tampered = b"bbbb  tsuburu-x86_64-unknown-linux-gnu.tar.gz\n";
        assert!(signed_by_publisher(tampered, &REAL_SIGNATURE).is_err());
    }

    #[test]
    fn a_signature_by_somebody_else_is_refused() {
        let mut theirs = REAL_SIGNATURE;
        theirs[0] ^= 0x01;
        assert!(signed_by_publisher(SIGNED_LISTING, &theirs).is_err());
        // And nothing at all where a signature should be.
        assert!(signed_by_publisher(SIGNED_LISTING, &[]).is_err());
        assert!(signed_by_publisher(SIGNED_LISTING, &[0u8; 63]).is_err());
    }

    /// The screen branches on `state`, so this is the one place the two
    /// halves agree on what a stopped phone update is called. They have gone
    /// out of step before, and a package whose core and interface disagree
    /// looks exactly like one that works.
    #[test]
    fn a_blocked_update_says_so_by_name_and_keeps_the_offer() {
        let said = serde_json::to_value(Progress::Blocked {
            version: "0.6.4".into(),
            notes: "what is in it".into(),
        })
        .unwrap();
        assert_eq!(said["state"], "blocked");
        assert_eq!(said["version"], "0.6.4");
        assert_eq!(said["notes"], "what is in it");
    }

    #[test]
    fn only_github_is_fetched_from() {
        assert!(is_published_at("https://github.com/owner/repo/releases/download/v1/x.zip"));
        assert!(is_published_at("https://objects.githubusercontent.com/whatever"));
        assert!(!is_published_at("https://evil.example/x.zip"));
        assert!(!is_published_at("http://github.com/x.zip"));
        assert!(!is_published_at("https://github.com.evil.example/x.zip"));
    }

    #[test]
    fn a_digest_is_read_by_the_name_beside_it() {
        let sums = "\
aaaa  tsuburu-x86_64-pc-windows-msvc.zip
bbbb  tsuburu-aarch64-apple-darwin.zip
";
        assert_eq!(
            published_digest(sums, "tsuburu-aarch64-apple-darwin.zip").as_deref(),
            Some("bbbb")
        );
        assert_eq!(published_digest(sums, "tsuburu-0.4.0.apk"), None);
    }

    /// What a release's signed list looks like: the desktop archives carry
    /// no version, the phone packages do.
    fn listing_for(version: &str) -> String {
        format!(
            "\
aaaa  compose.yaml
bbbb  tsuburu-{version}-unsigned.ipa
cccc  tsuburu-{version}.apk
dddd  tsuburu-aarch64-apple-darwin.zip
eeee  tsuburu-x86_64-unknown-linux-gnu.tar.gz
"
        )
    }

    #[test]
    fn a_signed_list_is_taken_for_the_version_it_names() {
        assert_eq!(belongs_to(&listing_for("0.6.18"), "v0.6.18", "0.6.17").unwrap(), "0.6.18");
    }

    /// An older release's signed files offered under a newer tag.
    #[test]
    fn a_signed_list_offered_under_another_version_is_refused() {
        assert!(matches!(
            belongs_to(&listing_for("0.6.0"), "v9.9.9", "0.6.17"),
            Err(UpdateError::NotThisVersion(_))
        ));
    }

    #[test]
    fn a_signed_list_that_is_not_newer_than_this_copy_is_refused() {
        assert!(matches!(
            belongs_to(&listing_for("0.6.17"), "v0.6.17", "0.6.17"),
            Err(UpdateError::NotNewer(_))
        ));
        assert!(matches!(
            belongs_to(&listing_for("0.6.10"), "v0.6.10", "0.6.17"),
            Err(UpdateError::NotNewer(_))
        ));
    }

    #[test]
    fn a_signed_list_that_names_no_version_or_two_is_refused() {
        let unnamed = std::str::from_utf8(SIGNED_LISTING).unwrap();
        assert!(matches!(
            belongs_to(unnamed, "v9.9.9", "0.6.17"),
            Err(UpdateError::NotThisVersion(_))
        ));
        let two = format!("{}ffff  tsuburu-9.9.9.apk\n", listing_for("0.6.0"));
        assert!(matches!(
            belongs_to(&two, "v9.9.9", "0.6.17"),
            Err(UpdateError::NotThisVersion(_))
        ));
    }

    #[test]
    fn a_digest_is_read_from_the_first_line_naming_the_file_as_written() {
        let sums = "\
AAAA  tsuburu-aarch64-apple-darwin.zip  
bbbb  tsuburu-aarch64-apple-darwin.zip
 cccc   tsuburu-x86_64-pc-windows-msvc.zip
dddd tsuburu-0.4.0.apk
";
        // The digest is lowercased and the name trimmed; the first line wins.
        assert_eq!(
            published_digest(sums, "tsuburu-aarch64-apple-darwin.zip").as_deref(),
            Some("aaaa")
        );
        // Split on the first two spaces, so the name's own leading space is trimmed.
        assert_eq!(
            published_digest(sums, "tsuburu-x86_64-pc-windows-msvc.zip").as_deref(),
            Some("cccc")
        );
        // One space is not the separator.
        assert_eq!(published_digest(sums, "tsuburu-0.4.0.apk"), None);
    }

    /// A key that only these tests know, so nothing signed here is a list
    /// any installed copy would take.
    fn test_key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[7u8; 32])
    }

    fn signed(key: &ed25519_dalek::SigningKey, listing: &[u8]) -> Vec<u8> {
        use ed25519_dalek::Signer;
        key.sign(listing).to_bytes().to_vec()
    }

    /// Every check `fetch_as_published` makes on the list, in its order,
    /// with the key swapped for the test one.
    fn chain(
        key: &ed25519_dalek::SigningKey,
        listing: &[u8],
        signature: &[u8],
        tag: &str,
        asset: &str,
    ) -> Result<String, UpdateError> {
        digest_to_fetch(&key.verifying_key().to_bytes(), listing, signature, tag, "0.6.17", asset)
    }

    const LINUX: &str = "tsuburu-x86_64-unknown-linux-gnu.tar.gz";

    #[test]
    fn a_signed_list_for_the_offered_version_gives_the_digest_to_fetch() {
        let key = test_key();
        let listing = listing_for("9.9.9").replace("eeee", "EEEE");
        let got =
            chain(&key, listing.as_bytes(), &signed(&key, listing.as_bytes()), "v9.9.9", LINUX);
        assert_eq!(got.unwrap(), "eeee");
    }

    #[test]
    fn a_list_changed_after_signing_is_not_signed() {
        let key = test_key();
        let listing = listing_for("9.9.9");
        let signature = signed(&key, listing.as_bytes());
        let changed = listing.replace("eeee", "ffff");
        let got = chain(&key, changed.as_bytes(), &signature, "v9.9.9", LINUX);
        assert!(matches!(got, Err(UpdateError::NotSigned)), "{got:?}");
    }

    #[test]
    fn a_list_signed_by_another_key_is_not_signed() {
        let key = test_key();
        let other = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let listing = listing_for("9.9.9");
        let got =
            chain(&key, listing.as_bytes(), &signed(&other, listing.as_bytes()), "v9.9.9", LINUX);
        assert!(matches!(got, Err(UpdateError::NotSigned)), "{got:?}");
        let got = chain(&key, listing.as_bytes(), &[0u8; 63], "v9.9.9", LINUX);
        assert!(matches!(got, Err(UpdateError::NotSigned)), "{got:?}");
    }

    #[test]
    fn a_signed_list_that_is_not_text_is_not_signed() {
        let key = test_key();
        let mut listing = listing_for("9.9.9").into_bytes();
        listing.push(0xff);
        let got = chain(&key, &listing, &signed(&key, &listing), "v9.9.9", LINUX);
        assert!(matches!(got, Err(UpdateError::NotSigned)), "{got:?}");
    }

    /// The signature is checked before what the list says: an unsigned list
    /// for the wrong version is refused as unsigned.
    #[test]
    fn the_signature_is_checked_before_the_version() {
        let key = test_key();
        let listing = listing_for("0.6.0");
        let got = chain(&key, listing.as_bytes(), &[0u8; 64], "v9.9.9", LINUX);
        assert!(matches!(got, Err(UpdateError::NotSigned)), "{got:?}");
    }

    #[test]
    fn a_signed_list_for_another_version_is_refused_before_its_digests_are_read() {
        let key = test_key();
        let listing = listing_for("0.6.0");
        let signature = signed(&key, listing.as_bytes());
        let got = chain(&key, listing.as_bytes(), &signature, "v9.9.9", "not-in-the-list.zip");
        assert!(matches!(got, Err(UpdateError::NotThisVersion(_))), "{got:?}");
        let got = chain(&key, listing.as_bytes(), &signature, "v0.6.0", LINUX);
        assert!(matches!(got, Err(UpdateError::NotNewer(_))), "{got:?}");
    }

    #[test]
    fn a_file_the_signed_list_does_not_name_is_not_as_published() {
        let key = test_key();
        let listing = listing_for("9.9.9");
        let signature = signed(&key, listing.as_bytes());
        let got = chain(
            &key,
            listing.as_bytes(),
            &signature,
            "v9.9.9",
            "tsuburu-x86_64-apple-darwin.zip",
        );
        assert!(
            matches!(&got, Err(UpdateError::NotAsPublished(name)) if name == "tsuburu-x86_64-apple-darwin.zip"),
            "{got:?}"
        );
    }

    /// The corpus is signed with the same key, and its list names shards
    /// only: it can never be taken as the list of a release.
    #[test]
    fn a_signed_list_of_corpus_shards_is_no_release() {
        let key = test_key();
        let listing =
            format!("{}  dialogue-0-99999-0123456789abcdef.tsd\n", "0123456789abcdef".repeat(4));
        let signature = signed(&key, listing.as_bytes());
        let got = chain(
            &key,
            listing.as_bytes(),
            &signature,
            "v9.9.9",
            "dialogue-0-99999-0123456789abcdef.tsd",
        );
        assert!(matches!(got, Err(UpdateError::NotThisVersion(_))), "{got:?}");
    }

    /// The screen shows this sentence as it is.
    #[test]
    fn an_unsigned_release_says_so_in_the_same_words() {
        assert_eq!(
            UpdateError::NotSigned.to_string(),
            "this release was not signed by whoever publishes tsuburu"
        );
    }

    fn release_of(assets: &[(&str, &str)]) -> Release {
        Release {
            tag_name: "v9.9.9".into(),
            body: String::new(),
            assets: assets
                .iter()
                .map(|(name, url)| Asset {
                    name: (*name).into(),
                    browser_download_url: (*url).into(),
                })
                .collect(),
        }
    }

    const AT_GITHUB: &str = "https://github.com/o/r/releases/download/v9.9.9/";

    #[test]
    fn the_signed_list_and_its_signature_are_found_where_releases_are_published() {
        let sums = format!("{AT_GITHUB}SHA256SUMS");
        let sig = format!("{AT_GITHUB}SHA256SUMS.sig");
        let file = format!("{AT_GITHUB}{LINUX}");
        let release = release_of(&[(SUMS, &sums), (SIGNATURE, &sig), (LINUX, &file)]);
        let (got_sums, got_sig) = signed_list_of(&release, &release.assets[2]).unwrap();
        assert_eq!((got_sums, got_sig), (sums.as_str(), sig.as_str()));
    }

    #[test]
    fn each_missing_or_misplaced_part_of_a_release_is_refused_in_order() {
        let sums = format!("{AT_GITHUB}SHA256SUMS");
        let file = format!("{AT_GITHUB}{LINUX}");
        let away = "https://evil.example/x";
        let asset = Asset { name: LINUX.into(), browser_download_url: file };
        let elsewhere = Asset { name: LINUX.into(), browser_download_url: away.into() };
        let refusal = |assets: &[(&str, &str)], asset: &Asset| {
            signed_list_of(&release_of(assets), asset).err()
        };

        // No list at all, even when nothing else is right either.
        let got = refusal(&[(SIGNATURE, away)], &elsewhere);
        assert!(matches!(&got, Some(UpdateError::NotAsPublished(n)) if n == SUMS), "{got:?}");
        // The list, then the file, must be where releases are; before the
        // signature is looked for.
        let got = refusal(&[(SUMS, away)], &asset);
        assert!(matches!(&got, Some(UpdateError::NotFromGitHub(u)) if u == away), "{got:?}");
        let got = refusal(&[(SUMS, &sums)], &elsewhere);
        assert!(matches!(&got, Some(UpdateError::NotFromGitHub(u)) if u == away), "{got:?}");
        // No signature.
        let got = refusal(&[(SUMS, &sums)], &asset);
        assert!(matches!(got, Some(UpdateError::NotSigned)), "{got:?}");
        // A signature somewhere else.
        let got = refusal(&[(SUMS, &sums), (SIGNATURE, away)], &asset);
        assert!(matches!(&got, Some(UpdateError::NotFromGitHub(u)) if u == away), "{got:?}");
    }

    #[test]
    fn the_phone_package_is_the_one_for_the_version_offered() {
        assert_eq!(package_name("0.6.18"), "tsuburu-0.6.18.apk");
    }

    #[test]
    fn the_package_installer_is_preferred_over_other_system_handlers() {
        let found = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        for (names, chosen) in [
            (found(&["com.android.packageinstaller"]), Some("com.android.packageinstaller")),
            (
                found(&["com.miui.fileexplorer", "com.miui.packageinstaller"]),
                Some("com.miui.packageinstaller"),
            ),
            (
                found(&["com.sec.android.app.myfiles", "com.samsung.android.packageinstaller"]),
                Some("com.samsung.android.packageinstaller"),
            ),
            (
                found(&["com.google.android.packageinstaller", "com.miui.packageinstaller"]),
                Some("com.google.android.packageinstaller"),
            ),
            (found(&["com.vendor.store", "com.vendor.files"]), Some("com.vendor.store")),
            (found(&[]), None),
        ] {
            assert_eq!(system_installer_among(&names), chosen, "{names:?}");
        }
    }

    #[test]
    fn later_numbers_are_newer() {
        assert!(newer("0.2.0", "0.2.1"));
        assert!(newer("0.2.0", "v0.3.0"));
        assert!(newer("0.9.9", "1.0.0"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.3.0", "0.2.9"));
    }

    #[test]
    fn a_tag_that_is_not_a_version_is_not_an_update() {
        assert!(!newer("0.2.0", "nightly"));
        assert!(!newer("0.2.0", "v1.0"));
        assert!(!newer("0.2.0", "1.0.0.1"));
        assert!(!newer("", "1.0.0"));
    }

    #[test]
    fn every_platform_the_release_builds_for_has_a_file() {
        assert_eq!(asset_for("macos", "aarch64"), Some("tsuburu-aarch64-apple-darwin.zip"));
        assert_eq!(asset_for("macos", "x86_64"), Some("tsuburu-x86_64-apple-darwin.zip"));
        assert_eq!(asset_for("linux", "x86_64"), Some("tsuburu-x86_64-unknown-linux-gnu.tar.gz"));
        assert_eq!(asset_for("windows", "x86_64"), Some("tsuburu-x86_64-pc-windows-msvc.zip"));
        assert_eq!(asset_for("freebsd", "x86_64"), None);
    }

    async fn serving(bytes: usize) -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![b'x'; bytes]))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_list_of_digests_larger_than_any_release_needs_is_refused() {
        let server = serving(SMALL_FILE_LIMIT as usize + 1).await;
        let updater = Updater::new();
        let got = updater.body(&format!("{}/SHA256SUMS", server.uri())).await;
        assert!(matches!(got, Err(UpdateError::TooLarge(_))), "{got:?}");
    }

    async fn slow_to_answer() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_bytes(vec![b'x'; 8])
                    .set_delay(std::time::Duration::from_secs(5)),
            )
            .mount(&server)
            .await;
        server
    }

    /// Each file has a ceiling for the whole transfer, not only between
    /// reads, so the update always leaves the fetching state.
    #[tokio::test]
    async fn a_transfer_that_runs_past_its_ceiling_is_given_up() {
        let server = slow_to_answer().await;
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("tsuburu.zip");
        let updater = Updater::with_pace(Pace {
            window: Duration::from_secs(60),
            at_least: 1,
            ceiling: Duration::from_millis(100),
        });

        let got = updater.fetch_at_most(&format!("{}/x.zip", server.uri()), &to, 64).await;
        assert!(matches!(got, Err(UpdateError::Unreachable(_))), "{got:?}");
        assert!(!to.exists());
        let got = updater.body(&format!("{}/SHA256SUMS", server.uri())).await;
        assert!(matches!(got, Err(UpdateError::Unreachable(_))), "{got:?}");
    }

    /// Answers with `chunks` pieces of `chunk` bytes, `gap` apart, out of a
    /// promised `promised` bytes, then holds the connection open.
    async fn trickling(chunks: usize, chunk: usize, gap: Duration, promised: usize) -> String {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {promised}\r\n\r\n");
                    if socket.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    for _ in 0..chunks {
                        tokio::time::sleep(gap).await;
                        if socket.write_all(&vec![b'x'; chunk]).await.is_err() {
                            return;
                        }
                        let _ = socket.flush().await;
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                });
            }
        });
        format!("http://{address}/x.zip")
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

        let answer = Updater::new().client.get(upstream.uri()).send().await;
        assert!(answer.is_err(), "followed: {answer:?}");
        assert!(inside.received_requests().await.unwrap().is_empty());
    }

    fn quick_pace() -> Pace {
        Pace { window: Duration::from_millis(300), at_least: 100, ceiling: Duration::from_secs(20) }
    }

    /// A transfer that starts and then stops sending is cut once a window
    /// passes with too little, and what it wrote is removed.
    #[tokio::test]
    async fn a_transfer_that_stalls_after_it_starts_is_given_up_and_removed() {
        let url = trickling(2, 100, Duration::from_millis(20), 1000).await;
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("tsuburu.zip");
        let updater = Updater::with_pace(quick_pace());

        let started = std::time::Instant::now();
        let got = updater.fetch_at_most(&url, &to, 1000).await;
        assert!(matches!(got, Err(UpdateError::Unreachable(_))), "{got:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "cut by the window, not the ceiling");
        assert!(!to.exists());
    }

    /// Slow is not the same as stalled: a transfer that keeps up the minimum
    /// rate finishes however long it takes in all.
    #[tokio::test]
    async fn a_slow_but_steady_transfer_finishes() {
        let url = trickling(25, 100, Duration::from_millis(100), 2500).await;
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("tsuburu.zip");
        // Ten times the gap, so a busy test runner pausing this task does not
        // read as a stall, and well short of the 2.5 s the transfer takes, so
        // a window that never restarted would cut it.
        let updater = Updater::with_pace(Pace { window: Duration::from_secs(1), ..quick_pace() });

        updater.fetch_at_most(&url, &to, 2500).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap().len(), 2500);
    }

    #[tokio::test]
    async fn a_download_larger_than_any_release_file_is_refused_and_removed() {
        let server = serving(64).await;
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("tsuburu.zip");
        let updater = Updater::new();
        let got = updater.fetch_at_most(&format!("{}/x.zip", server.uri()), &to, 32).await;
        assert!(matches!(got, Err(UpdateError::TooLarge(_))), "{got:?}");
        assert!(!to.exists());

        updater.fetch_at_most(&format!("{}/x.zip", server.uri()), &to, 64).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap().len(), 64);
    }

    #[test]
    fn a_file_is_hashed_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        std::fs::write(&path, b"hello").unwrap();
        assert_eq!(
            digest_of(&path).unwrap(),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    /// Answers the release listing with `status` and `tag` as the latest.
    async fn listing(server: &wiremock::MockServer, status: u16, tag: &str, times: Option<u64>) {
        let body = serde_json::json!({ "tag_name": tag, "body": "", "assets": [] });
        let mock = wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(status).set_body_json(body));
        match times {
            Some(n) => mock.up_to_n_times(n).mount(server).await,
            None => mock.mount(server).await,
        }
    }

    /// Waits for the check in flight, and for the one retry after it.
    async fn settled(updater: &Updater, wanted: impl Fn(&Progress) -> bool) -> Progress {
        let started = std::time::Instant::now();
        loop {
            let progress = updater.progress();
            if wanted(&progress) || started.elapsed() > Duration::from_secs(5) {
                return progress;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn asked(progress: &Progress) -> bool {
        !matches!(progress, Progress::Idle | Progress::Checking)
    }

    /// The bug: a check that never got an answer read as "this is the
    /// newest one", which is a claim nobody had checked.
    #[tokio::test]
    async fn a_check_that_cannot_reach_the_releases_is_not_the_newest() {
        let updater = Updater::new();
        updater.check_listing("http://127.0.0.1:1/releases/latest".into(), None);
        let got = settled(&updater, asked).await;
        assert_eq!(got, Progress::CheckFailed { reason: CheckFailure::Network });
    }

    #[tokio::test]
    async fn a_check_the_releases_refuse_is_not_the_newest() {
        let server = wiremock::MockServer::start().await;
        listing(&server, 403, "v0.0.1", None).await;
        let updater = Updater::new();
        updater.check_listing(format!("{}/releases/latest", server.uri()), None);
        let got = settled(&updater, asked).await;
        assert_eq!(got, Progress::CheckFailed { reason: CheckFailure::Refused });
    }

    #[tokio::test]
    async fn a_listing_that_is_not_a_release_is_not_the_newest() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("<html>"))
            .mount(&server)
            .await;
        let updater = Updater::new();
        updater.check_listing(format!("{}/releases/latest", server.uri()), None);
        let got = settled(&updater, asked).await;
        assert_eq!(got, Progress::CheckFailed { reason: CheckFailure::Unreadable });
    }

    #[tokio::test]
    async fn nothing_newer_is_said_only_after_asking() {
        let server = wiremock::MockServer::start().await;
        listing(&server, 200, "v0.0.1", None).await;
        let updater = Updater::new();
        updater.check_listing(format!("{}/releases/latest", server.uri()), None);
        assert_eq!(settled(&updater, asked).await, Progress::Current);
    }

    /// A failed check does not stick: asking again can still succeed.
    #[tokio::test]
    async fn a_check_after_a_failed_one_can_succeed() {
        let server = wiremock::MockServer::start().await;
        listing(&server, 503, "v0.0.1", Some(1)).await;
        listing(&server, 200, "v0.0.1", None).await;
        let url = format!("{}/releases/latest", server.uri());
        let updater = Updater::new();

        updater.check_listing(url.clone(), None);
        let failed = settled(&updater, asked).await;
        assert!(matches!(failed, Progress::CheckFailed { .. }), "{failed:?}");

        updater.check_listing(url, None);
        let got = settled(&updater, |p| matches!(p, Progress::Current)).await;
        assert_eq!(got, Progress::Current);
    }

    /// The check at start runs before a phone's network may be up, so it
    /// tries once more by itself.
    #[tokio::test]
    async fn the_check_at_start_tries_once_more_after_failing() {
        let server = wiremock::MockServer::start().await;
        listing(&server, 503, "v0.0.1", Some(1)).await;
        listing(&server, 200, "v0.0.1", None).await;
        let updater = Updater::new();
        updater.check_listing(
            format!("{}/releases/latest", server.uri()),
            Some(Duration::from_millis(50)),
        );
        let got = settled(&updater, |p| matches!(p, Progress::Current)).await;
        assert_eq!(got, Progress::Current);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    /// A "Check now" that got an answer while the retry at start waited
    /// leaves nothing for the retry to do.
    #[tokio::test]
    async fn the_retry_at_start_backs_off_after_a_manual_check_succeeded() {
        const DELAY: Duration = Duration::from_millis(200);
        let server = wiremock::MockServer::start().await;
        listing(&server, 503, "v0.0.1", Some(1)).await;
        listing(&server, 200, "v0.0.1", None).await;
        let url = format!("{}/releases/latest", server.uri());
        let updater = Updater::new();

        updater.check_listing(url.clone(), Some(DELAY));
        let failed = settled(&updater, asked).await;
        assert!(matches!(failed, Progress::CheckFailed { .. }), "{failed:?}");
        updater.check_listing(url, None);
        assert_eq!(settled(&updater, |p| matches!(p, Progress::Current)).await, Progress::Current);

        tokio::time::sleep(DELAY * 2).await;
        assert_eq!(updater.progress(), Progress::Current);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_listing_that_takes_too_long_is_a_network_failure() {
        let server = slow_to_answer().await;
        let updater =
            Updater::with_pace(Pace { ceiling: Duration::from_millis(100), ..quick_pace() });
        updater.check_listing(format!("{}/releases/latest", server.uri()), None);
        let got = settled(&updater, asked).await;
        assert_eq!(got, Progress::CheckFailed { reason: CheckFailure::Network });
    }

    #[tokio::test]
    async fn the_check_at_start_tries_only_once_more() {
        let server = wiremock::MockServer::start().await;
        listing(&server, 503, "v0.0.1", None).await;
        let updater = Updater::new();
        updater.check_listing(
            format!("{}/releases/latest", server.uri()),
            Some(Duration::from_millis(20)),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while server.received_requests().await.unwrap().len() < 2
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
        // Several more delays' worth, for a third request that should not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(updater.progress(), Progress::CheckFailed { reason: CheckFailure::Refused });
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    /// Two "Check now" presses at once send one request: the second sees the
    /// first one's `Checking`, however close together they land.
    #[tokio::test]
    async fn checks_started_together_ask_only_once() {
        const PRESSES: usize = 16;
        const ROUNDS: usize = 20;
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "tag_name": "v0.0.1" }))
                    .set_delay(Duration::from_millis(50)),
            )
            .mount(&server)
            .await;
        let url = format!("{}/releases/latest", server.uri());
        let runtime = tokio::runtime::Handle::current();

        for _ in 0..ROUNDS {
            let updater = Updater::new();
            let before = server.received_requests().await.unwrap().len();
            let together = Arc::new(std::sync::Barrier::new(PRESSES));
            let presses: Vec<_> = (0..PRESSES)
                .map(|_| {
                    let (updater, url, together, runtime) =
                        (Arc::clone(&updater), url.clone(), Arc::clone(&together), runtime.clone());
                    std::thread::spawn(move || {
                        let _inside = runtime.enter();
                        together.wait();
                        updater.check_listing(url, None);
                    })
                })
                .collect();
            for press in presses {
                press.join().unwrap();
            }
            assert_eq!(settled(&updater, asked).await, Progress::Current);
            assert_eq!(server.received_requests().await.unwrap().len() - before, 1);
        }
    }

    #[test]
    fn a_listing_too_large_to_read_is_unreadable() {
        let got = CheckFailure::of(&UpdateError::TooLarge("the release listing".into()));
        assert_eq!(got, CheckFailure::Unreadable);
    }

    #[test]
    fn the_states_of_a_check_keep_the_shape_the_screen_reads() {
        let failed = Progress::CheckFailed { reason: CheckFailure::Network };
        assert_eq!(
            serde_json::to_value(failed).unwrap(),
            serde_json::json!({ "state": "check_failed", "reason": "network" })
        );
        assert_eq!(
            serde_json::to_value(Progress::Current).unwrap(),
            serde_json::json!({ "state": "current" })
        );
        assert_eq!(
            serde_json::to_value(Progress::Idle).unwrap(),
            serde_json::json!({ "state": "idle" })
        );
    }

    /// A copy built from a checkout has nowhere to ask, so it asks nothing
    /// and says nothing.
    #[tokio::test]
    async fn a_copy_built_from_a_checkout_does_not_ask() {
        let updater = Updater::new();
        updater.check();
        updater.check_at_start();
        assert_eq!(updater.progress(), Progress::Idle);
    }

    #[test]
    fn a_copy_built_from_a_checkout_offers_nothing() {
        // No workflow set the variable, so this test binary has none either.
        assert!(!Updater::new().publishable());
        assert_eq!(Updater::new().progress(), Progress::Idle);
    }

    #[test]
    fn the_old_one_is_kept_until_the_new_one_is_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("tsuburu");
        let fresh = dir.path().join("fresh");
        std::fs::write(&here, b"old").unwrap();
        std::fs::write(&fresh, b"new").unwrap();

        swap(&here, &fresh).unwrap();
        assert_eq!(std::fs::read(&here).unwrap(), b"new");
    }

    #[test]
    fn release_notes_are_trimmed_to_something_a_line_can_hold() {
        let body = "\n\n| a | table |\n<img src=x>\nFirst line.\nSecond line.\nThird.\nFourth.";
        let notes = first_lines(body);
        assert!(notes.starts_with("First line."), "{notes}");
        assert!(!notes.contains("Fourth"));
        assert!(notes.len() <= 240);
    }

    /// The settings screen draws these as text, so markup written for the
    /// release page has to be gone by the time it gets there.
    #[test]
    fn release_notes_arrive_as_a_sentence_not_as_markdown() {
        let body = "## **Exporting a file works on a phone.** The `download` \
                    attribute did nothing. See [the notes](https://example.com/x).";
        let notes = first_lines(body);
        assert!(!notes.contains('*'), "{notes}");
        assert!(!notes.contains('`'), "{notes}");
        assert!(!notes.contains("https://"), "{notes}");
        assert!(notes.starts_with("Exporting a file works on a phone."), "{notes}");
        assert!(notes.contains("The download attribute"), "{notes}");
        assert!(notes.contains("See the notes."), "{notes}");
    }

    /// Prose is left alone: a stray bracket or asterisk in a sentence is not
    /// markup, and eating it would be a worse bug than showing it.
    #[test]
    fn ordinary_prose_is_left_as_it_was() {
        assert_eq!(plain("2 * 3 is 6, and a_b_c is a name"), "2 * 3 is 6, and a_b_c is a name");
        assert_eq!(plain("an unclosed [bracket stays"), "an unclosed [bracket stays");
    }
}
