//! Cargo can give the same build a new file on every call. macOS checks it again on its first launch.
use super::identity::{self, Identity};
use super::{Built, Program, Record, folder};
use crate::problem::{Problem, Result};
use crate::shared::{self, LIBRARY};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub fn program(built: &Built) -> Result<Program> {
    let bin = folder(&built.root, "bin")?;
    shared::patient(|| keep(built, &bin)).map_err(|error| {
        let problem = Problem::file(&bin, &error);
        match error.kind() {
            io::ErrorKind::TimedOut => return problem.fix("let the other launch finish or end it, then try again."),
            io::ErrorKind::NotADirectory => return problem.fix("use an ordinary folder there."),
            io::ErrorKind::InvalidData => return problem.fix("delete it, and call the same again"),
            io::ErrorKind::InvalidInput => {
                return problem
                    .fix("begin `main` with the two lines that `agentengine doctor` names, or build without `shared`");
            }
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
    let library = (!names.is_empty()).then(|| library(built, bin, &names, (time, size))).transpose()?;
    // Nobody has tried the microphone from a program with an identity. macOS then asks for the game and not for the
    // terminal, and it ends a program whose list does not say why it wants to listen.
    let path = if built.voice {
        if library.is_some() {
            return Err(io::Error::other(
                "a program with a voice has no folder of its own for the library of the engine",
            ));
        }
        bin.join(format!("{}-{time}-{size}", built.name))
    } else {
        let place = Identity::of(&built.root, &built.name).place(bin, &format!("{time}-{size}"))?;
        if let Some(key) = &library {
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
                    return Err(changed("the program changed while it was copied"));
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

/// Where the libraries of the engine are, each in a folder with the number of its build and its size for a name.
const LIBRARIES: &str = "library";

/// Keep the library of this build and tell the name of its folder. It appears whole or not at all and never changes, so
/// a game goes on with its own after another build or `cargo clean`. Every build that uses it has a link beside its
/// program. A copy or a hard link there would be another path, under which macOS checks it all again: 0.67 s a start.
///
/// The program tells which one it needs. What lies beside it in the build can be that of another game or of other
/// features, also an older one that cargo has put back.
fn library(built: &Built, bin: &Path, names: &[String], program: (u128, u64)) -> io::Result<String> {
    let stamp = shared::stamp(&built.exe)?;
    if key(&built.exe)? != program {
        return Err(changed("the program changed while it was read"));
    }
    let stamp = stamp.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "the program does not tell which library of the engine it needs")
    })?;
    let all = bin.join(LIBRARIES);
    match fs::create_dir(&all) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ if identity::is_real(&all) => {}
        _ => {
            let cause = format!("{} is a link or a file", all.display());
            return Err(io::Error::new(io::ErrorKind::NotADirectory, cause));
        }
    }
    let own = |name: &String| parted(name).is_some_and(|(own, _)| own == stamp);
    let name = match identity::folders(&all).into_iter().find(own) {
        Some(name) => name,
        None => publish(built, bin, names, stamp)?,
    };
    let (place, size) = (all.join(&name), parted(&name).map(|(_, size)| size));
    let whole = |name: &String| {
        let data = place.join(name).symlink_metadata();
        data.is_ok_and(|data| data.is_file() && (name != LIBRARY || Some(data.len()) == size))
    };
    if !names.iter().all(whole) {
        let cause = format!("{} is not a complete copy", place.display());
        return Err(io::Error::new(io::ErrorKind::InvalidData, cause));
    }
    Ok(name)
}

/// Copy the library with this number out of the build.
fn publish(built: &Built, bin: &Path, names: &[String], stamp: u128) -> io::Result<String> {
    let from = built.exe.with_file_name(LIBRARY);
    let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", from.display()));
    let other = || changed("the library of the engine in the build is that of another one");
    let (time, size) = key(&from).map_err(named)?;
    if shared::stamp(&from).map_err(named)? != Some(stamp) {
        return Err(other());
    }
    // Under this number nobody would ever look at another one.
    if !shared::is_whole(&from).map_err(named)? {
        return Err(changed("the library of the engine in the build is not complete"));
    }
    let (next, name) = (bin.join(".next-library"), format!("{stamp}-{size}"));
    clear(&next)?;
    let copy = || {
        fs::create_dir(&next)?;
        for name in names {
            fs::copy(built.exe.with_file_name(name), next.join(name))?;
        }
        let copied = next.join(LIBRARY);
        if copied.metadata()?.len() != size || key(&from)? != (time, size) || shared::stamp(&copied)? != Some(stamp) {
            return Err(other());
        }
        fs::rename(&next, bin.join(LIBRARIES).join(&name))
    };
    copy().inspect_err(|_| drop(clear(&next)))?;
    Ok(name)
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

/// The number and the size in the name of a folder with a library.
fn parted(name: &str) -> Option<(u128, u64)> {
    let (stamp, size) = name.split_once('-')?;
    let both = (stamp.parse().ok()?, size.parse().ok()?);
    (format!("{}-{}", both.0, both.1) == name).then_some(both)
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
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(shared::is_ours) {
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
        if parted(&name).is_some() && !links.contains(&way(&name, LIBRARY)) {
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
        Built { root: root.into(), exe, name: "ship-room-1-2".into(), warnings: 0, voice: false }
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

    /// A program that was built with this library.
    fn program_with(built: &Built, stamp: u128) {
        fs::write(&built.exe, shared::small(&[LIBRARY], Some(stamp), "")).unwrap();
    }

    fn library_at(root: &Path, stamp: u128, more: &str, ns: u64) {
        let from = root.join(LIBRARY);
        fs::write(&from, shared::small(&[], Some(stamp), more)).unwrap();
        File::options().append(true).open(&from).unwrap().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)).unwrap();
    }

    /// The number of the library that the kept program would find.
    fn beside(path: &Path) -> Option<u128> {
        shared::stamp(&path.with_file_name(LIBRARY)).unwrap()
    }

    #[test]
    fn a_program_comes_with_the_library_it_was_built_with_or_not_at_all() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let bin = root.path().join(".x/bin");
        let refused = |ns: u64| {
            File::open(&built.exe).unwrap().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)).unwrap();
            let problem = program(&built).err().expect("they do not fit");
            // Nothing half is left that a later launch could take.
            assert!(!bin.join(".next-library").exists() && !bin.join(".next").exists());
            problem.to_string()
        };
        fs::write(&built.exe, shared::small(&[LIBRARY], None, "")).unwrap();
        let said = refused(4);
        assert!(said.contains("does not tell which library") && said.contains("agentengine doctor"), "{said}");
        program_with(&built, 1);
        assert!(refused(5).contains(LIBRARY));
        // Its time says nothing: cargo also puts an older one back, and a clock can be wrong.
        for ns in [3, 9_000_000_000_000_000_000] {
            library_at(root.path(), 2, "", ns);
            let said = refused(5);
            assert!(said.contains("is that of another one") && said.contains("another build goes on"), "{said}");
        }
        library_at(root.path(), 1, "", 9_000_000_000_000_000_000);
        let first = built_at(&built, 7).path;
        assert_eq!(program_name(&first), built.name.as_str());
        program_with(&built, 3);
        library_at(root.path(), 3, "more", 6);
        let second = built_at(&built, 10).path;
        assert_eq!((beside(&first), beside(&second)), (Some(1), Some(3)));
        // Whatever lies there under its name gives way to the right one, also if it is a link to something else.
        fs::remove_file(second.with_file_name(LIBRARY)).unwrap();
        symlink(first.with_file_name(LIBRARY), second.with_file_name(LIBRARY)).unwrap();
        program(&built).unwrap();
        assert_eq!((beside(&first), beside(&second)), (Some(1), Some(3)));

        // The build has gone, as after `cargo clean`.
        fs::remove_file(root.path().join(LIBRARY)).unwrap();
        assert_eq!((beside(&first), beside(&second)), (Some(1), Some(3)));

        let [_, kept] = &identity::folders(&bin.join("library"))[..] else { panic!("one for each") };
        fs::write(bin.join("library").join(kept).join(LIBRARY), "half").unwrap();
        let said = refused(14);
        assert!(
            said.contains(&format!("library/{kept} is not a complete copy")) && said.contains("delete it"),
            "{said}"
        );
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

    /// Two games of one workspace with other features of the engine, or one game with two sets, share one build folder.
    #[test]
    fn a_kept_program_never_gets_the_library_of_other_features() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        program_with(&built, 1);
        library_at(root.path(), 1, "", 1);
        let plain = built_at(&built, 2).path;
        program_with(&built, 2);
        library_at(root.path(), 2, "", 3);
        let fast = built_at(&built, 4).path;
        // Cargo puts the older one back for the other call, before this one looks.
        library_at(root.path(), 1, "", 1);
        assert_eq!(program(&built).unwrap().path, fast);
        assert_eq!((beside(&plain), beside(&fast)), (Some(1), Some(2)));
        // The next program with the same features needs nothing from the build either.
        let next = built_at(&built, 5).path;
        assert_eq!((beside(&plain), beside(&fast), beside(&next)), (Some(1), Some(2), Some(2)));
        assert_eq!(identity::folders(&root.path().join(".x/bin/library")).len(), 2);
    }

    #[test]
    fn programs_share_one_file_of_a_library_and_it_goes_with_the_last() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        program_with(&built, 1);
        library_at(root.path(), 1, "", 1);
        let size = |stamp: u128| format!("{stamp}-{}", shared::small(&[], Some(stamp), "").len());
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
        program_with(&built, 6);
        library_at(root.path(), 6, "", 6);
        for time in [7, 8, 9] {
            built_at(&built, time);
        }
        assert!(three[1].is_file() && file(&three[1]) == one);
        assert!(!three[2].exists() && !fourth.exists());
        assert_eq!(libraries(), [size(1), size(6)]);
        drop(held);
        // An interrupted launch had only put the library there, or a part of the next one.
        let half = three[1].ancestors().nth(4).unwrap().join("77-88/Contents/MacOS");
        fs::create_dir_all(&half).unwrap();
        symlink(way(&size(1), LIBRARY), half.join(LIBRARY)).unwrap();
        fs::create_dir(bin.join(".next-library")).unwrap();
        fs::create_dir(bin.join("library/notes")).unwrap();
        program(&built).unwrap();
        assert!(!three[1].exists() && !half.exists() && !bin.join(".next-library").exists());
        assert_eq!(libraries(), [size(6), "notes".into()]);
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
        let mut built = build(root.path());
        assert!(built_at(&built, 1).path.starts_with(root.path().join(OWN)));
        built.voice = true;
        let all = [2, 3, 4].map(|time| built_at(&built, time).path);
        assert_eq!(all[0], root.path().join(".x/bin/ship-room-1-2-2-20"));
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
