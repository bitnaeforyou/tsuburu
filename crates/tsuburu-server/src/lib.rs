//! localhost에서 도는 HTTP 서버.

pub mod api;
pub mod artists;
pub mod assets;
pub mod boot;
pub mod corpus;
pub mod dialogue;
pub mod downloads;
pub mod error;
pub mod grinder;
pub mod guard;
pub mod handoff;
pub mod keywords;
pub mod launch_key;
pub mod library;
pub mod listed;
pub mod meta;
pub mod proxy;
pub mod quit;
pub mod similar;
pub mod state;
pub mod traces;
pub mod update;

use axum::Router;
use axum::routing::{delete, get, post, put};
use std::sync::Arc;
use tower_http::trace::TraceLayer;

pub use state::AppState;

/// 한 번에 그릴 수 있는 결과 수. 상한을 두지 않으면 클라이언트가 수천 개를
/// 한꺼번에 요청해 hitomi에 그대로 부하가 간다.
pub const MAX_LIMIT: usize = 100;

/// A packed shard is smaller than what it unpacks to, and no more than that
/// is taken in.
const SHARD_UPLOAD_LIMIT: usize = tsuburu_dialogue::shard::UNPACKED_LIMIT as usize;

/// The whole interface and API.
///
/// `reach` is what the person who started it chose: a program on their
/// machine, or a server on a network. It decides whether a request arriving
/// under a name is somebody's proxy or somebody's trick.
pub fn router(state: Arc<AppState>, reach: guard::Reach) -> Router {
    router_with_allowed_hosts(state, reach, guard::AllowedHosts::default())
}

/// [`router`] for a server that also answers to `allowed_hosts` when `reach`
/// is [`guard::Reach::Network`]; see [`guard::AllowedHosts`].
pub fn router_with_allowed_hosts(
    state: Arc<AppState>,
    reach: guard::Reach,
    allowed_hosts: guard::AllowedHosts,
) -> Router {
    let admission = guard::Admission { reach, allowed_hosts };
    Router::new()
        .route("/api/search", get(api::search))
        .route("/api/cards", get(api::cards))
        .route("/api/words", get(api::words))
        .route("/api/refresh", post(api::refresh))
        .route("/api/gallery/{id}", get(api::gallery))
        .route("/api/favorites", get(library::list_favorites))
        .route("/api/favorites/{id}", put(library::add_favorite).delete(library::remove_favorite))
        .route("/api/folders", get(library::list_folders).post(library::add_folder))
        .route("/api/folders/name/{name}", delete(library::remove_folder))
        .route("/api/folders/{id}", put(library::set_folder))
        .route("/api/history", get(library::list_history).delete(library::clear_history))
        .route("/api/kept", get(library::kept_cards).delete(library::forget_kept_cards))
        .route("/api/hidden", get(library::hidden_tags).put(library::set_hidden_tags))
        .route("/api/home", get(library::home_tags).put(library::set_home_tags))
        .route("/api/history/{id}", put(library::record_progress))
        .route("/api/traces", get(traces::all))
        .route(
            "/api/traces/searches",
            post(traces::remember_search).delete(traces::forget_searches),
        )
        .route("/api/traces/results", put(traces::keep_results))
        .route("/api/traces/scroll", put(traces::mark_scroll))
        .route(
            "/api/traces/import",
            post(traces::take_in)
                .layer(axum::extract::DefaultBodyLimit::max(traces::IMPORT_BODY_LIMIT)),
        )
        .route("/api/artists/following", get(artists::following))
        .route("/api/artists/{name}", get(artists::works))
        .route("/api/series/{name}", get(artists::series))
        .route("/api/artists/{name}/follow", put(artists::follow).delete(artists::unfollow))
        .route("/api/keywords/search", get(keywords::search))
        .route("/api/keywords/{id}", get(keywords::of))
        .route("/api/keywords/{id}/near", get(keywords::near))
        .route("/api/meta/status", get(meta::status))
        .route("/api/meta/search", get(meta::search))
        .route("/api/dialogue/status", get(dialogue::status))
        .route("/api/dialogue/corpus", get(dialogue::corpus_state).post(dialogue::fetch_corpus))
        .route("/api/dialogue/settings", put(dialogue::update_settings))
        .route("/api/dialogue/search", get(dialogue::search))
        .route("/api/dialogue/phrase", get(dialogue::phrase))
        .route("/api/dialogue/pack", get(dialogue::get_embedder).put(dialogue::set_embedder))
        .route("/api/dialogue/pack/check", get(dialogue::check_pack))
        .route("/api/update", get(update::state))
        .route("/api/update/check", post(update::check))
        .route("/api/update/apply", post(update::apply))
        .route("/api/update/allow", post(update::allow))
        .route("/api/update/settings", put(update::set_settings))
        .route("/api/quit", get(quit::state).post(quit::ask).layer(axum::Extension(reach)))
        .route("/api/model", get(dialogue::get_model))
        .route("/api/model/enable", post(dialogue::enable_model))
        .route("/api/model/disable", post(dialogue::disable_model))
        .route("/api/dialogue/stored", get(dialogue::stored).delete(dialogue::forget_read))
        .route("/api/dialogue/stored/{id}", axum::routing::delete(dialogue::forget))
        .route("/api/dialogue/enqueue", post(dialogue::enqueue))
        .route("/api/dialogue/hunt", post(dialogue::hunt))
        .route("/api/dialogue/import-artifact", post(dialogue::import_artifact))
        .route("/api/dialogue/export", post(dialogue::export))
        .route("/api/dialogue/shards", get(dialogue::stored_shards))
        .route("/api/dialogue/shards/{name}", get(dialogue::download_shard))
        .route("/api/dialogue/shards/hand-over", post(dialogue::hand_over_shards))
        .route("/api/dialogue/old-shards", get(dialogue::old_shards))
        .route("/api/dialogue/old-shards/remove", post(dialogue::remove_old_shards))
        .route("/api/handoff", get(handoff::state).post(handoff::take))
        .route(
            "/api/dialogue/import",
            post(dialogue::import).layer(axum::extract::DefaultBodyLimit::max(SHARD_UPLOAD_LIMIT)),
        )
        .route("/api/downloads", get(downloads::list))
        .route("/api/downloads/search", get(downloads::find))
        .route(
            "/api/downloads/{id}",
            post(downloads::start).get(downloads::status).delete(downloads::remove),
        )
        .route("/img/{file}", get(proxy::image))
        .route("/tn/{file}", get(proxy::thumbnail))
        .route("/tn/wide/{file}", get(proxy::wide_thumbnail))
        .fallback(assets::serve)
        .layer(axum::middleware::from_fn_with_state(admission, guard::only_this_machine))
        .layer(axum::middleware::map_response(guard::forbid_framing))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
