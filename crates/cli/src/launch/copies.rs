//! Cargo can give the same build a new file on every call. macOS checks it again on its first launch.
use super::identity::{self, Identity};
use super::{Built, Program, Record, folder};
use crate::problem::{Problem, Result};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub fn program(built: &Built) -> Result<Program> {
    let bin = folder(&built.root, "bin")?;
    keep(built, &bin).map_err(|error| {
        let problem = Problem::file(&bin, &error);
        if error.kind() == io::ErrorKind::TimedOut {
            return problem.fix("let the other launch finish or end it, then try again.");
        }
        if error.kind() == io::ErrorKind::NotADirectory {
            return problem.fix("use an ordinary folder there.");
        }
        problem.fix(format!("check that {} can be copied here and try again", built.exe.display()))
    })
}

fn key(exe: &Path) -> io::Result<(u128, u64)> {
    let data = exe.metadata()?;
    let modified = data.modified()?.duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
    Ok((modified.as_nanos(), data.len()))
}

fn keep(built: &Built, bin: &Path) -> io::Result<Program> {
    // Only the publication and cleanup exclude each other. Every caller can start the same program at once.
    let directory = File::open(bin)?;
    let began = Instant::now();
    while let Err(error) = directory.try_lock() {
        if let fs::TryLockError::Error(error) = error {
            return Err(error);
        }
        if began.elapsed() >= Duration::from_millis(500) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "another launch still holds the folder"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let (time, size) = key(&built.exe)?;
    let path = if identity::has_voice(&built.root) {
        bin.join(format!("{}-{time}-{size}", built.name))
    } else {
        Identity::of(&built.root, &built.name).place(bin, &format!("{time}-{size}"))?.join(&built.name)
    };
    match path.symlink_metadata() {
        Ok(data) if data.is_file() && data.len() == size => {}
        Ok(_) => return Err(io::Error::other(format!("{} is not a complete copy", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // A new destination lets fs::copy clone on APFS. An interrupted copy must never be used.
            let next = bin.join(".next");
            if let Err(e) = fs::remove_file(&next)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
            let publish = || {
                if fs::copy(&built.exe, &next)? != size || key(&built.exe)? != (time, size) {
                    return Err(io::Error::other("the program changed while it was copied"));
                }
                fs::rename(&next, &path)
            };
            publish().inspect_err(|_| drop(fs::remove_file(next)))?;
        }
        Err(e) => return Err(e),
    }
    let held = File::open(&path)?;
    held.try_lock_shared()?;
    let _ = prune(&built.root, bin, directory);
    Ok(Program { path, _held: Some(held) })
}

/// The way from `.x/bin`: that of `Identity::place`, or the name of the file alone, as with a voice or in older versions.
fn inside(path: &Path) -> Option<&Path> {
    let folder = path.parent()?;
    let bin = [Some(folder), folder.ancestors().nth(4)].into_iter().flatten().find(|bin| bin.ends_with(".x/bin"))?;
    path.strip_prefix(bin).ok()
}

/// Name, time and size, only of our own files. The name of a program may itself end in numbers with dashes.
pub(super) fn parts(path: &Path) -> Option<(&str, u128, u64)> {
    let way: Vec<&str> = inside(path)?.iter().map(|part| part.to_str()).collect::<Option<_>>()?;
    let (name, time, size) = match way[..] {
        [id, build, "Contents", "MacOS", name] if identity::is_ours(id) => {
            let (time, size) = build.split_once('-')?;
            (name, time, size)
        }
        [file] => {
            let (base, size) = file.rsplit_once('-')?;
            let (name, time) = base.rsplit_once('-')?;
            (name, time, size)
        }
        _ => return None,
    };
    Some((name, time.parse().ok()?, size.parse().ok()?))
}

/// The folders for programs, one for each build. What lies behind a link is not ours.
fn places(root: &Path, bin: &Path) -> Vec<PathBuf> {
    let ids = identity::known(root).into_iter().map(|id| bin.join(id));
    let builds =
        ids.flat_map(|id| identity::folders(&id).into_iter().map(move |build| id.join(build).join("Contents")));
    let real = builds.filter(|contents| identity::is_real(contents) && !contents.join("MacOS").is_symlink());
    real.map(|contents| contents.join("MacOS")).filter(|place| parts(&place.join("any")).is_some()).collect()
}

fn prune(root: &Path, bin: &Path, directory: File) -> io::Result<()> {
    let mut files = Vec::new();
    // Whoever was interrupted has left a folder without a program.
    let places = places(root, bin).into_iter().filter(|place| !identity::leave(place));
    for place in std::iter::once(bin.to_owned()).chain(places) {
        for entry in fs::read_dir(place).into_iter().flatten() {
            let entry = entry?;
            let (path, data) = (entry.path(), entry.metadata()?);
            // Our copies are complete. Another file beside the program is not a second one.
            if let Some((_, time, size)) = parts(&path)
                && data.is_file()
                && data.len() == size
            {
                files.push((time, path));
            }
        }
    }
    if files.len() <= 3 {
        return Ok(());
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    let old = &files[3..];
    let names = |record: &Record, path: &Path| inside(&record.exe) == inside(path);
    let mut dead = records(root)?;
    dead.retain(|record| old.iter().any(|(_, path)| names(record, path)));
    if !dead.is_empty() {
        // Games that ended on their own can leave a record. Ask once, without holding up other launches.
        directory.unlock()?;
        let pids = dead.iter().fold(std::process::id().to_string(), |mut text, record| {
            text.push_str(&format!(",{}", record.pid));
            text
        });
        let answer = crate::process::ask("ps", &["-o", "pid=", "-p", &pids]);
        let live = answer.as_deref().and_then(living);
        dead.retain(|record| live.as_ref().is_some_and(|live| !live.contains(&record.pid)));
        directory.try_lock()?;
    }
    let mut idle = Vec::new();
    for (_, path) in old {
        if let Ok(file) = File::open(path)
            && file.try_lock().is_ok()
        {
            idle.push((file, path));
        }
    }
    // Check again *after* taking the locks. A game can have started even with a number that was free.
    let current = records(root)?;
    for (_held, path) in idle {
        if !current.iter().any(|record| names(record, path) && !dead.contains(record)) {
            let _ = fs::remove_file(path);
            if path.parent() != Some(bin) {
                path.parent().map(identity::leave);
            }
        }
    }
    Ok(())
}

/// Only trust a list that includes this process.
fn living(answer: &str) -> Option<Vec<u32>> {
    let pids = answer.split_whitespace().map(|word| word.parse().ok()).collect::<Option<Vec<_>>>()?;
    pids.contains(&std::process::id()).then_some(pids)
}

fn records(root: &Path) -> io::Result<Vec<Record>> {
    let tool = root.join(".x/tool");
    let mut records = Vec::new();
    if !tool.try_exists()? {
        return Ok(records);
    }
    for entry in fs::read_dir(tool)? {
        let file = entry?.path();
        if file.extension().is_some_and(|ext| ext == "json")
            && let Some(pid) = file.file_stem().and_then(|stem| stem.to_str()?.parse().ok())
            && let Some(record) = Record::read(root, pid)
        {
            records.push(record);
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::program_name;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::process::Command;
    use std::sync::Barrier;

    fn build(root: &Path) -> Built {
        let exe = root.join("ship-room-1-2");
        fs::write(&exe, "#!/bin/sh\necho good\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        Built { root: root.into(), exe, name: "ship-room-1-2".into(), warnings: 0 }
    }
    const OWN: &str = ".x/bin/local.ship-room-1-2.development";

    fn built_at(built: &Built, ns: u64) -> Program {
        File::open(&built.exe).unwrap().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)).unwrap();
        program(built).unwrap()
    }

    #[test]
    fn the_same_build_keeps_its_file_and_a_change_gets_another() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let first = built_at(&built, 10);
        assert!(first.path.ends_with(format!("{OWN}/10-20/Contents/MacOS/ship-room-1-2")));
        assert_eq!(program_name(&first.path), built.name.as_str());
        assert_eq!(program_name(&built.exe), built.name.as_str());
        assert_eq!(first.path.metadata().unwrap().ino(), program(&built).unwrap().path.metadata().unwrap().ino());
        assert_ne!(first.path, built_at(&built, 11).path);
        fs::write(&built.exe, "a different size").unwrap();
        let last = built_at(&built, 11);
        assert!(last.path.ends_with("11-16/Contents/MacOS/ship-room-1-2"));
        assert_eq!(fs::read_to_string(last.path).unwrap(), "a different size");
        assert_eq!(fs::read_to_string(first.path).unwrap(), "#!/bin/sh\necho good\n");
    }

    #[test]
    fn two_launches_share_one_complete_program() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let together = Barrier::new(2);
        let launch = || {
            together.wait();
            let copy = program(&built).unwrap();
            let output = Command::new(&copy.path).output().unwrap();
            assert!(output.status.success());
            assert_eq!(output.stdout, b"good\n");
            copy._held.unwrap().metadata().unwrap().ino()
        };
        std::thread::scope(|scope| {
            let (one, two) = (scope.spawn(launch), scope.spawn(launch));
            assert_eq!(one.join().unwrap(), two.join().unwrap());
        });
        assert_eq!(root.path().join(OWN).read_dir().unwrap().count(), 1);
        assert_eq!(root.path().join(".x/bin").read_dir().unwrap().count(), 1);
    }

    #[test]
    fn a_stalled_publisher_does_not_hold_up_a_launch_forever() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let directory = File::open(folder(root.path(), "bin").unwrap()).unwrap();
        directory.try_lock().unwrap();
        let (release, until) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            let _ = until.recv_timeout(Duration::from_secs(5));
            drop(directory);
        });
        let problem = program(&built).err().expect("the other launch still holds the folder");
        drop(release);
        other.join().unwrap();
        assert!(problem.cause.contains("holds the folder") && problem.fix.contains("try again"));
        assert!(program(&built).is_ok());
    }

    #[test]
    fn the_newest_three_and_every_game_in_use_stay() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let playing = built_at(&built, 1).path;
        folder(&built.root, "tool").unwrap();
        let record = Record {
            exe: playing.clone(),
            pid: std::process::id(),
            log: built.root.join(".x/log/game.log"),
            ..Record::default()
        };
        record.write(&built.root).unwrap();
        let starting = built_at(&built, 2);
        let old = built_at(&built, 3).path;
        // The process ended by itself. Its record alone should not protect the copy.
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        child.wait().unwrap();
        Record { pid: child.id(), exe: old.clone(), ..record.clone() }.write(&built.root).unwrap();
        let bin = built.root.join(OWN);
        let other = old.with_file_name("other");
        fs::write(&other, "").unwrap();
        // An interrupted write does not keep every old copy.
        fs::write(Record::file(&built.root, 0), "{").unwrap();
        let newest = [4, 5, 6].map(|time| built_at(&built, time).path);
        assert!(playing.is_file() && starting.path.is_file() && !old.exists());
        assert!(newest.iter().all(|path| path.is_file()));
        drop(starting);
        fs::remove_file(Record::file(&built.root, record.pid)).unwrap();
        program(&built).unwrap();
        assert_eq!(bin.read_dir().unwrap().count(), 4);
        assert!(other.is_file() && other.parent().unwrap().with_file_name("Info.plist").is_file());
        assert!(newest.iter().all(|path| path.is_file()));
    }

    #[test]
    fn copies_and_records_of_an_older_version_count_and_go() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let bin = folder(&built.root, "bin").unwrap();
        let older = [1, 2].map(|time| bin.join(format!("ship-room-1-2-{time}-20")));
        for path in &older {
            fs::copy(&built.exe, path).unwrap();
            assert_eq!(program_name(path), built.name.as_str());
        }
        folder(&built.root, "tool").unwrap();
        let record = Record {
            exe: older[0].clone(),
            pid: std::process::id(),
            log: built.root.join(".x/log/game.log"),
            ..Record::default()
        };
        record.write(&built.root).unwrap();
        // The same build, which has a place of its own now. The old copy of it is another file.
        assert!(built_at(&built, 1).path.ends_with(format!("{OWN}/1-20/Contents/MacOS/ship-room-1-2")));
        for time in [3, 4, 5] {
            built_at(&built, time);
        }
        assert!(older[0].is_file() && !older[1].exists());
        assert_eq!(root.path().join(OWN).read_dir().unwrap().count(), 3);
        fs::remove_file(Record::file(&built.root, record.pid)).unwrap();
        program(&built).unwrap();
        assert!(!older[0].exists());
    }

    #[test]
    fn a_new_identifier_has_a_folder_of_its_own_and_an_empty_one_goes() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let first = built_at(&built, 1).path;
        let named = "[package]\nname = \"ship\"\n[package.metadata.bundle]\nidentifier = \"org.ex.ship\"\n";
        fs::write(root.path().join("Cargo.toml"), named).unwrap();
        // The same build under both. macOS keeps their shaders apart, so they are two files.
        let second = built_at(&built, 1).path;
        assert!(second.ends_with(".x/bin/org.ex.ship.development/1-20/Contents/MacOS/ship-room-1-2"));
        assert_eq!(first.file_name(), second.file_name());
        for time in [2, 3, 4] {
            built_at(&built, time);
        }
        assert!(!first.exists() && !second.exists());
        assert_eq!(identity::known(root.path()), ["org.ex.ship.development"]);
        assert_eq!(root.path().join(".x/bin").read_dir().unwrap().count(), 1);
    }

    #[test]
    fn a_game_with_a_voice_has_no_identity() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let bin = root.path().join(".x/bin");
        let dependency = |features: &str| {
            let text =
                format!("[package]\nname = \"ship\"\n[dependencies]\nagentengine-game = {{ features = {features} }}");
            fs::write(root.path().join("Cargo.toml"), text).unwrap();
        };
        dependency("[\"physics\"]");
        assert!(built_at(&built, 1).path.starts_with(root.path().join(OWN)));
        dependency("[\"physics\", \"voice\"]");
        let all = [2, 3, 4].map(|time| built_at(&built, time).path);
        assert_eq!(all[0], bin.join("ship-room-1-2-2-20"));
        assert_eq!(program_name(&all[0]), "ship-room-1-2");
        // They count together, so the one with an identity has gone.
        assert!(all.iter().all(|path| path.is_file()) && identity::known(root.path()).is_empty());
    }

    #[test]
    fn a_tool_of_an_older_version_recognises_a_running_game() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let path = program(&built).unwrap().path;
        // It took a file for a copy only directly in `.x/bin`, and compared this with the stem of what cargo built.
        let older =
            |exe: &Path| (!exe.parent().unwrap().ends_with(".x/bin")).then(|| exe.file_stem().unwrap().to_owned());
        assert_eq!(older(&path).as_deref(), built.exe.file_stem());
        assert_eq!(program_name(&path), "ship-room-1-2");
    }

    #[test]
    fn an_identifier_with_other_capitals_is_the_same() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let named = |id: &str| {
            let text = format!("[package]\nname = \"ship\"\n[package.metadata.bundle]\nidentifier = \"{id}\"\n");
            fs::write(root.path().join("Cargo.toml"), text).unwrap();
        };
        named("org.ex.ship");
        built_at(&built, 1);
        // The disk keeps the name of the first folder.
        named("org.ex.Ship");
        let playing = built_at(&built, 2).path;
        folder(&built.root, "tool").unwrap();
        let log = built.root.join(".x/log/game.log");
        let record = Record { exe: playing.clone(), pid: std::process::id(), log, ..Record::default() };
        record.write(&built.root).unwrap();
        let all = [3, 4, 5, 6].map(|time| built_at(&built, time).path);
        assert!(playing.is_file() && !all[0].exists() && all[3].is_file());
    }

    #[test]
    fn what_an_interrupted_launch_has_left_is_repaired_or_goes() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let place = root.path().join(OWN).join("7-20/Contents/MacOS");
        fs::create_dir_all(&place).unwrap();
        // The program is missing, and then all but the outer folders. Neither has a list.
        built_at(&built, 7);
        assert!(place.join("ship-room-1-2").is_file() && place.with_file_name("Info.plist").is_file());
        fs::create_dir_all(root.path().join(OWN).join("8-20/Contents")).unwrap();
        let theirs = root.path().join(OWN).join("notes/Contents");
        fs::create_dir_all(&theirs).unwrap();
        built_at(&built, 7);
        assert!(!root.path().join(OWN).join("8-20").exists() && theirs.is_dir());
    }

    #[test]
    fn a_missing_or_unreadable_answer_proves_no_process_dead() {
        let own = std::process::id();
        assert_eq!(living(""), None);
        assert_eq!(living(" 0\n"), None);
        assert_eq!(living(&format!("{own}\n?\n")), None);
        assert_eq!(living(&format!("  {own}\n 123\n")), Some(vec![own, 123]));
    }
}
