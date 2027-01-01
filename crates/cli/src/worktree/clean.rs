//! A cleanup suggestion and the explicit command have the same requirements. Never infer a
//! finished build from a name, a missing branch, or the timestamp of the top directory alone.
pub(super) mod games;
mod guard;
mod inventory;
mod list;
pub(super) mod scratch;

use super::{GIT, Git, Worktree, all, common, git, kept, last, meant, real, resolve, top};
use crate::out::Context;
use crate::problem::{Problem, Result};
#[cfg(not(target_os = "linux"))]
use crate::process::ask;
use agentengine_turns::{Job, snapshot};
use inventory::Inventory;
pub(super) use list::called;
pub use list::{list, told};
use serde_json::json;
use std::fs::{self, File, Metadata};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_hours(24);
const LOCKS: [&str; 2] = [".cargo-build-lock", ".cargo-lock"];

/// Keep Cargo out of the profiles we inspected until the whole build is gone.
struct Build {
    bytes: u64,
    /// How much of it is in `scratch`.
    scratch: u64,
    /// How much of it lies in `.x` of games.
    games: u64,
    /// Folders of which only those who work here know what is in them: links are nothing unusual there.
    trials: Vec<PathBuf>,
    /// Whether it has to rest for a day. Who cleans the worktree one stands in knows that its work has ended.
    rests: bool,
    locks: Vec<File>,
    #[cfg(target_os = "linux")]
    mount: u64,
}

/// What is known about `target`, or `None` if nothing is built: games can have made something all the same.
fn built(target: &Path) -> Result<Option<Metadata>> {
    if target.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(None);
    }
    checked(target).map(Some)
}

/// Who can still need a build.
struct Busy {
    jobs: Vec<Job>,
    /// The number of each process of this user, with its program or the folder in which it runs.
    programs: Vec<(u32, PathBuf)>,
}

/// How a program was called says little: `cargo run` starts one with a relative path.
#[cfg(target_os = "linux")]
fn programs() -> Option<Vec<(u32, PathBuf)>> {
    let mut all = Vec::new();
    for process in fs::read_dir("/proc").ok()?.flatten() {
        let Some(number) = process.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        // Those of others cannot be read, and they do not work here.
        let paths = ["exe", "cwd"].into_iter().filter_map(|link| fs::read_link(process.path().join(link)).ok());
        all.extend(paths.map(|path| (number, path)));
    }
    Some(all)
}

