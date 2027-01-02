//! Bring a game to the moment of a note. Nobody gets there without hearing what is different.
use super::keep::{FOLDER, NOTE};
use crate::any::AnyGame as _;
use crate::game::Game;
use crate::host::Host;
use crate::tape::Tape;
use agentengine_core::{Fault, Result, Tick};
use agentengine_reflect::serde_json::from_slice;
use agentengine_reflect::{Value, json};
use agentengine_sim::Replay;
use std::fs;
use std::path::Path;

const CANNOT: &str = "it cannot play the last seconds: ";

impl<G: Game> Host<G> {
    /// `played` says whether this build has played the last seconds and come to the same state. If not, the state of the
    /// note is loaded. Then `astray` is the first tick after which this build goes another way, if it could play them, and
    /// `said` has what else is different.
    pub(super) fn go_to_note(&mut self, number: u64) -> Result<Value> {
        let folder = self.session.root.join(FOLDER).join(number.to_string());
        let now = fs::read(folder.join("now.state")).map_err(|e| {
            let fix = format!("`{NOTE}` and the picture beside it still tell what was wrong");
            Fault::new(format!("note {number} has no state: {e}")).fix(fix)
        })?;
        // The player goes on with theirs.
        self.session.leave_no_trace();
        let mut said = Vec::new();
        let (played, astray) = match self.play_note(&folder, &now, &mut said) {
            Ok(astray) => (astray.is_none(), astray),
            Err(fault) => {
                said.push(format!("{CANNOT}{}", fault.cause));
                (false, None)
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
        // The player has gone on since, whatever this build asks for in between.
        self.session.quit = false;
        let astray = astray.map(|tick| tick.0);
        Ok(json!({"played": played, "astray": astray, "said": said, "tick": self.session.tick.0}))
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
        let file = folder.join("last.replay");
        if !file.exists() {
            return Err(Fault::new("they were not recorded"));
        }
        let replay = Replay::from_bytes(&fs::read(file)?)?;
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
        let wanted: Value = from_slice(now).map_err(|e| Fault::new(format!("this is no saved state: {e}")))?;
        let here: Value = from_slice(&self.session.save()).map_err(|e| Fault::new(e.to_string()))?;
        if ["state", "tick", "kept"].iter().any(|part| here[part] != wanted[part]) {
            return Ok(Some(same));
        }
        if let Some(mut tape) = self.history.take::<Tape<G>>() {
            let game = &self.session;
            tape.take_from_recording(|tick| {
                let mut commands = game.no_commands();
                let first = replay.commands.partition_point(|(at, _)| *at < tick);
                let all = replay.commands[first..].iter().take_while(|(at, _)| *at == tick);
                all.for_each(|(_, bytes)| game.state.game.read_command(bytes, game.base().reader(), &mut commands));
                std::mem::take(commands.list_mut())
            });
            self.history.put(tape);
        }
        Ok(None)
    }
}
