use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::time::Instant;
use tsuburu_fetch::{FetchConfig, HttpFetcher};
use tsuburu_hitomi::Config;
use tsuburu_server::guard::AllowedHosts;

mod console;

#[derive(Parser)]
#[command(name = "tsuburu", version, about = "A lightweight hitomi search client")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// 로그 상세도를 높인다.
    #[arg(short, long, global = true)]
    verbose: bool,
}

#[derive(Subcommand)]
enum Command {
    /// 로컬 서버를 띄우고 브라우저를 연다. 인자 없이 실행하면 이것이 기본이다.
    Serve {
        /// 0이면 비어 있는 포트를 자동으로 잡는다.
        #[arg(short, long, default_value_t = 8420)]
        port: u16,

        /// What to listen on. This machine only, unless you say otherwise -
        /// a container has to say `0.0.0.0`, because a port published out of
        /// one never reaches the loopback inside it.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        /// A name to answer to when listening on the network, besides any
        /// IP address and `localhost` - the name a reverse proxy forwards,
        /// for one. Repeat it or separate names with commas for more; names
        /// in `TSUBURU_ALLOW_HOSTS`, comma-separated, count too.
        /// Ignored when listening on loopback.
        #[arg(long = "allow-host", value_name = "NAME", value_delimiter = ',')]
        allow_hosts: Vec<String>,

        /// 브라우저를 자동으로 열지 않는다.
        #[arg(long)]
        no_open: bool,

        /// 배경에서 미리 받아둘 인덱스 깊이. 0이면 예열하지 않는다.
        #[arg(long, default_value_t = WARM_LEVELS)]
        warm_levels: usize,
    },
    /// 갤러리를 검색해 ID를 출력한다. `-태그`로 제외할 수 있다.
    Search {
        /// 검색어. 여러 개를 주면 AND로 묶인다. 제외 항목이 있으면
        /// 셸이 플래그로 오해하지 않도록 따옴표로 묶는다:
        /// `tsuburu search "glasses -school"`
        query: Vec<String>,

        #[arg(short, long, default_value_t = 25)]
        limit: usize,
    },
    /// `llm-search-index` 디렉터리에서 대사 텍스트를 가져온다.
    /// 서버가 떠 있으면 저장소가 잠겨 있으므로 먼저 끄거나 UI에서 실행한다.
    ImportArtifact { dir: std::path::PathBuf },
    /// `data.db`(SQLite)에서 갤러리 메타데이터 스냅샷을 가져온다.
    /// `sqlite3` 명령으로 읽으므로 그 명령이 있어야 한다. 서버를 먼저 끈다.
    ImportMeta {
        db: std::path::PathBuf,

        /// hitomi에서 이미 내려간 작품까지 포함한다.
        #[arg(long)]
        all: bool,
    },
    /// `graph.csv`에서 작품별 키워드를 가져온다. 서버를 먼저 끈다.
    ImportKeywords { csv: std::path::PathBuf },
    /// Writes every recognised page out as `.tsd` shards.
    ///
    /// This is how the corpus this project publishes is built. The Settings
    /// tab has an export too, but that one deliberately leaves out anything
    /// that came from somebody else's corpus - a reader sharing their own
    /// reading should not be forwarding work that is not theirs. Building
    /// the published corpus is the other case: it is that same corpus being
    /// put back where a reader can reach it.
    ///
    /// Stop the server first; the store is held open while it runs.
    ExportCorpus {
        /// Where to write them. Created if it is not there.
        dir: std::path::PathBuf,

        /// Leave out what is here because of a reader - history, hunts and
        /// pages opened - which is the part that says what somebody read.
        #[arg(long)]
        background_only: bool,
    },
    /// 갤러리 한 편의 메타데이터와 이미지 URL을 출력한다.
    Gallery {
        id: i32,

        /// 출력할 이미지 URL 개수.
        #[arg(short, long, default_value_t = 3)]
        images: usize,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    // 인자 없이 실행하는 것이 일반 사용자의 경로다. 더블클릭하면 서버가 뜬다.
    let command = cli.command.unwrap_or(Command::Serve {
        port: 8420,
        host: "127.0.0.1".into(),
        allow_hosts: Vec::new(),
        no_open: false,
        warm_levels: WARM_LEVELS,
    });

    let fetcher =
        HttpFetcher::new(FetchConfig::default()).context("failed to build the HTTP client")?;
    let cfg = Config::default();

    match command {
        Command::Serve { port, host, allow_hosts, no_open, warm_levels } => {
            let allowed_hosts = allowed_hosts(&allow_hosts, allow_hosts_env()?.as_deref())?;
            serve(cfg, &host, port, allowed_hosts, no_open, warm_levels).await?;
        }

        Command::Search { query, limit } => {
            let started = Instant::now();
            let version = tsuburu_hitomi::galleries_index_version(&fetcher, &cfg)
                .await
                .context("could not read the index version")?;
            tracing::debug!(version, "galleries index");

            let parsed = tsuburu_hitomi::parse_query(&query.join(" "));
            if parsed.include.is_empty() {
                anyhow::bail!("give at least one search term that is not an exclusion");
            }

            let ids = tsuburu_hitomi::search(&fetcher, &cfg, &version, &parsed, Some(limit))
                .await
                .map_err(describe)?;

            for id in &ids {
                println!("{id}");
            }

            let stats = fetcher.stats();
            eprintln!(
                "{} ids in {:?} — {} requests, {} cache hits, {} bytes",
                ids.len(),
                started.elapsed(),
                stats.requests,
                stats.cache_hits,
                stats.bytes
            );
        }

        Command::ExportCorpus { dir, background_only } => {
            let path = tsuburu_store::data_dir()?.join(tsuburu_store::DIALOGUE_FILE);
            let store = tsuburu_dialogue::DialogueStore::open(&path)
                .map_err(|e| anyhow::anyhow!("{e} (is the server running? stop it first)"))?;
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("could not make {}", dir.display()))?;

            let started = Instant::now();
            let shards = store
                .export_shards_with(tsuburu_dialogue::SHARD_RANGE, background_only, true)
                .map_err(|e| anyhow::anyhow!("{e}"))?;

            let mut works = 0usize;
            let mut bytes = 0usize;
            for shard in &shards {
                let encoded = shard.encode().map_err(|e| anyhow::anyhow!("{e}"))?;
                let name = shard.file_name(&encoded);
                std::fs::write(dir.join(&name), &encoded)
                    .with_context(|| format!("could not write {name}"))?;
                works += shard.entries.len();
                bytes += encoded.len();
            }
            println!(
                "{} shards, {works} works, {:.0} MB in {:.1}s",
                shards.len(),
                bytes as f64 / 1_048_576.0,
                started.elapsed().as_secs_f64()
            );
            println!("{}", dir.display());
        }

        Command::ImportArtifact { dir } => {
            let path = tsuburu_store::data_dir()?.join(tsuburu_store::DIALOGUE_FILE);
            let store = tsuburu_dialogue::DialogueStore::open(&path)
                .map_err(|e| anyhow::anyhow!("{e} (is the server running? stop it first)"))?;
            let reader = tsuburu_dialogue::artifact::ChunkReader::open(&dir)?;
            store.set_artifact_dir(&dir)?;
            let total = reader.len();
            eprintln!("importing {total} chunks from {}", dir.display());
            let started = Instant::now();
            let works =
                tsuburu_dialogue::artifact::WorkGrouper::new(reader).filter_map(|w| match w {
                    Ok(w) => Some(w),
                    Err(err) => {
                        eprintln!("skipping: {err}");
                        None
                    }
                });
            let summary = store.import_works(works, "artifact", 500, |seen| {
                if seen % 5000 == 0 {
                    eprintln!("  {seen} works, {:?}", started.elapsed());
                }
            })?;
            eprintln!(
                "done in {:?}: {} works, {} added, {} already present",
                started.elapsed(),
                summary.galleries,
                summary.added,
                summary.skipped
            );
        }

        Command::ImportMeta { db, all } => {
            let path = tsuburu_store::data_dir()?.join(tsuburu_store::META_SNAPSHOT_FILE);
            let store = tsuburu_meta::MetaStore::open(&path)
                .map_err(|e| anyhow::anyhow!("{e} (is the server running? stop it first)"))?;
            let started = Instant::now();
            let rows = artifact_meta::read_rows(&db, all)?;
            let summary = store.import_works(rows, 2_000, |seen| {
                if seen % 100_000 == 0 {
                    eprintln!("  {seen} works, {:?}", started.elapsed());
                }
            })?;
            eprintln!("done in {:?}: {} works", started.elapsed(), summary.works);
        }

        Command::ImportKeywords { csv } => {
            let path = tsuburu_store::data_dir()?.join(tsuburu_store::KEYWORDS_FILE);
            let store = tsuburu_keywords::KeywordStore::open(&path)
                .map_err(|e| anyhow::anyhow!("{e} (is the server running? stop it first)"))?;
            let started = Instant::now();
            eprintln!("reading {}", csv.display());
            let done = tsuburu_keywords::graph::import(&store, &csv, &mut |p| {
                if p.works % 20_000 == 0 {
                    eprintln!("  {} works, {:?}", p.works, started.elapsed());
                }
            })?;
            eprintln!(
                "done in {:?}: {} works, {} words ({} too common to keep)",
                started.elapsed(),
                done.works,
                done.words,
                done.too_common
            );
        }

        Command::Gallery { id, images } => {
            let gallery = tsuburu_hitomi::fetch_gallery(&fetcher, &cfg, id)
                .await
                .map_err(describe_gallery)?;
            let gg = tsuburu_hitomi::fetch_gg(&fetcher, &cfg).await.map_err(describe_gallery)?;

            println!("title: {}", gallery.title.as_deref().unwrap_or("(none)"));
            println!("type:  {}", gallery.kind.as_deref().unwrap_or("(none)"));
            println!("lang:  {}", gallery.language.as_deref().unwrap_or("(none)"));
            println!("pages: {}", gallery.files.len());
            if !gallery.tags.is_empty() {
                println!("tags:  {}", gallery.tags.join(", "));
            }
            for file in gallery.files.iter().take(images) {
                println!("{}", tsuburu_hitomi::image_url(&cfg, &gg, file)?);
            }
        }
    }

