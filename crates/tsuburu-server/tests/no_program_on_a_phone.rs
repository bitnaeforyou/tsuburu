//! Nothing the phone shell links starts a program.
//!
//! On Android std starts a program by forking and then exec'ing, and a child
//! that blocks between the two leaves the app waiting on it for ever; an
//! iPhone has no programs to start. So every place in the sources that can
//! start one is listed here with what keeps it out of a phone build, and a
//! new one fails this test until somebody decides the same for it.
//!
//! Reads only tracked sources and the shell's lockfile, all of which the
//! public mirror carries too.

use std::fs;
use std::path::{Path, PathBuf};

/// What starting a program looks like in this code base.
const SPAWN_MARKS: [&str; 4] =
    ["process::Command", "Command::new", "tokio::process", "posix_spawn"];

/// The cfg every phone-free item or module carries.
const NOT_ON_A_PHONE: &str = r#"not(any(target_os = "android", target_os = "ios"))"#;

/// Crates that start programs by design, none of which the shell may carry.
const SPAWNING_CRATES: [&str; 7] = [
    "open",
    "opener",
    "which",
    "webbrowser",
    "tauri-plugin-shell",
    "tauri-plugin-opener",
    "tauri-plugin-process",
];

/// Why a file that starts programs is not a phone's concern.
enum KeptOff {
    /// The whole file is a module declared, in `parent`, straight after a
    /// cfg that leaves phones out. Checked.
    Module { parent: &'static str },
    /// The file belongs to a crate the shell's lockfile does not carry.
    /// Checked.
    DesktopCrate { package: &'static str },
    /// Every mark is inside the file's `#[cfg(test)] mod tests`. Checked.
    TestsOnly,
    /// Each item that starts a program carries [`NOT_ON_A_PHONE`] (or is
    /// for macOS or Windows alone). Checked by whoever adds the file here.
    Items,
}

const ALLOWED: &[(&str, KeptOff)] = &[
    (
        "crates/tsuburu-ocr/src/tesseract.rs",
        KeptOff::Module { parent: "crates/tsuburu-ocr/src/lib.rs" },
    ),
    (
        "crates/tsuburu-embed/src/runner/launch.rs",
        KeptOff::Module { parent: "crates/tsuburu-embed/src/runner.rs" },
    ),
    ("crates/tsuburu/src/main.rs", KeptOff::DesktopCrate { package: "tsuburu" }),
    ("crates/tsuburu-dialogue/src/store.rs", KeptOff::TestsOnly),
    // `reveal` and the file managers it starts.
    ("crates/tsuburu-host/src/lib.rs", KeptOff::Items),
    // `replace_self` and its `tar`.
    ("crates/tsuburu-update/src/lib.rs", KeptOff::Items),
    // Names `tokio::process::Child`, the handle `launch` fills in, only.
    ("crates/tsuburu-embed/src/runner.rs", KeptOff::Items),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(relative: &str) -> String {
    let path = repo_root().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("listing {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(path);
        }
    }
}

/// The scanned sources, as `/`-separated paths from the repository root.
fn scanned_sources() -> Vec<String> {
    let root = repo_root();
    let mut dirs = vec![root.join("mobile/src-tauri/src")];
    for krate in fs::read_dir(root.join("crates")).expect("the crates directory") {
        let src = krate.expect("a crate entry").path().join("src");
        if src.is_dir() {
            dirs.push(src);
        }
    }
    let mut files = Vec::new();
    for dir in &dirs {
        rust_files(dir, &mut files);
    }
    let mut relative: Vec<String> = files
        .iter()
        .map(|file| {
            let inside = file.strip_prefix(&root).expect("a file under the root");
            let parts: Vec<String> =
                inside.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            parts.join("/")
        })
        .collect();
    relative.sort();
    relative
}

/// The lines that start a program, by line number; comments do not count.
fn spawn_lines(source: &str) -> Vec<(usize, &str)> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .filter(|(_, line)| SPAWN_MARKS.iter().any(|mark| line.contains(mark)))
        .map(|(index, line)| (index + 1, line))
        .collect()
}

fn module_name(relative: &str) -> &str {
    let file = relative.rsplit('/').next().expect("a file name");
    file.strip_suffix(".rs").expect("a Rust file")
}

fn locked_packages(lockfile: &str) -> Vec<&str> {
    lockfile
        .lines()
        .filter_map(|line| line.strip_prefix("name = \""))
        .filter_map(|rest| rest.strip_suffix('"'))
        .collect()
}

fn check_kept_off(relative: &str, kept_off: &KeptOff, source: &str) {
    match kept_off {
        KeptOff::Module { parent } => {
            let declaration = format!("mod {};", module_name(relative));
            let parent_source = read(parent);
            let lines: Vec<&str> = parent_source.lines().map(str::trim).collect();
            let gated = lines.windows(2).any(|pair| {
                pair[0].starts_with("#[cfg(")
                    && pair[0].contains(NOT_ON_A_PHONE)
                    && (pair[1] == declaration || pair[1] == format!("pub {declaration}"))
            });
            assert!(
                gated,
                "{parent} must declare `{declaration}` right after a cfg with {NOT_ON_A_PHONE}"
            );
        }
        KeptOff::DesktopCrate { package } => {
            let lockfile = read("mobile/src-tauri/Cargo.lock");
            assert!(
                !locked_packages(&lockfile).contains(package),
                "the phone shell now carries `{package}`, which starts programs in {relative}"
            );
        }
        KeptOff::TestsOnly => {
            let tests_start = source
                .lines()
                .position(|line| line.trim() == "mod tests {")
                .unwrap_or_else(|| panic!("{relative} has no `mod tests`"));
            for (number, line) in spawn_lines(source) {
                assert!(
                    number > tests_start,
                    "{relative}:{number} starts a program outside its tests: {line}"
                );
            }
        }
        KeptOff::Items => {}
    }
}

#[test]
fn every_place_that_starts_a_program_is_kept_off_a_phone() {
    let mut unlisted = Vec::new();
    for relative in scanned_sources() {
        let source = read(&relative);
        let found = spawn_lines(&source);
        match ALLOWED.iter().find(|(path, _)| *path == relative) {
            Some((_, kept_off)) => check_kept_off(&relative, kept_off, &source),
            None => unlisted
                .extend(found.iter().map(|(n, line)| format!("{relative}:{n}: {}", line.trim()))),
        }
    }
    assert!(
        unlisted.is_empty(),
        "these start a program and are not in ALLOWED; keep them off a phone and list them:\n{}",
        unlisted.join("\n")
    );
}

/// A stale entry would let a new spawn into that file unnoticed.
#[test]
fn every_listed_file_still_starts_a_program() {
    for (relative, _) in ALLOWED {
        assert!(
            !spawn_lines(&read(relative)).is_empty(),
            "{relative} no longer starts a program; drop it from ALLOWED"
        );
    }
}

#[test]
fn the_phone_shell_carries_no_crate_that_starts_programs() {
    let lockfile = read("mobile/src-tauri/Cargo.lock");
    let packages = locked_packages(&lockfile);
    assert!(packages.contains(&"tsuburu-mobile"), "not the shell's lockfile");
    for name in SPAWNING_CRATES {
        assert!(!packages.contains(&name), "mobile/src-tauri/Cargo.lock carries `{name}`");
    }
}