#[cfg(windows)]
fn programs() -> Option<Vec<(u32, PathBuf)>> {
    let query = "Get-Process | ForEach-Object { \"$($_.Id) $($_.Path)\" }";
    let list = ask("powershell", &["-NoProfile", "-Command", query])?;
    let read = |line: &str| line.trim().split_once(' ').and_then(|(id, path)| Some((id.parse().ok()?, path.into())));
    Some(list.lines().filter_map(read).collect())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn programs() -> Option<Vec<(u32, PathBuf)>> {
    // A line with `p` and the number, and one with `n` for each program, library and folder of it.
    let list = ask("/usr/sbin/lsof", &["-w", "-d", "txt,cwd", "-Fpn"])?;
    let mut number = 0;
    let mut all = Vec::new();
    for line in list.lines() {
        if let Some(process) = line.strip_prefix('p') {
            number = process.parse().ok()?;
        } else if let Some(path) = line.strip_prefix('n') {
            all.push((number, path.into()));
        }
    }
    Some(all)
}

fn busy(folder: &Path) -> Result<Busy> {
    let jobs = line(folder)?;
    let programs = programs().ok_or_else(|| Problem::no("cannot see which programs run").fix("try again"))?;
    Ok(Busy { jobs, programs })
}

fn line(folder: &Path) -> Result<Vec<Job>> {
    let problem = |why: &str| {
        Problem::no(format!("cannot check jobs in this worktree: {why}"))
            .fix("check AGENTENGINE_TURNS and try again with the line available")
    };
    snapshot(folder).map_err(|e| problem(&e.to_string()))?.ok_or_else(|| problem("the line is off"))
}

fn idle(one: &Worktree, busy: &Busy) -> Result<()> {
    for job in &busy.jobs {
        let at = real(&job.folder)
            .filter(|_| job.folder.is_absolute())
            .ok_or_else(|| Problem::no(format!("cannot locate {job}")).fix("wait for that job to finish"))?;
        if at.starts_with(&one.place) {
            return Err(Problem::no(format!("{job} still uses this worktree")).fix("let the job finish first"));
        }
    }
    let target = one.place.join("target");
    for (number, path) in &busy.programs {
        // Windows keeps the file of a program that runs. Elsewhere this one can take itself away.
        let is_own = *number == std::process::id();
        let is_in_game = path.strip_prefix(&one.place).is_ok_and(|path| path.iter().any(|part| part == games::FOLDER));
        if (path.starts_with(&target) || is_in_game) && (!is_own || cfg!(windows)) {
            let fix = if is_own { "call an `agentengine` from elsewhere" } else { "let it end first" };
            return Err(Problem::no(format!("process {number} still uses {}", path.display())).fix(fix));
        }
    }
    Ok(())
}

/// Pairs with agentengine_turns::using, even when the job uses another line.
fn exclusive(place: &Path) -> Result<File> {
    let marker = place.join(".git");
    if !checked(&marker)?.is_file() {
        return Err(Problem::no("the linked worktree has changed").fix("check the worktree list"));
    }
    agentengine_turns::cleaning(place).map_err(|_| {
        Problem::no("a job still uses this worktree or it cannot be locked").fix("let the job finish first")
    })
}

/// The branch is an ancestor, or a single squash on the first-parent history has its *complete*
/// change. Raw records include both blob IDs, both modes and the exact path. A matching subject,
/// a patch ID or one of several commits is not proof.
fn merged(place: &Path, head: &str, git: Git<'_>) -> Result<bool> {
    let remote = "refs/remotes/origin/main";
    let local = "refs/heads/main";
    let refs = git.text(place, &["for-each-ref", "--format=%(refname)", remote, local])?;
    let Some(main) = [remote, local].into_iter().find(|name| refs.lines().any(|line| line == *name)) else {
        return Ok(false);
    };
    let base = git.text(place, &["--no-replace-objects", "merge-base", "--all", head, main])?;
    if base == head {
        return Ok(true);
    }
    if base.lines().count() != 1 {
        return Ok(false);
    }
    let raw = ["-r", "--raw", "--no-renames", "--no-abbrev", "--ignore-submodules=none", "-z"];
    let diff = [&["--no-replace-objects", "diff-tree", "--no-commit-id", &base, head][..], &raw].concat();
    let change = git.bytes(place, &diff)?;
    if change.is_empty() {
        return Ok(false);
    }
    let since = format!("{base}..{main}");
    let log = ["--no-replace-objects", "log", "--first-parent", "--no-merges", "--format=%x00", &since];
    let mut history = git.bytes(place, &[&log[..], &raw].concat())?;
    // With -z the extra NUL in the format gives two consecutive NULs before each change.
    // No path or raw record can contain that separator. Include both ends to reject partial matches.
    history.push(0);
    let whole = [b"\0\0\n".as_slice(), &change, b"\0"].concat();
    if history.windows(whole.len()).any(|candidate| candidate == whole) {
        return Ok(true);
    }
    squashed(place, head, &base, main, git)
}

/// Whether one commit is what comes out when the branch is merged into the commit before it. This also finds a squash
/// after somebody else has changed the same files. Only a commit with the same files can be it. A Git before 2.38
/// cannot tell.
fn squashed(place: &Path, head: &str, base: &str, main: &str, git: Git<'_>) -> Result<bool> {
    let names = ["--name-only", "--no-renames", "-z"];
    let diff = [&["--no-replace-objects", "diff-tree", "-r", "--no-commit-id", base, head][..], &names].concat();
    let own = git.bytes(place, &diff)?;
    let since = format!("{base}..{main}");
    let log = ["--no-replace-objects", "log", "--first-parent", "--no-merges", "--format=%x00%H %T", &since];
    let log = git.bytes(place, &[&log[..], &names].concat())?;
    let mut parts = log.split(|byte| *byte == 0).peekable();
    while let Some(part) = parts.next() {
        // An empty part comes before each commit. No name of a file is empty.
        if !part.is_empty() {
            continue;
        }
        let Some((commit, tree)) = parts.next().and_then(|line| std::str::from_utf8(line).ok()?.split_once(' ')) else {
            continue;
        };
        let mut files = Vec::new();
        while let Some(file) = parts.next_if(|part| !part.is_empty()) {
            files.extend_from_slice(file.strip_prefix(b"\n").unwrap_or(file));
            files.push(0);
        }
        if files == own {
            let before = format!("{commit}^");
            let merge = ["--no-replace-objects", "merge-tree", "--write-tree", &before, head];
            if git.text(place, &merge).is_ok_and(|made| made == tree) {
                return Ok(true);
            }
        }
    }
    Ok(false)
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

/// A bind mount can expose unrelated files without changing the device number.
/// The fifth field is the mount point. Decode its escapes without losing any path bytes.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn mounted(target: &Path, table: &[u8]) -> Option<bool> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let mut saw_root = false;
    for line in table.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        let mut field = line.split(|b| *b == b' ').nth(4)?;
        let mut name = Vec::with_capacity(field.len());
        while let Some((&byte, rest)) = field.split_first() {
            field = rest;
            if byte == b'\\' {
                name.push(match field.get(..3)? {
                    b"040" => b' ',
                    b"011" => b'\t',
                    b"012" => b'\n',
                    b"134" => b'\\',
                    _ => return None,
                });
                field = &field[3..];
            } else {
                name.push(byte);
            }
        }
        let point = Path::new(OsStr::from_bytes(&name));
        if !point.is_absolute() {
            return None;
        }
        saw_root |= point == Path::new("/");
        if point.starts_with(target) {
            return Some(true);
        }
    }
    saw_root.then_some(false)
}

