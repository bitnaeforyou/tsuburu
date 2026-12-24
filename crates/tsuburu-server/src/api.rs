//! JSON API.
//!
//! 브라우저는 hitomi를 직접 보지 않는다. 여기서 내려가는 것은 카드 한 장에
//! 수백 바이트짜리 요약과 프록시 경로뿐이다.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::error::ApiError;
use crate::state::AppState;

use crate::MAX_LIMIT;
const MAX_CARDS: usize = 50;

#[derive(Debug, Deserialize)]
pub struct SearchParams {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// `date`(기본), `today`, `week`, `month`, `year`.
    #[serde(default)]
    pub sort: Option<String>,
    /// `korean`, `japanese`, `english` 등. 없으면 전체.
    #[serde(default)]
    pub language: Option<String>,
    /// `doujinshi`, `manga`, `artistcg` 등. 없으면 전체.
    #[serde(default)]
    pub kind: Option<String>,
    /// `default` (the sort's own order) or `asc` (smallest number first).
    #[serde(default)]
    pub order: Option<String>,
}

/// The order a request asked for, by the name the API gives it.
pub(crate) fn parse_order(said: Option<&str>) -> Result<tsuburu_hitomi::Order, ApiError> {
    match said {
        None | Some("default") => Ok(tsuburu_hitomi::Order::BySort),
        Some("asc") => Ok(tsuburu_hitomi::Order::LowestIdFirst),
        Some(other) => Err(ApiError::bad_request(format!("unknown order `{other}`"))),
    }
}

fn default_limit() -> usize {
    25
}

/// A language or kind filter as the API was given it: absent, empty and `all`
/// are no filter, and anything else has to be a word hitomi could use in a
/// list's file name.
pub(crate) fn list_filter(said: Option<String>, what: &str) -> Result<Option<String>, ApiError> {
    match said {
        None => Ok(None),
        Some(word) if word.is_empty() || word == "all" => Ok(None),
        Some(word) if tsuburu_hitomi::nozomi::is_list_word(&word) => Ok(Some(word)),
        Some(_) => Err(ApiError::bad_request(format!("not a {what} hitomi lists"))),
    }
}

#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub total: usize,
    pub ids: Vec<i32>,
    /// 입력의 각 낱말이 무엇으로 바뀌었는지. 화면이 이것을 그대로 보여준다.
    ///
    /// 한국어 사전은 태그를 잘 덮지만 작가 이름은 거의 덮지 못한다. 조용히
    /// 치환하면 작가 검색이 빈손으로 돌아올 때 "안 되는 기능"이 아니라
    /// "고장난 앱"으로 보인다(스펙 4.2절).
    pub terms: Vec<tsuburu_korean::Term>,
    /// Whether the first screen's tags narrowed this, so the screen can say
    /// why it is not showing everything.
    pub narrowed: bool,
}

/// Forgets what has already been read from hitomi.
///
/// Answering a search out of this process is what makes paging through one
/// instant, and is also why a list looked at an hour ago is the list as it
/// was an hour ago. A reader who wants to see what has been posted since
/// says so here, and the next search is asked of hitomi.
pub async fn refresh(State(state): State<Arc<AppState>>) -> StatusCode {
    state.forget_fetched().await;
    StatusCode::NO_CONTENT
}

/// What hitomi is asked, and what each of the reader's words became.
///
/// Both the searching and the hunt that fills the dialogue index start here,
/// and they were the same six lines twice - which is how they came to cap
/// their limits differently without anyone noticing.
pub(crate) fn asked_for(written: &str) -> (Vec<tsuburu_korean::Term>, tsuburu_hitomi::Query) {
    let terms = tsuburu_korean::translate(tsuburu_korean::Dictionary::embedded(), written);
    let query = tsuburu_hitomi::Query {
        include: terms.iter().filter(|t| !t.excluded).map(|t| t.used.to_lowercase()).collect(),
        exclude: terms.iter().filter(|t| t.excluded).map(|t| t.used.to_lowercase()).collect(),
    };
    (terms, query)
}

