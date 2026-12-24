//! Keeping pages on disk and reading them without the network.
//!
//! A download is a background job: the pages are fetched under the same
//! politeness cap as everything else, written by hash, and recorded so the
//! reader can open the work later with hitomi unreachable.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tsuburu_downloads::{
    Download, DownloadStore, DownloadedPage, Listed, Progress, Tagged, Tags, now_millis,
};
use tsuburu_hitomi::{FetchError, Fetcher, GalleryFetchError};
use tsuburu_korean::Term;

use crate::error::{ApiError, ErrorKind};
use crate::state::AppState;

/// Pages in flight for one job. The CDN gives about 150 KB/s per connection,
/// so a handful at once is the difference between minutes and an hour.
const PAGE_WORKERS: usize = 6;

/// Galleries asked for at once while filling in tags. Each answer is one
/// small JSON file, so this only has to keep the round trips overlapping.
const TAG_WORKERS: usize = 4;

fn store(state: &AppState) -> Result<&Arc<DownloadStore>, ApiError> {
    state.downloads.as_ref().ok_or_else(|| ApiError {
        error: ErrorKind::Storage,
        message: "downloads are unavailable: the store could not be opened".into(),
        code: None,
    })
}

/// What a job is doing, for the progress display.
#[derive(Debug, Clone, Default, Serialize)]
pub struct JobStatus {
    pub running: bool,
    pub wanted: usize,
    pub fetched: usize,
    pub failed: usize,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Jobs {
    inner: Mutex<HashMap<i32, JobStatus>>,
    /// Whether this run has already asked hitomi for the tags of older
    /// downloads. Once a launch: a run that stopped on a network failure
    /// would only fail again, and a retry loop is load on hitomi.
    tag_fill_started: AtomicBool,
    tag_fill_running: AtomicBool,
}

impl Jobs {
    pub fn status(&self, id: i32) -> Option<JobStatus> {
        self.inner.lock().ok()?.get(&id).cloned()
    }

    fn set(&self, id: i32, status: JobStatus) {
        if let Ok(mut jobs) = self.inner.lock() {
            jobs.insert(id, status);
        }
    }

    fn update(&self, id: i32, f: impl FnOnce(&mut JobStatus)) {
        if let Ok(mut jobs) = self.inner.lock()
            && let Some(status) = jobs.get_mut(&id)
        {
            f(status);
        }
    }

    /// Marks a work as being fetched, unless it already is.
    ///
    /// Checking and then marking were two steps with the network in between,
    /// so two presses of Download both passed the check and the second reset
    /// the first's count to zero.
    fn claim(&self, id: i32) -> bool {
        let Ok(mut jobs) = self.inner.lock() else { return false };
        if jobs.get(&id).is_some_and(|status| status.running) {
            return false;
        }
        jobs.insert(id, JobStatus { running: true, ..JobStatus::default() });
        true
    }

    /// Gives it back, for a start that got no further.
    fn release(&self, id: i32) {
        if let Ok(mut jobs) = self.inner.lock() {
            jobs.remove(&id);
        }
    }

    /// Takes this launch's one tag fill-in, marking it running at once so
    /// the answer that started it already says so. It stops running when
    /// what this returns is dropped.
    fn claim_tag_fill(self: &Arc<Self>) -> Option<TagFillRunning> {
        if self.tag_fill_started.swap(true, Ordering::SeqCst) {
            return None;
        }
        self.tag_fill_running.store(true, Ordering::SeqCst);
        Some(TagFillRunning(Arc::clone(self)))
    }

    fn finish_tag_fill(&self) {
        self.tag_fill_running.store(false, Ordering::SeqCst);
    }

