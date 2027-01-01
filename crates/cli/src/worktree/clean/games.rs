//! `.x` of the games in a worktree, which git ignores. Most of it is made again by the next start, and is as large as a
//! build: cooked files, and copies of a game that a test laid out. That goes away with the build. All else stays and is
//! named, because nobody can make it again: saved games, what was recorded before a crash, a file of one's own.
use super::list::bytes;
use super::{GIT, Problem, Result, linked, size};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const FOLDER: &str = ".x";
/// The folders in `.x` that commands and games make again, or that only tell what one of them did. What is not here,
/// such as a new name, stays.
const AGAIN: [&str; 19] = [
    "alone",
    "aside",
    "assets",
    "bin",
    "critic",
    "eager",
    "export-assets",
    "film",
    "log",
    "maps",
    "peer-assets",
    "pictures",
    "playtest",
    "probes",
    "run",
    "shots",
    "start",
    "tool",
    "watch",
];
/// Not worth a word.
const SMALL: [&str; 4] = [".gitignore", ".DS_Store", "run.lock", "piece"];

#[derive(PartialEq, Eq)]
pub struct Found {
    /// The folders that go away.
    pub again: Vec<PathBuf>,
    /// What stays, and holds something. With a path in it if only that is the reason.
    pub kept: Vec<(PathBuf, Option<PathBuf>)>,
}

/// What lies in `.x` of each game that belongs to this worktree. Submodules and repositories in it look after their own.
pub fn of(place: &Path) -> Result<Found> {
    let ask = ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"];
    let listed = GIT.bytes(place, &ask)?;
    let mut all = BTreeSet::new();
    for path in listed.split(|byte| *byte == 0).filter_map(|path| std::str::from_utf8(path).ok()) {
        let parts: Vec<_> = path.split('/').collect();
        // `target` has its own rules.
        if let Some(at) = parts.iter().position(|part| *part == FOLDER)
            && parts[0] != "target"
        {
            all.insert(parts[..=at].join("/"));
        }
    }
    let mut found = Found { again: Vec::new(), kept: Vec::new() };
    for folder in all {
        let is_tracked = !GIT.bytes(place, &["--icase-pathspecs", "ls-files", "-z", "--", &folder])?.is_empty();
        if !is_tracked {
            look(&place.join(folder), &mut found)?;
        }
    }
    Ok(found)
}

fn look(x: &Path, found: &mut Found) -> Result<()> {
    let data = fs::symlink_metadata(x).map_err(|e| Problem::file(x, &e))?;
    if linked(&data) || !data.is_dir() {
        return Ok(());
    }
    for path in inside(x)? {
        let name = path.file_name().unwrap_or_default();
        let is = |names: &[&str]| names.iter().any(|one| name == *one);
        let data = fs::symlink_metadata(&path).map_err(|e| Problem::file(&path, &e))?;
        let is_folder = data.is_dir() && !linked(&data);
        if is_folder && is(&AGAIN) {
            // Somebody can have played the copy of a game that lies in it.
            let mut nested = Found { again: Vec::new(), kept: Vec::new() };
            games_in(&path, &mut nested)?;
            match nested.kept.into_iter().next() {
                Some((inside, _)) => found.kept.push((path, Some(inside))),
                None => found.again.push(path),
            }
        } else if !is(&SMALL) && (!is_folder || holds(&path)?) {
            found.kept.push((path, None));
        }
    }
    Ok(())
}

fn games_in(folder: &Path, found: &mut Found) -> Result<()> {
    for path in inside(folder)? {
        if path.ends_with(FOLDER) {
            look(&path, found)?;
        } else if path.symlink_metadata().is_ok_and(|data| data.is_dir() && !linked(&data)) {
            games_in(&path, found)?;
        }
    }
    Ok(())
}

/// Whether there is more than empty folders.
fn holds(folder: &Path) -> Result<bool> {
    for path in inside(folder)? {
        let is_folder = path.symlink_metadata().is_ok_and(|data| data.is_dir() && !linked(&data));
        if !is_folder || holds(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn inside(folder: &Path) -> Result<Vec<PathBuf>> {
    let fail = |e| Problem::file(folder, &e);
    let mut all = Vec::new();
    for item in fs::read_dir(folder).map_err(fail)? {
        all.push(item.map_err(fail)?.path());
    }
    all.sort_unstable();
    Ok(all)
}

impl Found {
    /// What stays, for whoever cleans.
    pub fn told(&self, place: &Path) -> Option<String> {
        let short = |path: &Path| path.strip_prefix(place).unwrap_or(path).display().to_string();
        let one = |(path, inside): &(PathBuf, Option<PathBuf>)| {
            let held = if path.is_dir() { bytes(path) } else { path.metadata().map_or(0, |data| data.len()) };
            let held = if held < 1_000_000 { String::new() } else { format!(" with {}", size(held)) };
            let why = inside.as_ref().map_or_else(String::new, |inside| format!(" because of {}", short(inside)));
            format!("{}{held}{why}", short(path))
        };
        let all: Vec<String> = self.kept.iter().map(one).collect();
        (!all.is_empty()).then(|| {
            format!(
                "Left, as no command makes it again, such as saved games or what was recorded before a crash: {}. \
                 Look at it, and delete what nobody needs",
                all.join(", ")
            )
        })
    }
}
