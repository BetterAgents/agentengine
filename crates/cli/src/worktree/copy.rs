//! Decide once between sharing and an ordinary copy. Stage the complete build separately so
//! a failed copy cannot leave an incomplete Cargo unit or erase files from the new branch.
use super::{Unit, each, kept, moved, real};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Share,
    Plain,
}

pub(super) struct Copied {
    pub shared: bool,
    pub bytes: u64,
    pub seconds: f64,
}

/// An archive copy can preserve read-only directories with files still inside.
/// Only restore owner access to directories in our private stage, never to a link.
fn discard(stage: &Path) -> io::Result<()> {
    let result = fs::remove_dir_all(stage);
    #[cfg(unix)]
    if result.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
        use std::os::unix::fs::PermissionsExt;
        let mut open = vec![stage.to_owned()];
        while let Some(path) = open.pop() {
            let data = fs::symlink_metadata(&path)?;
            if !data.is_dir() {
                continue;
            }
            let mode = data.permissions().mode();
            if mode & 0o700 != 0o700 {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode | 0o700))?;
            }
            for entry in fs::read_dir(&path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    open.push(entry.path());
                }
            }
        }
        return fs::remove_dir_all(stage);
    }
    result
}

/// `free` in turns gives GiB. The copy cap, like the size reported to the caller, is decimal GB.
fn budget(bytes: u64, free: Option<f64>) -> io::Result<()> {
    const LIMIT: u64 = 20_000_000_000;
    let size = bytes as f64 / 1e9;
    if bytes > LIMIT {
        return Err(io::Error::other(format!("a plain copy would take {size:.3} GB, more than the 20 GB limit")));
    }
    let Some(free) = free.filter(|n| n.is_finite()) else {
        return Err(io::Error::other("cannot tell how much space a plain copy would leave free"));
    };
    if free < 15. + bytes as f64 / 1_073_741_824. {
        return Err(io::Error::other(format!(
            "{free:.2} GiB are free. A plain copy of {size:.3} GB must leave 15 GiB free"
        )));
    }
    Ok(())
}

fn weight(folder: &Path) -> io::Result<u64> {
    kept::files(folder)?.into_iter().try_fold(0_u64, |sum, file| {
        let data = fs::symlink_metadata(folder.join(file))?;
        sum.checked_add(data.len()).ok_or_else(|| io::Error::other("the build size overflows"))
    })
}

