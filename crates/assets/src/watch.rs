//! Cooking and reloading changed files while the game runs.
use crate::assets::Assets;
use crate::cook::{Root, cook_for_edit};
use agentengine_core::{Fault, Reload, Result};
use notify::{EventKind, PathOp, RecursiveMode, Watcher as _};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// News about one asset or table in use, or about the source files.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The asset or the table's file, or empty for what [`cook_for_edit()`] found.
    pub path: String,
    /// Why the new version is not used. The old one stays. If there are none, a
    /// new version is in place or an earlier problem is gone.
    pub faults: Vec<Fault>,
}

/// Watches source folders until it is dropped.
pub struct Watcher {
    _notify: notify::RecommendedWatcher,
    changes: Receiver<Change>,
}

/// Whether something below some folders may be different, for somebody who then looks himself.
pub struct Touched {
    changed: Arc<AtomicBool>,
    /// Nobody tells any more what happens there, so everything may have changed at any time.
    blind: Arc<AtomicBool>,
    /// Empty until it is ready, and for good if it cannot start. That is as if it were blind.
    notify: Arc<OnceLock<notify::RecommendedWatcher>>,
}

impl Touched {
    /// What happens in these folders and those below. The system can take seconds until it is ready to tell, so another
    /// thread waits for that.
    pub fn watch(folders: &[PathBuf]) -> Self {
        let watch = Self { changed: Arc::default(), blind: Arc::default(), notify: Arc::default() };
        let (changed, blind, notify) = (watch.changed.clone(), watch.blind.clone(), watch.notify.clone());
        // All at once: each call starts anew for all folders.
        let folders = folders.iter().map(PathOp::watch_recursive).collect();
        let start = move || {
            let seen = changed.clone();
            let Ok(mut watcher) = notify::recommended_watcher(move |event| note(&event, &seen, &blind)) else { return };
            if watcher.update_paths(folders).is_ok() {
                // Something can have happened between the last look and now.
                changed.store(true, Ordering::Release);
                let _ = notify.set(watcher);
            }
        };
        let _ = std::thread::Builder::new().name("file watcher".into()).spawn(start);
        watch
    }

    /// Whether there was something since the last call. Ask before you look, and what comes meanwhile counts for the next
    /// time.
    pub fn take(&self) -> bool {
        let blind = self.notify.get().is_none() || self.blind.load(Ordering::Acquire);
        self.changed.swap(false, Ordering::AcqRel) || blind
    }
}

fn note(event: &notify::Result<notify::Event>, changed: &AtomicBool, blind: &AtomicBool) {
    match event {
        // Reading a file is an event too on some systems. When too much happens at once, it is only told that.
        Ok(event) if matches!(event.kind, EventKind::Access(_)) && !event.need_rescan() => {}
        Ok(_) => changed.store(true, Ordering::Release),
        Err(_) => blind.store(true, Ordering::Release),
    }
}

/// Editors write a file in several steps. Wait until it is quiet.
const QUIET: Duration = Duration::from_millis(40);

impl Watcher {
    /// After every change, cook `roots` into `out` and refresh `assets`, which
    /// were opened from `out`. The files of `tables` are below `repository`.
    pub fn start(
        assets: Assets,
        roots: Vec<Root>,
        out: PathBuf,
        repository: &Path,
        tables: Vec<&'static dyn Reload>,
    ) -> Result<Self> {
        let problem = |e: notify::Error| Fault::new(format!("cannot watch the source folders: {e}"));
        let (touched, events) = channel();
        let mut notify = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            // Reading a file is an event too on some systems.
            if !event.is_ok_and(|e| matches!(e.kind, EventKind::Access(_))) {
                let _ = touched.send(());
            }
        })
        .map_err(problem)?;
        for root in &roots {
            notify.watch(&root.folder, RecursiveMode::Recursive).map_err(problem)?;
        }
        let tables: Vec<Tuning> = tables.into_iter().map(|table| Tuning::new(table, repository)).collect();
        // Folders and not files, because many editors replace a file.
        let folders: BTreeSet<&Path> = tables.iter().filter_map(|table| table.file.parent()).collect();
        for folder in folders {
            notify.watch(folder, RecursiveMode::NonRecursive).map_err(problem)?;
        }
        let (sender, changes) = channel();
        let mut studio = Studio { assets, roots, out, tables, faults: Vec::new() };
        std::thread::Builder::new()
            .name("asset watcher".into())
            .spawn(move || follow(&events, &sender, || studio.update()))?;
        Ok(Self { _notify: notify, changes })
    }

    /// What happened since the last call. Call it once per frame.
    pub fn poll(&self) -> Vec<Change> {
        self.changes.try_iter().collect()
    }
}

