//! Cargo can give the same build a new file on every call. macOS checks it again on its first launch.
use super::identity::{self, Identity};
use super::{Built, Program, Record, folder};
use crate::problem::{Problem, Result};
use crate::shared::{self, LIBRARY};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub fn program(built: &Built) -> Result<Program> {
    let bin = folder(&built.root, "bin")?;
    keep(built, &bin).map_err(|error| {
        let problem = Problem::file(&bin, &error);
        match error.kind() {
            io::ErrorKind::TimedOut => return problem.fix("let the other launch finish or end it, then try again."),
            io::ErrorKind::NotADirectory => return problem.fix("use an ordinary folder there."),
            io::ErrorKind::InvalidData => return problem.fix("delete it, and call the same again"),
            io::ErrorKind::ResourceBusy => {
                return problem.fix("another build goes on in this folder: call the same again when it is over");
            }
            _ => {}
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
    let names = shared::needs(&built.exe, &built.root)?;
    let library = (!names.is_empty()).then(|| library(built, bin, &names, time)).transpose()?;
    // Such a game never has the library: `shared::program` knows.
    let path = if library.is_none() && identity::has_voice(&built.root) {
        bin.join(format!("{}-{time}-{size}", built.name))
    } else {
        let place = Identity::of(&built.root, &built.name).place(bin, &format!("{time}-{size}"))?;
        if let Some((key, _)) = &library {
            names.iter().try_for_each(|name| link(&way(key, name), &place.join(name), bin))?;
        }
        place.join(&built.name)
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
                if let Some((_, now)) = &library
                    && key(&built.exe.with_file_name(LIBRARY))? != *now
                {
                    return Err(changed("the library of the engine changed while the program was copied"));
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

fn changed(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, what)
}

/// Where the libraries of the engine are, each in a folder with its time and size for a name.
const LIBRARIES: &str = "library";

/// Keep the library of this build and tell the name of its folder. It appears whole or not at all and never changes, so
/// a game goes on with its own after another build or `cargo clean`. Every build that uses it has a link beside its
/// program. A copy or a hard link there would be another path, under which macOS checks it all again: 0.67 s a start.
fn library(built: &Built, bin: &Path, names: &[String], program: u128) -> io::Result<(String, (u128, u64))> {
    let from = built.exe.with_file_name(LIBRARY);
    let now = key(&from).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", from.display())))?;
    let (time, size) = now;
    // Cargo links the program last. Otherwise somebody builds here at this moment.
    if time > program {
        return Err(changed("the library of the engine is newer than the program"));
    }
    let (all, name) = (bin.join(LIBRARIES), format!("{time}-{size}"));
    match fs::create_dir(&all) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ if identity::is_real(&all) => {}
        _ => {
            let cause = format!("{} is a link or a file", all.display());
            return Err(io::Error::new(io::ErrorKind::NotADirectory, cause));
        }
    }
    let place = all.join(&name);
    if let Err(e) = place.symlink_metadata() {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
        let next = bin.join(".next-library");
        clear(&next)?;
        let publish = || {
            fs::create_dir(&next)?;
            for name in names {
                fs::copy(built.exe.with_file_name(name), next.join(name))?;
            }
            if next.join(LIBRARY).metadata()?.len() != size || key(&from)? != now {
                return Err(changed("the library of the engine changed while it was copied"));
            }
            fs::rename(&next, &place)
        };
        publish().inspect_err(|_| drop(clear(&next)))?;
    }
    let whole = |name: &String| {
        let data = place.join(name).symlink_metadata();
        data.is_ok_and(|data| data.is_file() && (name != LIBRARY || data.len() == size))
    };
    if !identity::is_real(&place) || !names.iter().all(whole) {
        let cause = format!("{} is not a complete copy", place.display());
        return Err(io::Error::new(io::ErrorKind::InvalidData, cause));
    }
    Ok((name, now))
}

fn clear(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// From the folder of a program to a file of a library. A game that is moved with its `.x` keeps its own.
fn way(library: &str, name: &str) -> PathBuf {
    ["../../../..", LIBRARIES, library, name].iter().collect()
}

/// Put a link there, in place of whatever has that name. A program that runs keeps what it has loaded.
fn link(way: &Path, to: &Path, bin: &Path) -> io::Result<()> {
    if fs::read_link(to).is_ok_and(|old| old == way) {
        return Ok(());
    }
    let next = bin.join(".next-link");
    match fs::remove_file(&next) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    symlink(way, &next).and_then(|()| fs::rename(&next, to))
}

/// Whether this is the name of a folder with a library: its time and its size.
fn is_library(name: &OsStr) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    name.to_str().and_then(|name| name.split_once('-')).is_some_and(|(time, size)| number(time) && number(size))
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
    for place in std::iter::once(bin.to_owned()).chain(places(root, bin)) {
        let before = files.len();
        for entry in fs::read_dir(&place).into_iter().flatten() {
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
        // Whoever was interrupted has left a folder without a program.
        if place != bin && files.len() == before {
            leave(&place);
        }
    }
    if files.len() <= 3 {
        return unused(root, bin);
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
            path.parent().filter(|place| *place != bin).into_iter().for_each(leave);
        }
    }
    unused(root, bin)
}

/// The folder of a build goes after its program, with what we have put beside it.
fn leave(place: &Path) {
    let ours = |name: &str| name == LIBRARY || name.starts_with("libstd-") && name.ends_with(".dylib");
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(ours) {
            let _ = fs::remove_file(entry.path());
        }
    }
    identity::leave(place);
}

/// A library goes when no build that is kept leads to it. The builds of all games that run are kept, and nobody can add
/// one now, because that needs the lock of `bin`.
fn unused(root: &Path, bin: &Path) -> io::Result<()> {
    // What a launch that was interrupted has left.
    clear(&bin.join(".next-library"))?;
    // Under another name first. Half of one would look like a library to the next launch.
    let old = bin.join(".old-library");
    clear(&old)?;
    let all = bin.join(LIBRARIES);
    if !identity::is_real(&all) {
        return Ok(());
    }
    let links: Vec<PathBuf> =
        places(root, bin).iter().filter_map(|place| fs::read_link(place.join(LIBRARY)).ok()).collect();
    for name in identity::folders(&all) {
        if is_library(OsStr::new(&name)) && !links.contains(&way(&name, LIBRARY)) {
            fs::rename(all.join(name), &old)?;
            clear(&old)?;
        }
    }
    // Only when it is empty.
    let _ = fs::remove_dir(all);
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

    /// The head of a program that looks for the library beside itself.
    fn head() -> Vec<u8> {
        let path = format!("@rpath/{LIBRARY}\0");
        let size = (24 + path.len()).next_multiple_of(8);
        let numbers = [0xfeed_facf_u32, 0, 0, 2, 1, size as u32, 0, 0, 0xc, size as u32, 24, 0, 0, 0];
        let mut head: Vec<u8> = numbers.iter().flat_map(|number| number.to_le_bytes()).collect();
        head.extend(path.as_bytes());
        head.resize(32 + size, 0);
        head
    }

    fn library_at(root: &Path, text: &str, ns: u64) {
        let from = root.join(LIBRARY);
        fs::write(&from, text).unwrap();
        File::options().append(true).open(&from).unwrap().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)).unwrap();
    }

    #[test]
    fn a_program_comes_with_the_library_it_was_built_with_or_not_at_all() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        fs::write(&built.exe, head()).unwrap();
        let bin = root.path().join(".x/bin");
        let refused = |ns: u64| {
            File::open(&built.exe).unwrap().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)).unwrap();
            let problem = program(&built).err().expect("they do not fit");
            // Nothing half is left that a later launch could take.
            assert!(!bin.join(".next-library").exists() && !bin.join(".next").exists());
            problem.to_string()
        };
        assert!(refused(5).contains(LIBRARY));
        library_at(root.path(), "one", 6);
        let said = refused(5);
        assert!(said.contains("newer than the program") && said.contains("another build goes on"), "{said}");

        let first = built_at(&built, 7).path;
        assert_eq!(program_name(&first), built.name.as_str());
        library_at(root.path(), "three", 9);
        let second = built_at(&built, 10).path;
        let beside = |path: &Path| fs::read_to_string(path.with_file_name(LIBRARY)).unwrap();
        assert_eq!((beside(&first), beside(&second)), ("one".into(), "three".into()));
        // Whatever lies there under its name gives way to the right one, also if it is a link to something else.
        fs::remove_file(second.with_file_name(LIBRARY)).unwrap();
        symlink(first.with_file_name(LIBRARY), second.with_file_name(LIBRARY)).unwrap();
        program(&built).unwrap();
        assert_eq!((beside(&first), beside(&second)), ("one".into(), "three".into()));

        // The build has gone, as after `cargo clean`.
        fs::remove_file(root.path().join(LIBRARY)).unwrap();
        assert_eq!((beside(&first), beside(&second)), ("one".into(), "three".into()));
        library_at(root.path(), "three", 9);

        fs::write(bin.join("library/9-5").join(LIBRARY), "half").unwrap();
        let said = refused(14);
        assert!(said.contains(".x/bin/library/9-5 is not a complete copy") && said.contains("delete it"), "{said}");
        // Nothing is written or removed behind a link.
        let theirs = tempfile::tempdir().unwrap();
        fs::create_dir(theirs.path().join("1-1")).unwrap();
        fs::remove_dir_all(bin.join("library")).unwrap();
        symlink(theirs.path(), bin.join("library")).unwrap();
        let said = refused(15);
        assert!(said.contains("library is a link or a file") && said.contains("an ordinary folder"), "{said}");
        unused(root.path(), &bin).unwrap();
        assert_eq!(identity::folders(theirs.path()), ["1-1"]);
    }

    #[test]
    fn programs_share_one_file_of_a_library_and_it_goes_with_the_last() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        fs::write(&built.exe, head()).unwrap();
        library_at(root.path(), "one", 1);
        let bin = root.path().join(".x/bin");
        let file = |path: &Path| path.with_file_name(LIBRARY).metadata().unwrap().ino();
        let libraries = || identity::folders(&bin.join("library"));
        let three = [2, 3, 4].map(|time| built_at(&built, time).path);
        let one = file(&three[0]);
        assert!(three.iter().all(|path| file(path) == one && path.with_file_name(LIBRARY).is_symlink()));
        // The first goes, and the others keep the library.
        let fourth = built_at(&built, 5).path;
        assert!(!three[0].exists() && !three[0].ancestors().nth(3).unwrap().exists());
        assert!([&three[1], &three[2], &fourth].iter().all(|path| file(path) == one));

        // The next library, while the oldest program of the first is in use.
        let held = File::open(&three[1]).unwrap();
        held.try_lock_shared().unwrap();
        library_at(root.path(), "two", 6);
        for time in [7, 8, 9] {
            built_at(&built, time);
        }
        assert!(three[1].is_file() && file(&three[1]) == one);
        assert!(!three[2].exists() && !fourth.exists());
        assert_eq!(libraries(), ["1-3", "6-3"]);
        drop(held);
        // An interrupted launch had only put the library there, or a part of the next one.
        let half = three[1].ancestors().nth(4).unwrap().join("77-88/Contents/MacOS");
        fs::create_dir_all(&half).unwrap();
        symlink(way("1-3", LIBRARY), half.join(LIBRARY)).unwrap();
        fs::create_dir(bin.join(".next-library")).unwrap();
        fs::create_dir(bin.join("library/notes")).unwrap();
        program(&built).unwrap();
        assert!(!three[1].exists() && !half.exists() && !bin.join(".next-library").exists());
        assert_eq!(libraries(), ["6-3", "notes"]);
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
    fn a_missing_or_unreadable_answer_proves_no_process_dead() {
        let own = std::process::id();
        assert_eq!(living(""), None);
        assert_eq!(living(" 0\n"), None);
        assert_eq!(living(&format!("{own}\n?\n")), None);
        assert_eq!(living(&format!("  {own}\n 123\n")), Some(vec![own, 123]));
    }
}
