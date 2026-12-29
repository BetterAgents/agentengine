//! A cleanup suggestion and the explicit command have the same requirements. Never infer a
//! finished build from a name, a missing branch, or the timestamp of the top directory alone.
mod guard;
mod inventory;

use super::{GIT, Git, Worktree, all, common, git, kept, last, meant, real, resolve, top};
use crate::out::Context;
use crate::problem::{Problem, Result};
use agentengine_turns::{Job, snapshot};
use inventory::Inventory;
use serde_json::json;
use std::fs::{self, File, Metadata};
use std::path::Path;
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_hours(24);
const LOCKS: [&str; 2] = [".cargo-build-lock", ".cargo-lock"];

/// Keep Cargo out of the profiles we inspected until the whole build is gone.
struct Build {
    bytes: u64,
    locks: Vec<File>,
    #[cfg(target_os = "linux")]
    mount: u64,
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
    let data = fs::symlink_metadata(path).map_err(|e| Problem::file(path, &e))?;
    if linked(&data) || !(data.is_dir() || data.is_file()) {
        return Err(Problem::no(format!("{} is a link or special file", path.display()))
            .fix("choose a build with only ordinary files and folders"));
    }
    Ok(data)
}

#[cfg(unix)]
fn flags(_path_only: bool) -> rustix::fs::OFlags {
    use rustix::fs::OFlags;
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
    if linked(&after) || !same_entry(before, &after) {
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
    fn entry(&self, path: &Path, now: SystemTime) -> Result<Metadata> {
        let data = checked(path)?;
        old(path, &data, now)?;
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

fn old_build(target: &Path, mut inventory: Option<&mut Inventory>) -> Result<Build> {
    no_mounts(target)?;
    let now = SystemTime::now();
    let mut build = Build {
        bytes: 0,
        locks: Vec::new(),
        #[cfg(target_os = "linux")]
        mount: {
            let checkout = target.parent().unwrap_or(target);
            mount_id(checkout, &checked(checkout)?)?
        },
    };
    let mut open = vec![target.to_owned()];
    let mut tagged = false;
    while let Some(path) = open.pop() {
        let fail = |e| Problem::file(&path, &e);
        let data = build.entry(&path, now)?;
        if path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(".git")) {
            return Err(Problem::no(format!("{} belongs to a repository", path.display())).fix("choose another build"));
        }
        if data.is_dir() {
            if cargo_lock(&path) {
                return Err(Problem::no(format!("{} is a folder instead of a Cargo lock", path.display()))
                    .fix("check this build before cleaning it"));
            }
            if !same_disk(target, &path) {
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
            if cargo_lock(&path) {
                let lock = open_entry(&path, &data, false)?;
                lock.try_lock().map_err(|_| {
                    Problem::no(format!("a build holds {}", path.display())).fix("let Cargo finish first")
                })?;
                build.locks.push(lock);
            } else if path == target.join("CACHEDIR.TAG") && data.len() < 4096 {
                let file = open_entry(&path, &data, false)?;
                tagged = std::io::read_to_string(file).map_err(fail)?.lines().next() == kept::TAG.lines().next();
            }
        }
        if let Some(entries) = &mut inventory {
            entries.record(path, data)?;
        }
    }
    if !tagged && build.locks.is_empty() {
        return Err(Problem::no("no Cargo build lock or cache tag identifies this target")
            .fix("check that the directory belongs to a finished build"));
    }
    Ok(build)
}

fn finished(here: &Path, main: &Path, one: &Worktree, jobs: &[Job], git: Git<'_>) -> Result<()> {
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
    old(&target, &checked(&target)?, SystemTime::now())?;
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
    if !git.bytes(place, &status)?.is_empty() {
        return Err(Problem::no("this worktree has changes that are not committed").fix("check `git status` there"));
    }
    Ok(())
}

/// Only explicit cleanup may reserve the index and missing profile locks.
pub fn clean(context: &mut Context, name: &str) -> Result<()> {
    if std::env::args_os().any(|arg| arg.to_str().is_none()) {
        return Err(Problem::usage("cleanup needs an unambiguous UTF-8 path").fix("check the worktree name"));
    }
    let here = top(&context.folder)?;
    let trees = all(&here)?;
    let main = &trees[0].place;
    let one = resolve(context, &here, main, &trees[1..], name, true)?;
    let target = one.place.join("target");
    let inspect = || {
        let input = meant(context, &here, name);
        let marker = one.place.join(".git");
        let original = checked(&marker)?;
        let before = checked(&target)?;
        let unchanged = || {
            if input.try_exists().unwrap_or(true) {
                for ancestor in input.ancestors().filter(|p| !p.as_os_str().is_empty()) {
                    checked(ancestor)?;
                }
            }
            finished(&here, main, one, &line(&context.folder)?, GIT)?;
            let now = all(&here)?;
            if now[0].place != *main
                || resolve(context, &here, main, &now[1..], name, true)? != one
                || real(&one.place).as_ref() != Some(&one.place)
                || !same_entry(&original, &checked(&marker)?)
                || !same_entry(&before, &checked(&target)?)
            {
                return Err(
                    Problem::no("the worktree or build changed during the check").fix("try again when it is idle")
                );
            }
            // A ticket can arrive while Git checks the checkout.
            idle(&one.place, &line(&context.folder)?)
        };
        unchanged()?;
        let lock = exclusive(&one.place)?;
        let mut entries = Inventory::new(&one.place)?;
        let mut build = old_build(&target, Some(&mut entries))?;
        build.locks.push(lock);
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
        let status = finished(&here, main, one, &line(&context.folder)?, Git(&run));
        // Ctrl-C can also have stopped the Git subprocess. Report the
        // interruption even if it left us with an unsuccessful Git status.
        entries.interrupt.check()?;
        status?;
        index.verify()?;
        if !same_entry(&original, &checked(&marker)?) || !same_entry(&before, &checked(&target)?) {
            return Err(Problem::no("the worktree or build changed during the check").fix("try again when it is idle"));
        }
        entries.verify_locks(&reserved)?;
        idle(&one.place, &line(&context.folder)?)?;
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
            if finished(&here, &trees[0].place, one, &jobs, GIT).is_ok()
                && guard::available(&here, &one.place)
                && exclusive(&one.place).is_ok()
                && let Ok(build) = old_build(&one.place.join("target"), None)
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
        let mut build = Build { bytes: 0, locks: Vec::new(), mount };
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
