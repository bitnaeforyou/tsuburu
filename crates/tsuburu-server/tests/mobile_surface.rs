//! What the phone shell and the CLI name from this crate, with the argument
//! types they pass.
//!
//! The shell (`mobile/src-tauri`) is outside the workspace, so nothing here
//! builds it; this file breaks instead when a name it uses moves or changes
//! shape. Nothing is started: `boot::assemble` is named as a function item
//! and never called, and the closures are only type-checked. The shell's
//! `tsuburu_host::note_machine` exists on Android alone and is not named here.

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use tsuburu_server::boot::{self, BootError};
use tsuburu_server::guard::{AllowedHosts, Reach};
use tsuburu_server::launch_key::LaunchKey;
use tsuburu_server::{AppState, router, router_with_allowed_hosts, update};

/// Pins the argument and output of `boot::assemble` without calling it, so
/// no store is opened whatever shape the function takes.
fn boots<F, Fut>(_: F)
where
    F: Fn(tsuburu_hitomi::Config) -> Fut,
    Fut: Future<Output = Result<Arc<AppState>, BootError>>,
{
}

#[test]
fn what_the_shell_names_still_compiles() {
    boots(boot::assemble);
    let _opened = |assembled: Result<Arc<AppState>, BootError>| -> Result<Router, String> {
        let state = assembled.map_err(|e| e.to_string())?;
        Ok(router(Arc::clone(&state), Reach::ThisMachine))
    };
    let _warm = |state: Arc<AppState>| async move { state.warm(2).await };
    let _check_at_start: fn(&Arc<AppState>) = update::check_at_start;
    let _generate: fn() -> std::io::Result<LaunchKey> = LaunchKey::generate;
    let _entry = |key: Option<LaunchKey>| {
        key.as_ref().map_or_else(|| "/".to_string(), LaunchKey::entry_path)
    };
    let _front = |key: &LaunchKey, front: Router| -> (LaunchKey, Router) {
        (key.clone(), key.required_by(front))
    };
    let _data_dir: fn() -> Result<std::path::PathBuf, tsuburu_store::StoreError> =
        tsuburu_store::data_dir;
    let _kept_out: &[&str] = tsuburu_store::KEPT_OUT_OF_SYSTEM_BACKUP;
}

#[test]
fn what_the_cli_names_still_compiles() {
    let _serve = |assembled: Result<Arc<AppState>, BootError>,
                  reach: Reach,
                  allowed_hosts: AllowedHosts|
     -> Option<Router> {
        let state = match assembled {
            Ok(state) => state,
            Err(BootError::AlreadyRunning) => return None,
            Err(err) => panic!("{err}"),
        };
        tsuburu_update::sweep();
        state.updater.check_at_start();
        state.quit.offer();
        let _quit = state.quit.asked();
        let app = router_with_allowed_hosts(Arc::clone(&state), reach, allowed_hosts.clone());
        if reach == Reach::Network || reach == Reach::ThisMachine {
            let _names: Vec<&str> = allowed_hosts.iter().collect();
        }
        if let Some(grinder) = &state.grinder {
            grinder.shutdown();
        }
        Some(app)
    };
    let _warm = |state: Arc<AppState>, levels: usize| async move { state.warm(levels).await };
    let _parse = |entries: Vec<&str>| -> Result<bool, String> {
        let hosts = AllowedHosts::parse(entries).map_err(|e| e.to_string())?;
        Ok(hosts.is_empty() && hosts == AllowedHosts::default())
    };
}

#[test]
fn boot_errors_read_as_the_shell_and_the_cli_show_them() {
    assert_eq!(BootError::AlreadyRunning.to_string(), "tsuburu is already running");
    assert_eq!(
        BootError::Fatal("failed to build the HTTP client: no TLS".into()).to_string(),
        "failed to build the HTTP client: no TLS"
    );
}