pub async fn search(
    State(state): State<Arc<AppState>>,
    Query(params): Query<SearchParams>,
) -> Result<Json<SearchResponse>, ApiError> {
    // 한국어를 hitomi가 아는 영어로 보정한다. 사전에 없으면 입력 그대로 쓴다.
    let (mut terms, query) = asked_for(&params.q);

    let sort = match params.sort.as_deref() {
        None | Some("") => tsuburu_hitomi::Sort::Date,
        Some(name) => tsuburu_hitomi::Sort::parse(name)
            .ok_or_else(|| ApiError::bad_request(format!("unknown sort `{name}`")))?,
    };
    let filters = tsuburu_hitomi::Filters {
        language: list_filter(params.language, "language")?,
        kind: list_filter(params.kind, "kind")?,
    };

    // 검색어가 없어도 필터나 정렬만으로 둘러볼 수 있다. 다만 제외어만 준 것은
    // 무엇을 빼야 할 대상인지가 없으므로 요청이 성립하지 않는다.
    if query.include.is_empty() && !query.exclude.is_empty() {
        return Err(ApiError::bad_request("exclusions need at least one term to exclude from"));
    }
    let order = parse_order(params.order.as_deref())?;
    if order == tsuburu_hitomi::Order::LowestIdFirst {
        // Popularity is a ranking, and browsing everything by number would
        // mean reading the whole of hitomi's list.
        if !sort.is_date() {
            return Err(ApiError::bad_request("lowest number first only goes with newest first"));
        }
        if query.include.is_empty() {
            return Err(ApiError::bad_request("lowest number first needs something to search for"));
        }
    }

    let limit = params.limit.clamp(1, MAX_LIMIT);
    let version = state.version().await?;
    let hidden = state.hidden().await;
    // Only browsing is narrowed, and asking for the set costs every tag's
    // list the first time - not something a search should wait for.
    let home = if query.include.is_empty() { state.home().await } else { None };
    let page = tsuburu_hitomi::search_page(
        state.fetcher.as_ref(),
        &state.cfg,
        &version,
        &tsuburu_hitomi::SearchRequest {
            query: &query,
            filters: &filters,
            sort,
            order,
            offset: params.offset,
            limit,
            hidden: &hidden,
            within: home.as_deref(),
        },
    )
    .await?;

    if page.total == 0 {
        offer_meant(&state, &mut terms).await;
    }
    let narrowed = home.is_some();
    Ok(Json(SearchResponse { total: page.total, ids: page.ids, terms, narrowed }))
}

/// How many dictionary candidates one empty search may ask hitomi about.
///
/// Each costs up to three small requests the first time any search asks,
/// the same ones the suggestion list asks and writes down, and nothing after.
const MEANT_ASKED: usize = 4;

/// How many candidates one misspelt term contributes to [`MEANT_ASKED`].
const MEANT_PER_TERM: usize = 2;

/// The longest an empty search waits for hitomi to confirm a candidate.
///
/// The empty page was instant before it offered anything, and each length
/// request may retry for far longer than a reader waits for "no results".
/// Past this the page comes back with no offer, and nothing half-answered
/// is written down.
const MEANT_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Fills [`tsuburu_korean::Term::meant`] for the terms whose likely tag
/// hitomi confirms it keeps, under the namespace typed, with works in it.
///
/// The dictionary proposes and hitomi decides: its English words carry no
/// namespace and include series and character names, so offering one
/// unchecked could send the reader on to a second empty page. A term whose
/// candidates hitomi does not confirm, or could not be asked about, is
/// offered nothing, and so is an excluded term: a tag hitomi does not keep
/// excludes nothing, so excluding the one it does keep cannot fill the page.
async fn offer_meant(state: &Arc<AppState>, terms: &mut [tsuburu_korean::Term]) {
    let dictionary = tsuburu_korean::Dictionary::embedded();
    let mut candidates: Vec<(usize, String)> = Vec::new();
    for (at, term) in terms.iter().enumerate() {
        if term.translated || term.excluded {
            continue;
        }
        for candidate in dictionary.meant(&term.used, MEANT_PER_TERM) {
            if candidates.len() < MEANT_ASKED {
                candidates.push((at, candidate));
            }
        }
    }
    if candidates.is_empty() {
        return;
    }
    let mut words: Vec<String> = candidates
        .iter()
        .filter_map(|(_, candidate)| listed_as(candidate).map(|(_, word)| word))
        .collect();
    words.sort_unstable();
    words.dedup();
    let Ok((under, _)) = tokio::time::timeout(MEANT_WAIT, looked_up(state, &words, &[])).await
    else {
        tracing::debug!("hitomi did not confirm a did-you-mean tag in time");
        return;
    };

    for (at, candidate) in candidates {
        let Some((about, word)) = listed_as(&candidate) else { continue };
        let kept = under
            .get(&word)
            .is_some_and(|lists| lists.iter().any(|(held, works)| *held == about && *works > 0));
        if kept && terms[at].meant.is_none() {
            terms[at].meant = Some(candidate);
        }
    }
}

/// The namespace and word a typed tag is written down under by [`words`]:
/// `female:big_breasts` is `("female", "big breasts")`, and `tag:` is the
/// bare word, which hitomi keeps about nobody.
fn listed_as(typed: &str) -> Option<(&'static str, String)> {
    let (namespace, word) = typed.split_once(':')?;
    let about = ABOUT.into_iter().find(|about| match *about {
        "" => namespace == "tag",
        about => namespace == about,
    })?;
    Some((about, word.replace('_', " ")))
}

