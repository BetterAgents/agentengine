//! A dry run lists the actual writes, including the module declarations and credits.
//! A patch can carry even the binary pictures both ways. Only this option needs Git.
use super::{Done, Problem, Result, games, short, whole, write};
use crate::out::Context;
use std::fs;
use std::path::{Component, Path};
use std::process::Command;

pub(super) fn show(context: &mut Context, root: &Path, done: &Done, patch: Option<&str>) -> Result<()> {
    let mut value = done.value();
    let mut text = vec![format!("preview of {}. No game files changed.", done.kits.join(", "))];
    let mut names = Vec::new();
    for file in done.edits.keys() {
        let name = file.strip_prefix(root).unwrap_or(file);
        if name.components().any(|part| !matches!(part, Component::Normal(_))) {
            return Err(Problem::no(format!("{} is outside the game", file.display()))
                .fix("put the files of the game under its own folder"));
        }
        names.push(name.to_string_lossy().replace('\\', "/"));
    }
    let size: u64 = done.edits.values().map(|data| data.len() as u64).sum();
    value["preview"] = true.into();
    value["writes"] = serde_json::json!(names);
    value["bytes"] = size.into();
    if names.is_empty() {
        text.push("no files to write".into());
    } else {
        let (meta, files): (Vec<_>, Vec<_>) = names.iter().map(String::as_str).partition(|name| !name.contains('/'));
        if !meta.is_empty() {
            text.push(format!("would write {}", meta.join(", ")));
        }
        if !files.is_empty() {
            text.push(format!("would write {}", short(files.into_iter(), size)));
        }
    }
    for (what, files) in [
        ("would update", &done.updated),
        ("would replace local changes in", &done.replaced),
        ("would leave local changes in", &done.kept),
        ("would leave deleted", &done.away),
        ("no longer supplied", &done.gone),
    ] {
        if !files.is_empty() {
            text.push(format!("{what} {}", files.join(", ")));
        }
    }
    text.extend(done.todo.iter().map(|item| format!("would still need {item}")));
    if let Some(label) = patch {
        if label.is_empty()
            || label.len() > 48
            || !label.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(Problem::usage("invalid name for a kit patch")
                .fix("give --patch a name up to 48 letters, digits, underscores or dashes, such as shore-1"));
        }
        if !names.is_empty() {
            let path = format!(".x/kits/{label}.patch");
            let folder = games::folder(root, "kits")?;
            let scratch = folder.join(format!(".prepare-{label}-{}", std::process::id()));
            fs::create_dir(&scratch).map_err(|e| Problem::file(&scratch, &e))?;
            let result = save(root, &scratch, done, &root.join(&path));
            let _ = fs::remove_dir_all(&scratch);
            result?;
            let apply = format!("git apply -p2 {path}");
            let undo = format!("git apply -p2 --reverse {path}");
            text.push(format!("from the game folder apply with `{apply}` and undo with `{undo}`"));
            value["patch"] = path.into();
            value["apply"] = apply.into();
            value["undo"] = undo.into();
        }
    }
    whole(context, text, &value);
    Ok(())
}

fn save(root: &Path, scratch: &Path, done: &Done, destination: &Path) -> Result<()> {
    let before = scratch.join("before");
    let after = scratch.join("after");
    fs::create_dir(&before).map_err(|e| Problem::file(&before, &e))?;
    for (path, data) in &done.edits {
        let name = path.strip_prefix(root).unwrap_or(path);
        write(&after.join(name), data)?;
        match fs::read(path) {
            Ok(previous) => write(&before.join(name), &previous)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Problem::file(path, &e)),
        }
    }
    let failed = |e: std::io::Error| {
        Problem::no(format!("cannot run Git to make a kit patch ({e})"))
            .fix("install Git, or give --preview without --patch to see the changes")
    };
    let patch = scratch.join("change.patch");
    let file = fs::File::create(&patch).map_err(|e| Problem::file(&patch, &e))?;
    let diff = Command::new("git")
        .current_dir(scratch)
        .args([
            "-c",
            "core.autocrlf=false",
            "diff",
            "--no-index",
            "--binary",
            "--full-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            "before",
            "after",
        ])
        .stdout(file)
        .output()
        .map_err(failed)?;
    // One means the two folders differ. Check against the actual game before offering the patch.
    if diff.status.code() != Some(1) {
        return Err(Problem::no(format!("cannot make a patch. {}", String::from_utf8_lossy(&diff.stderr).trim()))
            .fix("check that Git can compare both folders with diff --no-index"));
    }
    let check =
        Command::new("git").current_dir(root).args(["apply", "--check", "-p2"]).arg(&patch).output().map_err(failed)?;
    if !check.status.success() {
        return Err(Problem::no(format!(
            "the patch does not apply. {}",
            String::from_utf8_lossy(&check.stderr).trim()
        ))
        .fix("check the files named by Git and preview the change again"));
    }
    // Publish the complete file without replacing an earlier trial.
    fs::hard_link(&patch, destination).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Problem::no(format!("{} exists", destination.display())).fix("choose a new name after --patch")
        } else {
            Problem::file(destination, &e)
        }
    })
}
