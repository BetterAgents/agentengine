//! Bring a game to the moment of a note. Nobody gets there without hearing what is different.
use super::carry::{Carried, carry};
use super::keep::{FOLDER, Fresh, NOTE};
use crate::any::AnyGame as _;
use crate::game::{Game, Settings};
use crate::host::Host;
use crate::session::Session;
use crate::tape::Tape;
use agentengine_core::{Fault, Result, Tick, jobs};
use agentengine_reflect::serde_json::{self, from_slice};
use agentengine_reflect::{Value, json};
use agentengine_sim::Replay;
use std::fs;
use std::path::{Path, PathBuf};

const CANNOT: &str = "it cannot play the last seconds: ";

/// What a new game in this scene begins with, as the files and the code are now. That can take as long as the start of a
/// game, so somebody else computes it.
pub fn beginning<G: Game>(session: &Session<G>, seed: u64, scene: Option<String>) -> Fresh {
    let (common, game, tables) = (session.base().common(), session.state.game.clone(), crate::tuning::apart());
    Box::new(move || {
        crate::tuning::go_on_with(tables);
        let base = crate::base::Base::with(common);
        #[cfg(feature = "mods")]
        let _tables = base.tables();
        let mut fresh = Session::around(game, base, Settings::of::<G>())?;
        (fresh.files, fresh.seed) = (crate::files::Files::none(), seed);
        fresh.restart(scene.as_deref())?;
        Ok(fresh.save())
    })
}

fn value(bytes: &[u8]) -> Result<Value> {
    from_slice(bytes).map_err(|e| Fault::new(format!("this is no saved state: {e}")))
}

/// One of the states of a note, with what was repaired since.
pub fn repaired<G: Game>(session: &Session<G>, folder: &Path, file: &str) -> Result<(Vec<u8>, Carried)> {
    let bytes = fs::read(folder.join(file)).map_err(|e| {
        let fix = format!("`{NOTE}` and the picture beside it still tell what was wrong");
        Fault::new(format!("the note has no {file}: {e}")).fix(fix)
    })?;
    let Ok(then) = fs::read(folder.join("fresh.state")) else { return Ok((bytes, Carried::default())) };
    let (mut state, then) = (value(&bytes)?, value(&then)?);
    let facts = fs::read(folder.join(NOTE)).ok().and_then(|facts| value(&facts).ok()).unwrap_or_default();
    let scene = facts["scene"].as_str().map(str::to_owned);
    let begin = beginning(session, then["seed"].as_u64().unwrap_or(session.seed), scene);
    let work = move || crate::crash::guard(begin).flatten();
    let fresh = std::thread::Builder::new().stack_size(jobs::STACK).spawn(work)?.join();
    let now = match fresh.unwrap_or_else(|_| Err(Fault::new("it has ended"))) {
        Ok(now) => value(&now)?,
        Err(fault) => {
            let left = vec![format!("nobody knows what was repaired, because no new game begins: {}", fault.cause)];
            return Ok((bytes, Carried { left, ..Carried::default() }));
        }
    };
    let carried = carry(&then["state"], &now["state"], &mut state["state"]);
    if carried.taken.is_empty() {
        return Ok((bytes, carried));
    }
    // All that the files have now is in it, or is told.
    state["scenes"] = now["scenes"].clone();
    Ok((serde_json::to_vec(&state).map_err(|e| Fault::new(e.to_string()))?, carried))
}

impl<G: Game> Host<G> {
    pub(super) fn folder_of(&self, number: u64) -> PathBuf {
        self.session.root.join(FOLDER).join(number.to_string())
    }