#[cfg(target_os = "linux")]
fn no_mounts(target: &Path) -> Result<()> {
    match fs::read("/proc/self/mountinfo").ok().and_then(|table| mounted(target, &table)) {
        Some(false) => Ok(()),
        Some(true) => Err(Problem::no("a file system is mounted in the build folder").fix("choose another build")),
        None => Err(Problem::no("cannot check the mount points of the build").fix("check access to the mount table")),
    }
}

#[cfg(not(target_os = "linux"))]
fn no_mounts(_: &Path) -> Result<()> {
    Ok(())
}

/// A case-folding file system can spell a path differently in mountinfo.
/// Linux can bind a single file as well as a directory.
#[cfg(target_os = "linux")]
fn mount_id(path: &Path, data: &Metadata) -> Result<u64> {
    file_mount(path, &open_entry(path, data, true)?)
}

#[cfg(target_os = "linux")]
fn file_mount(path: &Path, entry: &File) -> Result<u64> {
    use std::os::fd::AsRawFd;
    let info = format!("/proc/self/fdinfo/{}", entry.as_raw_fd());
    fs::read_to_string(info).ok().and_then(|text| mount_number(&text)).ok_or_else(|| {
        Problem::no(format!("cannot check the mount of {}", path.display())).fix("check access to /proc/self/fdinfo")
    })
}

#[cfg(any(target_os = "linux", test))]
fn mount_number(info: &str) -> Option<u64> {
    let mut ids = info.lines().filter_map(|line| line.strip_prefix("mnt_id:"));
    let id = ids.next()?.trim().parse().ok()?;
    ids.next().is_none().then_some(id)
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
    let data = found(path)?;
    if linked(&data) {
        return Err(special(path));
    }
    Ok(data)
}

/// Also a link. Whoever gets one never follows it.
fn found(path: &Path) -> Result<Metadata> {
    let data = fs::symlink_metadata(path).map_err(|e| Problem::file(path, &e))?;
    if linked(&data) || data.is_dir() || data.is_file() { Ok(data) } else { Err(special(path)) }
}

fn special(path: &Path) -> Problem {
    Problem::no(format!("{} is a link or special file", path.display()))
        .fix("look at it, and delete it if it is yours and nothing needs it")
}

#[cfg(unix)]
fn flags(_path_only: bool) -> rustix::fs::OFlags {
    use rustix::fs::OFlags;
    // A link in the trials has to be opened itself to compare it. What was opened is checked afterwards.
    #[cfg(target_os = "macos")]
    let flags = OFlags::CLOEXEC | OFlags::SYMLINK;
    #[cfg(not(target_os = "macos"))]
    let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW;
    #[cfg(target_os = "linux")]
    if _path_only {
        return flags | OFlags::PATH;
    }
    flags | OFlags::RDONLY | OFlags::NONBLOCK
}