/// 결과 그리드에 그릴 최소 정보.
///
/// Read back as well as written: a card kept from the last run is parsed out
/// of the library again rather than fetched.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Card {
    pub id: i32,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub language: Option<String>,
    pub pages: usize,
    /// Who drew it, where that is known: hitomi writes "N/A" when it is not,
    /// which is not a name and is not shown as one.
    pub artists: Vec<String>,
    /// Who published it, for the works that name a group and nobody else.
    pub groups: Vec<String>,
    pub tags: Vec<String>,
    /// 이 서버의 썸네일 프록시 경로. 브라우저는 hitomi를 직접 보지 않는다.
    pub thumbnail: Option<String>,
    /// Whether hitomi still lists it. `None` until the list has been read,
    /// and never believed from a kept row: whether a work is still listed is
    /// this run's question.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub listed: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CardsParams {
    /// 쉼표로 구분된 갤러리 ID 목록.
    pub ids: String,
    /// What to say the tags in. hitomi's vocabulary is English, and the
    /// dictionary that lets a Korean reader search in Korean can say them
    /// back the same way. Anything else, or a tag it does not know, is left
    /// as hitomi wrote it.
    #[serde(default)]
    pub lang: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WordsParams {
    /// What has been typed so far.
    #[serde(default)]
    pub q: String,
    /// What to show them as; see [`CardsParams::lang`].
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default = "default_words")]
    pub limit: usize,
}

fn default_words() -> usize {
    12
}

#[derive(Debug, Serialize)]
pub struct Word {
    /// hitomi's own word, which is what the search is made of.
    pub used: String,
    /// What to put on the screen.
    pub shown: String,
    /// How many works hitomi lists under it, where that is known. The list
    /// is ordered by this, so the common reading of a word comes first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub works: Option<usize>,
}

/// The namespaces a tag can be about, and the bare form for the ones that
/// are about nobody.
///
/// hitomi keeps `female:blowjob` and `male:blowjob` as separate lists with
/// separate works in them, so offering one `blowjob` offers a search the
/// reader did not mean. Which of the three a word has is not written down
/// anywhere; it is asked, once, and then kept.
const ABOUT: [&str; 3] = ["female", "male", ""];

/// How many words are taken from the dictionary before their variants are
/// looked up.
///
/// Wide, because most of what the dictionary offers for two letters is a
/// series or a character rather than a tag, and those fall away. A word only
/// costs requests the first time anybody is offered it.
const ASKED_ABOUT: usize = 16;

/// What one word's lists were found to be: a namespace and how many works.
type Under = Vec<(String, usize)>;

/// Words the reader might have meant, while they are still typing one.
///
/// Three sources, because hitomi publishes no list of its own vocabulary
/// that can be searched by prefix - its indexes are keyed by hash:
///
/// - **tags** come from the same dictionary that lets them search in Korean,
///   so this needs nothing imported and works on a phone;
/// - **artists** come from the works this machine has already drawn, which
///   is the only record of who draws for hitomi that a fresh install has;
/// - **everything** comes from the metadata snapshot where one was imported.
///
/// What each one is then measured against is hitomi itself: one small
/// request per list says whether it carries it and how many works it has,
/// which is what puts the reading somebody meant at the top. The answers are
/// written down, so that cost is paid once per word rather than per letter.
pub async fn words(
    State(state): State<Arc<AppState>>,
    Query(params): Query<WordsParams>,
) -> Json<Vec<Word>> {
    let typed = params.q.trim().to_lowercase();
    let limit = params.limit.clamp(1, 50);
    if typed.is_empty() {
        return Json(Vec::new());
    }
    let dictionary = tsuburu_korean::Dictionary::embedded();
    let korean = params.lang.as_deref() == Some("ko");

    let mut said: HashMap<String, String> = HashMap::new();
    let mut wanted: Vec<String> = Vec::new();
    for found in dictionary.suggest(&typed, ASKED_ABOUT) {
        said.insert(found.used.clone(), found.korean);
        wanted.push(found.used);
    }
    let names = named_locally(&state, &typed);

    let (under, unsure) = looked_up(&state, &wanted, &names).await;

    let mut found: Vec<(u8, usize, Word)> = Vec::new();
    for word in &wanted {
        // hitomi could not be asked, so nothing is known about who this word
        // is about. Offering it plain is what this did before it learned to
        // ask; offering nothing at all is the search box going empty because
        // the network faltered.
        if unsure.contains(word) && under.get(word).is_none_or(Vec::is_empty) {
            let shown = if korean {
                said.get(word).cloned().unwrap_or_else(|| word.clone())
            } else {
                word.clone()
            };
            found.push((
                rank_of(&typed, word, &shown),
                0,
                Word { used: word.replace(' ', "_"), shown, works: None },
            ));
            continue;
        }
        for (about, works) in under.get(word).into_iter().flatten() {
            // Underscores, so the term survives being cut at whitespace on
            // its way back in through the search box.
            let used = if about.is_empty() {
                word.clone()
            } else {
                format!("{about}:{}", word.replace(' ', "_"))
            };
            let shown = match (korean, about.is_empty()) {
                (false, _) => used.clone(),
                (true, true) => said.get(word).cloned().unwrap_or_else(|| word.clone()),
                (true, false) => {
                    format!("{about}:{}", said.get(word).cloned().unwrap_or_else(|| word.clone()))
                }
            };
            found.push((
                rank_of(&typed, word, &shown),
                *works,
                Word { used, shown, works: Some(*works) },
            ));
        }
    }
    for (namespace, name) in &names {
        let used = format!("{namespace}:{}", name.replace(' ', "_"));
        let held = format!("{namespace}:{name}");
        let Some(works) = under.get(&held).and_then(|u| u.first().map(|(_, n)| *n)) else {
            continue;
        };
        found.push((
            rank_of(&typed, name, &used),
            works,
            Word { used: used.clone(), shown: used, works: Some(works) },
        ));
    }

    // Prefix before substring, then whichever hitomi has more of.
    found.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.used.cmp(&b.2.used)));
    found.dedup_by(|a, b| a.2.used == b.2.used);
    Json(found.into_iter().take(limit).map(|(_, _, word)| word).collect())
}