/// Ends when the watcher or the receiver is gone.
fn follow(events: &Receiver<()>, sender: &Sender<Change>, mut update: impl FnMut() -> Vec<Change>) {
    while events.recv().is_ok() {
        loop {
            match events.recv_timeout(QUIET) {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if update().into_iter().any(|change| sender.send(change).is_err()) {
            return;
        }
    }
}

struct Studio {
    assets: Assets,
    roots: Vec<Root>,
    out: PathBuf,
    tables: Vec<Tuning>,
    /// What the last cook found.
    faults: Vec<Fault>,
}

impl Studio {
    /// Bring everything up to date. Each problem is news only once.
    fn update(&mut self) -> Vec<Change> {
        let mut changes: Vec<Change> = self.tables.iter_mut().filter_map(Tuning::update).collect();
        let refreshed =
            cook_for_edit(&self.roots, &self.out).and_then(|report| Ok((report.faults, self.assets.refresh()?)));
        let (faults, reloaded) = refreshed.unwrap_or_else(|fault| (vec![fault], Vec::new()));
        if faults != self.faults {
            self.faults.clone_from(&faults);
            changes.push(Change { path: String::new(), faults });
        }
        changes.extend(reloaded);
        changes
    }
}

/// A table and its file.
struct Tuning {
    table: &'static dyn Reload,
    file: PathBuf,
    /// The text in use, or nothing if it could not be read at the start.
    text: Option<String>,
    faults: Vec<Fault>,
}

impl Tuning {
    fn new(table: &'static dyn Reload, repository: &Path) -> Self {
        let file = repository.join(table.path());
        let text = std::fs::read_to_string(&file).ok();
        Self { table, file, text, faults: Vec::new() }
    }

    fn update(&mut self) -> Option<Change> {
        let read = std::fs::read_to_string(&self.file);
        let read = read.map_err(|e| vec![Fault::from(e).at(self.table.path(), 0).fix("restore the file")]);
        let result = match read {
            Ok(text) if self.text.as_ref() == Some(&text) => {
                if self.faults.is_empty() {
                    return None;
                }
                Ok(())
            }
            Ok(text) => self.table.replace(&text).map(|()| self.text = Some(text)),
            Err(faults) => Err(faults),
        };
        let faults = result.err().unwrap_or_default();
        if !faults.is_empty() && faults == self.faults {
            return None;
        }
        self.faults.clone_from(&faults);
        Some(Change { path: self.table.path().to_owned(), faults })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, Event, Flag, ModifyKind};

    #[test]
    fn what_a_watcher_tells_or_cannot_tell_counts_as_changed() {
        let seen = |event: notify::Result<Event>| {
            let (changed, blind) = (AtomicBool::new(false), AtomicBool::new(false));
            note(&event, &changed, &blind);
            (changed.into_inner(), blind.into_inner())
        };
        let read = Event::new(EventKind::Access(AccessKind::Any));
        assert_eq!(seen(Ok(read.clone())), (false, false));
        assert_eq!(seen(Ok(read.set_flag(Flag::Rescan))), (true, false), "there was too much to tell");
        assert_eq!(seen(Ok(Event::new(EventKind::Modify(ModifyKind::Any)))), (true, false));
        assert_eq!(seen(Err(notify::Error::generic("lost"))), (false, true));
    }

    #[test]
    fn a_folder_is_watched_or_always_changed() {
        let folder = tempfile::tempdir().unwrap();
        let absent = Touched::watch(&[folder.path().to_owned(), folder.path().join("absent")]);
        let there = Touched::watch(&[folder.path().to_owned()]);
        // Long, because a busy system takes its time.
        let until = std::time::Instant::now() + Duration::from_secs(120);
        let wait = |changed: bool, meanwhile: &dyn Fn()| {
            while there.take() != changed {
                assert!(std::time::Instant::now() < until, "changed is not {changed}");
                meanwhile();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait(false, &|| ());
        // Again and again, because a busy system loses some changes for good.
        wait(true, &|| std::fs::write(folder.path().join("new"), "").unwrap());
        assert!(absent.take() && absent.take());
    }
}
