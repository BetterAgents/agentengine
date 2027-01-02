//! A separate patch for each lift, even in a game with edits that haven't been committed.
use super::*;
use std::io::Write;
use std::process::Command;

pub(super) type Changes = BTreeMap<String, (Option<String>, String)>;

pub(super) fn apply(root: &Path, changes: &Changes, name: &str, check: impl FnOnce() -> Result<()>) -> Result<String> {
    if [".x", ".x/tune"].iter().any(|path| root.join(path).is_symlink()) {
        return Err(Problem::no("the patch folder is a link").fix("keep .x/tune in the game folder"));
    }
    for (name, (old, _)) in changes {
        if &read(root, name)? != old {
            return Err(Problem::no(format!("{name} changed during the build")).fix("check the line and lift again"));
        }
    }
    let folder = crate::games::folder(root, "tune")?;
    let scratch = folder.join(format!(".lift-{}", std::process::id()));
    fs::create_dir(&scratch).map_err(|e| Problem::file(&scratch, &e))?;
    let result = save(root, &scratch, changes);
    let _ = fs::remove_dir_all(&scratch);
    let patch = result?;
    let path = format!(".x/tune/{name}-{}.patch", std::process::id());
    let file = root.join(&path);
    fs::File::create_new(&file).and_then(|mut f| f.write_all(&patch)).map_err(|e| Problem::file(&file, &e))?;
    let args = "-c core.autocrlf=false -c core.eol=lf apply --no-index --unidiff-zero -p2";
    let undo = format!("git {args} --reverse {path}");
    let git = |reverse: bool| {
        let mut cmd = Command::new("git");
        cmd.current_dir(root).args(args.split_ascii_whitespace());
        if reverse {
            cmd.arg("--reverse");
        }
        let out = cmd.arg(&file).output().map_err(|e| Problem::file(&file, &e))?;
        if !out.status.success() {
            return Err(Problem::no(format!("cannot apply {path}: {}", String::from_utf8_lossy(&out.stderr).trim()))
                .fix("check the files for other edits"));
        }
        Ok(())
    };
    if let Err(problem) = git(false) {
        let _ = fs::remove_file(file);
        return Err(problem);
    }
    let verify = || {
        for (name, (_, new)) in changes {
            if read(root, name)?.as_ref() != Some(new) {
                return Err(
                    Problem::no(format!("{name} differs from the patch")).fix("check the diff and local Git settings")
                );
            }
        }
        check()
    };
    if let Err(mut problem) = verify() {
        if let Err(error) = git(true) {
            problem.fix = format!("undo failed ({error}). Check your edits before running `{undo}`");
        } else {
            problem.fix = format!("the lift was undone. {}", problem.fix);
            let _ = fs::remove_file(file);
        }
        return Err(problem);
    }
    Ok(undo)
}

fn save(root: &Path, scratch: &Path, changes: &Changes) -> Result<Vec<u8>> {
    // Even with --no-index, git apply from a subdirectory silently skips other paths.
    let prefix = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .map_err(|e| Problem::no(format!("Git: {e}")).fix("install Git to keep a reversible patch"))?;
    let prefix = if prefix.status.success() {
        String::from_utf8_lossy(&prefix.stdout).trim_end_matches(['\r', '\n']).to_owned()
    } else {
        String::new()
    };
    if Path::new(&prefix).components().any(|part| !matches!(part, std::path::Component::Normal(_))) {
        return Err(Problem::no("unexpected Git prefix").fix("lift from the game folder"));
    }
    let mut patch = Vec::new();
    // Keep context for Rust. Other fields in the table may be tuned between any two lifts.
    for (file, (old, new)) in changes {
        let separate = file == TABLE && old.is_some();
        let sides = if separate { ["old", "new"] } else { ["before", "after"] };
        for (side, text) in [(sides[0], old.as_ref()), (sides[1], Some(new))] {
            if let Some(text) = text {
                let path = scratch.join(side).join(&prefix).join(file);
                fs::create_dir_all(path.parent().unwrap_or(scratch))
                    .and_then(|()| fs::write(&path, text))
                    .map_err(|e| Problem::file(&path, &e))?;
            }
        }
    }
    patch.extend(diff(scratch, "-U3", "before", "after")?);
    if scratch.join("old").is_dir() {
        patch.extend(diff(scratch, "-U0", "old", "new")?);
    }
    Ok(patch)
}

fn diff(scratch: &Path, lines: &str, old: &str, new: &str) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(scratch)
        .args([
            "-c",
            "core.autocrlf=false",
            "diff",
            "--no-index",
            lines,
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            old,
            new,
        ])
        .output()
        .map_err(|e| Problem::no(format!("Git: {e}")).fix("install Git to keep a reversible patch"))?;
    if out.status.code() != Some(1) || out.stdout.is_empty() {
        return Err(Problem::no(format!("cannot save the lift: {}", String::from_utf8_lossy(&out.stderr)))
            .fix("check git diff --no-index"));
    }
    Ok(out.stdout)
}