/// What was typed at the front beats what was typed in the middle: somebody
/// typing `bl` means a word that begins with it.
///
/// The namespace is not part of what they typed - nobody starts a search
/// with `female:` - so the word is what is measured, in either language.
fn rank_of(typed: &str, word: &str, shown: &str) -> u8 {
    let bare = |said: &str| said.rsplit(':').next().unwrap_or(said).to_string();
    u8::from(!bare(word).starts_with(typed) && !bare(shown).starts_with(typed))
}

/// Aborts the tasks it holds when dropped; aborting a finished one does
/// nothing.
struct AbortOnDrop(Vec<tokio::task::AbortHandle>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// What hitomi carries each of these under, from what is already written
/// down, and by asking about the rest.
async fn looked_up(
    state: &Arc<AppState>,
    words: &[String],
    names: &[(String, String)],
) -> (HashMap<String, Under>, std::collections::HashSet<String>) {
    let mut known: HashMap<String, Under> = HashMap::new();
    let store = state.store.as_ref();
    let asking: Vec<String> = words
        .iter()
        .cloned()
        .chain(names.iter().map(|(namespace, name)| format!("{namespace}:{name}")))
        .collect();

    if let Some(store) = store
        && let Ok(rows) = store.known_words(&asking)
    {
        for (word, json) in rows {
            if let Ok(under) = serde_json::from_str::<Under>(&json) {
                known.insert(word, under);
            }
        }
    }

    // One task per list that nobody has asked about yet.
    let mut asked = Vec::new();
    for word in words.iter().filter(|word| !known.contains_key(*word)) {
        for about in ABOUT {
            let state = Arc::clone(state);
            let (word, about) = (word.clone(), about.to_string());
            asked.push(tokio::spawn(async move {
                let name = if about.is_empty() { word.clone() } else { format!("{about}:{word}") };
                let works = tsuburu_hitomi::works_under(
                    state.fetcher.as_ref(),
                    &state.cfg,
                    "tag",
                    &name,
                    "all",
                )
                .await;
                (word, about, works)
            }));
        }
    }
    for (namespace, name) in names {
        let held = format!("{namespace}:{name}");
        if known.contains_key(&held) {
            continue;
        }
        let state = Arc::clone(state);
        let (namespace, name) = (namespace.clone(), name.clone());
        asked.push(tokio::spawn(async move {
            let works = tsuburu_hitomi::works_under(
                state.fetcher.as_ref(),
                &state.cfg,
                &namespace,
                &name,
                "all",
            )
            .await;
            (format!("{namespace}:{name}"), namespace, works)
        }));
    }

    // A caller that stops waiting, as an empty search does after
    // [`MEANT_WAIT`], takes the questions still out with it.
    let _abort = AbortOnDrop(asked.iter().map(tokio::task::JoinHandle::abort_handle).collect());

    let mut learned: HashMap<String, Under> = HashMap::new();
    // Words hitomi was asked about and did not answer. "It has none" and
    // "it did not say" arrive at the same place and must not be read as the
    // same thing: one is worth remembering and the other would hide the word
    // from every later search on this machine.
    let mut unsure: std::collections::HashSet<String> = std::collections::HashSet::new();
    for task in asked {
        let Ok((word, about, answer)) = task.await else { continue };
        let entry = learned.entry(word.clone()).or_default();
        match answer {
            tsuburu_hitomi::Under::Works(works) if works > 0 => entry.push((about, works)),
            tsuburu_hitomi::Under::Works(_) | tsuburu_hitomi::Under::Nothing => {}
            tsuburu_hitomi::Under::Unknown => {
                unsure.insert(word);
            }
        }
    }

    if let Some(store) = store {
        let written: Vec<(String, String)> = learned
            .iter()
            .filter(|(word, _)| !unsure.contains(*word))
            .filter_map(|(word, under)| Some((word.clone(), serde_json::to_string(under).ok()?)))
            .collect();
        if let Err(err) =
            store.learn_words(written.iter().map(|(word, json)| (word.as_str(), json.as_str())))
        {
            tracing::debug!(%err, "could not write down what a word is");
        }
    }
    known.extend(learned);
    (known, unsure)
}

/// Artists, series, groups and characters the reader may be typing.
///
/// Three places know a name, in the order they are trusted. The vocabulary
/// built into this binary covers hitomi as it stood when the release was
/// made, which is the only thing a fresh install has - hitomi publishes
/// nothing that can be searched by prefix. A snapshot the reader imported
/// is newer than that where there is one. What they have already read
/// covers whoever appeared after the release went out.
fn named_locally(state: &AppState, typed: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (namespace, name) in
        tsuburu_vocabulary::Vocabulary::embedded().named_like(typed, ASKED_ABOUT)
    {
        out.push((namespace.to_string(), name.to_string()));
    }
    // The two that follow hold names with spaces in them too, and what was
    // typed reached here through a box that cuts at every space.
    let typed = &typed.replace('_', " ");
    if let Some(meta) = state.meta.as_ref() {
        for (namespace, name) in meta.named_like(typed, ASKED_ABOUT) {
            if !out.iter().any(|(_, held)| *held == name) {
                out.push((namespace, name));
            }
        }
    }
    if let Some(store) = state.store.as_ref()
        && let Ok(cards) = store.kept_cards()
    {
        for json in cards {
            let Ok(kept) = serde_json::from_str::<Remembered>(&json) else { continue };
            for artist in kept.card.artists {
                let name = artist.to_lowercase();
                if name.contains(typed) && !out.iter().any(|(_, held)| *held == name) {
                    out.push(("artist".into(), name));
                }
            }
        }
    }
    out.truncate(ASKED_ABOUT);
    out
}

/// Says the tags in the reader's language where the dictionary knows them.
///
/// Saying them can bring two together: `female:corruption` and
/// `female:mind break` are both `female:타락`. Two of the same word is not
/// something a reader can tell apart, so only the first is kept - and a list
/// that repeats itself is one the page cannot draw at all, because the tags
/// are what the chips are keyed by.
fn said_in(lang: Option<&str>, tags: &mut Vec<String>) {
    if lang != Some("ko") {
        return;
    }
    let dictionary = tsuburu_korean::Dictionary::embedded();
    let mut said = std::collections::HashSet::with_capacity(tags.len());
    tags.retain_mut(|tag| {
        if let Some(korean) = dictionary.korean_for(tag) {
            *tag = korean;
        }
        said.insert(tag.clone())
    });
}

pub async fn cards(
    State(state): State<Arc<AppState>>,
    Query(params): Query<CardsParams>,
) -> Result<Json<Vec<Card>>, ApiError> {
    let ids: Vec<i32> = params
        .ids
        .split(',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.trim().parse().ok())
        .take(MAX_CARDS)
        .collect();

    if ids.is_empty() {
        return Err(ApiError::bad_request("ids must contain at least one gallery id"));
    }

    // Reading hitomi's list of works is worth doing once and never worth
    // waiting for: the first page of results goes out without it.
    state.listing.warm(
        Arc::clone(&state.fetcher),
        state.cfg.sort_list_url(tsuburu_hitomi::Sort::Date, "all"),
    );

    let gg = state.gg().await?;
    let mut out = Vec::with_capacity(ids.len());

    // The local snapshot answers for anything it covers: no network, no
    // 200 KB gallery JSON per card.
    let snapshot: std::collections::HashMap<i32, Card> = match &state.meta {
        Some(meta) => meta
            .works(&ids)
            .unwrap_or_default()
            .into_iter()
            .map(|w| (w.id, card_from_work(w)))
            .collect(),
        None => Default::default(),
    };

    // 갤러리 메타는 최대 200 KB를 넘기도 하므로 동시 요청 수는 fetcher의
    // 세마포어가 조인다. 여기서는 순서를 유지한 채 모으기만 한다.
    let mut tasks = Vec::with_capacity(ids.len());
    for id in ids {
        // Older snapshot rows carry no thumbnail; their text is used as is
        // and the picture is fetched, falling back to text-only on failure.
        let fallback = snapshot.get(&id).cloned();
        if let Some(local) = &fallback
            && local.thumbnail.is_some()
        {
            tasks.push(CardTask::Ready(local.clone()));
            continue;
        }
        if let Some(cached) = state.cards.get(&id) {
            tasks.push(CardTask::Ready(cached));
            continue;
        }
        // Then what the last run learned. The memory cache above is gone the
        // moment the program closes, which on a phone is every time.
        if let Some(kept) = recall_card(&state, id) {
            state.cards.insert(id, kept.clone());
            tasks.push(CardTask::Ready(kept));
            continue;
        }
        let state = Arc::clone(&state);
        let gg = gg.clone();
        tasks.push(CardTask::Pending(
            tokio::spawn(async move { build_card(&state, &gg, id).await }),
            fallback,
        ));
    }

    // What had to be fetched, kept together at the end: one commit instead
    // of one per card.
    let mut fetched: Vec<Card> = Vec::new();
    for task in tasks {
        match task {
            CardTask::Ready(card) => out.push(card),
            CardTask::Pending(handle, fallback) => match handle.await {
                Ok(Ok(card)) => {
                    state.cards.insert(card.id, card.clone());
                    fetched.push(card.clone());
                    out.push(card);
                }
                // 한 장이 실패했다고 페이지 전체를 버리지 않는다.
                Ok(Err(err)) => {
                    tracing::warn!(%err, "card fetch failed");
                    if let Some(card) = fallback {
                        out.push(card);
                    }
                }
                Err(err) => tracing::warn!(%err, "card task panicked"),
            },
        }
    }

    keep_cards(&state, &fetched);

    // Said once the list has been read, and not guessed at before then.
    for card in &mut out {
        card.listed = state.listing.listed(card.id);
        // After the cache, never before it: what is kept is hitomi's own
        // vocabulary, so the same card can be handed to a reader of any
        // language.
        said_in(params.lang.as_deref(), &mut card.tags);
    }

    Ok(Json(out))
}

/// How long a remembered card is believed. A gallery's title, tags and page
/// count do not change once it is posted; the month is against the few that
/// are edited soon after, not against decay.
const REMEMBERED_FOR: Duration = Duration::from_secs(60 * 60 * 24 * 30);

#[derive(Serialize, Deserialize)]
struct Remembered {
    /// Seconds since the epoch, so a row written by another run can be aged.
    at: u64,
    card: Card,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Neither reading nor writing this is worth failing a request over: the card
/// is still there to be fetched.
fn recall_card(state: &AppState, id: i32) -> Option<Card> {
    let store = state.store.as_ref()?;
    let raw = store.remembered_card(id).ok().flatten()?;
    let kept: Remembered = serde_json::from_str(&raw).ok()?;
    let age = now().saturating_sub(kept.at);
    (age < REMEMBERED_FOR.as_secs()).then_some(kept.card)
}

/// Writes down the cards a page had to fetch, in one commit.
fn keep_cards(state: &AppState, cards: &[Card]) {
    let Some(store) = state.store.as_ref() else { return };
    let at = now();
    let written: Vec<(i32, String)> = cards
        .iter()
        .filter_map(|card| {
            let kept = Remembered { at, card: card.clone() };
            Some((card.id, serde_json::to_string(&kept).ok()?))
        })
        .collect();
    if written.is_empty() {
        return;
    }
    if let Err(err) = store.remember_cards(written.iter().map(|(id, json)| (*id, json.as_str()))) {
        tracing::debug!(%err, "could not remember the cards");
    }
}

/// The names among them, at most two: a result has room for that much.
fn named(artists: Vec<String>) -> Vec<String> {
    artists
        .into_iter()
        .filter(|name| !name.trim().is_empty() && !name.eq_ignore_ascii_case("N/A"))
        .take(2)
        .collect()
}

fn card_from_work(w: tsuburu_meta::Work) -> Card {
    Card {
        id: w.id,
        title: (!w.title.is_empty()).then_some(w.title),
        kind: (!w.kind.is_empty()).then_some(w.kind),
        language: (!w.language.is_empty()).then_some(w.language),
        pages: w.pages as usize,
        artists: named(w.artists),
        groups: named(w.groups),
        tags: w.tags.into_iter().take(8).collect(),
        thumbnail: w
            .thumbnail_hash
            .filter(|h| tsuburu_hitomi::is_image_hash(h))
            .map(|h| format!("/tn/{h}.avif")),
        listed: None,
    }
}

#[cfg(test)]
mod cover_tests {
    use super::card_from_work;

    /// A snapshot is a file somebody can hand over; its cover hashes become
    /// addresses the screen asks for, so only real hashes make it that far.
    #[test]
    fn a_snapshot_cover_that_is_not_a_hash_draws_no_cover() {
        let work = |hash: &str| tsuburu_meta::Work {
            id: 1,
            thumbnail_hash: Some(hash.to_owned()),
            ..tsuburu_meta::Work::default()
        };
        assert_eq!(card_from_work(work("../api/cards?ids=1&")).thumbnail, None);
        let hash = "0123456789abcdef".repeat(4);
        assert_eq!(card_from_work(work(&hash)).thumbnail, Some(format!("/tn/{hash}.avif")));
    }
}

#[cfg(test)]
mod said_tests {
    use super::said_in;

    /// Two tags hitomi keeps apart can be the same word in Korean. A work
    /// can carry both `female:corruption` and `female:mind break`,
    /// which are each `female:타락`, and a list with the same entry twice is
    /// one the reader cannot tell apart and the page cannot draw.
    #[test]
    fn two_tags_that_become_one_word_are_said_once() {
        let mut tags = vec![
            "female:corruption".to_string(),
            "female:big breasts".to_string(),
            "female:mind break".to_string(),
        ];
        said_in(Some("ko"), &mut tags);
        assert_eq!(tags.len(), 2, "said {tags:?}");
        assert_eq!(tags[0], "female:타락");
        assert_ne!(tags[1], "female:타락");
    }

    #[test]
    fn the_first_of_the_two_keeps_its_place() {
        let mut tags = vec![
            "female:big breasts".to_string(),
            "female:corruption".to_string(),
            "female:mind break".to_string(),
            "uncensored".to_string(),
        ];
        said_in(Some("ko"), &mut tags);
        assert_eq!(tags.len(), 3);
        assert_eq!(tags[1], "female:타락");
    }

    #[test]
    fn a_language_without_a_dictionary_is_left_as_it_is() {
        let mut tags = vec!["female:corruption".to_string(), "female:mind break".to_string()];
        said_in(Some("en"), &mut tags);
        assert_eq!(tags, vec!["female:corruption".to_string(), "female:mind break".to_string()]);
    }
}

#[cfg(test)]
mod card_tests {
    use super::{Card, Remembered, named};

    /// A card as the library's `cards` table holds it inside [`Remembered`].
    const KEPT_CARD: &str = r#"{"at":1700000000,"card":{"id":7,"title":"A title","kind":"manga","language":"korean","pages":12,"artists":["someone"],"groups":[],"tags":["female:glasses"],"thumbnail":"/tn/abc.avif"}}"#;

    fn card() -> Card {
        Card {
            id: 7,
            title: Some("A title".into()),
            kind: Some("manga".into()),
            language: Some("korean".into()),
            pages: 12,
            artists: vec!["someone".into()],
            groups: Vec::new(),
            tags: vec!["female:glasses".into()],
            thumbnail: Some("/tn/abc.avif".into()),
            listed: None,
        }
    }

    #[test]
    fn a_kept_card_is_written_in_the_format_the_cache_holds() {
        let kept = Remembered { at: 1_700_000_000, card: card() };
        assert_eq!(serde_json::to_string(&kept).unwrap(), KEPT_CARD);
    }

    #[test]
    fn a_kept_card_written_today_reads_back_as_the_same_card() {
        let kept: Remembered = serde_json::from_str(KEPT_CARD).unwrap();
        assert_eq!(kept.at, 1_700_000_000);
        let (read, want) = (kept.card, card());
        assert_eq!((read.id, read.pages, read.listed), (want.id, want.pages, want.listed));
        assert_eq!((read.title, read.kind, read.language), (want.title, want.kind, want.language));
        assert_eq!((read.artists, read.groups, read.tags), (want.artists, want.groups, want.tags));
        assert_eq!(read.thumbnail, want.thumbnail);
    }

    #[test]
    fn whether_a_card_is_listed_is_written_only_once_it_is_known() {
        let listed = Card { listed: Some(false), ..card() };
        let written = serde_json::to_value(&listed).unwrap();
        assert_eq!(written["listed"], false);
        assert!(serde_json::to_value(card()).unwrap().get("listed").is_none());
    }

    #[test]
    fn keeps_the_names_and_drops_what_is_not_one() {
        assert_eq!(named(vec!["pallomi".into()]), vec!["pallomi".to_string()]);
        assert!(named(vec!["N/A".into()]).is_empty());
        assert!(named(vec!["n/a".into(), "  ".into()]).is_empty());
        assert_eq!(named(vec!["N/A".into(), "pallomi".into()]), vec!["pallomi".to_string()]);
    }

    #[test]
    fn a_result_has_room_for_two() {
        let many = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        assert_eq!(named(many), vec!["a".to_string(), "b".to_string()]);
    }
}

enum CardTask {
    Ready(Card),
    Pending(tokio::task::JoinHandle<Result<Card, tsuburu_hitomi::GalleryFetchError>>, Option<Card>),
}

async fn build_card(
    state: &AppState,
    gg: &tsuburu_hitomi::GgMap,
    id: i32,
) -> Result<Card, tsuburu_hitomi::GalleryFetchError> {
    let gallery = tsuburu_hitomi::fetch_gallery(state.fetcher.as_ref(), &state.cfg, id).await?;
    remember(state, id, &gallery);
    // URL을 실제로 만들어보고, 만들 수 있을 때만 경로를 내보낸다.
    //
    // A cover slot is upright. A picture on its side has to be blown up to
    // fill one, and the small thumbnail is 300 across - so those, and only
    // those, are asked for at the size that survives it.
    let thumbnail = gallery.files.first().and_then(|f| {
        let size = tsuburu_hitomi::Thumbnail::for_shape(f.width, f.height);
        tsuburu_hitomi::thumbnail_url(&state.cfg, gg, &f.hash, size).ok()?;
        Some(match size {
            tsuburu_hitomi::Thumbnail::Big => format!("/tn/wide/{}.avif", f.hash),
            tsuburu_hitomi::Thumbnail::Small => format!("/tn/{}.avif", f.hash),
        })
    });

    Ok(Card {
        id,
        title: gallery.title,
        kind: gallery.kind,
        language: gallery.language,
        pages: gallery.files.len(),
        artists: named(gallery.artists),
        groups: named(gallery.groups),
        tags: gallery.tags.into_iter().take(8).collect(),
        thumbnail,
        listed: None,
    })
}

/// The reader's view of a work that only exists on disk.
fn from_download(stored: tsuburu_downloads::Download) -> GalleryResponse {
    GalleryResponse {
        id: stored.id,
        title: stored.title,
        japanese_title: None,
        kind: stored.kind,
        language: stored.language,
        date: None,
        tags: Vec::new(),
        artists: Vec::new(),
        groups: Vec::new(),
        series: Vec::new(),
        characters: Vec::new(),
        pages: stored
            .pages
            .into_iter()
            .map(|p| Page {
                src: format!("/img/{}.{}", p.hash, p.ext),
                width: p.width,
                height: p.height,
            })
            .collect(),
    }
}

/// Notes which of a work's pages have no text yet.
///
/// The reader is about to pull those pages through the image proxy, and the
/// proxy can hand what it is already carrying to recognition. Pages that are
/// already stored are left out, so re-reading a work costs nothing.
async fn expect_unread_pages(state: &AppState, id: i32, gallery: &tsuburu_hitomi::Gallery) {
    let Some(grinder) = state.grinder.as_ref() else { return };
    if !grinder.settings().await.read_indexing {
        return;
    }
    let known: std::collections::HashSet<u16> = grinder
        .store()
        .text(id)
        .ok()
        .flatten()
        .map(|pages| pages.into_iter().map(|p| p.page).collect())
        .unwrap_or_default();
    let language = gallery.language.clone().unwrap_or_default();
    let waiting = gallery.files.iter().enumerate().filter_map(|(at, file)| {
        let page = u16::try_from(at).ok()?;
        (!known.contains(&page)).then(|| {
            (
                file.hash.clone(),
                crate::state::UnreadPage { gallery: id, page, language: language.clone() },
            )
        })
    });
    state.expect_pages(waiting).await;
}

/// Files a gallery fetched from hitomi into the local snapshot.
///
/// Failing to write is not worth failing the request over; the snapshot is
/// an optimisation, and the response is already in hand.
fn remember(state: &AppState, id: i32, gallery: &tsuburu_hitomi::Gallery) {
    let Some(meta) = state.meta.as_ref() else { return };
    let work = tsuburu_meta::Work {
        id,
        title: gallery.title.clone().unwrap_or_default(),
        kind: tsuburu_meta::normalized_kind(&gallery.kind.clone().unwrap_or_default()),
        language: gallery.language.clone().unwrap_or_default().to_lowercase(),
        artists: gallery.artists.clone(),
        groups: gallery.groups.clone(),
        series: gallery.series.clone(),
        characters: gallery.characters.clone(),
        tags: gallery.tags.clone(),
        published: None,
        pages: gallery.files.len() as u32,
        thumbnail_hash: gallery.files.first().map(|f| f.hash.clone()),
        exists: true,
    };
    if let Err(err) = meta.upsert(&work) {
        tracing::debug!(id, %err, "could not add the gallery to the snapshot");
    }
}

#[derive(Debug, Serialize)]
pub struct GalleryResponse {
    pub id: i32,
    pub title: Option<String>,
    pub japanese_title: Option<String>,
    pub kind: Option<String>,
    pub language: Option<String>,
    pub date: Option<String>,
    pub tags: Vec<String>,
    pub artists: Vec<String>,
    /// Who published it. Plenty of works carry a group and no artist at all,
    /// and those used to arrive with nobody's name on them.
    pub groups: Vec<String>,
    pub series: Vec<String>,
    pub characters: Vec<String>,
    pub pages: Vec<Page>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    /// 이 서버의 이미지 프록시 경로.
    pub src: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Deserialize)]
pub struct GalleryParams {
    /// What to say the tags in; see [`CardsParams::lang`].
    #[serde(default)]
    pub lang: Option<String>,
}

pub async fn gallery(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i32>,
    Query(params): Query<GalleryParams>,
) -> Result<Json<GalleryResponse>, ApiError> {
    let gallery = match tsuburu_hitomi::fetch_gallery(state.fetcher.as_ref(), &state.cfg, id).await
    {
        Ok(gallery) => gallery,
        // A downloaded work must open with hitomi unreachable; its page list
        // is on disk, which is all the reader needs.
        Err(err) => {
            return match crate::downloads::stored_gallery(&state, id) {
                Some(stored) => {
                    let mut response = from_download(stored);
                    said_in(params.lang.as_deref(), &mut response.tags);
                    Ok(Json(response))
                }
                None => Err(err.into()),
            };
        }
    };
    remember(&state, id, &gallery);
    expect_unread_pages(&state, id, &gallery).await;

    let pages = gallery
        .files
        .iter()
        .map(|f| Page {
            src: format!("/img/{}.{}", f.hash, tsuburu_hitomi::image::image_extension(f)),
            width: f.width,
            height: f.height,
        })
        .collect();

    let mut tags = gallery.tags;
    said_in(params.lang.as_deref(), &mut tags);

    Ok(Json(GalleryResponse {
        id,
        title: gallery.title,
        japanese_title: gallery.japanese_title,
        kind: gallery.kind,
        language: gallery.language,
        date: gallery.date,
        tags,
        artists: gallery.artists,
        groups: gallery.groups,
        characters: gallery.characters,
        series: gallery.series,
        pages,
    }))
}
