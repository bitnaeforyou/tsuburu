//! tsuburu on a phone.
//!
//! The same program, in a window the operating system gave it rather than one
//! a browser did. The server runs inside the app on a loopback port, and the
//! webview is pointed at it - so the interface, which already knows how to be
//! held in one hand, is the one that ships. Where [`REQUIRES_LAUNCH_KEY`]
//! holds, the window is opened with a key made at each start and the server
//! answers only requests that carry it. Nothing is talking to a machine
//! somewhere else; the phone is the machine.

use std::sync::{Arc, OnceLock};

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse};
use axum::Router;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tower::ServiceExt;
use tsuburu_server::launch_key::LaunchKey;

#[cfg(target_os = "ios")]
mod back_swipe;

/// Whether the window is opened with a launch key and every request must
/// carry it.
const REQUIRES_LAUNCH_KEY: bool = cfg!(target_os = "android");

/// Android hands the Java machine to a library as it loads it, and never
/// offers it again. Anything that reaches another application needs it -
/// replacing this app through the system installer, handing an exported file
/// to the share sheet - because reaching one is a Java call.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "C" fn JNI_OnLoad(vm: *mut std::ffi::c_void, _reserved: *mut std::ffi::c_void) -> i32 {
    tsuburu_host::note_machine(vm);
    // JNI_VERSION_1_6, the oldest every Android supports.
    0x0001_0006
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(
            |_| "tsuburu_server=info,tsuburu_store=info,tsuburu_mobile_lib=info".into(),
        ))
        .init();

    tauri::Builder::default()
        .setup(|app| {
            // Where this phone lets the app keep things. `directories` has
            // nothing to go on here - there is no home directory - so the
            // place the operating system gave us is passed along.
            if let Ok(dir) = app.path().app_data_dir() {
                std::fs::create_dir_all(&dir).ok();
                // SAFETY: setup runs before anything else is spawned, so
                // nothing is reading the environment while this writes it.
                unsafe { std::env::set_var("TSUBURU_DATA_DIR", &dir) };
                tracing::info!(path = %dir.display(), "keeping things here");
            }
            // Exported files and a fetched update are staged under here, in
            // the `shards` and `update` directories the FileProvider may share
            // out of, which is how the share sheet and the installer read them.
            if let Ok(dir) = app.path().app_cache_dir() {
                std::fs::create_dir_all(&dir).ok();
                // SAFETY: as above - nothing else is running yet.
                unsafe { std::env::set_var("TSUBURU_CACHE_DIR", &dir) };
            }
            let listener = tauri::async_runtime::block_on(bind())?;
            let address = listener.local_addr()?;
            let key = if REQUIRES_LAUNCH_KEY { Some(LaunchKey::generate()?) } else { None };
            tauri::async_runtime::spawn(serve(listener, key.clone()));
            let entry = key.as_ref().map_or_else(|| "/".to_string(), LaunchKey::entry_path);
            let url = format!("http://{address}{entry}");
            // The address alone: the entry carries the key.
            tracing::info!(%address, "serving");
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                .title("tsuburu")
                .build()?;
            #[cfg(target_os = "ios")]
            window.with_webview(|webview| {
                // SAFETY: on iOS `inner()` is the window's WKWebView, which
                // Tauri keeps retained for the life of the app, and Tauri
                // runs this closure on the main thread.
                unsafe { back_swipe::follow_reader(webview.inner()) }
            })?;
            #[cfg(not(target_os = "ios"))]
            let _ = window;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("tsuburu could not start");
}

/// What the address answers while the stores are still being opened.
const OPENING: &str = include_str!("opening.html");

/// Serves the window straight away, and the interface once there is one.
///
/// Opening the stores is not always quick: a database the phone closed by
/// ending the process is checked through before it opens, and after an
/// update that is all of a two-gigabyte dialogue index. Waiting for it before
/// the window existed showed nothing for minutes, on the thread Android
/// expects to answer it.
///
/// With a `key`, the page shown while they open is behind it too, so the
/// window's very first request is the one that sets its cookie.
async fn serve(listener: tokio::net::TcpListener, key: Option<LaunchKey>) {
    let opened: Arc<OnceLock<Result<Router, String>>> = Arc::new(OnceLock::new());
    let front = Router::new().fallback({
        let opened = Arc::clone(&opened);
        move |request: Request| {
            let opened = Arc::clone(&opened);
            async move {
                match opened.get() {
                    Some(Ok(router)) => router.clone().oneshot(request).await.into_response(),
                    Some(Err(error)) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("tsuburu could not start: {error}"),
                    )
                        .into_response(),
                    None => (StatusCode::SERVICE_UNAVAILABLE, Html(OPENING)).into_response(),
                }
            }
        }
    });
    let front = match &key {
        Some(key) => key.required_by(front),
        None => front,
    };
    tauri::async_runtime::spawn(async move {
        if let Err(err) = axum::serve(listener, front).await {
            tracing::error!(%err, "the server stopped");
        }
    });

    // On a thread of its own, because opening a store is reading a file, not
    // waiting on one. Run here it held this worker for as long as it took,
    // and the server spawned just above was queued on the same worker where
    // no other could take it: the address answered nothing at all until the
    // stores were open, which is what the page was there to cover.
    let assembled = tauri::async_runtime::spawn_blocking(|| {
        tauri::async_runtime::block_on(tsuburu_server::boot::assemble(
            tsuburu_hitomi::Config::default(),
        ))
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|assembled| assembled.map_err(|e| e.to_string()));
    match assembled {
        Ok(state) => {
            // Asked once, as the desktop program does, and only asked: the
            // installer opens only when the reader presses the button. Here,
            // inside the runtime, because the check is a spawned task, and
            // before the router is handed over, so the first answer to the
            // window already says it is looking.
            tsuburu_server::update::check_at_start(&state);
            // Loopback only. A launch key, where there is one, is checked in
            // front of this router.
            let router = tsuburu_server::router(
                Arc::clone(&state),
                tsuburu_server::guard::Reach::ThisMachine,
            );
            opened.set(Ok(router)).ok();
            tracing::info!("opened");
            // After the stores are open, because opening them is what
            // creates the files.
            #[cfg(target_os = "ios")]
            keep_out_of_system_backup();
            // The top of the index is worth having before the first screen is drawn.
            state.warm(2).await;
        }
        Err(err) => {
            tracing::error!(%err, "tsuburu could not start");
            opened.set(Err(err)).ok();
        }
    }
}

/// Marks the files and folders [`tsuburu_store::KEPT_OUT_OF_SYSTEM_BACKUP`]
/// names as left out of iCloud and computer backups: the reading history,
/// the cards and words learned from hitomi and whatever can be fetched or
/// rebuilt again. A marked folder leaves out everything inside it. Paths
/// that exist only on Android, such as its WebView's session storage, are
/// not there and are passed over; WebKit keeps session storage in memory.
///
/// Done at every start: marking a file again changes nothing, and a file
/// made again after it was deleted - clearing the app's data, say - starts
/// without the mark. Android says the same in its backup rules instead.
#[cfg(target_os = "ios")]
fn keep_out_of_system_backup() {
    let dir = match tsuburu_store::data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            tracing::warn!(%error, "could not find the files to keep out of the backup");
            return;
        }
    };
    for name in tsuburu_store::KEPT_OUT_OF_SYSTEM_BACKUP {
        let path = dir.join(name);
        if !path.exists() {
            continue;
        }
        if let Err(error) = exclude_from_backup(&path) {
            tracing::warn!(%error, file = name, "could not keep a file out of the backup");
        }
    }
}

