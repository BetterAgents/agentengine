//! Bring a game to the moment of a note. Nobody gets there without hearing what is different.
use super::keep::{FOLDER, NOTE};
use crate::game::Game;
use crate::host::Host;
use agentengine_core::{Fault, Result, Tick};
use agentengine_reflect::serde_json::from_slice;
use agentengine_reflect::{Value, json};
use agentengine_sim::Replay;
use std::fs;
use std::path::Path;

impl<G: Game> Host<G> {
    /// `played` says whether this build has played the last seconds and come to the same state. The state of the note is
    /// loaded if not, and `said` has the reason.
    pub(super) fn go_to_note(&mut self, number: u64) -> Result<Value> {
        let folder = self.session.root.join(FOLDER).join(number.to_string());
        let now = fs::read(folder.join("now.state")).map_err(|e| {
            let fix = format!("`{NOTE}` and the picture beside it still tell what was wrong");
            Fault::new(format!("note {number} has no state: {e}")).fix(fix)
        })?;
        let mut said = Vec::new();
        let played = match self.play_note(&folder, &now) {
            Ok(played) => played,
            Err(fault) => {
                said.push(format!("it cannot play the last seconds: {}", fault.cause));
                false
            }
        };
        self.session.set_free();
        if !played {
            if said.is_empty() {
                said.push("the same input leads elsewhere with this build, so it stands at the kept state".into());
            }
            let told = self.session.log(Tick(0)).len();
            self.session.load(&now)?;
            // What this build does not know any more is left out, and its files can be others.
            let more = self.session.log(Tick(0)).into_iter().skip(told);
            said.extend(more.filter_map(|(_, event)| event["text"].as_str().map(str::to_owned)));
        }
        Ok(json!({"played": played, "said": said, "tick": self.session.tick.0}))
    }

    fn play_note(&mut self, folder: &Path, now: &[u8]) -> Result<bool> {
        let file = folder.join("last.replay");
        if !file.exists() {
            return Err(Fault::new("they were not recorded"));
        }
        let replay = Replay::from_bytes(&fs::read(file)?)?;
        let until = replay.until;
        self.session.play(replay)?;
        while self.session.tick < until {
            self.step();
            if let Some(fault) = &self.session.broken {
                return Err(fault.clone());
            }
        }
        let wanted: Value = from_slice(now).map_err(|e| Fault::new(format!("this is no saved state: {e}")))?;
        let here: Value = from_slice(&self.session.save()).map_err(|e| Fault::new(e.to_string()))?;
        Ok(here["state"] == wanted["state"] && here["tick"] == wanted["tick"])
    }
}