/// Refuse a replacement between symlink_metadata and open. With O_PATH,
/// O_NOFOLLOW opens the link itself, so compare the descriptor before using it.
fn open_entry(path: &Path, before: &Metadata, _path_only: bool) -> Result<File> {
    let fail = |e| Problem::file(path, &e);
    #[cfg(unix)]
    let file =
        File::from(rustix::fs::open(path, flags(_path_only), rustix::fs::Mode::empty()).map_err(|e| fail(e.into()))?);
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        File::options().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path).map_err(fail)?
    };
    let after = file.metadata().map_err(fail)?;
    if linked(&after) != linked(before) || !same_entry(before, &after) {
        return Err(
            Problem::no(format!("{} changed while opening it", path.display())).fix("try again when the build is idle")
        );
    }
    Ok(file)
}

/// A build or checkout marker can be replaced while its locks are still open.
fn same_entry(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if before.creation_time() != after.creation_time() {
            return false;
        }
    }
    before.file_type() == after.file_type() && before.modified().is_ok_and(|time| after.modified().ok() == Some(time))
}

fn old(path: &Path, data: &Metadata, now: SystemTime) -> Result<()> {
    let modified = data.modified().map_err(|e| Problem::file(path, &e))?;
    if !now.duration_since(modified).is_ok_and(|age| age >= DAY) {
        return Err(Problem::no(format!("{} changed in the last 24 hours", path.display()))
            .fix("leave the build until it has been idle for a day"));
    }
    Ok(())
}

impl Build {
    fn is_trial(&self, path: &Path) -> bool {
        self.trials.iter().any(|folder| path != folder && path.starts_with(folder))
    }

    fn entry(&self, path: &Path, now: SystemTime) -> Result<Metadata> {
        let data = if self.is_trial(path) { found(path)? } else { checked(path)? };
        if self.rests {
            old(path, &data, now)?;
        }
        #[cfg(target_os = "linux")]
        if mount_id(path, &data)? != self.mount {
            return Err(Problem::no("a file system is mounted in the build folder").fix("choose another build"));
        }
        Ok(data)
    }
}

fn cargo_lock(path: &Path) -> bool {
    LOCKS.iter().any(|name| path.ends_with(name))
}

fn old_build(target: &Path, games: &[PathBuf], rests: bool, mut inventory: Option<&mut Inventory>) -> Result<Build> {
    no_mounts(target)?;
    let now = SystemTime::now();
    let checkout = target.parent().unwrap_or(target);
    let mut build = Build {
        bytes: 0,
        scratch: 0,
        games: 0,
        trials: [&scratch::trials(target), games].concat(),
        rests,
        locks: Vec::new(),
        #[cfg(target_os = "linux")]
        mount: mount_id(checkout, &checked(checkout)?)?,
    };
    let mut open = games.to_vec();
    if built(target)?.is_some() {
        open.insert(0, target.to_owned());
    }
    // A lock in a trial says nothing about the rest. The folder can also hold nothing but `scratch`.
    let mut is_known = false;
    let mut is_other = false;
    while let Some(path) = open.pop() {
        let fail = |e| Problem::file(&path, &e);
        let data = build.entry(&path, now)?;
        let is_trial = build.is_trial(&path);
        is_other |= !is_trial && path != target && path != build.trials[0] && !games.contains(&path);
        if !is_trial && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(".git")) {
            return Err(Problem::no(format!("{} belongs to a repository", path.display())).fix("choose another build"));
        }
        if data.is_dir() && !linked(&data) {
            if cargo_lock(&path) {
                return Err(Problem::no(format!("{} is a folder instead of a Cargo lock", path.display()))
                    .fix("check this build before cleaning it"));
            }
            if !same_disk(checkout, &path) {
                return Err(Problem::no(format!("{} is on another disk", path.display())).fix("choose another build"));
            }
            let start = open.len();
            for entry in fs::read_dir(&path).map_err(fail)? {
                open.push(entry.map_err(fail)?.path());
            }
            // Take the profile locks before walking its artifacts.
            if inventory.is_some() {
                open[start..].sort_unstable_by_key(|path| cargo_lock(path));
            }
        } else {
            build.bytes = build.bytes.saturating_add(data.len());
            if path.starts_with(&build.trials[0]) {
                build.scratch = build.scratch.saturating_add(data.len());
            } else if !path.starts_with(target) {
                build.games = build.games.saturating_add(data.len());
            }
            if cargo_lock(&path) && !linked(&data) {
                let lock = open_entry(&path, &data, false)?;
                lock.try_lock().map_err(|_| {
                    Problem::no(format!("a build holds {}", path.display())).fix("let Cargo finish first")
                })?;
                build.locks.push(lock);
                is_known |= !is_trial;
            } else if path == target.join("CACHEDIR.TAG") && data.len() < 4096 {
                let file = open_entry(&path, &data, false)?;
                is_known |= std::io::read_to_string(file).map_err(fail)?.lines().next() == kept::TAG.lines().next();
            }
        }
        if let Some(entries) = &mut inventory {
            entries.record(path, data)?;
        }
    }
    if is_other && !is_known {
        return Err(Problem::no("no Cargo build lock or cache tag identifies this target")
            .fix("check that the directory belongs to a finished build"));
    }
    Ok(build)
}

