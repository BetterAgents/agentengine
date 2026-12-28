//! The hook observes a build. It cannot request one, consume its result or keep the game alive.
use super::{FOLDER, busy, dependencies, enabled, game_folder, inputs, read, sources};
use crate::compile::{self, Output};
use crate::games::Record;
use crate::out::Context;
use crate::problem::Problem;
use crate::{kept, process};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Bound the whole lookup, including slow file reads and the check for a dead game.
pub fn failure(context: &Context) -> Option<Problem> {
    if !enabled() {
        return None;
    }
    let until = context.until.min(Instant::now() + Duration::from_secs(1));
    let (folder, game) = (context.folder.clone(), context.game.clone());
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = send.send(reported(&folder, game.as_deref(), until));
        })
        .ok()?;
    receive.recv_timeout(until.saturating_duration_since(Instant::now())).ok()?
}

pub(super) fn reported(folder: &Path, game: Option<&str>, until: Instant) -> Option<Problem> {
    let root = game_folder(folder)?;
    let dir = root.join(FOLDER);
    let watching = || busy(&dir.join("watch"));
    if !watching() {
        return None;
    }
    let note = read(&dir.join("game"))?;
    let pid = u32::try_from(note["pid"].as_u64()?).ok()?;
    let settings = note["settings"].as_u64()?;
    let version = || Some(sources::Sources::for_build(root, settings).ok()?.version);
    let edit = version()?;
    // The hook usually arrives before the watcher's 200 ms quiet period has passed. Ignore
    // a previous job, even a finished one, while waiting for the job for this edit.
    let (job, mut answer) = loop {
        if Instant::now() >= until || !watching() {
            return None;
        }
        if let Some(job) = read(&dir.join("job"))
            && job["version"] == edit
            && job["pid"] == pid
            && job["settings"] == settings
            && let Some(answer) = read(&dir.join("answer"))
            && answer["id"].is_string()
            && answer["id"] == job["id"]
        {
            break (job, answer);
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    if answer["success"] != false || answer["verified"] != true {
        return None;
    }
    let output = Output {
        success: false,
        messages: std::mem::take(answer["messages"].as_array_mut()?),
        errors: String::new(),
        text: String::new(),
    };
    let found = compile::diagnostics(&output.messages);
    if !found.iter().any(|diagnostic| diagnostic.is_error) {
        return None;
    }
    let problem = compile::failed(&output, &found);
    let entry = agentengine_remote::entries(root).into_iter().find(|entry| entry.pid == pid)?;
    let record = Record::read(root, pid)?;
    if game.is_some_and(|name| name != entry.name && name != pid.to_string())
        || job["args"] != json!(record.build)
        || !process::is_program(pid, &record.exe)
        || job["inputs"] != inputs(root)?
        || edit != version()?
        || note != read(&dir.join("game"))?
        || job != read(&dir.join("job"))?
        || !watching()
        || Instant::now() >= until
    {
        return None;
    }
    Some(problem)
}

/// A new include! or module outside the game might not be in the last successful build's
/// dep-info. Check the failed rustc invocation's own file list against the set we stamped.
pub(super) fn verified(root: &Path, messages: &[Value], began: SystemTime) -> bool {
    let errors = messages.iter().filter(|m| m["reason"] == "compiler-message" && m["message"]["level"] == "error");
    let mut errors = errors.peekable();
    if errors.peek().is_none() {
        return false;
    }
    let Some(files) = dependencies(root).and_then(|dep| sources::paths(root, &dep)) else { return false };
    let Some(known) = files.iter().map(|path| kept::real(path)).collect::<Option<BTreeSet<_>>>() else { return false };
    // Cargo can put the build directory anywhere. Use the artifacts in this same build.
    let builds: BTreeSet<_> = messages
        .iter()
        .filter(|m| m["reason"] == "compiler-artifact")
        .filter_map(|m| Path::new(m["filenames"][0].as_str()?).ancestors().nth(4))
        .filter(|folder| folder.ends_with("build"))
        .collect();
    let mut checked = BTreeSet::new();
    errors.all(|error| {
        let Some(manifest) = error["manifest_path"].as_str().map(Path::new) else { return false };
        let Some(workspace) = manifest.parent().and_then(kept::root) else { return false };
        if syntax(&error["message"], &workspace, &known) {
            return true;
        }
        let Some(source) = error["target"]["src_path"].as_str().and_then(|p| kept::real(Path::new(p))) else {
            return false;
        };
        !checked.insert(source.clone()) || covered(&builds, manifest, &workspace, &source, &known, began) == Some(true)
    })
}

/// A direct parse error in a known file can prevent rustc from writing any dep-info at all.
fn syntax(message: &Value, workspace: &Path, known: &BTreeSet<PathBuf>) -> bool {
    let Some(cause) = message["message"].as_str() else { return false };
    let Some(spans) = message["spans"].as_array() else { return false };
    message["code"].is_null()
        && (cause.starts_with("expected ")
            || cause.contains("unclosed delimiter")
            || cause.contains("closing delimiter"))
        && !spans.is_empty()
        && spans.iter().all(|span| {
            span["expansion"].is_null()
                && span["file_name"]
                    .as_str()
                    .and_then(|path| kept::real(&workspace.join(path)))
                    .is_some_and(|file| known.contains(&file))
        })
}

/// With the pinned Cargo, each unit has build/PACKAGE/HASH/out. Only accept a unique, fresh
/// dep-info for this crate root. An unfamiliar build layout leaves diagnostics to foreground Cargo.
fn covered(
    builds: &BTreeSet<&Path>,
    manifest: &Path,
    workspace: &Path,
    source: &Path,
    known: &BTreeSet<PathBuf>,
    began: SystemTime,
) -> Option<bool> {
    let doc = fs::read_to_string(manifest).ok()?.parse::<toml::Table>().ok()?;
    let name = doc.get("package")?.get("name")?.as_str()?;
    let mut found = false;
    for build in builds {
        let units = fs::read_dir(build.join(name)).into_iter().flatten().flatten();
        for unit in units {
            let out = unit.path().join("out");
            for file in fs::read_dir(out).into_iter().flatten().flatten() {
                let path = file.path();
                if !path.extension().is_some_and(|ext| ext == "d") || file.metadata().ok()?.modified().ok()? <= began {
                    continue;
                }
                let list = fs::read_to_string(path).ok()?;
                let files = sources::rule(workspace, list.lines().next()?)?;
                if kept::real(files.first()?)?.as_path() == source {
                    if found || !files.iter().all(|file| kept::real(file).is_some_and(|file| known.contains(&file))) {
                        return Some(false);
                    }
                    found = true;
                }
            }
        }
    }
    Some(found)
}
