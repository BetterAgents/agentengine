//! What a page shows of the installed mods, what the player chooses there, and whether the game lives with it.
use super::code::Broken;
use super::table::Known as Table;
use super::{Choice, Code, Consent, Manifest, Selection, bad, package, rights};
use crate::Mods;
use crate::any::GameKind;
use crate::game::Ask;
use agentengine_core::{Fault, Result, Tick};
use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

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
    /// Why it or its code cannot be used, or which of its surfaces are off. Empty if nothing is known to be wrong.
    pub fault: String,
    /// What its code can do if the player allows it, in sentences to read before that. Empty if it has none, or if the
    /// game lets mods run no code.
    pub wants: Vec<String>,
    /// Whether the player has allowed just this code and what it wants.
    pub allowed: bool,
    /// Which code that is, for [`Step::allow_mod_code`](crate::Step::allow_mod_code).
    pub digest: String,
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
    /// For what a right lets a mod do.
    kind: Option<GameKind>,
    table: OnceLock<Table>,
    permissions: Mods,
    choice: Selection,
    listed: Vec<Listed>,
    looked: Option<Instant>,
    /// What is wrong with the code that runs, by the name of its mod.
    broken: BTreeMap<String, Broken>,
    /// The code that was read, for as long as its file and what it asks for stay the same.
    read: BTreeMap<PathBuf, Known>,
    /// Whose surfaces have no room in the game that runs, and the mods of that game.
    full: (BTreeMap<String, Fault>, Vec<String>),
}

#[derive(Clone)]
struct Known {
    stamp: (Option<SystemTime>, u64),
    code: Code,
    digest: String,
}