/// Others can only guess from its age that nobody goes on with a build.
fn rests(here: &Path, one: &Worktree) -> bool {
    here != one.place
}

fn finished(here: &Path, main: &Path, one: &Worktree, busy: &Busy, git: Git<'_>) -> Result<()> {
    let place = &one.place;
    let other = "choose another finished worktree";
    // One that lies in another is no reason to clean that.
    if here != place && here.starts_with(place)
        || one.locked
        || one.branch.as_deref().is_none_or(|branch| branch == "main")
        || ["check", "full"].iter().any(|end| main.with_file_name(format!("{}-{end}", last(main))) == *place)
    {
        return Err(Problem::no("this worktree is locked, detached or reserved, or holds the current one").fix(other));
    }
    let target = place.join("target");
    let build = built(&target)?;
    if !checked(place)?.is_dir()
        || real(place).as_ref() != Some(place)
        || !checked(&place.join(".git"))?.is_file()
        || build.as_ref().is_some_and(|data| !data.is_dir() || !same_disk(place, &target))
    {
        return Err(Problem::no("this is not a local build folder in a linked worktree").fix(other));
    }
    idle(one, busy)?;
    if let Some(data) = build.filter(|_| rests(here, one)) {
        old(&target, &data, SystemTime::now())?;
    }
    let branch = format!("refs/heads/{}", one.branch.as_deref().unwrap_or_default());
    if git.top(place)? != *place
        || git.common(place).is_none_or(|dir| Some(dir) != git.common(here))
        || git.text(place, &["symbolic-ref", "--quiet", "HEAD"])? != branch
        || git.text(place, &["rev-parse", "HEAD"])? != one.commit
    {
        return Err(Problem::no("the repository, branch or commit changed").fix("check `git worktree list`"));
    }
    // On a case-insensitive disk Git's tracked Target can be Cargo's target.
    if !git.bytes(place, &["--icase-pathspecs", "ls-files", "-z", "--", "target"])?.is_empty() {
        return Err(Problem::no("git tracks files in target").fix(other));
    }
    if !merged(place, &one.commit, git)? {
        return Err(Problem::no("cannot confirm the whole branch was merged into main")
            .fix("finish the merge, and then `git fetch origin main` before trying again"));
    }
    if changed(place, git)? {
        return Err(Problem::no("this worktree has changes that are not committed").fix("check `git status` there"));
    }
    Ok(())
}

/// Whether something is not committed, also in a submodule.
fn changed(place: &Path, git: Git<'_>) -> Result<bool> {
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
    Ok(!git.bytes(place, &status)?.is_empty())
}

