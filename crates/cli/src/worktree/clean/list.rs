//! All worktrees with what they hold, and the command that cleans each finished one.
use super::super::each;
use super::{GIT, Result, Worktree, all, busy, changed, games, idle, merged, plain, ready, scratch, size, top};
use crate::compile::many;
use crate::out::Context;
use crate::show;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// The bytes below a folder, without following links. What cannot be read counts nothing.
pub(super) fn bytes(folder: &Path) -> u64 {
    let mut open = vec![folder.to_owned()];
    let mut sum = 0;
    while let Some(path) = open.pop() {
        for item in fs::read_dir(&path).into_iter().flatten().flatten() {
            match item.file_type() {
                Ok(kind) if kind.is_dir() => open.push(item.path()),
                Ok(_) => sum += item.metadata().map_or(0, |data| data.len()),
                Err(_) => {}
            }
        }
    }
    sum
}

/// How to call a worktree from here, for the shell.
pub fn called(here: &Path, trees: &[Worktree], one: &Worktree) -> String {
    if here == one.place {
        return ".".into();
    }
    plain(here, trees, one).unwrap_or_else(|| {
        let path = one.place.to_string_lossy();
        let is_plain = path.chars().all(|c| c.is_alphanumeric() || "/\\:-_.".contains(c));
        if is_plain { path.into_owned() } else { format!("'{}'", path.replace('\'', r"'\''")) }
    })
}

pub fn list(context: &mut Context) -> Result<()> {
    let here = top(&context.folder)?;
    let trees = all(&here)?;
    let main = &trees[0].place;
    let busy = busy(&context.folder)?;
    let look = |one: &Worktree| {
        let target = one.place.join("target");
        let scratch = bytes(&scratch::folder(&target));
        // What games have made beside it goes away with it.
        let games: u64 = games::of(&one.place).map_or(0, |found| found.again.iter().map(|one| bytes(one)).sum());
        let build = bytes(&target).saturating_sub(scratch) + games;
        let is_main = one.place == *main;
        let mut value = json!({
            "folder": one.place, "branch": one.branch, "build": build, "scratch": scratch,
            "merged": null, "uncommitted": null, "used": idle(one, &busy).is_err(), "clean": null, "why": null,
        });
        if !one.place.is_dir() {
            value["why"] = "its folder is gone, or on a drive that is not there".into();
            return value;
        }
        let is_branch = !is_main && one.branch.is_some();
        value["merged"] = is_branch.then(|| merged(&one.place, &one.commit, GIT).ok()).flatten().into();
        value["uncommitted"] = changed(&one.place, GIT).ok().into();
        if is_main {
            value["why"] = "the main checkout, which stays".into();
        } else if games == 0 && !target.exists() {
            value["why"] = "nothing is built".into();
        } else {
            match ready(&here, main, one, &busy) {
                Ok(_) => {
                    let command = format!("agentengine worktree --clean {}", called(&here, &trees, one));
                    value["clean"] = command.into();
                }
                // The folder has a column of its own.
                Err(problem) => {
                    let own = format!("{}{}", one.place.display(), std::path::MAIN_SEPARATOR);
                    value["why"] = problem.cause.replace(&own, "").into();
                }
            }
        }
        value
    };
    let mut rows = each(&trees, look);
    let held = |row: &Value| row["build"].as_u64().unwrap_or(0) + row["scratch"].as_u64().unwrap_or(0);
    rows.sort_by_key(|row| (row["clean"].is_null(), std::cmp::Reverse(held(row))));
    let ready: Vec<_> = rows.iter().filter(|row| !row["clean"].is_null()).collect();
    let mut text = vec![format!(
        "{}. {} can be cleaned, with {}",
        many(rows.len(), "worktree"),
        many(ready.len(), "build"),
        size(ready.iter().map(|row| held(row)).sum()),
    )];
    let line = |row: &Value| {
        let part = |key: &str| row[key].as_u64().filter(|bytes| *bytes > 0).map_or("-".into(), size);
        let state = match (row["merged"].as_bool(), row["branch"].is_null()) {
            (Some(true), _) => "yes",
            (Some(false), _) => "no",
            (None, true) => "detached",
            (None, false) => "-",
        };
        // A reason can hold a whole command of somebody else.
        let mut next: String = row["clean"].as_str().or(row["why"].as_str()).unwrap_or_default().to_owned();
        if row["clean"].is_null() && next.chars().count() > 120 {
            next = next.chars().take(119).chain(['…']).collect();
        }
        let is = |key: &str| row[key].as_bool().map_or("?", |is| if is { "yes" } else { "-" }).to_owned();
        let folder = row["folder"].as_str().unwrap_or_default().to_owned();
        vec![folder, state.into(), is("uncommitted"), is("used"), part("build"), part("scratch"), next]
    };
    let lines: Vec<Vec<String>> = rows.iter().map(line).collect();
    text.extend(show::table(
        &["folder", "in-main", "uncommitted", "in-use", "build", "scratch", "command or why not"],
        &lines,
    ));
    let advice = "`git fetch origin main` first shows what was merged since. `--remove NAME` takes a whole worktree";
    context.answer(text, &json!({"worktrees": rows}), advice);
    Ok(())
}

/// How many others are finished and what they hold, for `doctor`. `None` when there is nothing to clean.
pub fn told(folder: &Path) -> Option<String> {
    let here = top(folder).ok()?;
    let trees = all(&here).ok().filter(|trees| trees.len() > 1)?;
    let busy = busy(folder).ok()?;
    // The one that asks may just have begun.
    let look = |one: &Worktree| {
        let ready = || ready(&here, &trees[0].place, one, &busy).ok();
        (!here.starts_with(&one.place)).then(ready).flatten().map(|build| build.bytes)
    };
    let held = each(&trees[1..], look);
    let held: Vec<u64> = held.into_iter().flatten().filter(|bytes| *bytes > 0).collect();
    let (count, bytes) = (held.len(), size(held.iter().sum()));
    (count > 0)
        .then(|| format!("{} with {bytes} can be cleaned. `agentengine worktree` lists them", many(count, "build")))
}