    pub fn tag_fill_running(&self) -> bool {
        self.tag_fill_running.load(Ordering::SeqCst)
    }
}

/// The tag fill-in, while it runs.
///
/// A guard rather than a call at the end, so a task that panics or is
/// dropped unstarted cannot leave every later answer saying it is filling.
struct TagFillRunning(Arc<Jobs>);

impl Drop for TagFillRunning {
    fn drop(&mut self) {
        self.0.finish_tag_fill();
    }
}

#[derive(Debug, Deserialize)]
pub struct StartBody {
    /// Page numbers to fetch, 0-based. Empty means the whole work.
    #[serde(default)]
    pub pages: Vec<u16>,
}

#[derive(Debug, Serialize)]
pub struct StartResponse {
    pub id: i32,
    pub wanted: usize,
}

/// Downloads a whole work, or the pages named.
pub async fn start(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
    Json(body): Json<StartBody>,
) -> Result<Json<StartResponse>, ApiError> {
    // Claimed before anything is fetched, because fetching is where the two
    // presses of Download used to pass each other.
    if !state.download_jobs.claim(id) {
        return Err(ApiError::bad_request("that gallery is already downloading"));
    }
    let started = begin(&state, id, body).await;
    if started.is_err() {
        state.download_jobs.release(id);
    }
    started
}

async fn begin(
    state: &Arc<AppState>,
    id: i32,
    body: StartBody,
) -> Result<Json<StartResponse>, ApiError> {
    let downloads = Arc::clone(store(state)?);

    let gallery = tsuburu_hitomi::fetch_gallery(state.fetcher.as_ref(), &state.cfg, id).await?;
    let gg = tsuburu_hitomi::fetch_gg(state.fetcher.as_ref(), &state.cfg).await?;

    let all: Vec<DownloadedPage> = gallery
        .files
        .iter()
        .enumerate()
        .map(|(i, file)| DownloadedPage {
            page: i as u16,
            hash: file.hash.clone(),
            ext: tsuburu_hitomi::image::image_extension(file).to_string(),
            width: file.width,
            height: file.height,
        })
        .collect();

    // The record always lists the whole work, so a partial download still
    // knows how long the thing is and which pages are missing.
    let record = Download {
        id,
        title: gallery.title.clone(),
        language: gallery.language.clone(),
        kind: gallery.kind.clone(),
        pages: all.clone(),
        added_at: downloads.get(id)?.map(|d| d.added_at).unwrap_or_else(now_millis),
        tagged: Tagged::Known(tags_of(&gallery)),
    };
    downloads.put(&record)?;

    let wanted: Vec<DownloadedPage> = all
        .iter()
        .filter(|p| body.pages.is_empty() || body.pages.contains(&p.page))
        .cloned()
        .collect();
    if wanted.is_empty() {
        return Err(ApiError::bad_request("no such page in that gallery"));
    }
    let missing: Vec<_> =
        wanted.into_iter().filter(|p| !downloads.has_image(&p.hash, &p.ext)).collect();

    let response = StartResponse { id, wanted: missing.len() };
    if missing.is_empty() {
        state.download_jobs.set(id, JobStatus::default());
        return Ok(Json(response));
    }

    state
        .download_jobs
        .set(id, JobStatus { running: true, wanted: missing.len(), ..JobStatus::default() });

    let fetcher = Arc::clone(&state.fetcher);
    let cfg = state.cfg.clone();
    let jobs = Arc::clone(&state.download_jobs);
    tokio::spawn(async move {
        let limiter = Arc::new(tokio::sync::Semaphore::new(PAGE_WORKERS));
        let mut tasks = tokio::task::JoinSet::new();
        for page in missing {
            let Ok(url) = tsuburu_hitomi::image_url(
                &cfg,
                &gg,
                &tsuburu_hitomi::GalleryFile {
                    hash: page.hash.clone(),
                    name: String::new(),
                    width: 0,
                    height: 0,
                    hasavif: u8::from(page.ext == "avif"),
                },
            ) else {
                jobs.update(id, |s| s.failed += 1);
                continue;
            };
            let permit = match Arc::clone(&limiter).acquire_owned().await {
                Ok(permit) => permit,
                Err(_) => break,
            };
            let fetcher = Arc::clone(&fetcher);
            let downloads = Arc::clone(&downloads);
            let jobs = Arc::clone(&jobs);
            tasks.spawn(async move {
                let _permit = permit;
                match fetcher.get_at_most(&url, crate::proxy::MOST_A_PAGE_IS as u64).await {
                    Ok(bytes) => match downloads.save_image(&page.hash, &page.ext, &bytes) {
                        Ok(()) => jobs.update(id, |s| s.fetched += 1),
                        Err(err) => {
                            tracing::warn!(id, page = page.page, %err, "could not store a page");
                            jobs.update(id, |s| s.failed += 1);
                        }
                    },
                    Err(err) => {
                        tracing::debug!(id, page = page.page, %err, "page download failed");
                        jobs.update(id, |s| s.failed += 1);
                    }
                }
            });
        }
        while tasks.join_next().await.is_some() {}
        jobs.update(id, |s| s.running = false);
    });

    Ok(Json(response))
}

#[derive(Debug, Serialize)]
pub struct DownloadStatus {
    #[serde(flatten)]
    pub progress: Progress,
    pub complete: bool,
    pub job: JobStatus,
    /// The shelf the work is on, which is the library's to say: a shelf
    /// belongs to the work, not to the copy of it that happens to be on
    /// disk. Absent where there is no library to ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

/// `null` for a work that was never downloaded: every work page asks, and
/// most works are not on disk, so that is an answer rather than an error.
pub async fn status(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
) -> Result<Json<Option<DownloadStatus>>, ApiError> {
    let Some(progress) = store(&state)?.progress(id)? else {
        return Ok(Json(None));
    };
    Ok(Json(Some(DownloadStatus {
        complete: progress.complete(),
        job: state.download_jobs.status(id).unwrap_or_default(),
        folder: state.store.as_ref().and_then(|s| s.folder(id).ok()).flatten(),
        progress,
    })))
}

#[derive(Debug, Serialize)]
pub struct ListResponse {
    pub items: Vec<DownloadStatus>,
    pub bytes: u64,
}

pub async fn list(State(state): State<Arc<AppState>>) -> Result<Json<ListResponse>, ApiError> {
    let shelves = state.store.as_ref().and_then(|s| s.folder_map().ok()).unwrap_or_default();
    let items: Vec<DownloadStatus> = store(&state)?
        .list()?
        .into_iter()
        .map(|progress| DownloadStatus {
            complete: progress.complete(),
            job: state.download_jobs.status(progress.id).unwrap_or_default(),
            folder: shelves.get(&progress.id).cloned(),
            progress,
        })
        .collect();
    let bytes = items.iter().map(|i| i.progress.bytes).sum();
    Ok(Json(ListResponse { items, bytes }))
}

#[derive(Debug, Serialize)]
pub struct Removed {
    pub removed: bool,
}

pub async fn remove(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
) -> Result<Json<Removed>, ApiError> {
    Ok(Json(Removed { removed: store(&state)?.remove(id)? }))
}

/// The stored page list for a downloaded work.
///
/// The gallery endpoint falls back to this when hitomi cannot be reached,
/// which is what makes a downloaded work readable offline.
pub fn stored_gallery(state: &AppState, id: i32) -> Option<Download> {
    state.downloads.as_ref()?.get(id).ok().flatten()
}

#[derive(Debug, Deserialize)]
pub struct FindParams {
    #[serde(default)]
    pub q: String,
}

#[derive(Debug, Serialize)]
pub struct FindResponse {
    /// Downloaded works that match, in no particular order.
    pub ids: Vec<i32>,
    /// Downloaded works whose tags are not known, which could only be
    /// matched by title and number.
    pub untagged: usize,
    /// Tags are being read from hitomi; asking again later finds more.
    pub filling: bool,
}

/// Finds downloaded works by title, number, tag or name.
///
/// Answers from what is stored and never waits on the network: the reader
/// is typing, and a download is exactly what is meant to work offline.
pub async fn find(
    State(state): State<Arc<AppState>>,
    Query(params): Query<FindParams>,
) -> Result<Json<FindResponse>, ApiError> {
    if params.q.trim().is_empty() {
        return Err(ApiError::bad_request("say what to look for"));
    }
    let downloads = Arc::clone(store(&state)?);
    // Read before the records: a fill-in that had finished by now wrote
    // everything first, so `false` promises the answer below is complete.
    let was_filling = state.download_jobs.tag_fill_running();
    // Reading every record and matching it is disk and CPU work; keep it
    // off the runtime, as the dialogue search does.
    let reading = Arc::clone(&state);
    let stored = Arc::clone(&downloads);
    let (ids, untagged, unread) = tokio::task::spawn_blocking(move || {
        let mut listed = stored.list_tagged()?;
        fill_from_snapshot(&reading, &stored, &mut listed);
        let (terms, _) = crate::api::asked_for(&params.q);
        let ids: Vec<i32> = listed.iter().filter(|w| finds(&terms, w)).map(|w| w.id).collect();
        let untagged = listed.iter().filter(|w| !w.tagged.is_known()).count();
        let unread: Vec<i32> =
            listed.iter().filter(|w| w.tagged == Tagged::Unread).map(|w| w.id).collect();
        Ok::<_, ApiError>((ids, untagged, unread))
    })
    .await
    .map_err(|e| ApiError {
        error: ErrorKind::Storage,
        message: e.to_string(),
        code: None,
    })??;

    let mut filling = was_filling;
    if !unread.is_empty()
        && let Some(running) = state.download_jobs.claim_tag_fill()
    {
        spawn_tag_fill(&state, downloads, unread, running);
        filling = true;
    }
    Ok(Json(FindResponse { ids, untagged, filling }))
}

fn tags_of(gallery: &tsuburu_hitomi::Gallery) -> Tags {
    Tags {
        tags: gallery.tags.clone(),
        artists: gallery.artists.clone(),
        groups: gallery.groups.clone(),
        series: gallery.series.clone(),
        characters: gallery.characters.clone(),
    }
}

/// Takes the tags of works not read yet from the metadata snapshot, which
/// costs no network and so can be done before answering.
fn fill_from_snapshot(state: &AppState, downloads: &DownloadStore, listed: &mut [Listed]) {
    let Some(meta) = &state.meta else { return };
    let unread: Vec<i32> =
        listed.iter().filter(|w| w.tagged == Tagged::Unread).map(|w| w.id).collect();
    if unread.is_empty() {
        return;
    }
    let works = match meta.works(&unread) {
        Ok(works) => works,
        Err(err) => {
            tracing::warn!(%err, "could not read tags from the metadata snapshot");
            return;
        }
    };
    let known: Vec<(i32, Tagged)> = works
        .into_iter()
        .map(|w| {
            let tags = Tags {
                tags: w.tags,
                artists: w.artists,
                groups: w.groups,
                series: w.series,
                characters: w.characters,
            };
            (w.id, Tagged::Known(tags))
        })
        .collect();
    if let Err(err) = downloads.set_tagged_many(&known) {
        tracing::warn!(%err, "could not store tags from the metadata snapshot");
        return;
    }
    let known: HashMap<i32, Tagged> = known.into_iter().collect();
    for work in listed.iter_mut() {
        if let Some(tagged) = known.get(&work.id) {
            work.tagged = tagged.clone();
        }
    }
}

/// Reads the remaining works' tags from hitomi, in the background.
///
/// Detached so a reader who stops typing does not cancel it halfway, and
/// saved one work at a time so what has arrived is found at once.
fn spawn_tag_fill(
    state: &AppState,
    downloads: Arc<DownloadStore>,
    ids: Vec<i32>,
    running: TagFillRunning,
) {
    let fetcher = Arc::clone(&state.fetcher);
    let cfg = state.cfg.clone();
    tokio::spawn(async move {
        // Dropped when this ends, however it ends.
        let _running = running;
        let limiter = Arc::new(tokio::sync::Semaphore::new(TAG_WORKERS));
        let stopped = Arc::new(AtomicBool::new(false));
        let mut tasks = tokio::task::JoinSet::new();
        for id in ids {
            let Ok(permit) = Arc::clone(&limiter).acquire_owned().await else { break };
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            let fetcher = Arc::clone(&fetcher);
            let cfg = cfg.clone();
            let downloads = Arc::clone(&downloads);
            let stopped = Arc::clone(&stopped);
            tasks.spawn(async move {
                let _permit = permit;
                let tagged = match tsuburu_hitomi::fetch_gallery(fetcher.as_ref(), &cfg, id).await {
                    Ok(gallery) => Tagged::Known(tags_of(&gallery)),
                    Err(err) if is_gone(&err) => Tagged::Unavailable,
                    Err(err) => {
                        // Every other gallery would fail the same way.
                        tracing::info!(id, %err, "stopped reading tags of older downloads");
                        stopped.store(true, Ordering::SeqCst);
                        return;
                    }
                };
                if let Err(err) = downloads.set_tagged(id, tagged) {
                    tracing::warn!(id, %err, "could not store a work's tags");
                }
            });
        }
        while tasks.join_next().await.is_some() {}
    });
}

/// hitomi no longer has this gallery, and asking again will not change that.
///
/// Only a 404. A body that cannot be read may be hitomi changing its format
/// or a captive portal answering for it, and marking every old download as
/// gone on that would be permanent; it stops the run instead.
fn is_gone(err: &GalleryFetchError) -> bool {
    matches!(err, GalleryFetchError::Fetch(FetchError::Status(404)))
}

/// The namespaces a term can name, as the main search reads them.
enum Named<'a> {
    /// `female:x` or `male:x`: the gendered tag, written as hitomi writes it.
    Gendered(&'a str),
    /// `tag:x`: the plain tag only.
    Plain,
    Artist,
    Group,
    Series,
    Character,
}

/// Mirrors the namespace rules of `Config::term_list_url` in
/// tsuburu-hitomi's `nozomi.rs`, and must change with them.
fn named(term: &str) -> Option<(Named<'_>, String)> {
    let (namespace, name) = term.split_once(':')?;
    // Underscores stand for spaces, as in the main search box.
    let spaced = name.replace('_', " ");
    let kind = match namespace {
        "female" | "male" => Named::Gendered(namespace),
        "tag" => Named::Plain,
        "artist" => Named::Artist,
        "group" => Named::Group,
        "series" => Named::Series,
        "character" => Named::Character,
        _ => return None,
    };
    (!spaced.trim().is_empty()).then_some((kind, spaced))
}

fn ungendered(tag: &str) -> &str {
    tag.strip_prefix("female:").or_else(|| tag.strip_prefix("male:")).unwrap_or(tag)
}

fn holds(list: &[String], name: &str) -> bool {
    list.iter().any(|item| item.to_lowercase() == name)
}

/// Whether a work carries exactly what a namespaced term names.
fn carries(tags: &Tags, kind: &Named<'_>, name: &str) -> bool {
    match kind {
        Named::Gendered(gender) => holds(&tags.tags, &format!("{gender}:{name}")),
        Named::Plain => tags.tags.iter().any(|t| ungendered(t) == t && t.to_lowercase() == name),
        Named::Artist => holds(&tags.artists, name),
        Named::Group => holds(&tags.groups, name),
        Named::Series => holds(&tags.series, name),
        Named::Character => holds(&tags.characters, name),
    }
}

fn every_name(tags: &Tags) -> impl Iterator<Item = &str> {
    tags.tags
        .iter()
        .map(|t| ungendered(t))
        .chain(tags.artists.iter().map(String::as_str))
        .chain(tags.groups.iter().map(String::as_str))
        .chain(tags.series.iter().map(String::as_str))
        .chain(tags.characters.iter().map(String::as_str))
}

/// Whether a downloaded work answers what the reader typed.
///
/// Every included term must match, and no excluded one may. A bare word is
/// looked for inside tags and names in hitomi's words, and the reader's own
/// words inside the title and `#number`, so a Korean title is still found
/// by the Korean the dictionary would have translated. An exclusion removes
/// only an exact tag or name: `-big` leaves `big breasts` alone. A work
/// whose tags are not known is matched by title and number alone and is
/// never removed by an exclusion, since nobody knows what it carries.
pub(crate) fn finds(terms: &[Term], work: &Listed) -> bool {
    let tags = match &work.tagged {
        Tagged::Known(tags) => Some(tags),
        Tagged::Unread | Tagged::Unavailable => None,
    };
    let label =
        format!("{} #{}", work.title.as_deref().unwrap_or_default(), work.id).to_lowercase();
    terms.iter().all(|term| {
        let used = term.used.to_lowercase();
        if term.excluded {
            return !tags.is_some_and(|tags| match named(&used) {
                Some((kind, name)) => carries(tags, &kind, &name),
                None => every_name(tags).any(|n| n.to_lowercase() == used),
            });
        }
        match named(&used) {
            Some((kind, name)) => tags.is_some_and(|tags| carries(tags, &kind, &name)),
            None => {
                let in_tags = tags
                    .is_some_and(|tags| every_name(tags).any(|n| n.to_lowercase().contains(&used)));
                in_tags || in_title(&term.input, &label)
            }
        }
    })
}

fn in_title(input: &str, label: &str) -> bool {
    let words = input.strip_prefix('-').unwrap_or(input).to_lowercase();
    let mut words = words.split_whitespace().peekable();
    words.peek().is_some() && words.all(|word| label.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(id: i32, title: &str, tags: &[&str]) -> Listed {
        Listed {
            id,
            title: Some(title.into()),
            tagged: Tagged::Known(Tags {
                tags: tags.iter().map(|t| t.to_string()).collect(),
                artists: vec!["pallomi".into()],
                groups: vec!["circle ab".into()],
                series: vec!["lantern archive".into()],
                characters: vec!["mira tamsin".into()],
            }),
        }
    }

    fn untagged(id: i32, title: &str) -> Listed {
        Listed { id, title: Some(title.into()), tagged: Tagged::Unread }
    }

    fn found(query: &str, works: &[Listed]) -> Vec<i32> {
        let (terms, _) = crate::api::asked_for(query);
        works.iter().filter(|w| finds(&terms, w)).map(|w| w.id).collect()
    }

    #[test]
    fn a_namespaced_term_matches_that_exact_tag_or_name() {
        let works = [
            work(1, "One", &["female:glasses"]),
            work(2, "Two", &["glasses"]),
            work(3, "Three", &["female:big glasses"]),
        ];
        assert_eq!(found("female:glasses", &works), vec![1]);
        assert_eq!(found("tag:glasses", &works), vec![2], "tag: reads the plain tag only");
        assert_eq!(found("artist:pallomi", &works), vec![1, 2, 3]);
        assert_eq!(found("artist:pallo", &works), Vec::<i32>::new());
        assert_eq!(found("series:lantern_archive", &works), vec![1, 2, 3]);
        assert_eq!(found("character:mira_tamsin group:circle_ab", &works), vec![1, 2, 3]);
    }

    #[test]
    fn a_bare_word_is_found_inside_tags_and_names() {
        let works = [work(1, "One", &["female:big breasts"]), work(2, "Two", &["glasses"])];
        assert_eq!(found("breasts", &works), vec![1]);
        assert_eq!(found("archive", &works), vec![1, 2], "names count too");
    }

    #[test]
    fn a_korean_word_finds_the_tag_the_dictionary_translates_it_to() {
        let works = [work(1, "One", &["female:big breasts"]), work(2, "Two", &["glasses"])];
        assert_eq!(found("거유", &works), vec![1]);
        assert_eq!(found("안경", &works), vec![2]);
    }

    #[test]
    fn a_korean_title_is_found_by_its_own_word_whether_tags_are_known_or_not() {
        let works = [work(1, "안경 선배", &["female:big breasts"]), untagged(2, "안경 후배")];
        assert_eq!(found("안경", &works), vec![1, 2]);
    }

    #[test]
    fn an_exclusion_removes_only_an_exact_tag() {
        let works = [
            work(1, "One", &["female:big breasts"]),
            work(2, "Two", &["glasses"]),
            work(3, "Three", &["female:big breasts", "glasses"]),
        ];
        assert_eq!(found("archive -glasses", &works), vec![1]);
        assert_eq!(found("archive -big", &works), vec![1, 2, 3], "-big is not big breasts");
        assert_eq!(found("archive -big_breasts", &works), vec![1, 2, 3], "bare words keep _");
        assert_eq!(found("archive -female:big_breasts", &works), vec![2]);
        assert_eq!(found("archive -tag:glasses", &works), vec![1]);
        assert_eq!(found("archive -artist:pallomi", &works), Vec::<i32>::new());
    }

    #[test]
    fn exclusions_alone_filter_the_whole_list() {
        let works = [work(1, "One", &["glasses"]), work(2, "Two", &["stockings"])];
        assert_eq!(found("-glasses", &works), vec![2]);
    }

    #[test]
    fn a_work_with_unknown_tags_is_never_removed_by_an_exclusion() {
        let works = [work(1, "Same title", &["glasses"]), untagged(2, "Same title")];
        assert_eq!(found("same -glasses", &works), vec![2]);
        assert_eq!(found("female:glasses", &[untagged(3, "female:glasses")]), Vec::<i32>::new());
    }

    #[test]
    fn a_title_word_and_a_tag_combine() {
        let works = [
            work(1, "Summer Story", &["glasses"]),
            work(2, "Winter Story", &["glasses"]),
            work(3, "Summer Story", &["stockings"]),
        ];
        assert_eq!(found("summer glasses", &works), vec![1]);
    }

    #[test]
    fn a_number_is_found_with_or_without_its_hash() {
        let works = [work(123, "One", &[]), work(456, "Two", &[])];
        assert_eq!(found("123", &works), vec![123]);
        assert_eq!(found("#123", &works), vec![123]);
        assert_eq!(found("#12", &works), vec![123]);
    }
}