impl Choosing {
    /// `now` is what this game runs with.
    pub fn new(root: &Path, home: Option<&Path>, kind: GameKind, permissions: Mods, now: Selection) -> Self {
        let home = home.map(Path::to_owned);
        Self {
            root: root.to_owned(),
            home,
            game: kind.name,
            kind: Some(kind),
            permissions,
            choice: now,
            ..Self::default()
        }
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
        if !self.permissions.any() {
            return;
        }
        self.load();
        let home = self.home.as_deref().or(self.shown.as_deref());
        let (mut found, faults) = package::candidates(&self.root, home, None);
        // Without that folder nobody knows whether one lies there.
        let missing = if home.is_some() { "it is not installed" } else { "" };
        let mut listed = Vec::new();
        for Choice { name, .. } in &self.choice.active.clone() {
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

    fn describe(&mut self, one: package::Candidate, on: bool) -> Listed {
        let (manifest, mut fault) = match one.usable.and_then(|()| package::inspect(&one.path, &one.name)) {
            Ok(manifest) => {
                let accepted = manifest.accepts(self.game, self.permissions.version);
                (Some(manifest), accepted.err())
            }
            Err(fault) => (None, Some(super::named(fault, &one.path))),
        };
        // With other mods there may be room at the next start.
        let full = self.full.0.get(&one.name).filter(|_| on && self.full.1 == self.names());
        let full = full.map(|full| Fault::new(full.cause.trim_start_matches("warning: ")).fix(full.fix.as_str()));
        let mut listed = Listed { name: one.name, on, ..Listed::default() };
        let code = manifest.as_ref().and_then(|manifest| manifest.code.as_ref()).filter(|_| self.permissions.code);
        if let Some(code) = code {
            match self.digest(&listed.name, &one.path, code) {
                Ok(digest) => {
                    let consent = self.choice.active.iter().find(|choice| choice.name == listed.name);
                    let consent = consent.and_then(|choice| choice.code.as_ref());
                    listed.allowed = consent.is_some_and(|consent| consent.is_for(&digest, &one.path));
                    let before = match consent {
                        Some(Consent::Exact { rights, .. }) if !listed.allowed => Some(rights),
                        _ => None,
                    };
                    listed.wants = wants(&listed.name, code, before, self.table());
                    listed.digest = digest;
                }
                Err(wrong) => fault = fault.or(Some(super::named(wrong, &one.path))),
            }
        }
        listed.manifest = manifest;
        listed.fault = match (fault, self.broken.get(&listed.name)) {
            (Some(fault), _) => fault.to_string(),
            // The next start has the code that lies there now, and that can be another one.
            (None, Some(Broken { why, digest }))
                if on && listed.allowed && [&listed.digest, ""].contains(&&**digest) =>
            {
                why.clone()
            }
            _ => full.map_or_else(String::new, |full| full.to_string()),
        };
        listed
    }

    fn table(&self) -> &Table {
        self.table.get_or_init(|| self.kind.map(Table::of).unwrap_or_default())
    }

    /// Of the code as it lies there now.
    fn digest(&mut self, name: &str, path: &Path, code: &Code) -> Result<String> {
        let file = if path.is_dir() { path.join(&code.file) } else { path.to_owned() };
        let meta = package::plain(&file)?;
        let stamp = (meta.modified().ok(), meta.len());
        if let Some(known) = self.read.get(&file).filter(|known| known.stamp == stamp && known.code == *code) {
            return Ok(known.digest.clone());
        }
        let digest = rights::digest(name, code, &package::code(path, code)?.0);
        self.read.insert(file, Known { stamp, code: code.clone(), digest: digest.clone() });
        Ok(digest)
    }

    /// What is wrong with the code that runs now.
    pub fn tell(&mut self, broken: &BTreeMap<String, Broken>) {
        if self.broken != *broken {
            (self.broken, self.looked) = (broken.clone(), None);
        }
    }

    /// What lies in the folder of the player counts. A damaged file is replaced by the next choice.
    fn load(&mut self) {
        if let Some(home) = &self.home {
            self.choice = Selection::load(home, self.game).unwrap_or_default();
        }
    }

    /// Keep these for the next start, the first with the lowest priority. What the player has said of one that stays on
    /// goes on to count.
    pub fn choose(&mut self, names: &[String]) -> Result<()> {
        if !self.permissions.any() {
            return Err(bad("this game has not enabled mod files"));
        }
        self.load();
        let mut before = std::mem::take(&mut self.choice.active);
        let choice = |name: &String| {
            let at = before.iter().position(|choice| choice.name == *name);
            let old =
                at.map_or_else(|| Choice { name: name.clone(), ..Choice::default() }, |at| before.swap_remove(at));
            Choice { files: self.permissions.files, ..old }
        };
        let active: Vec<_> = names.iter().map(choice).collect();
        if let Some(one) = active.iter().find(|choice| !choice.files && choice.code.is_none()) {
            self.looked = None;
            return Err(Fault::new(format!("the player has not allowed the code of `{}`", one.name))
                .fix("ask for it with `Step::allow_mod_code`, which switches the mod on too"));
        }
        self.keep(Selection { active })
    }

    /// Whether this only switches mods off or takes a yes back. The order says which of two mods wins, so another one is
    /// more.
    pub fn is_less(&mut self, ask: &Ask) -> bool {
        self.load();
        match ask {
            Ask::Mods(names) => {
                let mut active = self.choice.active.iter();
                names.iter().all(|name| active.any(|choice| choice.name == *name))
            }
            Ask::ModCode { digest, .. } => digest.is_empty(),
            _ => false,
        }
    }

    /// Let this code of a mod run from the next start on, or no code of it if `digest` is empty.
    pub fn allow_code(&mut self, name: &str, digest: &str) -> Result<()> {
        if !self.permissions.code {
            return Err(bad("this game lets mods run no code"));
        }
        self.load();
        let mut next = self.choice.clone();
        let at = next.active.iter().position(|choice| choice.name == name);
        if digest.is_empty() {
            let Some(at) = at else { return Ok(()) };
            next.active[at].code = None;
            next.active.retain(|choice| choice.files || choice.code.is_some());
            return self.keep(next);
        }
        let (mut found, _) = package::candidates(&self.root, self.home.as_deref(), None);
        let one = found.remove(&name.to_ascii_lowercase()).filter(|one| one.name == name);
        let one =
            one.ok_or_else(|| Fault::new(format!("the mod `{name}` is not installed")).fix("install it again"))?;
        one.usable?;
        let manifest = package::inspect(&one.path, name)?;
        let code = manifest.code.ok_or_else(|| bad(format!("the mod `{name}` has no code")))?;
        if self.digest(name, &one.path, &code)? != digest {
            self.looked = None;
            return Err(Fault::new(format!("the code of `{name}` is not the one that was shown"))
                .fix("look at what it wants now, and allow that"));
        }
        let consent = Consent::to(digest, code, &one.path)?;
        let at = at.unwrap_or_else(|| {
            next.active.push(Choice { name: name.into(), files: self.permissions.files, ..Choice::default() });
            next.active.len() - 1
        });
        next.active[at].code = Some(consent);
        self.keep(next)
    }

    fn keep(&mut self, choice: Selection) -> Result<()> {
        // Whatever goes wrong here, the page looks anew at what counts.
        self.looked = None;
        choice.check()?;
        if let Some(home) = &self.home {
            choice.save(home, self.game)?;
        }
        self.choice = choice;
        Ok(())
    }
}

/// So many names are shown of what a mod only reads. Each right that changes something is shown, however many there are:
/// nobody may say yes to one that they have not seen.
const READS: usize = 8;

/// In place of the paths into what a mod itself makes. Nobody but its author knows its names.
const OWN: &str = "its own things";

/// What the code of the mod `who` can do, for whoever has to decide about it. `before` is what they have allowed already.
fn wants(who: &str, code: &Code, before: Option<&Code>, table: &Table) -> Vec<String> {
    let mut all = vec!["It cannot reach your files, the network or other programs.".to_owned()];
    if before.is_some() {
        all.insert(0, "It has changed since you allowed it.".to_owned());
    }
    let mut say = |most: usize, words: &str, now: Vec<&str>, then: Option<Vec<&str>>| {
        if now.is_empty() {
            return;
        }
        let is_new = |name: &&str| then.as_ref().is_some_and(|then| !then.contains(name));
        let one = |name: &&str| {
            let name_of = if *name == OWN { OWN.to_owned() } else { format!("`{name}`") };
            name_of + if is_new(name) { " (new)" } else { "" }
        };
        // What is new comes first, so that it is among those that are shown.
        let (new, old): (Vec<_>, Vec<_>) = now.iter().partition(|name| is_new(name));
        let mut shown: Vec<_> = new.iter().chain(&old).take(most).map(one).collect();
        if now.len() > most {
            let new = new.len().saturating_sub(most);
            let new = if new > 0 { format!(", {new} of them new") } else { String::new() };
            shown.push(format!("and {} more{new}", now.len() - most));
        }
        all.push(format!("{words} {}.", shown.join(", ")));
    };
    const ALL: usize = usize::MAX;
    fn list(all: &[String]) -> Vec<&str> {
        all.iter().map(String::as_str).collect()
    }
    fn does<'a>(code: &'a Code, verb: &str) -> Vec<&'a str> {
        code.does.iter().filter_map(|right| right.strip_prefix(verb)).collect()
    }
    // Each right for a path with what it does beyond that, and the path or whose things these are.
    let writes = |code: &'_ Code| -> Vec<(Option<&'static str>, String)> {
        let mut all = Vec::new();
        for right in does(code, "write:") {
            let is_own = table.is_own(right, who);
            let one = (table.says(right, is_own), if is_own { OWN.to_owned() } else { right.to_owned() });
            if !all.contains(&one) {
                all.push(one);
            }
        }
        all
    };
    let (now, then) = (writes(code), before.map(writes));
    fn of<'a>(all: &'a [(Option<&'static str>, String)], says: Option<&'static str>) -> Vec<&'a str> {
        all.iter().filter(|(own, _)| *own == says).map(|(_, path)| path.as_str()).collect()
    }
    let removes = |code: &Code| -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for right in does(code, "remove:") {
            let one = if super::code::is_made_by(who, right) { OWN } else { right };
            if !all.iter().any(|known| known == one) {
                all.push(one.to_owned());
            }
        }
        all
    };
    // What does the most comes first.
    say(ALL, "It gives the commands", list(&code.sends), before.map(|code| list(&code.sends)));
    // A path does not say what comes of it, so a sentence does.
    let mut said = Vec::new();
    for says in now.iter().filter_map(|(says, _)| *says) {
        if !said.contains(&says) {
            said.push(says);
            say(ALL, &format!("{says}:"), of(&now, Some(says)), then.as_ref().map(|then| of(then, Some(says))));
        }
    }
    say(ALL, "It changes", of(&now, None), then.as_ref().map(|then| of(then, None)));
    say(ALL, "It adds", does(code, "spawn:"), before.map(|code| does(code, "spawn:")));
    let (now, then) = (removes(code), before.map(removes));
    say(ALL, "It removes", list(&now), then.as_ref().map(|then| list(then)));
    say(ALL, "It decides about", list(&code.answers), before.map(|code| list(&code.answers)));
    // How many bodies are left for it says nothing about the game.
    let reads = |code: &'_ Code| code.reads.iter().filter(|path| *path != rights::BODIES).cloned().collect::<Vec<_>>();
    let (now, then) = (reads(code), before.map(reads));
    say(READS, "It reads", list(&now), then.as_ref().map(|then| list(then)));
    for (word, text) in [("play", "It plays sounds"), ("tell", "It writes into the log")] {
        let has = |code: &Code| code.does.iter().any(|right| right == word);
        if has(code) {
            let is_new = before.is_some_and(|before| !has(before));
            all.push(format!("{text}{}.", if is_new { " (new)" } else { "" }));
        }
    }
    all
}