    Ok(())
}

/// 예열할 인덱스 깊이의 기본값. 한 레벨이 노드 17개이므로 1이면 18개,
/// 2면 300개 남짓을 받는다.
const WARM_LEVELS: usize = 2;

/// Names to answer to on a network besides those given with `--allow-host`,
/// comma-separated. Read once at start, so a container sets it in its
/// environment.
const ALLOW_HOSTS_ENV: &str = "TSUBURU_ALLOW_HOSTS";

/// The value of [`ALLOW_HOSTS_ENV`], if it is set.
fn allow_hosts_env() -> Result<Option<String>> {
    match std::env::var(ALLOW_HOSTS_ENV) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("{ALLOW_HOSTS_ENV} is not valid UTF-8")
        }
    }
}

/// The names given with `--allow-host`, followed by the comma-separated ones
/// in `env`, the value of [`ALLOW_HOSTS_ENV`].
///
/// # Errors
///
/// When an entry can never match a request's host, naming it.
fn allowed_hosts(flags: &[String], env: Option<&str>) -> Result<AllowedHosts> {
    let from_env = env.into_iter().flat_map(|value| value.split(','));
    let entries = flags.iter().map(String::as_str).chain(from_env);
    AllowedHosts::parse(entries).context(format!("in --allow-host or {ALLOW_HOSTS_ENV}"))
}