#[cfg(target_os = "ios")]
fn exclude_from_backup(path: &std::path::Path) -> Result<(), String> {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSNumber, NSString, NSURLIsExcludedFromBackupKey, NSURL};

    let path = path.to_str().ok_or("the path is not UTF-8")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let yes = NSNumber::numberWithBool(true);
    let value: &AnyObject = &yes;
    // SAFETY: the key is a static Foundation exports, and the value it takes
    // is an NSNumber holding a boolean, which `value` is.
    unsafe { url.setResourceValue_forKey_error(Some(value), NSURLIsExcludedFromBackupKey) }
        .map_err(|error| error.localizedDescription().to_string())
}

/// Loopback only, on the same port as last time if it can be had.
///
/// The interface keeps what the reader chose - the age they confirmed, how
/// they read, what they looked for lately - in the webview's own storage,
/// which belongs to an origin, and an origin is a port. A port of the
/// system's choosing is a different one every launch, so every launch opened
/// a phone that had never been used before. Nothing outside the phone can
/// reach any of these.
async fn bind() -> std::io::Result<tokio::net::TcpListener> {
    for port in 8420..8430 {
        if let Ok(listener) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            return Ok(listener);
        }
    }
    tokio::net::TcpListener::bind(("127.0.0.1", 0)).await
}
