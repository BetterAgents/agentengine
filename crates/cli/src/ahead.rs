//! What the first `check` and `test` of a new game need is built before somebody asks for it.
//!
//! `new` leaves a note. When the first `run` is over and somebody looks at the picture, cargo begins at a low priority,
//! in a turn that only gets the processors that nobody else wants. Every build of this program ends it first, so nobody
//! ever waits for it, and what it has finished by then is there.
use crate::kept;
use crate::process::{behind, end_behind};
use crate::shared;
use std::fs;
use std::path::{Path, PathBuf};

const WORDS: [&str; 5] = ["turn", "--spare", "--", "cargo", "build"];

/// Empty while nothing is built ahead yet, and then the number of the process.
fn note(folder: &Path) -> Option<PathBuf> {
    kept::root(folder).map(|root| root.join(".x").join("tool").join("ahead"))
}

/// Remember that this game is new.
pub fn plan(folder: &Path) {
    // It is only about time.
    let _ = note(folder).and_then(|note| Some(fs::create_dir_all(note.parent()?).and_then(|()| fs::write(&note, ""))));
}

/// Begin after the first `run` of a new game. The process that does the work of the `run` calls this and ends then, also
/// when somebody else has waited for its answer. So nobody has to take the end of this one.
pub fn begin(folder: &Path) {
    let Some(note) = note(folder) else { return };
    if fs::read(&note).ok().is_none_or(|text| !text.is_empty()) {
        return;
    }
    // The `run` before it has built the program.
    let words = [&WORDS[..], shared::others(folder, &[])].concat();
    let child = std::env::current_exe().ok().and_then(|own| behind(&own, &words, folder));
    let _ = match child {
        Some(child) => fs::write(&note, child.id().to_string()),
        None => fs::remove_file(&note),
    };
}

/// Before a foreground command. Keep the guard until it is done, so a save cannot start a competing build.
pub fn end(folder: &Path) -> Option<crate::eager::Foreground> {
    let front = crate::eager::foreground(folder);
    end_first(folder);
    front
}

/// Before the next build, even one on save.
pub fn end_first(folder: &Path) {
    let Some(note) = note(folder) else { return };
    let Some(pid) = fs::read_to_string(&note).ok().and_then(|text| text.trim().parse().ok()) else { return };
    end_behind(pid, &["agentengine", WORDS[1]]);
    let _ = fs::remove_file(&note);
}