/// Only explicit cleanup may reserve the index and missing profile locks.
pub fn clean(context: &mut Context, name: &str) -> Result<()> {
    if std::env::args_os().any(|arg| arg.to_str().is_none()) {
        return Err(Problem::usage("cleanup needs an unambiguous UTF-8 path").fix("check the worktree name"));
    }
    let here = top(&context.folder)?;
    let trees = all(&here)?;
    let main = &trees[0].place;
    // `.` is where one stands, and no name beside it.
    let own = here.to_string_lossy();
    if name == "." && here == *main {
        return Err(Problem::usage("this is the main checkout, which stays").fix("see `agentengine worktree`"));
    }
    let name = if name == "." { &*own } else { name };
    let one = resolve(context, &here, main, &trees[1..], name, true)?;
    let target = one.place.join("target");
    let found = games::of(&one.place)?;
    if found.again.is_empty() && built(&target)?.is_none() {
        let kept = found.told(&one.place).map(|told| format!(". {told}")).unwrap_or_default();
        return Err(Problem::no(format!("nothing is built in {}{kept}", one.place.display()))
            .fix("`agentengine worktree` lists what can be cleaned"));
    }
    let inspect = || {
        let input = meant(context, &here, name);
        let marker = one.place.join(".git");
        let original = checked(&marker)?;
        let before = built(&target)?;
        let is_same = || {
            built(&target).is_ok_and(|now| match (&before, now) {
                (Some(before), Some(now)) => same_entry(before, &now),
                (before, now) => before.is_none() && now.is_none(),
            })
        };
        let unchanged = || {
            if input.try_exists().unwrap_or(true) {
                for ancestor in input.ancestors().filter(|p| !p.as_os_str().is_empty()) {
                    checked(ancestor)?;
                }
            }
            finished(&here, main, one, &busy(&context.folder)?, GIT)?;
            let now = all(&here)?;
            if now[0].place != *main
                || resolve(context, &here, main, &now[1..], name, true)? != one
                || real(&one.place).as_ref() != Some(&one.place)
                || !same_entry(&original, &checked(&marker)?)
                || !is_same()
            {
                return Err(
                    Problem::no("the worktree or build changed during the check").fix("try again when it is idle")
                );
            }
            // A ticket can arrive while Git checks the checkout.
            idle(one, &busy(&context.folder)?)
        };
        unchanged()?;
        let lock = exclusive(&one.place)?;
        let mut entries = Inventory::new(&one.place, &found.again)?;
        let mut build = old_build(&target, &found.again, rests(&here, one), Some(&mut entries))?;
        build.locks.push(lock);
        // Whatever changes in it from now on, the inventory finds.
        scratch::kept(&build.trials)?;
        if games::of(&one.place)? != found {
            return Err(
                Problem::no("a game in this worktree changed during the check").fix("try again when it is idle")
            );
        }
        // Git can still switch or lock this checkout while we walk a large build.
        unchanged()?;
        entries.verify(&build)?;
        unchanged()?;
        // Git ignores build output. Keep Git from staging it or switching
        // branches during the last walk and until the last unlink.
        let index = guard::Index::reserve(&here, &one.place, &mut entries.interrupt);
        entries.interrupt.check()?;
        let index = index?;
        entries.verify(&build)?;
        let reserved = entries.reserve_profiles(&build)?;
        // A checkout lock or a plain edit need not write the index. Check
        // Git again here, without another full walk between Git and removal.
        let run = |command: &mut std::process::Command| entries.interrupt.output(command, context.until);
        let status = finished(&here, main, one, &busy(&context.folder)?, Git(&run));
        // Ctrl-C can also have stopped the Git subprocess. Report the
        // interruption even if it left us with an unsuccessful Git status.
        entries.interrupt.check()?;
        status?;
        index.verify()?;
        if !same_entry(&original, &checked(&marker)?) || !is_same() {
            return Err(Problem::no("the worktree or build changed during the check").fix("try again when it is idle"));
        }
        entries.verify_locks(&reserved)?;
        idle(one, &busy(&context.folder)?)?;
        no_mounts(&target)?;
        Ok((build, entries, reserved, index))
    };
    let (build, entries, reserved, index) = inspect().map_err(|mut problem: Problem| {
        problem.cause = format!("kept {}: {}", target.display(), problem.cause);
        if problem.fix.is_empty() {
            problem.fix = "check the worktree, its files and its branch before trying again".into();
        }
        problem
    })?;
    let removed = entries.remove(&build, reserved);
    index.release()?;
    entries.interrupt.check()?;
    removed?;
    let what = match (build.games, entries.holds(&target)) {
        (0, _) => format!("{} with {}", target.display(), size(build.bytes)),
        (games, true) => {
            format!("{} with {}, {} of it from `.x` of games", target.display(), size(build.bytes), size(games))
        }
        (games, false) => format!("{} from `.x` of games in {}", size(games), one.place.display()),
    };
    let mut text = vec![format!("removed {what}. The worktree and branch stay")];
    text.extend(found.told(&one.place));
    let value = json!({
        "cleaned": target, "bytes": build.bytes, "scratch": build.scratch, "games": build.games,
        "kept": found.kept.iter().map(|(path, _)| path).collect::<Vec<_>>(),
    });
    context.answer(text, &value, "");
    Ok(())
}