/// What a server on a network prints about the names it answers to.
fn names_line(allowed_hosts: &AllowedHosts) -> String {
    if allowed_hosts.is_empty() {
        return format!(
            "answering to IP addresses and localhost; add a name with --allow-host <name> or \
             {ALLOW_HOSTS_ENV}"
        );
    }
    let names: Vec<&str> = allowed_hosts.iter().collect();
    format!("also answering to the names: {}", names.join(", "))
}

async fn serve(
    cfg: Config,
    host: &str,
    port: u16,
    allowed_hosts: AllowedHosts,
    no_open: bool,
    warm_levels: usize,
) -> Result<()> {
    use std::sync::Arc;

    // Opening the stores, the sweep and the model is the same work on a
    // desktop and on a phone, so it lives in one place.
    let state = match tsuburu_server::boot::assemble(cfg).await {
        Ok(state) => state,
        Err(tsuburu_server::boot::BootError::AlreadyRunning) => {
            eprintln!("tsuburu is already running.");
            eprintln!("Open {} , or stop the other one first.", running_url(host, port));
            std::process::exit(1);
        }
        Err(err) => return Err(anyhow::anyhow!("{err}")),
    };

    // What a previous update left behind on a platform that could not delete
    // it while it was running.
    tsuburu_update::sweep();
    // Asked once, at the start, and only asked: nothing is replaced until
    // somebody presses the button.
    tsuburu_server::update::check_at_start(&state);
    let listener = bind(host, port).await?;
    let addr = listener.local_addr().context("could not read the local address")?;
    let reach = reach_of(addr);
    let app =
        tsuburu_server::router_with_allowed_hosts(Arc::clone(&state), reach, allowed_hosts.clone());

    // 상위 노드 예열은 배경에서 돌린다. 서버 기동을 막지 않는다.
    if warm_levels > 0 {
        let state = Arc::clone(&state);
        tokio::spawn(async move { state.warm(warm_levels).await });
    }

    let url = url_for(addr);

    // A window on this machine is what makes quitting from Settings safe to
    // offer: whoever closes the page can start tsuburu again from where the
    // window came from. A service, `nohup` or a tunnelled headless box has
    // none, and quitting there strands the reader.
    let output = console::Output::of_stdout();
    if console::in_a_window(output, reach) {
        state.quit.offer();
    }
    let hangup = hangup_for(output, std::process::id());

    let banner = console::banner(console::Language::of_this_machine(), &url, output, reach);
    let _title = console::show(&banner);
    if reach == tsuburu_server::guard::Reach::Network {
        println!("listening on {addr} - anything that can reach this machine can open it");
        println!("{}", names_line(&allowed_hosts));
    } else if !allowed_hosts.is_empty() {
        println!("--allow-host and {ALLOW_HOSTS_ENV} change nothing on loopback; ignoring them");
    }

    if !no_open && let Err(err) = open::that_detached(&url) {
        // 브라우저를 못 여는 것은 치명적이지 않다. 주소를 이미 출력했다.
        eprintln!("could not open a browser automatically ({err}); open {url} yourself");
    }

    axum::serve(listener, app)
        .with_graceful_shutdown({
            let state = Arc::clone(&state);
            async move { stop_asked(&state.quit, hangup).await }
        })
        .await
        .context("the server stopped unexpectedly")?;

    if let Some(grinder) = &state.grinder {
        grinder.shutdown();
    }
    Ok(())
}

