//! Cargo can give the same build a new file on every call. macOS checks it again on its first launch.
use super::{Built, Program, Record, folder};
use crate::problem::{Problem, Result};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub fn program(built: &Built) -> Result<Program> {
    let bin = folder(&built.root, "bin")?;
    keep(built, &bin).map_err(|error| {
        Problem::file(&bin, &error).fix(format!("check that {} can be copied here and try again", built.exe.display()))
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
    directory.lock()?;
    let (time, size) = key(&built.exe)?;
    let path = bin.join(format!("{}-{time}-{size}", built.name));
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
    let _ = prune(&built.root, bin);
    Ok(Program { path, _held: Some(held) })
}

/// Only our own files. The name of a program may itself end in numbers with dashes.
pub(super) fn parts(path: &Path) -> Option<(&str, u128)> {
    if !path.parent()?.ends_with(".x/bin") {
        return None;
    }
    let (base, size) = path.file_name()?.to_str()?.rsplit_once('-')?;
    size.parse::<u64>().ok()?;
    let (name, time) = base.rsplit_once('-')?;
    Some((name, time.parse().ok()?))
}

fn prune(root: &Path, bin: &Path) -> io::Result<()> {
    let mut files = Vec::new();
    for entry in fs::read_dir(bin)? {
        let entry = entry?;
        let path = entry.path();
        if let Some((_, time)) = parts(&path)
            && entry.file_type()?.is_file()
        {
            files.push((time, path));
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    for (_, path) in files.into_iter().skip(3) {
        // Check the records *after* taking the lock. The starter can release it as soon as it writes the record.
        let file = File::open(&path)?;
        if file.try_lock().is_ok() && !recorded(root, &path)? {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

fn recorded(root: &Path, path: &Path) -> io::Result<bool> {
    let tool = root.join(".x/tool");
    if !tool.try_exists()? {
        return Ok(false);
    }
    for entry in fs::read_dir(tool)? {
        let file = entry?.path();
        if file.extension().is_some_and(|ext| ext == "json")
            && let Some(pid) = file.file_stem().and_then(|stem| stem.to_str()?.parse().ok())
            && Record::read(root, pid).is_some_and(|record| record.exe.file_name() == path.file_name())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::program_name;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::process::Command;
    use std::sync::Barrier;
    use std::time::Duration;

    fn build(root: &Path) -> Built {
        let exe = root.join("ship-room-1-2");
        fs::write(&exe, "#!/bin/sh\necho good\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        Built { root: root.into(), exe, name: "ship-room-1-2".into(), warnings: 0 }
    }

    fn built_at(built: &Built, ns: u64) -> Program {
        File::open(&built.exe).unwrap().set_modified(UNIX_EPOCH + Duration::from_nanos(ns)).unwrap();
        program(built).unwrap()
    }

    #[test]
    fn the_same_build_keeps_its_file_and_a_change_gets_another() {
        let root = tempfile::tempdir().unwrap();
        let built = build(root.path());
        let first = built_at(&built, 10);
        assert!(first.path.ends_with(".x/bin/ship-room-1-2-10-20"));
        assert_eq!(program_name(&first.path), built.name.as_str());
        assert_eq!(program_name(&built.exe), built.name.as_str());
        assert_eq!(first.path.metadata().unwrap().ino(), program(&built).unwrap().path.metadata().unwrap().ino());
        assert_ne!(first.path, built_at(&built, 11).path);
        fs::write(&built.exe, "a different size").unwrap();
        let last = built_at(&built, 11);
        assert!(last.path.ends_with("ship-room-1-2-11-16"));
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
        assert_eq!(root.path().join(".x/bin").read_dir().unwrap().count(), 1);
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
        let bin = built.root.join(".x/bin");
        let other = bin.join("other");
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
        assert!(other.is_file() && newest.iter().all(|path| path.is_file()));
    }
}