/// What `clean` would take away, without writing anything.
fn ready(here: &Path, main: &Path, one: &Worktree, busy: &Busy) -> Result<Build> {
    finished(here, main, one, busy, GIT)?;
    if !guard::available(here, &one.place) {
        return Err(Problem::no("git works in it, or its index is elsewhere"));
    }
    drop(exclusive(&one.place)?);
    let target = one.place.join("target");
    let build = old_build(&target, &games::of(&one.place)?.again, rests(here, one), None)?;
    scratch::kept(&build.trials)?;
    Ok(build)
}

/// The name of a worktree if nobody can take it for another one, or for an option.
fn plain(here: &Path, trees: &[Worktree], one: &Worktree) -> Option<String> {
    let name = last(&one.place);
    let near = here.with_file_name(&name);
    let is_free = || fs::symlink_metadata(&near).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let is_plain = !name.starts_with(['-', '.'])
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && trees.iter().filter(|other| last(&other.place) == name).count() == 1
        && (near == one.place || is_free());
    is_plain.then_some(name)
}

fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes < 1e9 { format!("{:.0} MB", bytes / 1e6) } else { format!("{:.1} GB", bytes / 1e9) }
}

/// Largest first, only on the affected disk. Never suggest a name that might select a different folder.
pub fn room(folder: &Path) -> String {
    let available = || -> Result<Vec<(u64, String)>> {
        let here = top(folder)?;
        let trees = all(&here)?;
        let busy = busy(folder)?;
        let mut found = Vec::new();
        for one in &trees[1..] {
            // The one that asks goes on with its own.
            if !here.starts_with(&one.place)
                && same_disk(folder, &one.place)
                && let Some(name) = plain(&here, &trees, one)
                && let Ok(build) = ready(&here, &trees[0].place, one, &busy)
            {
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

#[cfg(all(test, unix))]
#[test]
fn bind_mounts_inside_a_build_are_boundaries_even_on_the_same_device() {
    let target = Path::new("/repo space/target");
    let root = b"1 0 8:1 / / rw - ext4 disk rw\n";
    let table = |at: &str| {
        let bind = format!("2 1 8:1 /other {at} rw - ext4 disk rw\n");
        [root.as_slice(), bind.as_bytes()].concat()
    };
    assert_eq!(mounted(target, root), Some(false));
    assert_eq!(mounted(target, &table(r"/repo\040space/target-old")), Some(false));
    assert_eq!(mounted(target, &table(r"/repo\040space/target")), Some(true));
    assert_eq!(mounted(target, &table(r"/repo\040space/target/debug/linked")), Some(true));
    assert_eq!(mounted(target, b""), None);
    assert_eq!(mounted(target, &table(r"/bad\escape")), None);
}

#[cfg(test)]
#[test]
fn an_entry_needs_one_unambiguous_mount_number() {
    assert_eq!(mount_number("pos:\t0\nflags:\t0100000\nmnt_id:\t74\nino:\t19\n"), Some(74));
    for bad in ["", "ino:\t19\n", "mnt_id:\tbad\n", "mnt_id: 1\nmnt_id: 2\n"] {
        assert_eq!(mount_number(bad), None);
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn a_different_mount_is_refused_even_if_the_path_check_misses_it() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Target/debug/linked");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.with_file_name("bound.o");
    fs::write(&file, "original").unwrap();
    let mount = mount_id(root.path(), &checked(root.path()).unwrap()).unwrap();
    for path in [&dir, &file] {
        let later = path.metadata().unwrap().modified().unwrap() + DAY;
        assert!(same_disk(root.path(), path));
        let mut build =
            Build { bytes: 0, scratch: 0, games: 0, trials: Vec::new(), rests: true, locks: Vec::new(), mount };
        build.entry(path, later).unwrap();
        // Model a bind on the same device, where only the mount number differs.
        build.mount ^= 1;
        assert!(build.entry(path, later).unwrap_err().cause.contains("mounted in the build folder"));
    }
    assert_eq!(fs::read_to_string(file).unwrap(), "original");
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn a_link_replacing_a_checked_file_cannot_redirect_an_open_to_the_same_inode() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("artifact");
    let moved = root.path().join("moved");
    fs::write(&path, "keep").unwrap();
    let before = checked(&path).unwrap();
    fs::rename(&path, &moved).unwrap();
    symlink(&moved, &path).unwrap();
    // Following the link would give precisely the metadata we expected.
    assert!(mount_id(&path, &before).is_err());
    assert!(open_entry(&path, &before, false).is_err());
    assert_eq!(fs::read_to_string(moved).unwrap(), "keep");
}