/// A stop signal, or Quit pressed in Settings.
async fn stop_asked(quit: &tsuburu_server::quit::Quit, hangup: Hangup) {
    either_stop(quit, stop_signal(hangup)).await;
}

/// What a hangup (SIGHUP) does to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hangup {
    /// Caught and handled as a stop, so the stores close cleanly.
    Quits,
    /// Left as it was inherited: ignored under `nohup` and for PID 1, and
    /// otherwise ending the process as it always did.
    LeftAlone,
}

/// The process id the kernel shields from signals it has no handler for.
const INIT_PID: u32 = 1;

/// Closing the terminal a program runs in hangs it up, and redb repairs the
/// files it did not close, so wherever stdout is a terminal the hangup is
/// caught, on loopback or on a network. Anywhere else it is not ours to
/// take: listening for it replaces the disposition the process inherited,
/// which would undo `nohup`. Under `nohup`, in a service, or in a container
/// without `-t`, stdout is never a terminal. In a container with `-t` the
/// program is PID 1, which the kernel already keeps from being hung up, and
/// catching the hangup there would stop the container when the terminal
/// that started it goes away.
///
/// The inherited disposition itself cannot be read without a new dependency
/// (`sigaction`), so `trap '' HUP` in a terminal is still overridden.
fn hangup_for(output: console::Output, pid: u32) -> Hangup {
    if output == console::Output::Window && pid != INIT_PID {
        Hangup::Quits
    } else {
        Hangup::LeftAlone
    }
}

/// Completes on whichever comes first: `signal`, or `quit` being asked.
async fn either_stop(quit: &tsuburu_server::quit::Quit, signal: impl Future<Output = ()>) {
    tokio::select! {
        () = signal => {}
        () = quit.asked() => {}
    }
}

/// Ctrl-C, the TERM a process manager sends, or the window being closed
/// (on Unix only where `hangup` says a hangup quits).
///
/// All of them have to be caught: redb repairs a file that was not closed,
/// and on a corpus this size that costs half a minute and two gigabytes of
/// memory the next time the program starts. Waiting on Ctrl-C alone meant
/// every `kill` left the databases dirty, and the window says closing it is
/// how to quit.
#[cfg_attr(
    not(unix),
    expect(unused_variables, reason = "only a Unix terminal hangs up the program in it")
)]
async fn stop_signal(hangup: Hangup) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::SignalKind;
        let hung_up = async {
            match hangup {
                Hangup::Quits => received(SignalKind::hangup()).await,
                Hangup::LeftAlone => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = received(SignalKind::terminate()) => {}
            () = hung_up => {}
        }
    }
    #[cfg(windows)]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = window_closed() => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Completes when `kind` arrives; never, when it cannot be listened for.
#[cfg(unix)]
async fn received(kind: tokio::signal::unix::SignalKind) {
    match tokio::signal::unix::signal(kind) {
        Ok(mut signal) => {
            signal.recv().await;
        }
        Err(err) => {
            tracing::warn!("cannot listen for signal {}: {err}", kind.as_raw_value());
            std::future::pending::<()>().await;
        }
    }
}

/// Completes when the console window is closed; never, when that cannot be
/// listened for.
///
/// Windows ends the process as soon as the handler for a close returns, and
/// at the latest about five seconds after the close. Tokio's handler does
/// not return for a close, so the graceful shutdown runs until `main`
/// returns or Windows runs out of patience.
#[cfg(windows)]
async fn window_closed() {
    match tokio::signal::windows::ctrl_close() {
        Ok(mut close) => {
            close.recv().await;
        }
        Err(err) => {
            tracing::warn!("cannot listen for the console window closing: {err}");
            std::future::pending::<()>().await;
        }
    }
}

/// 원하는 포트가 이미 쓰이고 있으면 아무 빈 포트나 잡는다. 일반 사용자에게
/// "포트가 사용 중입니다"라고 말하고 끝내는 것은 도움이 되지 않는다.
async fn bind(host: &str, port: u16) -> Result<tokio::net::TcpListener> {
    if port != 0 {
        match tokio::net::TcpListener::bind((host, port)).await {
            Ok(listener) => return Ok(listener),
            Err(err) => eprintln!("port {port} is not available ({err}); picking another"),
        }
    }
    tokio::net::TcpListener::bind((host, 0)).await.context("could not bind a local port")
}

/// Who can reach a server bound to `addr`. Read from the bound socket rather
/// than from `--host`, so a name such as `localhost` counts by what it bound.
fn reach_of(addr: std::net::SocketAddr) -> tsuburu_server::guard::Reach {
    if addr.ip().to_canonical().is_loopback() {
        tsuburu_server::guard::Reach::ThisMachine
    } else {
        tsuburu_server::guard::Reach::Network
    }
}

