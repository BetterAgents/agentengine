//! A folder edition can outlive the process that cooked it. Give each open
//! store one locked file, independent of the lock that serializes writers.
use super::{Place, Store, left_over, new_part};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const NAME: &str = ".asset-reader";
const TAG: &[u8] = b"agentengine-assets reader\n";
const SHARED: &str = ".asset-readers";

/// Called under the writer lock before replacing the manifest or sweeping. A folder
/// without the shared file can already have readers locking the manifest
/// itself. Keep those locks reachable across every publication.
pub(super) fn install(folder: &Path) -> io::Result<()> {
    let shared = folder.join(SHARED);
    if shared.try_exists()? {
        return Ok(());
    }
    let manifest = folder.join("manifest.json");
    let previous = manifest.try_exists()?.then(|| File::open(&manifest)).transpose()?;
    if previous.as_ref().is_some_and(|file| file.try_lock().is_err()) {
        return fs::hard_link(manifest, shared);
    }
    // Keep the exclusive lock until new readers can see the stable file.
    File::create_new(shared)?;
    Ok(())
}

pub(super) struct Reader {
    marker: Option<PathBuf>,
    file: File,
}

impl Reader {
    pub(super) fn open(folder: &Path) -> io::Result<Self> {
        if folder.metadata()?.permissions().readonly() {
            return Self::read_only(folder);
        }
        let (path, file) = match new_part(&folder.join(NAME)) {
            Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => {
                return Self::read_only(folder);
            }
            result => result?,
        };
        let mut reader = Self { marker: Some(path), file };
        // A sweep between creation and locking sees an empty file and leaves
        // it alone. Only read the manifest once the marker is locked.
        reader.file.lock()?;
        reader.file.write_all(TAG)?;
        Ok(reader)
    }

    fn read_only(folder: &Path) -> io::Result<Self> {
        let shared = folder.join(SHARED);
        if !shared.try_exists()? {
            let reader = Self::hold(&folder.join("manifest.json"))?;
            // A cook may have installed the lock while we were opening the manifest.
            if !shared.try_exists()? {
                return Ok(reader);
            }
        }
        Self::hold(&shared)
    }

    fn hold(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        file.lock_shared()?;
        Ok(Self { marker: None, file })
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(path) = &self.marker {
            let _ = fs::remove_file(path);
        }
    }
}

/// Called after publication. A reader that arrives after this scan can only
/// open the new manifest. Local readers with markers keep only their own blobs.
pub(crate) fn check(folder: &Path, local: &[Arc<Store>]) -> io::Result<()> {
    // An unchanged cook can reach its first sweep without ever writing a manifest here.
    install(folder)?;
    // A read-only store has no private marker. Defer the sweep, never the cook.
    File::open(folder.join(SHARED))?.try_lock()?;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if left_over(&entry.file_name().to_string_lossy()) != Some(NAME) || !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        if local
            .iter()
            .any(|store| matches!(&store.source, Place::Folder(_, reader) if reader.marker.as_ref() == Some(&path)))
        {
            continue;
        }
        // Never wait for another reader. The OS releases its lock even on
        // abnormal exit. Only remove a complete marker of our own format.
        let mut file = File::open(&path)?;
        file.try_lock()?;
        if file.metadata()?.len() == TAG.len() as u64 {
            let mut bytes = [0; TAG.len()];
            file.read_exact(&mut bytes)?;
            if bytes == TAG {
                let _ = fs::remove_file(path);
            }
        }
    }
    Ok(())
}

#[test]
fn read_only_stores_share_the_lock_until_the_last_one_closes() -> io::Result<()> {
    let folder = tempfile::tempdir()?;
    let out = folder.path();
    fs::write(out.join("manifest.json"), b"{}")?;
    install(out)?;
    assert_eq!(fs::metadata(out.join(SHARED))?.len(), 0, "an idle folder needs no copy of the old manifest");
    let first = Reader::read_only(out)?;
    let second = Reader::read_only(out)?;
    drop(first);
    assert!(check(out, &[]).is_err());
    drop(second);
    check(out, &[])
}

#[test]
fn a_sweep_during_open_cannot_remove_the_marker_before_it_is_locked() -> io::Result<()> {
    let folder = tempfile::tempdir()?;
    install(folder.path())?;
    let (path, mut file) = new_part(&folder.path().join(NAME))?;
    check(folder.path(), &[])?;
    assert!(path.is_file());
    file.lock()?;
    file.write_all(TAG)?;
    assert!(check(folder.path(), &[]).is_err());
    drop(file);
    check(folder.path(), &[])?;
    assert!(!path.exists());
    Ok(())
}
