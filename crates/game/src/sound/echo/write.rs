//! Publish a bake in the game's own echo folder. Only a regular previous bake can be replaced.
use agentengine_core::{Fault, Result, fault::retry_io};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub(super) fn check_name(name: &str) -> Result {
    let upper = name.to_ascii_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"]
            .into_iter()
            .any(|prefix| upper.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit()));
    if name.len() > 96
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || device
    {
        return Err(Fault::new(format!("invalid room response name `{name}`")).fix(
            "use a short file stem like stone-room, starting with a letter or digit and containing only ASCII letters, digits, - or _",
        ));
    }
    Ok(())
}

fn io(path: &Path, error: std::io::Error) -> Fault {
    Fault::from(error).at(path.display().to_string(), 0).fix("check the echo folder, free space and write access")
}

fn directory(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    if let Err(error) = fs::create_dir(&path)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(io(&path, error));
    }
    let metadata = fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
    if !metadata.is_dir() || fs::canonicalize(&path).map_err(|e| io(&path, e))? != path {
        return Err(Fault::new("the bake folder is a link or is not a directory")
            .at(path.display().to_string(), 0)
            .fix("use ordinary directories for assets and echo"));
    }
    Ok(path)
}

pub(super) fn publish(folder: &Path, name: &str, bytes: &[u8]) -> Result<String> {
    check_name(name)?;
    let root = fs::canonicalize(folder).map_err(|e| io(folder, e))?;
    let echo = directory(&directory(&root, "assets")?, "echo")?;
    let path = echo.join(format!("{name}.echo"));
    for candidate in [echo.join(format!("{name}.wav")), path.clone()] {
        match fs::symlink_metadata(&candidate) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io(&candidate, error)),
            Ok(meta) if candidate == path && meta.is_file() => {}
            Ok(_) => {
                return Err(Fault::new(format!("cannot bake `{name}` over a recording, link or directory"))
                    .at(candidate.display().to_string(), 0)
                    .fix("choose a different name with --bake"));
            }
        }
    }

    let part = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let mut file = fs::File::create_new(&part).map_err(|e| io(&part, e))?;
    let wrote = file.write_all(bytes);
    drop(file);
    wrote
        .and_then(|()| retry_io(|| fs::rename(&part, &path)))
        .inspect_err(|_| drop(fs::remove_file(&part)))
        .map_err(|e| io(&path, e))?;
    Ok(format!("assets/echo/{name}.echo"))
}