/// The address to print and open for a server bound to `addr`.
///
/// Nobody can open `http://0.0.0.0/`, so an unspecified bind is opened by a
/// loopback address it answers; any other bind is opened by itself, since a
/// listener on one address does not answer another. An IPv4-mapped bind
/// answers IPv4 only, so it is opened by its IPv4 address.
fn url_for(addr: std::net::SocketAddr) -> String {
    use std::net::SocketAddr;
    let open = match addr.ip().to_canonical() {
        ip if ip.is_unspecified() => SocketAddr::new(loopback_for_unspecified(ip), addr.port()),
        // Keeps the scope id of a link-local IPv6 bind.
        ip if ip == addr.ip() => addr,
        ip => SocketAddr::new(ip, addr.port()),
    };
    format!("http://{open}/")
}

/// The loopback address that opens a server bound to the unspecified `ip`.
///
/// Windows binds `[::]` IPv6-only by default, so there `[::]` is opened by
/// `[::1]`; elsewhere it is opened by `127.0.0.1`, as it always was.
fn loopback_for_unspecified(ip: std::net::IpAddr) -> std::net::IpAddr {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    match ip {
        IpAddr::V6(_) if cfg!(windows) => Ipv6Addr::LOCALHOST.into(),
        _ => Ipv4Addr::LOCALHOST.into(),
    }
}

/// The address of a server already running with `--host host --port port`,
/// told without binding anything.
///
/// An address goes through [`url_for`]. `localhost` stays a name: it binds
/// `[::1]` on some systems and `127.0.0.1` on others, and a browser tries
/// both. Any other name is pointed at loopback, which a fallback port can
/// miss too; only the running server knows where it ended up.
fn running_url(host: &str, port: u16) -> String {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    match host.parse::<IpAddr>() {
        Ok(ip) => url_for(SocketAddr::new(ip, port)),
        Err(_) if host.eq_ignore_ascii_case("localhost") => format!("http://localhost:{port}/"),
        Err(_) => url_for(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port)),
    }
}

/// 포맷 변경과 네트워크 오류를 구분해 안내한다(스펙 7절).
fn describe(err: tsuburu_hitomi::SearchError) -> anyhow::Error {
    if err.is_format_error() {
        anyhow::anyhow!(
            "hitomi's index format appears to have changed, so tsuburu needs an update ({err})"
        )
    } else {
        anyhow::anyhow!("could not reach hitomi ({err})")
    }
}

fn describe_gallery(err: tsuburu_hitomi::GalleryFetchError) -> anyhow::Error {
    if err.is_format_error() {
        anyhow::anyhow!(
            "hitomi's gallery format appears to have changed, so tsuburu needs an update ({err})"
        )
    } else {
        anyhow::anyhow!("could not reach hitomi ({err})")
    }
}

/// `Targets` rather than `EnvFilter`: it reads the same
/// `tsuburu=debug,other=warn` that anyone would type, and `EnvFilter`'s extra
/// syntax - matching on a field's value - costs a regex engine, which was
/// 130 KB of a 2.6 MB program to serve one environment variable.
fn init_tracing(verbose: bool) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let default = if verbose { "tsuburu=debug,tsuburu_fetch=debug" } else { "warn" };
    let filter: tracing_subscriber::filter::Targets = std::env::var("TSUBURU_LOG")
        .ok()
        .and_then(|asked| asked.parse().ok())
        .or_else(|| default.parse().ok())
        .unwrap_or_default();
    tracing_subscriber::registry()
        .with(log_layer(|| BestEffort(std::io::stderr())))
        .with(filter)
        .init();
}

/// The log layer, writing to what `writer` makes.
///
/// It does not report a failed write: tracing-subscriber reports one with
/// `eprintln!`, which panics when stderr cannot be written to either, and
/// the release build aborts on a panic before the stores are closed.
fn log_layer<S, W>(
    writer: W,
) -> tracing_subscriber::fmt::Layer<
    S,
    tracing_subscriber::fmt::format::DefaultFields,
    tracing_subscriber::fmt::format::Format,
    W,
>
where
    S: tracing::Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span>,
    W: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + 'static,
{
    tracing_subscriber::fmt::layer().with_writer(writer).log_internal_errors(false)
}

/// A log destination that drops what it cannot write.
///
/// Once the window is closed, stderr leads nowhere and every write fails
/// (`EIO` from a terminal that is gone, `EPIPE` from a closed pipe), while
/// the shutdown that closing the window started is still running. A log line
/// lost then costs nothing; failing the write could end the program before
/// the databases are closed, which is what the shutdown is for.
struct BestEffort<W>(W);

impl<W: std::io::Write> std::io::Write for BestEffort<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.0.write(buf) {
            // `write_all` retries an interrupted write; the terminal is fine.
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => Err(err),
            written => Ok(written.unwrap_or(buf.len())),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        // A flush that cannot reach the terminal has nothing left to save.
        let _ = self.0.flush();
        Ok(())
    }
}