pub(super) fn builds(
    here: &Path,
    place: &Path,
    targets: &[PathBuf],
    units: &[&Unit],
    notes: &mut Vec<String>,
) -> io::Result<Copied> {
    let stage = place.join(format!(".agentengine-copy-{}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = install(here, place, targets, units, &stage);
    if let Err(error) = discard(&stage) {
        let left = format!("could not remove the temporary copy at {}: {error}", stage.display());
        if let Err(first) = result {
            return Err(io::Error::other(format!("{first}. {left}")));
        }
        notes.push(left);
    }
    result
}

fn install(here: &Path, place: &Path, targets: &[PathBuf], units: &[&Unit], stage: &Path) -> io::Result<Copied> {
    let start = Instant::now();
    let empty = |path: &Path| match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(io::Error::other(format!("{} already exists", path.display()))),
    };
    for target in targets {
        let to = place.join(target);
        let parent = to.parent().ok_or(io::ErrorKind::InvalidInput)?;
        if real(parent).as_deref() != Some(parent) || !parent.starts_with(place) {
            return Err(io::Error::other(format!("{} is not a local build folder", to.display())));
        }
        empty(&to)?;
    }
    let Some(first) = targets.first() else { return Err(io::Error::other("no matching package")) };
    let mode = probe(&here.join(first), stage)?;
    let sizes = each(units, |unit| weight(&here.join(&unit.folder)));
    let bytes = sizes.into_iter().try_fold(0_u64, |sum, size| {
        sum.checked_add(size?).ok_or_else(|| io::Error::other("the build size overflows"))
    })?;
    if mode == Mode::Plain {
        budget(bytes, agentengine_turns::free(place))?;
    }
    let root = here.to_string_lossy();
    let one = |unit: &&Unit| -> io::Result<()> {
        let to = stage.join(&unit.folder);
        fs::create_dir_all(to.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        copy(&here.join(&unit.folder), &to, mode)?;
        for file in unit.lists(here) {
            let source = here.join(&file);
            let dest = stage.join(&file);
            if !fs::symlink_metadata(&dest)?.is_file() || real(&dest).as_deref() != Some(&dest) {
                return Err(io::Error::other(format!("{} is not an ordinary file", file.display())));
            }
            let time = source.metadata()?.modified()?;
            let list = moved(&fs::read(source)?, &root, &place.to_string_lossy());
            fs::write(&dest, list.ok_or(io::ErrorKind::InvalidData)?)?;
            File::open(dest)?.set_modified(time)?;
        }
        Ok(())
    };
    each(units, one).into_iter().collect::<io::Result<()>>()?;
    let targets: Vec<_> = targets.iter().filter(|target| stage.join(target).is_dir()).collect();
    for target in &targets {
        fs::write(stage.join(target).join("CACHEDIR.TAG"), kept::TAG)?;
    }
    if mode == Mode::Plain {
        // File system overhead or another build can take more space than the measured files.
        budget(0, agentengine_turns::free(place))?;
    }
    for (i, target) in targets.iter().enumerate() {
        let to = place.join(target);
        if let Err(error) = empty(&to).and_then(|()| fs::rename(stage.join(target), &to)) {
            // Only take back folders we just published. Never remove a preexisting target.
            for done in &targets[..i] {
                fs::rename(place.join(done), stage.join(done))?;
            }
            return Err(error);
        }
    }
    Ok(Copied { shared: mode == Mode::Share, bytes, seconds: start.elapsed().as_secs_f64() })
}

/// The probe is a file on the source disk, copied to the destination disk. Some versions of
/// cp create a zero-byte destination even on failure. That file belongs to our private stage.
fn probe(source: &Path, stage: &Path) -> io::Result<Mode> {
    let from = source.join(format!(".agentengine-probe-{}", std::process::id()));
    let to = stage.join("probe");
    let mut file = File::create_new(&from)?;
    let result = file.write_all(b"build").and_then(|()| copy(&from, &to, Mode::Share));
    drop(file);
    fs::remove_file(from)?;
    match result {
        Ok(()) if fs::symlink_metadata(&to)?.is_file() && fs::read(to)? == b"build" => Ok(Mode::Share),
        Ok(()) => Err(io::Error::other("the cloned probe file is incomplete")),
        #[cfg(target_os = "linux")]
        Err(error) if unsupported(&error.to_string()) => Ok(Mode::Plain),
        Err(error) => Err(error),
    }
}

#[cfg(any(target_os = "linux", test))]
fn unsupported(message: &str) -> bool {
    let Some((what, why)) = message.rsplit_once(": ") else { return false };
    what.starts_with("cp: failed to clone ")
        && matches!(why, "Operation not supported" | "Invalid cross-device link" | "Inappropriate ioctl for device")
}

#[cfg(target_os = "linux")]
fn copy(from: &Path, to: &Path, mode: Mode) -> io::Result<()> {
    let mut command = std::process::Command::new("cp");
    command.env("LC_ALL", "C").arg("-a");
    if mode == Mode::Share {
        command.arg("--reflink=always");
    }
    let out = command.arg("--").args([from, to]).output()?;
    if out.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    let first = error.lines().next().filter(|text| !text.is_empty());
    Err(io::Error::other(first.map_or_else(|| format!("cp ended with {}", out.status), str::to_owned)))
}

#[cfg(not(target_os = "linux"))]
fn copy(from: &Path, to: &Path, _: Mode) -> io::Result<()> {
    super::clone(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn discard_only_repairs_directories_inside_its_own_stage() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join("copy");
        let part = stage.join("unit/partial");
        let other = root.path().join("keep");
        fs::create_dir_all(&part).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(part.join("incomplete"), b"partial").unwrap();
        fs::write(other.join("data"), b"unchanged").unwrap();
        symlink(&other, part.join("link")).unwrap();
        for folder in [&part, &other] {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o555)).unwrap();
        }
        discard(&stage).unwrap();
        assert!(!stage.exists());
        assert_eq!(other.metadata().unwrap().permissions().mode() & 0o777, 0o555);
        assert_eq!(fs::read(other.join("data")).unwrap(), b"unchanged");
        fs::set_permissions(other, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn plain_copy_needs_room_for_the_whole_build_and_fifteen_gib_left() {
        let cap = 20_000_000_000;
        let free = 15. + cap as f64 / 1_073_741_824.;
        budget(cap, Some(free)).unwrap();
        assert!(budget(cap + 1, Some(100.)).is_err());
        assert!(budget(cap, Some(free - 1. / 1_073_741_824.)).is_err());
        assert!(budget(1, Some(15.)).is_err());
        assert!(budget(1, None).is_err() && budget(1, Some(f64::NAN)).is_err());
    }

    #[test]
    fn only_a_failed_clone_on_an_unsupported_disk_allows_a_plain_copy() {
        for why in ["Operation not supported", "Invalid cross-device link", "Inappropriate ioctl for device"] {
            assert!(unsupported(&format!("cp: failed to clone 'b' from 'a': {why}")));
        }
        assert!(!unsupported("cp: cannot set attributes on 'b': Operation not supported"));
        for why in ["Permission denied", "No space left on device", "Input/output error", "Invalid argument"] {
            assert!(!unsupported(&format!("cp: failed to clone 'b' from 'a': {why}")));
        }
    }
}
