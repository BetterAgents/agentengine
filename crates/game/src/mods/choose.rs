//! What a page shows of the installed mods, what the player chooses there, and whether the game lives with it.
use super::{Choice, Manifest, Selection, bad, package};
use crate::Mods;
use agentengine_core::{Fault, Result, Tick};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often a page looks whether somebody has installed one.
const OFTEN: Duration = Duration::from_secs(1);

/// A mod for a page on which the player chooses: [`ui.mods()`](crate::Pages::mods).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    /// For [`Step::choose_mods`](crate::Step::choose_mods).
    pub name: String,
    /// Whether the next start has it.
    pub on: bool,
    /// What it says of itself. `None` if that cannot be read.
    pub manifest: Option<Manifest>,
    /// Why it cannot be used, or which of its surfaces are off. Empty if nothing is known to be wrong.
    pub fault: String,
}

/// The mods and the choice of one player.
#[derive(Clone, Default)]
pub(crate) struct Choosing {
    root: PathBuf,
    /// The folder of the player. Without one the choice is forgotten at the end, like all that a new player does.
    home: Option<PathBuf>,
    /// The same in an open room, only to look there.
    pub shown: Option<PathBuf>,
    game: &'static str,
    permissions: Mods,
    choice: Selection,
    listed: Vec<Listed>,
    looked: Option<Instant>,
    /// Whose surfaces have no room in the game that runs, and the mods of that game.
    full: (BTreeMap<String, Fault>, Vec<String>),
}

impl Choosing {
    /// `now` is what this game runs with.
    pub fn new(root: &Path, home: Option<&Path>, game: &'static str, permissions: Mods, now: Selection) -> Self {
        let home = home.map(Path::to_owned);
        Self { root: root.to_owned(), home, game, permissions, choice: now, ..Self::default() }
    }

    /// The same with [`Layers::full`](super::Layers) of this game.
    pub fn with_full(mut self, full: BTreeMap<String, Fault>) -> Self {
        self.full = (full, self.names());
        self
    }

    fn names(&self) -> Vec<String> {
        self.choice.active.iter().map(|choice| choice.name.clone()).collect()
    }

    /// For a copy of the game that looks into the future: it shows the same page, and writes nothing.
    pub fn branch(&self) -> Self {
        Self { home: None, looked: self.looked.map(|_| Instant::now() + Duration::from_secs(3600)), ..self.clone() }
    }

    /// Those that are on in their order, then the others by their names.
    pub fn list(&mut self) -> Vec<Listed> {
        if self.looked.is_none_or(|looked| looked.elapsed() > OFTEN && looked <= Instant::now()) {
            self.looked = Some(Instant::now());
            self.look();
        }
        self.listed.clone()
    }

    fn look(&mut self) {
        self.listed.clear();
        if !self.permissions.files {
            return;
        }
        self.read();
        let home = self.home.as_deref().or(self.shown.as_deref());
        let (mut found, faults) = package::candidates(&self.root, home, None);
        // Without that folder nobody knows whether one lies there.
        let missing = if home.is_some() { "it is not installed" } else { "" };
        let mut listed = Vec::new();
        for Choice { name, .. } in &self.choice.active {
            let key = name.to_ascii_lowercase();
            listed.push(match found.get(&key).is_some_and(|one| one.name == *name).then(|| found.remove(&key)) {
                Some(Some(one)) => self.describe(one, true),
                _ => Listed { name: name.clone(), on: true, fault: missing.into(), ..Listed::default() },
            });
        }
        listed.extend(found.into_values().map(|one| self.describe(one, false)));
        // One of the two places cannot be read.
        let broken = |fault: Fault| Listed { name: fault.file.clone(), fault: fault.to_string(), ..Listed::default() };
        listed.extend(faults.into_iter().map(broken));
        self.listed = listed;
    }

    /// Where the choice lies, if there is a player.
    pub fn file(&self) -> Option<PathBuf> {
        self.home.as_deref().map(|home| Selection::path(home, self.game))
    }

    fn describe(&self, one: package::Candidate, on: bool) -> Listed {
        let (manifest, fault) = match one.usable.and_then(|()| package::inspect(&one.path, &one.name)) {
            Ok(manifest) => {
                let accepted = manifest.accepts(self.game, self.permissions.version);
                (Some(manifest), accepted.err())
            }
            Err(fault) => (None, Some(super::named(fault, &one.path))),
        };
        // With other mods there may be room at the next start.
        let full = self.full.0.get(&one.name).filter(|_| on && self.full.1 == self.names());
        let full = full.map(|full| Fault::new(full.cause.trim_start_matches("warning: ")).fix(full.fix.as_str()));
        let fault = fault.or(full).map_or_else(String::new, |fault| fault.to_string());
        Listed { name: one.name, on, manifest, fault }
    }

    /// What lies in the folder of the player counts. A damaged file is replaced by the next choice.
    fn read(&mut self) {
        if let Some(home) = &self.home {
            self.choice = Selection::load(home, self.game).unwrap_or_default();
        }
    }

    /// Keep these for the next start, the first with the lowest priority.
    pub fn choose(&mut self, names: &[String]) -> Result<()> {
        if !self.permissions.files {
            return Err(bad("this game has not enabled mod files"));
        }
        let choice = Selection { active: names.iter().map(Choice::files).collect() };
        choice.check()?;
        if let Some(home) = &self.home {
            choice.save(home, self.game)?;
        }
        (self.choice, self.looked) = (choice, None);
        Ok(())
    }
}

/// A file beside the choices, for as long as nobody knows whether the game lives with them. A game that hangs, stops or
/// is ended by the system in its first second leaves it.
pub(crate) struct Trial {
    file: PathBuf,
    ticks: u64,
    /// The seconds of pictures for which the game made no step, as in a lobby.
    still: f64,
}

/// After so many seconds the player has seen the page on which the mods are switched off.
const STILL: f64 = 10.;

impl Trial {
    /// A player without a place for it plays all the same.
    pub fn begin(home: &Path, game: &str) -> Self {
        let file = Self::file(home, game);
        let _ = std::fs::write(&file, "the game has started with mods and has not yet run for a second\n");
        Self { file, ticks: 0, still: 0. }
    }
    fn file(home: &Path, game: &str) -> PathBuf {
        Selection::path(home, game).with_extension("trial")
    }

    /// Why the mods stay off this time. The next start tries them again.
    pub fn failed(home: &Path, game: &str, choices: &Selection) -> Option<Fault> {
        std::fs::remove_file(Self::file(home, game)).ok()?;
        let names: Vec<_> = choices.active.iter().map(|choice| choice.name.as_str()).collect();
        let cause = format!("the last start with the mods `{}` did not last a second", names.join("`, `"));
        Some(Fault::new(cause).fix("switch off the one that came last, or start again to try all of them once more"))
    }

    /// Whether the game has shown now that it runs.
    pub fn pass(&mut self) -> bool {
        self.ticks += 1;
        self.ticks >= u64::from(Tick::RATE)
    }
    /// The same for a picture without a step.
    pub fn wait(&mut self, seconds: f64) -> bool {
        self.still += seconds;
        self.still >= STILL
    }
    /// The game has stopped, and the next start has to know it.
    pub fn leave(mut self) {
        self.file = PathBuf::new();
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}
