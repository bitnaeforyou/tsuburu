//! The iPhone shell's back swipe decision, tested from the root workspace.
//!
//! The shell (`mobile/src-tauri`) is outside the workspace, so the workspace
//! tests would never run the tests beside its matcher. Building the same
//! file here does, and its check against the router's address list then
//! breaks the run when the two disagree. Its iOS half is behind
//! `cfg(target_os = "ios")` and is not built here.

#[path = "../../../mobile/src-tauri/src/back_swipe.rs"]
mod back_swipe;
