//! A cleanup suggestion and the explicit command have the same requirements. Never infer a
//! finished build from a name, a missing branch, or the timestamp of the top directory alone.
use super::{Worktree, all, common, git, git_bytes, kept, last, meant, real, resolve, top};
use crate::out::Context;
use crate::problem::{Problem, Result};
use agentengine_turns::{Job, snapshot};
use serde_json::json;
use std::fs::{self, File, Metadata};
use std::path::Path;
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_hours(24);

/// Keep Cargo out of the profiles we inspected until the whole build is gone.
#[derive(Default)]
struct Build {
    bytes: u64,
    locks: Vec<File>,
}

fn line(folder: &Path) -> Result<Vec<Job>> {
    let problem = |why: &str| {
        Problem::no(format!("cannot check jobs in this worktree: {why}"))
            .fix("check AGENTENGINE_TURNS and try again with the line available")
    };
    snapshot(folder).map_err(|e| problem(&e.to_string()))?.ok_or_else(|| problem("the line is off"))
}

fn idle(place: &Path, jobs: &[Job]) -> Result<()> {
    for job in jobs {
        let at = real(&job.folder)
            .filter(|_| job.folder.is_absolute())
            .ok_or_else(|| Problem::no(format!("cannot locate {job}")).fix("wait for that job to finish"))?;
        if at.starts_with(place) {
            return Err(Problem::no(format!("{job} still uses this worktree")).fix("let the job finish first"));
        }
    }
    Ok(())
}

/// The branch is an ancestor, or a single squash on the first-parent history has its *complete*
/// change. Raw records include both blob IDs, both modes and the exact path. A matching subject,
/// a patch ID or one of several commits is not proof.
fn merged(place: &Path, head: &str) -> Result<bool> {
    let remote = "refs/remotes/origin/main";
    let local = "refs/heads/main";
    let refs = git(place, &["for-each-ref", "--format=%(refname)", remote, local])?;
    let Some(main) = [remote, local].into_iter().find(|name| refs.lines().any(|line| line == *name)) else {
        return Ok(false);
    };
    let base = git(place, &["--no-replace-objects", "merge-base", "--all", head, main])?;
    if base == head {
        return Ok(true);
    }
    if base.lines().count() != 1 {
        return Ok(false);
    }
    let raw = ["-r", "--raw", "--no-renames", "--no-abbrev", "--ignore-submodules=none", "-z"];
    let diff = [&["--no-replace-objects", "diff-tree", "--no-commit-id", &base, head][..], &raw].concat();
    let change = git_bytes(place, &diff)?;
    if change.is_empty() {
        return Ok(false);
    }
    let since = format!("{base}..{main}");
    let log = ["--no-replace-objects", "log", "--first-parent", "--no-merges", "--format=%x00", &since];
    let mut history = git_bytes(place, &[&log[..], &raw].concat())?;
    // With -z the extra NUL in the format gives two consecutive NULs before each change.
    // No path or raw record can contain that separator. Include both ends to reject partial matches.
    history.push(0);
    let whole = [b"\0\0\n".as_slice(), &change, b"\0"].concat();
    Ok(history.windows(whole.len()).any(|candidate| candidate == whole))
}

#[cfg(unix)]
fn same_disk(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.metadata().and_then(|a| Ok(a.dev() == b.metadata()?.dev())).unwrap_or(false)
}

#[cfg(not(unix))]
fn same_disk(a: &Path, b: &Path) -> bool {
    a.components().next() == b.components().next()
}

fn linked(data: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes directory junctions and mounted volumes.
        if data.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    data.is_symlink()
}

fn checked(path: &Path) -> Result<Metadata> {
    let data = fs::symlink_metadata(path).map_err(|e| Problem::file(path, &e))?;
    if linked(&data) || !(data.is_dir() || data.is_file()) {
        return Err(Problem::no(format!("{} is a link or special file", path.display()))
            .fix("choose a build with only ordinary files and folders"));
    }
    Ok(data)
}

/// A build can be moved aside while its lock files are still open.
fn same_build(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return false;
        }
    }
    after.is_dir() && before.modified().is_ok_and(|time| after.modified().ok() == Some(time))
}

fn old_build(target: &Path) -> Result<Build> {
    let now = SystemTime::now();
    let mut build = Build::default();
    let mut open = vec![target.to_owned()];
    let mut tagged = false;
    while let Some(path) = open.pop() {
        let fail = |e| Problem::file(&path, &e);
        let data = checked(&path)?;
        if !now.duration_since(data.modified().map_err(fail)?).is_ok_and(|age| age >= DAY) {
            return Err(Problem::no(format!("{} changed in the last 24 hours", path.display()))
                .fix("leave the build until it has been idle for a day"));
        }
        if path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(".git")) {
            return Err(Problem::no(format!("{} belongs to a repository", path.display())).fix("choose another build"));
        }
        if data.is_dir() {
            if !same_disk(target, &path) {
                return Err(Problem::no(format!("{} is on another disk", path.display())).fix("choose another build"));
            }
            for entry in fs::read_dir(&path).map_err(fail)? {
                open.push(entry.map_err(fail)?.path());
            }
        } else {
            build.bytes = build.bytes.saturating_add(data.len());
            if path.ends_with(".cargo-lock") || path.ends_with(".cargo-build-lock") {
                let lock = File::open(&path).map_err(fail)?;
                lock.try_lock().map_err(|_| {
                    Problem::no(format!("a build holds {}", path.display())).fix("let Cargo finish first")
                })?;
                build.locks.push(lock);
            } else if path == target.join("CACHEDIR.TAG") && data.len() < 4096 {
                tagged = fs::read_to_string(&path).map_err(fail)?.lines().next() == kept::TAG.lines().next();
            }
        }
    }
    if !tagged && build.locks.is_empty() {
        return Err(Problem::no("no Cargo build lock or cache tag identifies this target")
            .fix("check that the directory belongs to a finished build"));
    }
    Ok(build)
}

