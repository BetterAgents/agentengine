//! `target/scratch`: clones, trial games, logs and pictures of whoever works in this worktree. By the rules of the
//! repository nothing in it has to be kept. Work in a repository is an exception, as somebody can have forgotten it.
//! `target/tmp`, which cargo gives to tests, holds the same kinds of things and is treated the same.
use super::super::are;
use super::{GIT, Problem, Result, real};
use std::fs;
use std::path::{Path, PathBuf};

pub fn folder(target: &Path) -> PathBuf {
    target.join("scratch")
}

/// Where links and repositories are nothing unusual.
pub fn trials(target: &Path) -> [PathBuf; 2] {
    [folder(target), target.join("tmp")]
}

/// The folders with files of a repository, and those in which git keeps one. The second can be there without the first,
/// as for a submodule that was given up. Never through a link.
fn repositories(scratch: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut checkouts, mut stores) = (Vec::new(), Vec::new());
    let mut open = vec![scratch.to_owned()];
    while let Some(path) = open.pop() {
        let fail = |e| Problem::file(&path, &e);
        let mut names = Vec::new();
        for item in fs::read_dir(&path).map_err(fail)? {
            let item = item.map_err(fail)?;
            if item.file_type().map_err(fail)?.is_dir() {
                open.push(item.path());
            }
            names.push(item.file_name().to_ascii_lowercase());
        }
        let has = |name: &str| names.iter().any(|one| one == name);
        if has("head") && has("objects") && has("refs") {
            stores.push(path.clone());
        }
        if has(".git") {
            checkouts.push(path);
        }
    }
    Ok((checkouts, stores))
}

/// Refuse while there is work in the trials of this build that is nowhere else.
pub fn kept(target: &Path) -> Result<()> {
    trials(target).iter().try_for_each(|folder| kept_in(folder))
}

fn kept_in(scratch: &Path) -> Result<()> {
    match fs::symlink_metadata(scratch) {
        Ok(data) if data.is_dir() => {}
        Ok(_) => return Err(Problem::no(format!("{} is no folder", scratch.display())).fix("look at it first")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Problem::file(scratch, &e)),
    }
    let whole = real(scratch).ok_or_else(|| Problem::no(format!("cannot locate {}", scratch.display())))?;
    let is_inside = |path: &str| real(Path::new(path)).is_some_and(|path| path.starts_with(&whole));
    let (checkouts, stores) = repositories(scratch)?;
    let refuse = |place: &Path, what: &str, fix: &str| {
        let delete = format!("if it is only a trial of your own, delete {}", place.display());
        Problem::no(format!("{} {what}", place.display())).fix(format!("{fix}, or {delete}"))
    };
    let unknown = |place: &Path| refuse(place, "is a repository that git cannot read", "look at what is in it");
    // Nothing here may write, not even the index.
    let quiet = ["--no-optional-locks", "-c", "core.fsmonitor=false"];
    for place in &checkouts {
        let git = |words: &[&str]| GIT.text(place, &[&quiet, words].concat()).map_err(|_| unknown(place));
        let common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        if !is_inside(&common) {
            // Git passes over a broken one, such as what a cleanup that was stopped has left, and finds the one around.
            if place.join(".git").is_dir() {
                return Err(unknown(place));
            }
            // Git would go on listing it, and its branch would stay taken.
            let what = format!("belongs to the repository {common}");
            return Err(refuse(place, &what, "take it away with `git worktree remove`"));
        }
        let ask = ["status", "--porcelain", "--ignore-submodules=none", "--untracked-files=normal"];
        if !git(&ask)?.is_empty() {
            return Err(refuse(place, "has work that is not committed", "commit and push it"));
        }
    }
    for store in &stores {
        let folder = store.to_string_lossy();
        // The files of a submodule can be gone, and git would look for them.
        let from = ["--git-dir", &*folder, "--work-tree", "."];
        let git = |words: &[&str]| GIT.text(store, &[&quiet[..], &from, words].concat());
        let own = if store.ends_with(".git") { store.parent().unwrap_or(store) } else { store };
        let trees = git(&["worktree", "list", "--porcelain", "-z"]).map_err(|_| unknown(own))?;
        let mut trees = trees.split('\0').filter_map(|line| line.strip_prefix("worktree "));
        if let Some(outside) = trees.find(|tree| !is_inside(tree)) {
            let fix = "take that away with `git worktree remove` or `git worktree prune`";
            return Err(refuse(own, &format!("has the worktree {outside}"), fix));
        }
        // Only made by `git clone`, and nothing since. Without all branches its commit can be on no remote.
        let past = git(&["reflog", "show", "--all", "--format=%gs"]).unwrap_or_default();
        if !past.is_empty() && past.lines().all(|line| line.starts_with("clone: ")) {
            continue;
        }
        // A new repository has no HEAD to name yet. The stash is one more of all its names.
        let head: &[&str] = if git(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() { &["HEAD"] } else { &[] };
        let ask = [&["rev-list", "--count"], head, &["--all", "--not", "--remotes"]].concat();
        let count = git(&ask).map_err(|_| unknown(own))?;
        if count != "0" {
            return Err(refuse(own, &format!("has {} on no remote", are(&count)), "push them"));
        }
    }
    Ok(())
}
