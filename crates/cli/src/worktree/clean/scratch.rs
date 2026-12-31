//! `target/scratch`: clones, trial games, logs and pictures of whoever works in this worktree. By the rules of the
//! repository nothing in it has to be kept. Work in a repository is an exception, as somebody can have forgotten it.
use super::super::are;
use super::{GIT, Problem, Result, real};
use std::fs;
use std::path::{Path, PathBuf};

pub fn folder(target: &Path) -> PathBuf {
    target.join("scratch")
}

/// Every folder with a `.git`, and those that are a repository without files. Never through a link.
fn repositories(scratch: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut open = vec![scratch.to_owned()];
    while let Some(path) = open.pop() {
        let fail = |e| Problem::file(&path, &e);
        let (mut names, mut below) = (Vec::new(), Vec::new());
        for item in fs::read_dir(&path).map_err(fail)? {
            let item = item.map_err(fail)?;
            let name = item.file_name().to_ascii_lowercase();
            if item.file_type().map_err(fail)?.is_dir() && name != ".git" {
                below.push(item.path());
            }
            names.push(name);
        }
        let has = |name: &str| names.iter().any(|one| one == name);
        if has(".git") || has("head") && has("objects") && has("refs") {
            found.push(path);
        }
        open.append(&mut below);
    }
    Ok(found)
}

/// Refuse while there is work in the scratch folder of this build that is nowhere else.
pub fn kept(target: &Path) -> Result<()> {
    let scratch = folder(target);
    match fs::symlink_metadata(&scratch) {
        Ok(data) if data.is_dir() => {}
        Ok(_) => return Err(Problem::no(format!("{} is no folder", scratch.display())).fix("look at it first")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Problem::file(&scratch, &e)),
    }
    let whole = real(&scratch).ok_or_else(|| Problem::no(format!("cannot locate {}", scratch.display())))?;
    for place in repositories(&scratch)? {
        let refuse = |what: &str, fix: &str| {
            let delete = format!("if it is only a trial of your own, delete {}", place.display());
            Problem::no(format!("{} {what}", place.display())).fix(format!("{fix}, or {delete}"))
        };
        let look = "look at what is in it";
        let unknown = |_| refuse("is a repository that git cannot read", look);
        let git = |words: &[&str]| {
            let quiet = ["--no-optional-locks", "-c", "core.fsmonitor=false"];
            GIT.text(&place, &[&quiet, words].concat())
        };
        let common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).map_err(unknown)?;
        if real(Path::new(&common)).is_none_or(|common| !common.starts_with(&whole)) {
            // Git would go on listing it, and its branch would stay taken.
            return Err(refuse(&format!("is a worktree of {common}"), "take it away with `git worktree remove`"));
        }
        if git(&["rev-parse", "--is-bare-repository"]).map_err(unknown)? != "true" {
            let ask = ["status", "--porcelain", "--ignore-submodules=none", "--untracked-files=normal"];
            if !git(&ask).map_err(unknown)?.is_empty() {
                return Err(refuse("has work that is not committed", "commit and push it"));
            }
        }
        // A new repository has no HEAD to name yet. The stash is one more of all its names.
        let head: &[&str] = if git(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() { &["HEAD"] } else { &[] };
        let ask = [&["rev-list", "--count"], head, &["--all", "--not", "--remotes"]].concat();
        let count = git(&ask).map_err(unknown)?;
        if count != "0" {
            return Err(refuse(&format!("has {} on no remote", are(&count)), "push them"));
        }
    }
    Ok(())
}