/// A file beside the choices, for as long as nobody knows whether the game lives with them. A game that hangs, stops or
/// is ended by the system in its first second leaves it. The game holds a lock on it, which ends with the program
/// however that ends. So the next start knows which games still run, and these have not failed.
pub(crate) struct Trial {
    file: PathBuf,
    held: Option<File>,
    ticks: u64,
    /// The seconds of pictures for which the game made no step, as in a lobby.
    still: f64,
    /// It is about code too, so only the ticks in which that runs tell something. In a room it runs at the host alone.
    of_code: bool,
}

/// So many games of one player can be in their first second at once. One more leaves no mark.
const AT_ONCE: usize = 16;

/// After so many seconds the player has seen the page on which the mods are switched off.
const STILL: f64 = 10.;

impl Trial {
    /// A player without a place for it plays all the same.
    pub fn begin(home: &Path, game: &str) -> Self {
        let new = |file, held| Self { file, held, ticks: 0, still: 0., of_code: false };
        let text = b"the game has started with mods and has not yet run for a second\n";
        for file in Self::files(home, game) {
            let Ok(mut held) = File::options().write(true).create(true).truncate(false).open(&file) else { continue };
            // Where a file cannot be locked, each start with the mark counts as failed.
            if !matches!(held.try_lock(), Err(TryLockError::WouldBlock)) {
                let _ = held.set_len(0).and_then(|()| held.write_all(text));
                return new(file, Some(held));
            }
        }
        new(PathBuf::new(), None)
    }
    fn files(home: &Path, game: &str) -> impl Iterator<Item = PathBuf> {
        let choices = Selection::path(home, game);
        (0..AT_ONCE).map(move |at| match at {
            0 => choices.with_extension("trial"),
            _ => choices.with_extension(format!("{at}.trial")),
        })
    }