fn finished(here: &Path, main: &Path, one: &Worktree, jobs: &[Job]) -> Result<Build> {
    let place = &one.place;
    let other = "choose another finished worktree";
    if here.starts_with(place)
        || one.locked
        || one.branch.as_deref().is_none_or(|branch| branch == "main")
        || ["check", "full"].iter().any(|end| main.with_file_name(format!("{}-{end}", last(main))) == *place)
    {
        return Err(Problem::no("this worktree is current, locked, detached or reserved").fix(other));
    }
    let target = place.join("target");
    if !checked(place)?.is_dir()
        || real(place).as_ref() != Some(place)
        || !checked(&place.join(".git"))?.is_file()
        || !checked(&target)?.is_dir()
        || !same_disk(place, &target)
    {
        return Err(Problem::no("this is not a local build folder in a linked worktree").fix(other));
    }
    idle(place, jobs)?;
    let build = old_build(&target)?;
    let branch = format!("refs/heads/{}", one.branch.as_deref().unwrap_or_default());
    if top(place)? != *place
        || common(place).is_none_or(|git| Some(git) != common(here))
        || git(place, &["symbolic-ref", "--quiet", "HEAD"])? != branch
        || git(place, &["rev-parse", "HEAD"])? != one.commit
    {
        return Err(Problem::no("the repository, branch or commit changed").fix("check `git worktree list`"));
    }
    if !git_bytes(place, &["ls-files", "-z", "--", "target"])?.is_empty() {
        return Err(Problem::no("git tracks files in target").fix(other));
    }
    if !merged(place, &one.commit)? {
        return Err(Problem::no("cannot confirm the whole branch was merged into main")
            .fix("finish the merge and update main before trying again"));
    }
    let status = [
        "--no-optional-locks",
        "-c",
        "status.showUntrackedFiles=normal",
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    if !git_bytes(place, &status)?.is_empty() {
        return Err(Problem::no("this worktree has changes that are not committed").fix("check `git status` there"));
    }
    Ok(build)
}

/// Explicitly remove the build alone. Hold all existing Cargo locks through the removal.
pub fn clean(context: &mut Context, name: &str) -> Result<()> {
    let here = top(&context.folder)?;
    let trees = all(&here)?;
    let main = &trees[0].place;
    let one = resolve(context, &here, main, &trees[1..], name, true)?;
    let target = one.place.join("target");
    let inspect = || {
        let input = meant(context, &here, name);
        if input.try_exists().unwrap_or(true) {
            for ancestor in input.ancestors().filter(|p| !p.as_os_str().is_empty()) {
                checked(ancestor)?;
            }
        }
        let before = checked(&target)?;
        let build = finished(&here, main, one, &line(&context.folder)?)?;
        // The walk and git history can take time. Verify that this still names the same
        // checkout, branch, commit and build before touching it.
        let now = all(&here)?;
        if now[0].place != *main
            || resolve(context, &here, main, &now[1..], name, true)? != one
            || real(&one.place).as_ref() != Some(&one.place)
            || !same_build(&before, &checked(&target)?)
        {
            return Err(Problem::no("the worktree or build changed during the check").fix("try again when it is idle"));
        }
        idle(&one.place, &line(&context.folder)?)?;
        Ok(build)
    };
    let build = inspect().map_err(|mut problem: Problem| {
        problem.cause = format!("kept {}: {}", target.display(), problem.cause);
        if problem.fix.is_empty() {
            problem.fix = "check the worktree, its files and its branch before trying again".into();
        }
        problem
    })?;
    fs::remove_dir_all(&target).map_err(|e| Problem::file(&target, &e).fix("check permissions in the build folder"))?;
    let text = format!("removed {}. The worktree and branch stay", target.display());
    context.answer(vec![text], &json!({"cleaned":target, "bytes":build.bytes}), "");
    Ok(())
}

/// Largest first, only on the affected disk. Never suggest a name that might select a different folder.
pub fn room(folder: &Path) -> String {
    let available = || -> Result<Vec<(u64, String)>> {
        let here = top(folder)?;
        let trees = all(&here)?;
        let jobs = line(folder)?;
        let mut found = Vec::new();
        for one in &trees[1..] {
            let name = last(&one.place);
            if name.starts_with('-')
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                || trees.iter().filter(|other| last(&other.place) == name).count() != 1
                || !same_disk(folder, &one.place)
            {
                continue;
            }
            let near = here.with_file_name(&name);
            if near != one.place && !fs::symlink_metadata(near).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                continue;
            }
            if let Ok(build) = finished(&here, &trees[0].place, one, &jobs) {
                found.push((build.bytes, name));
            }
        }
        found.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        Ok(found)
    };
    let builds = available().unwrap_or_default();
    let Some((_, first)) = builds.first() else {
        return "free space on this disk or choose another build folder".to_owned();
    };
    let sizes = builds
        .iter()
        .take(3)
        .map(|(bytes, name)| format!("{name} {:.2} GB", *bytes as f64 / 1_073_741_824.))
        .collect::<Vec<_>>()
        .join(", ");
    format!("target of finished worktrees: {sizes}. Free it with `agentengine worktree --clean {first}`")
}
