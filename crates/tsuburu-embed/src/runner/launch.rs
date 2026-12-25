//! Unpacking and starting the model server: the only part of the runner that
//! starts programs.
//!
//! Not compiled for a phone. Neither has a model server to run, and on
//! Android std starts a program by forking, which can leave the child
//! blocked before its exec (see `platform_ocr` in tsuburu-ocr).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use tokio::process::Command;

use super::{LLAMA, Pinned, Progress, RunError, Runner, Serving, VERIFIED, find_server};

/// How long to wait for the server to load the weights and answer.
const READY_TRIES: usize = 600;

/// llama.cpp's server reads `--api-key` from this variable as well.
pub(super) const API_KEY_VARIABLE: &str = "LLAMA_API_KEY";

/// Where the system's own `tar` is.
///
/// Named in full rather than looked up: on Windows the search for a bare
/// command includes the directory the program is in, so an install directory
/// somebody else can write to is a way to be handed a different `tar` - and
/// this one is run on bytes that have just been downloaded.
fn system_tar() -> &'static str {
    if cfg!(windows) { r"C:\Windows\System32\tar.exe" } else { "/usr/bin/tar" }
}

impl Runner {
    /// The llama.cpp build for this computer, unpacked beside the weights.
    pub(super) async fn fetch_server(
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

    pub(super) async fn start(
        self: &Arc<Self>,
        server: &Path,
        model: &Path,
    ) -> Result<(), RunError> {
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

pub(super) fn fresh_key() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn free_port() -> Option<u16> {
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
