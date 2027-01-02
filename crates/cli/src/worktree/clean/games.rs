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
const AGAIN: [&str; 21] = [
    "alone",
    "aside",
    "ask",
    "assets",
    "bin",
    "critic",
    "eager",
    "export-assets",
    "far",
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
/// The most that the answer of a cleanup names.
const NAMED: usize = 8;
/// Not worth a word.
const SMALL: [&str; 5] = [".gitignore", ".DS_Store", "run.lock", "piece", "icon.res"];
/// The same, if it is a file.
const LOGS: [&str; 2] = ["rounds.jsonl", "rounds.old.jsonl"];

#[derive(Default, PartialEq, Eq)]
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
    let mut found = Found::default();
    for folder in all {
        let is_tracked = !GIT.bytes(place, &["--icase-pathspecs", "ls-files", "-z", "--", &folder])?.is_empty();
        if !is_tracked {
            look(&place.join(folder), true, &mut found)?;
        }
    }
    Ok(found)
}

/// The same for whoever deletes the whole worktree. What `of` leaves alone goes away then, so this looks there too:
/// beside files that git tracks, and in folders that git ignores as a whole. Work in a repository there is a refusal.
pub fn all_of(place: &Path) -> Result<Found> {
    let mut found = of(place)?;
    let ask = ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"];
    let listed = GIT.bytes(place, &ask)?;
    let mut partly = BTreeSet::new();
    for path in listed.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        let Ok(path) = std::str::from_utf8(path) else {
            found.kept.push((place.join(&*String::from_utf8_lossy(path)), None));
            continue;
        };
        let parts: Vec<_> = path.split('/').collect();
        if parts.contains(&"target") {
            continue;
        }
        let whole = place.join(path);
        if let Some(at) = parts.iter().position(|part| *part == FOLDER) {
            let x = place.join(parts[..=at].join("/"));
            if let Some(name) = parts.get(at + 1).filter(|name| !name.is_empty())
                && partly.insert(x.join(name))
            {
                one(&x.join(name), true, &mut found)?;
            }
        } else if path.ends_with('/') {
            super::scratch::kept(std::slice::from_ref(&whole))?;
            games_in(&whole, true, &mut found)?;
        }
    }
    found.again.sort_unstable();
    found.again.dedup();
    found.kept.sort_unstable();
    found.kept.dedup();
    Ok(found)
}

/// The script that leads to a crash, which a bot found in a run that no other is like.
fn is_crash(file: &Path) -> bool {
    file.to_string_lossy().ends_with("-crash.play")
}

/// A picture with a name of its own, from whoever played or compares. Those of commands begin with their tick.
fn is_picture(file: &Path) -> bool {
    file.extension().is_some_and(|end| end == "png") && !crate::sheets::is_numbered(file) && !is_hidden(file)
}
fn is_hidden(file: &Path) -> bool {
    file.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

/// `is_own` says that it is a game that somebody works on, and no copy that a command laid out.
fn look(x: &Path, is_own: bool, found: &mut Found) -> Result<()> {
    let data = fs::symlink_metadata(x).map_err(|e| Problem::file(x, &e))?;
    if linked(&data) || !data.is_dir() {
        return Ok(());
    }
    inside(x)?.iter().try_for_each(|path| one(path, is_own, found))
}

/// One file or folder in `.x`.
fn one(path: &Path, is_own: bool, found: &mut Found) -> Result<()> {
    let name = path.file_name().unwrap_or_default();
    let is = |names: &[&str]| names.iter().any(|one| name == *one);
    let data = fs::symlink_metadata(path).map_err(|e| Problem::file(path, &e))?;
    let is_folder = data.is_dir() && !linked(&data);
    if is_folder && is(&AGAIN) {
        // Somebody can have played the copy of a game that lies in it.
        let mut nested = Found::default();
        games_in(path, false, &mut nested)?;
        let made = match name.to_str() {
            Some("playtest") => first(path, is_crash)?,
            Some("shots") if is_own => first(path, is_picture)?,
            _ => None,
        };
        match made.or_else(|| nested.kept.into_iter().next().map(|(inside, _)| inside)) {
            Some(inside) => found.kept.push((path.to_owned(), Some(inside))),
            None => found.again.push(path.to_owned()),
        }
    } else if !(is(&SMALL) || is(&LOGS) && !is_folder) && (!is_folder || first(path, |file| !is_told(file))?.is_some())
    {
        found.kept.push((path.to_owned(), None));
    }
    Ok(())
}

/// How to use the pieces that `add` has just brought, beside what it has replaced.
fn is_told(file: &Path) -> bool {
    file.ends_with("kits/use.txt")
}

fn games_in(folder: &Path, is_own: bool, found: &mut Found) -> Result<()> {
    for path in inside(folder)? {
        if path.ends_with(FOLDER) {
            look(&path, is_own, found)?;
        } else if path.symlink_metadata().is_ok_and(|data| data.is_dir() && !linked(&data)) {
            games_in(&path, is_own, found)?;
        }
    }
    Ok(())
}

/// The first file of this kind in a folder and those in it.
fn first(folder: &Path, is: fn(&Path) -> bool) -> Result<Option<PathBuf>> {
    for path in inside(folder)? {
        let is_folder = path.symlink_metadata().is_ok_and(|data| data.is_dir() && !linked(&data));
        let found = if is_folder { first(&path, is)? } else { is(&path).then_some(path) };
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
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
    /// Each `.x` that holds anything.
    pub fn folders(&self) -> Vec<PathBuf> {
        let all = self.again.iter().chain(self.kept.iter().map(|(path, _)| path));
        let all: BTreeSet<_> = all.filter_map(|path| path.parent()).collect();
        all.into_iter().map(Path::to_owned).collect()
    }
    /// What nobody can make again, by its path in `place`. At most so many.
    pub fn names(&self, place: &Path, most: usize) -> Option<String> {
        let short = |path: &Path| path.strip_prefix(place).unwrap_or(path).display().to_string();
        let one = |(path, inside): &(PathBuf, Option<PathBuf>)| {
            let held = if path.is_dir() { bytes(path) } else { path.metadata().map_or(0, |data| data.len()) };
            let held = if held < 1_000_000 { String::new() } else { format!(" with {}", size(held)) };
            let why = inside.as_ref().map_or_else(String::new, |inside| format!(" because of {}", short(inside)));
            format!("{}{held}{why}", short(path))
        };
        let mut all: Vec<String> = self.kept.iter().take(most).map(one).collect();
        if self.kept.len() > most {
            all.push(format!("and {} more beside them", self.kept.len() - most));
        }
        (!all.is_empty()).then(|| all.join(", "))
    }
    /// What stays, for whoever cleans.
    pub fn told(&self, place: &Path) -> Option<String> {
        self.names(place, NAMED).map(|names| {
            format!(
                "Left, because it may be all there is of it, such as saved games or what was recorded before a crash: \
                 {names}. Look at it, and delete what nobody needs"
            )
        })
    }
}
