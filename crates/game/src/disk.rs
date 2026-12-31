//! Files that somebody would miss: saved games, the settings of a player, their mods.
use agentengine_reflect::serde_json;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Result, Write};
use std::path::{Path, PathBuf};

/// Everything is on the disk before it gets its name. So a crash, a full disk or a power cut leaves the old file or the
/// new one, and never a part of it. It waits for the disk, so not on the thread of the game.
pub(crate) fn replace(options: &OpenOptions, temp: &Path, file: &Path, bytes: &[u8]) -> Result<()> {
    write(options, temp, bytes)?;
    name(temp, file)
}

/// The same for JSON that one program alone writes.
pub(crate) fn replace_json(file: &Path, bytes: &[u8]) -> Result<()> {
    replace(&json(), &file.with_extension("tmp"), file, bytes)
}

/// The same, and the one that was there stays: as `other`, or else as the one [`before`] this. A damaged one does not take
/// the place of that. Where it is now, if it stays.
pub(crate) fn replace_and_keep(file: &Path, bytes: &[u8], other: Option<&Path>) -> Result<Option<PathBuf>> {
    let temp = file.with_extension("tmp");
    write(&json(), &temp, bytes)?;
    let before = before(file);
    // The file keeps its own name until the new one takes it, so there is one at each moment.
    let stays = match (other, fs::read(file)) {
        (Some(other), _) => {
            keep_as(file, other).inspect_err(|_| drop(fs::remove_file(&temp)))?;
            Some(other.to_owned())
        }
        // That there is no room for it is no reason to lose the new one.
        (None, Ok(old)) if is_whole(&old) => keep_as(file, &before).is_ok().then_some(before),
        (None, Err(e)) if e.kind() == ErrorKind::NotFound => {
            // It belongs to a game that somebody has deleted.
            let _ = fs::remove_file(before);
            None
        }
        _ => None,
    };
    name(&temp, file).inspect_err(|_| drop(other.map(fs::remove_file)))?;
    Ok(stays)
}

/// Where the one before `file` stays. The dot in its name keeps it out of a list of saved games.
pub(crate) fn before(file: &Path) -> PathBuf {
    file.with_extension("old.json")
}

/// What is in `file`, or in the one [`before`] it if it is damaged and that one is not. Then it is `true`.
pub(crate) fn newest(file: &Path) -> Option<(Vec<u8>, bool)> {
    let bytes = match fs::read(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        read => read.ok(),
    };
    if bytes.as_deref().is_none_or(|bytes| !is_whole(bytes))
        && let Some(old) = fs::read(before(file)).ok().filter(|old| is_whole(old))
    {
        return Some((old, true));
    }
    bytes.map(|bytes| (bytes, false))
}

/// Give what is in `file` another name too. A disk without links gets a copy.
pub(crate) fn keep_as(file: &Path, other: &Path) -> Result<()> {
    let _ = fs::remove_file(other);
    fs::hard_link(file, other).or_else(|_| fs::copy(file, other).map(drop))
}

fn json() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    options
}
fn write(options: &OpenOptions, temp: &Path, bytes: &[u8]) -> Result<()> {
    let mut new = options.open(temp)?;
    let flushed = |e: std::io::Error| match e.kind() {
        // The bytes have no place on the disk, or it is broken.
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded | ErrorKind::FileTooLarge => Err(e),
        #[cfg(unix)]
        _ if e.raw_os_error() == Some(5) => Err(e),
        // Some network folders cannot flush. The file is written there as well as it can be.
        _ => Ok(()),
    };
    let done = new.write_all(bytes).and_then(|()| new.sync_all().or_else(flushed));
    drop(new);
    done.inspect_err(|_| drop(fs::remove_file(temp)))
}
fn name(temp: &Path, file: &Path) -> Result<()> {
    fs::rename(temp, file).inspect_err(|_| drop(fs::remove_file(temp)))?;
    // The name goes to the disk too, where a folder can be flushed. The file is whole without that.
    #[cfg(unix)]
    if let Some(folder) = file.parent() {
        let _ = fs::File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

fn is_whole(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_ok()
}