    /// `played` says whether this build has played the last seconds and come to the same state. If not, the state of the
    /// note is loaded with what was repaired since, which is in `taken` and, if it did not fit, in `left`. Then `astray`
    /// is the first tick after which this build goes another way, if it could play them, and `said` has what else is
    /// different. With `again` it begins some seconds before, and gets the same commands.
    pub(super) fn go_to_note(&mut self, number: u64, again: bool) -> Result<Value> {
        let folder = self.folder_of(number);
        // The player goes on with theirs.
        self.session.leave_no_trace();
        let (now, carried) = repaired(&self.session, &folder, if again { "before.state" } else { "now.state" })?;
        let mut said = Vec::new();
        let (played, astray) = if again || !carried.taken.is_empty() {
            (false, None)
        } else {
            match self.play_note(&folder, &now, &mut said) {
                Ok(astray) => (astray.is_none(), astray),
                Err(fault) => {
                    said.push(format!("{CANNOT}{}", fault.cause));
                    (false, None)
                }
            }
        };
        if !played {
            let told = self.session.log(Tick(0)).len();
            self.session.load(&now)?;
            self.forget_ticks();
            // That the files are others is said once, by the state.
            said.retain(|one| one.starts_with(CANNOT));
            // What this build does not know any more is left out, and its files can be others.
            self.told_since(told, &mut said);
        }
        if again {
            self.play_again(&recording(&folder)?, &mut said)?;
        }
        // The player has gone on since, whatever this build asks for in between.
        self.session.quit = false;
        let astray = astray.map(|tick| tick.0);
        let tick = self.session.tick.0;
        let Carried { taken, left } = carried;
        Ok(json!({"played": played, "astray": astray, "said": said, "tick": tick, "taken": taken, "left": left}))
    }

    /// What was before is no way to here.
    fn forget_ticks(&mut self) {
        if self.history.get::<Tape<G>>().is_some() {
            self.remember();
        }
    }
    fn told_since(&self, count: usize, said: &mut Vec<String>) {
        let more = self.session.log(Tick(0)).into_iter().skip(count);
        said.extend(more.filter_map(|(_, event)| event["text"].as_str().map(str::to_owned)));
    }

    /// Returns the tick after which it came to other states, or `None` if it has come to the one of the note.
    fn play_note(&mut self, folder: &Path, now: &[u8], said: &mut Vec<String>) -> Result<Option<Tick>> {
        let replay = recording(folder)?;
        let (until, mut same) = (replay.until, replay.from);
        self.forget_ticks();
        let told = self.session.log(Tick(0)).len();
        self.session.play(replay.clone())?;
        self.told_since(told, said);
        while self.session.tick < until {
            self.step();
            if let Some(fault) = &self.session.broken {
                return Err(fault.clone());
            }
            if self.session.is_astray() {
                self.session.set_free();
                return Ok(Some(same));
            }
            same = self.session.tick;
        }
        self.session.set_free();
        let (wanted, here) = (value(now)?, value(&self.session.save())?);
        if ["state", "tick", "kept"].iter().any(|part| here[part] != wanted[part]) {
            return Ok(Some(same));
        }
        if let Some(mut tape) = self.history.take::<Tape<G>>() {
            tape.take_from_recording(|tick| commands_of(&self.session, &replay, tick));
            self.history.put(tape);
        }
        Ok(None)
    }

    /// What the player did, in a game that is another one by now.
    fn play_again(&mut self, replay: &Replay, said: &mut Vec<String>) -> Result<()> {
        let mut lost = 0;
        while self.session.tick < replay.until {
            let tick = self.session.tick.next();
            let commands = commands_of(&self.session, replay, tick);
            lost += replay.commands.iter().filter(|(at, _)| *at == tick).count().saturating_sub(commands.len());
            commands.into_iter().for_each(|command| self.session.send(command));
            self.session.controls.given = true;
            self.step();
            self.session.controls.given = false;
            if let Some(fault) = &self.session.broken {
                return Err(fault.clone());
            }
        }
        if lost > 0 {
            said.push(format!("{lost} of their commands are not known to this build, and are left out"));
        }
        Ok(())
    }
}

fn recording(folder: &Path) -> Result<Replay> {
    let file = folder.join("last.replay");
    if !file.exists() {
        return Err(Fault::new("they were not recorded"));
    }
    Replay::from_bytes(&fs::read(file)?)
}

/// What a recording has for this tick.
fn commands_of<G: Game>(game: &Session<G>, replay: &Replay, tick: Tick) -> Vec<G::Command> {
    let mut commands = game.no_commands();
    let first = replay.commands.partition_point(|(at, _)| *at < tick);
    let all = replay.commands[first..].iter().take_while(|(at, _)| *at == tick);
    all.for_each(|(_, bytes)| game.state.game.read_command(bytes, game.base().reader(), &mut commands));
    std::mem::take(commands.list_mut())
}
