//! A new game might have no commits. Dirty worktrees can carry different
//! pictures at the same commit. Fingerprint the files as well, in path order.
use crate::process;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

pub(super) const START: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a, as in the build cache. These are change detectors.
pub(super) fn add(start: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(start, |n, b| (n ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

fn file(start: u64, path: &Path) -> io::Result<u64> {
    let mut source = File::open(path)?;
    let mut digest = add(start, &source.metadata()?.len().to_le_bytes());
    let mut block = [0u8; 65536];
    loop {
        let read = source.read(&mut block)?;
        if read == 0 {
            return Ok(digest);
        }
        digest = add(digest, &block[..read]);
    }
}

/// With the engine in a library beside it, the program still holds the number of that one library.
pub(super) fn program(path: &Path) -> Option<String> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    file(START, path).ok().map(|digest| format!("{digest:016x}"))
}

fn sources(root: &Path, engine: bool) -> io::Result<String> {
    let mut projects = vec![root.to_owned()];
    if engine {
        let crates = root.join("crates");
        if crates.symlink_metadata()?.is_dir() {
            for project in fs::read_dir(crates)? {
                let project = project?;
                if project.file_type()?.is_dir() {
                    projects.push(project.path());
                }
            }
        }
    }
    let mut open = Vec::new();
    for project in projects {
        for entry in fs::read_dir(project)? {
            let path = entry?.path();
            if matches!(
                path.file_name().and_then(|s| s.to_str()),
                Some(
                    "src"
                        | "assets"
                        | "shaders"
                        | "Cargo.toml"
                        | "Cargo.lock"
                        | "build.rs"
                        | "input.toml"
                        | "kits.toml"
                )
            ) {
                open.push(path);
            }
        }
    }
    let mut files = Vec::new();
    while let Some(path) = open.pop() {
        let kind = path.symlink_metadata()?.file_type();
        if kind.is_dir() {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if !matches!(entry.file_name().to_str(), Some(".git" | ".x" | "target")) {
                    open.push(entry.path());
                }
            }
        } else if kind.is_file() {
            let name =
                path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
            files.push((name, path));
        }
    }
    files.sort();
    let mut digest = START;
    for (name, path) in files {
        digest = file(add(add(digest, name.as_bytes()), &[0]), &path)?;
    }
    Ok(format!("{digest:016x}"))
}

pub(super) fn revision(folder: &Path, engine: bool) -> Value {
    let at = folder.to_string_lossy();
    let git = |what: &str| process::ask("git", &["-C", &at, "rev-parse", what]);
    // A vendored copy of the engine can live inside an unrelated repository.
    let head = git("--show-prefix").filter(|prefix| !engine || prefix.trim().is_empty()).and_then(|_| git("HEAD"));
    let dirty = head.as_ref().and_then(|_| process::ask("git", &["-C", &at, "status", "--porcelain", "--", "."]));
    json!({"commit":head.map(|s|s.trim().to_string()),"dirty":dirty.map(|s|!s.is_empty()),
        "fingerprint":sources(folder,engine).ok()})
}

#[test]
fn changed_images_and_shaders_are_identifiable_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["assets", "src", "target", "crates/card/shaders"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    let before = sources(root, false).unwrap();
    fs::write(root.join("target/ignore"), "a build").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("target"), root.join("assets/link")).unwrap();
    assert_eq!(sources(root, false).unwrap(), before);
    let with_crates = sources(root, true).unwrap();
    fs::write(root.join("crates/card/shaders/water.wgsl"), "new").unwrap();
    assert_ne!(sources(root, true).unwrap(), with_crates);
    assert_eq!(sources(root, false).unwrap(), before);
    fs::write(root.join("assets/path.toml"), "a").unwrap();
    let after = sources(root, false).unwrap();
    assert_ne!(after, before);
    fs::write(root.join("assets/path.toml"), "b").unwrap();
    assert_ne!(sources(root, false).unwrap(), after);
}