/// Reading a `data.db` through the `sqlite3` command.
///
/// The file is a SQLite database with FTS5 virtual tables. Linking a SQL
/// engine into the binary would either bring in C or a large Rust crate for
/// a one-time import, so the local `sqlite3` tool streams the rows out
/// instead, with unit/record separators that cannot appear in the data.
mod artifact_meta {
    use anyhow::{Context, Result};
    use std::io::{BufRead, BufReader};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use tsuburu_meta::Work;

    const FIELD: u8 = 0x1f;
    const RECORD: u8 = 0x1e;

    pub fn read_rows(db: &Path, all: bool) -> Result<impl Iterator<Item = Work>> {
        let filter = if all { "" } else { " WHERE ExistOnHitomi = 1" };
        let sql = format!(
            "SELECT Id, Title, Type, Language, Artists, Groups, Series, Characters, Tags, \
             Published, Files, ExistOnHitomi, Thumbnail FROM HitomiColumnModel{filter} ORDER BY Id"
        );
        let mut child = Command::new("sqlite3")
            .arg("-readonly")
            .arg("-list")
            .arg("-noheader")
            .arg("-separator")
            .arg(String::from_utf8_lossy(&[FIELD]).to_string())
            .arg("-newline")
            .arg(String::from_utf8_lossy(&[RECORD]).to_string())
            .arg(db)
            .arg(&sql)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context(
                "could not run `sqlite3`. macOS ships it; on Linux install the sqlite3 \
                 package, and on Windows put sqlite3.exe from sqlite.org on PATH",
            )?;
        let stdout = child.stdout.take().context("no stdout from sqlite3")?;
        let reader = BufReader::with_capacity(4 << 20, stdout);
        Ok(reader
            .split(RECORD)
            .filter_map(|record| record.ok())
            .filter(|record| !record.is_empty())
            .filter_map(|record| parse_row(&record)))
    }

    fn parse_row(record: &[u8]) -> Option<Work> {
        let fields: Vec<String> = record
            .split(|&b| b == FIELD)
            .map(|f| String::from_utf8_lossy(f).into_owned())
            .collect();
        if fields.len() < 13 {
            return None;
        }
        let id: i32 = fields[0].trim().parse().ok()?;
        Some(Work {
            id,
            title: fields[1].trim().to_string(),
            kind: tsuburu_meta::normalized_kind(&fields[2]),
            language: fields[3].trim().to_lowercase(),
            artists: split_list(&fields[4]),
            groups: split_list(&fields[5]),
            series: split_list(&fields[6]),
            characters: split_list(&fields[7]),
            tags: split_list(&fields[8]),
            published: parse_published(&fields[9]),
            pages: fields[10].trim().parse().unwrap_or(0),
            exists: fields[11].trim() == "1",
            thumbnail_hash: thumbnail_hash(&fields[12]),
        })
    }

    /// `|a|b|` -> ["a", "b"]
    fn split_list(s: &str) -> Vec<String> {
        s.split('|').map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect()
    }