    /// Why the mods stay off this time. The next start tries them again.
    pub fn failed(home: &Path, game: &str, choices: &Selection) -> Option<Fault> {
        let mut failed = false;
        for file in Self::files(home, game) {
            let Ok(mark) = File::options().read(true).write(true).open(&file) else { continue };
            let runs = matches!(mark.try_lock(), Err(TryLockError::WouldBlock));
            // An empty one is just being made or removed.
            if !runs && mark.metadata().is_ok_and(|mark| mark.len() > 0) {
                failed |= std::fs::remove_file(&file).is_ok();
            }
        }
        if !failed {
            return None;
        }
        let names: Vec<_> = choices.active.iter().map(|choice| choice.name.as_str()).collect();
        let cause = format!("the last start with the mods `{}` did not last a second", names.join("`, `"));
        Some(Fault::new(cause).fix("switch off the one that came last, or start again to try all of them once more"))
    }

    /// The game runs the code of its mods too.
    pub fn with_code(mut self, of_code: bool) -> Self {
        self.of_code = of_code;
        self
    }
    /// Whether it can go on in a game that runs code of mods, or runs none.
    pub fn fits(&self, code: bool) -> bool {
        code || !self.of_code
    }

    /// Whether the game has shown now that it runs. `code` says whether that of its mods has run in this tick.
    pub fn pass(&mut self, code: bool) -> bool {
        self.ticks += u64::from(self.fits(code));
        self.ticks >= u64::from(Tick::RATE)
    }
    /// The same for a picture without a step.
    pub fn wait(&mut self, seconds: f64) -> bool {
        // Code that has not run yet can still stop the game in its first tick.
        self.still += if self.of_code && self.ticks == 0 { 0. } else { seconds };
        self.still >= STILL
    }
    /// The game has stopped, and the next start has to know it.
    pub fn leave(mut self) {
        self.held = None;
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if let Some(held) = self.held.take()
            && !std::thread::panicking()
        {
            // Empty first, for a start that has it open already and gets the lock right after this.
            let _ = held.set_len(0);
            let _ = std::fs::remove_file(&self.file);
        }
    }
}
