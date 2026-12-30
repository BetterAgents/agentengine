//! `{"do": "check"}`: play the game with a mod, and tell what goes wrong that goes well without it.
use super::choose::{Choosing, Listed};
use super::list::{SAME, UNUSED, told};
use super::manifest::{Choice, Selection};
use crate::crash::guard;
use crate::files::Files;
use crate::player::Player;
use crate::saves::{Saves, shared};
use crate::session::Session;
use crate::{Game, Settings};
use agentengine_core::{Fault, Result, closest};
use agentengine_reflect::{Value, json};
use std::path::Path;

/// So many faults and so many notes are told.
const TOLD: usize = 16;

/// What the game says while it plays, each once: the first tick, and the text with its place and fix.
#[derive(Default)]
struct Heard {
    faults: Vec<(u64, String)>,
    notes: Vec<(u64, String)>,
}

impl Heard {
    fn add(&mut self, tick: u64, is_fault: bool, text: String) {
        let all = if is_fault { &mut self.faults } else { &mut self.notes };
        if !all.iter().any(|(_, known)| *known == text) {
            all.push((tick, text));
        }
    }
    /// Those that the other one does not have.
    fn without(self, other: &Self) -> Self {
        let new = |own: Vec<(u64, String)>, others: &[(u64, String)]| {
            own.into_iter().filter(|(_, text)| !others.iter().any(|(_, known)| known == text)).take(TOLD).collect()
        };
        Self { faults: new(self.faults, &other.faults), notes: new(self.notes, &other.notes) }
    }
}

/// `name` is the mod, and `ticks` is how long it plays, in `scene` if there is one. On are also the mods that it needs.
pub(super) fn check<G: Game>(asked: &Value, folder: &Path) -> Result<Value> {
    let name = asked["name"].as_str().unwrap_or_default();
    let settings = Settings::of::<G>();
    let all = Choosing::new(folder, None, G::NAME, settings.mods, Selection::default()).list();
    let on = with_all_it_needs(&all, name)?;
    let play = |on: &[String]| {
        let choices = Selection { active: on.iter().map(Choice::files).collect() };
        played::<G>(folder, asked["scene"].as_str(), &choices, asked["ticks"].as_u64().unwrap_or(0))
    };
    let others: Vec<_> = on.iter().filter(|other| *other != name).cloned().collect();
    let (_, before) = play(&others).map_err(|fault| {
        let cause = format!("the game has this fault also without `{name}`: {}", fault.cause);
        Fault { cause, ..fault }
    })?;
    let said = |all: Vec<(u64, String)>| -> Value {
        all.into_iter().map(|(tick, text)| json!({"tick": tick, "text": text})).collect()
    };
    let (session, heard) = match play(&on) {
        Ok(played) => played,
        // It does not even start.
        Err(fault) => {
            let faults = said(vec![(0, fault.to_string())]);
            return Ok(json!({"mod": name, "good": false, "ticks": 0, "files": [], "faults": faults, "notes": []}));
        }
    };
    let (base, mut heard) = (session.base(), heard.without(&before));
    let mut files = Vec::new();
    if let Some(layers) = &base.layers {
        files = layers.changes(name, &base.library, &settings.tables);
        // Its surfaces are a part of what it wants to show.
        if let Some(full) = layers.full.get(name) {
            heard.notes.retain(|(_, text)| *text != full.to_string());
            heard.add(0, true, full.to_string().replacen("warning: ", "", 1));
        }
    }
    let proven = files.iter().any(|(_, how)| ![SAME, UNUSED].contains(how));
    Ok(json!({
        "mod": name, "good": proven && heard.faults.is_empty(), "scene": session.seen(), "ticks": session.tick.0,
        "files": told(&files), "faults": said(heard.faults), "notes": said(heard.notes),
    }))
}

/// The mod with those in its `after`, and in theirs. The game puts them in order.
fn with_all_it_needs(all: &[Listed], name: &str) -> Result<Vec<String>> {
    let mut on = vec![name.to_owned()];
    let mut at = 0;
    while let Some(next) = on.get(at).cloned() {
        at += 1;
        let Some(one) = all.iter().find(|one| one.name == next) else {
            if next == name {
                let near = closest(name, all.iter().map(|one| one.name.as_str()));
                return Err(Fault::new(format!("there is no mod `{name}` in mods/")).fix(near));
            }
            return Err(Fault::new(format!("there is no mod `{next}` in mods/, and `{name}` needs it"))
                .fix(format!("put `{next}` there, or take it out of `after` in mod.toml")));
        };
        for need in one.manifest.iter().flat_map(|manifest| &manifest.after) {
            if !on.contains(need) {
                on.push(need.clone());
            }
        }
    }
    on.reverse();
    Ok(on)
}

/// Start the game with these mods, and let time pass. A fault is why it does not start.
fn played<G: Game>(folder: &Path, scene: Option<&str>, choices: &Selection, ticks: u64) -> Result<(Session<G>, Heard)> {
    let mut session = guard(|| Session::<G>::selected(1, scene, folder.to_owned(), Player::default(), choices))??;
    // Nobody edits, saves or wants to know more of it afterwards.
    (session.files, session.saves, session.keeps) = (Files::none(), shared(Saves::memory()), false);
    let mut heard = Heard::default();
    let (errors, warnings) = crate::absent::mistakes(session.base());
    errors.iter().for_each(|fault| heard.add(0, true, fault.to_string()));
    warnings.iter().for_each(|fault| heard.add(0, false, fault.to_string()));
    loop {
        for (tick, event) in session.log(session.tick) {
            let level = event["level"].as_str().unwrap_or_default();
            if ["error", "warn"].contains(&level) {
                heard.add(tick.0, level == "error", event["text"].as_str().unwrap_or_default().to_owned());
            }
        }
        if session.tick.0 >= ticks || session.broken.is_some() || session.quit {
            return Ok((session, heard));
        }
        session.step();
        session.forget_told();
    }
}