    /// The source spells types inconsistently ("artist CG", "artist cg");
    /// hitomi's own list names are the canonical form.
    /// Either "YYYY-MM-DD HH:MM:SS" or .NET ticks (100 ns since year 1).
    fn parse_published(s: &str) -> Option<i64> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        if let Ok(ticks) = s.parse::<i64>() {
            const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
            return Some((ticks - UNIX_EPOCH_TICKS) / 10_000_000);
        }
        let (date, time) = s.split_once(' ')?;
        let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
        let (y, m, day) = (d.next()??, d.next()??, d.next()??);
        let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
        let (h, mi, sec) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));
        Some(days_from_civil(y, m, day) * 86_400 + h * 3_600 + mi * 60 + sec)
    }

    /// Howard Hinnant's algorithm; avoids a date crate for one field.
    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// `//tn.gold-usergeneratedcontent.net/webpbigtn/a/30/<64 hex>.webp` -> hash
    fn thumbnail_hash(url: &str) -> Option<String> {
        let name = url.rsplit('/').next()?;
        let stem = name.split('.').next()?;
        (stem.len() == 64 && stem.chars().all(|c| c.is_ascii_hexdigit())).then(|| stem.to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_both_date_forms() {
            assert_eq!(parse_published("2026-07-04 15:47:00"), Some(1_783_180_020));
            // 633309743400000000 ticks = 2007-11-18 10:39:00 UTC
            assert_eq!(parse_published("633309743400000000"), Some(1_195_377_540));
            assert_eq!(parse_published(""), None);
        }

        #[test]
        fn parses_a_row() {
            let fields = [
                "777000777",
                "Drip Coffee | 드립 커피",
                "manga",
                "korean",
                "|borusiti|",
                "",
                "",
                "",
                "|female:big breasts|digital|",
                "2026-07-04 15:47:00",
                "40",
                "1",
                "//tn.gold-usergeneratedcontent.net/webpbigtn/a/30/753fff08a7c5c60af802a94e56128c4c3cd40791e719ae1c4fa3e89f5526e30a.webp",
            ];
            let record = fields.join(std::str::from_utf8(&[FIELD]).unwrap());
            let w = parse_row(record.as_bytes()).unwrap();
            assert_eq!(w.id, 777000777);
            assert_eq!(w.artists, vec!["borusiti"]);
            assert_eq!(w.tags, vec!["female:big breasts", "digital"]);
            assert_eq!(w.pages, 40);
            assert!(w.exists);
            assert_eq!(w.thumbnail_hash.as_deref().map(|h| h.len()), Some(64));
        }

        #[test]
        fn kinds_are_normalised() {
            assert_eq!(tsuburu_meta::normalized_kind("artist CG"), "artistcg");
            assert_eq!(tsuburu_meta::normalized_kind("image set"), "imageset");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::net::SocketAddr;
    use tsuburu_server::guard::Reach;

    #[tokio::test]
    async fn quit_pressed_in_settings_stops_the_server() {
        let quit = tsuburu_server::quit::Quit::default();
        quit.ask();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            stop_asked(&quit, Hangup::LeftAlone),
        )
        .await
        .expect("the server kept running after Quit was pressed");
    }

    #[tokio::test]
    async fn a_stop_signal_stops_the_server() {
        let quit = tsuburu_server::quit::Quit::default();
        tokio::time::timeout(std::time::Duration::from_secs(2), either_stop(&quit, async {}))
            .await
            .expect("the server kept running after the signal");
    }

    #[test]
    fn a_terminal_quits_on_a_hangup_whatever_the_reach() {
        use console::Output;
        assert_eq!(hangup_for(Output::Window, 4242), Hangup::Quits);
        // `nohup`, a service, a container without a terminal, a shell that
        // pipes the output somewhere: the hangup is left as it was inherited.
        assert_eq!(hangup_for(Output::Elsewhere, 4242), Hangup::LeftAlone);
        assert_eq!(hangup_for(Output::Elsewhere, INIT_PID), Hangup::LeftAlone);
        // `docker run -t`: the kernel ignores the hangup for PID 1, and
        // catching it would stop the container when its terminal goes away.
        assert_eq!(hangup_for(Output::Window, INIT_PID), Hangup::LeftAlone);
    }

    /// Fails every write, as stderr does once its window is gone.
    struct Gone;

    impl std::io::Write for Gone {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(5))
        }
    }

    #[test]
    fn a_log_line_with_nowhere_to_go_is_dropped() {
        use std::io::Write;
        let mut log = BestEffort(Gone);
        log.write_all(b"a warning nobody can read\n").expect("the failed write was reported");
        log.flush().expect("the failed flush was reported");
    }

    #[test]
    fn a_log_line_with_somewhere_to_go_is_written() {
        use std::io::Write;
        let mut log = BestEffort(Vec::new());
        log.write_all(b"kept\n").unwrap();
        assert_eq!(log.0, b"kept\n");
    }

    #[test]
    fn an_interrupted_log_write_is_reported_so_it_is_retried() {
        use std::io::Write;
        let mut log = BestEffort(Interrupted { left: 1, written: Vec::new() });
        log.write_all(b"kept\n").expect("the retried write failed");
        assert_eq!(log.0.written, b"kept\n");
    }

    /// Interrupts the first `left` writes, as a signal can, then accepts.
    struct Interrupted {
        left: usize,
        written: Vec<u8>,
    }

    impl std::io::Write for Interrupted {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.left > 0 {
                self.left -= 1;
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            self.written.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_log_event_through_a_failing_writer_does_not_panic() {
        use tracing_subscriber::layer::SubscriberExt;
        let subscriber = tracing_subscriber::registry().with(log_layer(|| BestEffort(Gone)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!("written after the window closed");
        });
    }

    fn at(addr: &str) -> SocketAddr {
        addr.parse().unwrap()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn allow_host_can_be_given_more_than_once() {
        let cli = Cli::try_parse_from([
            "tsuburu",
            "serve",
            "--allow-host",
            "tsuburu.lan",
            "--allow-host=proxy.example",
        ])
        .unwrap();
        let Some(Command::Serve { allow_hosts, .. }) = cli.command else {
            panic!("not serve");
        };
        assert_eq!(allow_hosts, names(&["tsuburu.lan", "proxy.example"]));

        let cli = Cli::try_parse_from(["tsuburu", "serve"]).unwrap();
        let Some(Command::Serve { allow_hosts, .. }) = cli.command else {
            panic!("not serve");
        };
        assert!(allow_hosts.is_empty());
    }

    #[test]
    fn allow_host_splits_on_commas_like_the_environment() {
        let cli = Cli::try_parse_from(["tsuburu", "serve", "--allow-host", "a.lan,b.lan"]).unwrap();
        let Some(Command::Serve { allow_hosts, .. }) = cli.command else {
            panic!("not serve");
        };
        assert_eq!(allow_hosts, names(&["a.lan", "b.lan"]));
    }

    fn listed(hosts: &AllowedHosts) -> Vec<&str> {
        hosts.iter().collect()
    }

    #[test]
    fn the_flag_and_the_environment_are_combined() {
        let flags = names(&["tsuburu.lan"]);
        let hosts = allowed_hosts(&flags, Some("proxy.example, Other.lan:8443,,")).unwrap();
        assert_eq!(listed(&hosts), ["tsuburu.lan", "proxy.example", "other.lan"]);
        assert_eq!(listed(&allowed_hosts(&flags, None).unwrap()), ["tsuburu.lan"]);
        assert_eq!(listed(&allowed_hosts(&[], Some("a.lan")).unwrap()), ["a.lan"]);
        assert!(allowed_hosts(&[], Some(" , ")).unwrap().is_empty());
    }

    #[test]
    fn an_entry_that_is_not_a_name_stops_the_start() {
        for entry in
            ["https://tsuburu.lan", "tsuburu.lan/", "*.lan", "\u{3064}\u{3076}\u{308b}.lan"]
        {
            let err = allowed_hosts(&names(&[entry]), None).unwrap_err();
            assert!(format!("{err:#}").contains(entry), "{entry}: {err:#}");
            let err = allowed_hosts(&[], Some(entry)).unwrap_err();
            assert!(format!("{err:#}").contains(entry), "{entry}: {err:#}");
        }
    }

    #[test]
    fn a_network_start_says_which_names_it_answers_to() {
        let hosts = allowed_hosts(&names(&["a.lan", "b.lan"]), None).unwrap();
        assert_eq!(names_line(&hosts), "also answering to the names: a.lan, b.lan");
        assert_eq!(
            names_line(&AllowedHosts::default()),
            "answering to IP addresses and localhost; add a name with --allow-host <name> or \
             TSUBURU_ALLOW_HOSTS"
        );
    }

    #[test]
    fn the_bound_address_decides_who_can_reach_the_server() {
        assert_eq!(reach_of(at("127.0.0.1:8420")), Reach::ThisMachine);
        assert_eq!(reach_of(at("[::1]:8420")), Reach::ThisMachine);
        assert_eq!(reach_of(at("0.0.0.0:8420")), Reach::Network);
        assert_eq!(reach_of(at("[::]:8420")), Reach::Network);
        assert_eq!(reach_of(at("192.168.1.5:8420")), Reach::Network);
        assert_eq!(reach_of(at("[::ffff:127.0.0.1]:8420")), Reach::ThisMachine);
    }

    #[test]
    fn the_running_one_is_pointed_at_by_the_host_it_was_asked_for() {
        assert_eq!(running_url("127.0.0.1", 8420), "http://127.0.0.1:8420/");
        assert_eq!(running_url("::1", 8420), "http://[::1]:8420/");
        assert_eq!(running_url("localhost", 8420), "http://localhost:8420/");
        assert_eq!(running_url("LOCALHOST", 8420), "http://localhost:8420/");
        assert_eq!(running_url("0.0.0.0", 8420), "http://127.0.0.1:8420/");
        assert_eq!(running_url("::ffff:127.0.0.1", 8420), "http://127.0.0.1:8420/");
        assert_eq!(running_url("::ffff:0.0.0.0", 8420), "http://127.0.0.1:8420/");
        assert_eq!(running_url("::", 8420), unspecified_v6_opens(8420));
        assert_eq!(running_url("tsuburu.example.com", 8420), "http://127.0.0.1:8420/");
    }

    fn unspecified_v6_opens(port: u16) -> String {
        if cfg!(windows) {
            format!("http://[::1]:{port}/")
        } else {
            format!("http://127.0.0.1:{port}/")
        }
    }

    #[test]
    fn the_bound_address_is_opened_unless_it_is_unspecified() {
        assert_eq!(url_for(at("127.0.0.1:8420")), "http://127.0.0.1:8420/");
        assert_eq!(url_for(at("127.0.0.2:8420")), "http://127.0.0.2:8420/");
        assert_eq!(url_for(at("192.168.1.5:8420")), "http://192.168.1.5:8420/");
        assert_eq!(url_for(at("[::1]:8421")), "http://[::1]:8421/");
        assert_eq!(url_for(at("0.0.0.0:8420")), "http://127.0.0.1:8420/");
        assert_eq!(url_for(at("[::]:8420")), unspecified_v6_opens(8420));
        assert_eq!(url_for(at("[::ffff:127.0.0.1]:8420")), "http://127.0.0.1:8420/");
        assert_eq!(url_for(at("[::ffff:192.168.1.5]:8420")), "http://192.168.1.5:8420/");
        assert_eq!(url_for(at("[::ffff:0.0.0.0]:8420")), "http://127.0.0.1:8420/");
    }
}
