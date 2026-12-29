//! Prepare all the files before publishing any. Refuse existing names, including
//! hard links and dangling symlinks. Publish the model last.
use agentengine_core::{Fault, Result};
use image::{ImageFormat, RgbImage};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub enum Data<'a> {
    Bytes(&'a [u8]),
    Image(&'a RgbImage),
}

fn fault(path: &Path, cause: impl ToString) -> Fault {
    Fault::new(cause.to_string())
        .at(path.display().to_string(), 0)
        .fix("choose a new name in a writable folder with --out")
}

pub fn publish(files: &[(PathBuf, Data)]) -> Result<()> {
    for (path, _) in files {
        match fs::symlink_metadata(path) {
            Ok(_) => return Err(fault(path, "the output already exists")),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(fault(path, e)),
        }
    }
    let mut ready = Vec::new();
    for (path, data) in files {
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        fs::create_dir_all(folder).map_err(|e| fault(folder, e))?;
        let mut temp = NamedTempFile::new_in(folder).map_err(|e| fault(path, e))?;
        match data {
            Data::Bytes(bytes) => temp.write_all(bytes).map_err(|e| fault(path, e))?,
            Data::Image(image) => image.write_to(&mut temp, ImageFormat::Png).map_err(|e| fault(path, e))?,
        }
        ready.push((path, temp));
    }
    for (path, temp) in ready {
        // Check again atomically in case another run has since claimed this name.
        temp.persist_noclobber(path).map_err(|e| fault(path, e.error))?;
    }
    Ok(())
}
