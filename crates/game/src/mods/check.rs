//! `{"do": "check"}`: play the game with a mod, and tell what goes wrong that goes well without it. It can say that it
//! does not know, and why. It never calls a mod good of which it has not seen that.
//!
//! Code runs here only if it lies in a folder in `mods` beside the assets of a game in development. Whoever makes the
//! game has put it there, as they have its own code. A pack is from somebody else, and waits for the yes of a player.
use super::api::judge;
use super::choose::{Choosing, Listed};
use super::list::{ADDS, REPLACES, SAME, told};
use super::manifest::{Choice, Selection};
use super::package;
use crate::any::GameKind;
use crate::base::Base;
use crate::crash::guard;
use crate::files::Files;
use crate::saves::{Saves, shared};
use crate::session::Session;
use crate::{Game, Settings};
use agentengine_core::{Fault, Result, closest};
use agentengine_reflect::{Value, json};
use agentengine_scene::{Origin, target};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod code;
use code::{Hands, Watched};

/// So many faults, notes and files are told.
const TOLD: usize = 16;
/// Every so many ticks somebody looks what is in the game and what is wrong with it.
const LOOK: u64 = 10;

/// What the game says while it plays, each once: the first tick, and the text with its place and fix.
#[derive(Default)]
struct Heard {
    faults: Vec<(u64, String)>,
    notes: Vec<(u64, String)>,
    /// The scenes and prefabs that were in the game when somebody looked for problems.
    played: BTreeSet<String>,
}

impl Heard {
    fn add(&mut self, tick: u64, is_fault: bool, text: String) {
        let all = if is_fault { &mut self.faults } else { &mut self.notes };
        if !all.iter().any(|(_, known)| *known == text) {
            all.push((tick, text));
        }
    }
    /// Also what the engine tells only while the game plays, such as a body that the physics refuses.
    fn look<G: Game>(&mut self, session: &Session<G>) {
        let problems = session.problems(true).into_iter().chain(session.base().library.take_faults());
        problems.for_each(|fault| self.add(session.tick.0, !agentengine_scene::is_warning(&fault), fault.to_string()));
        // `--scene` can name a map, and that is no scene file.
        self.played.extend(session.state.game.map().map(|map| format!("scenes/{}.toml", map.name())));
        for (_, origin) in session.state.game.world().into_iter().flat_map(|world| world.all::<Origin>()) {
            if !self.played.contains(&origin.file) {
                self.played.insert(origin.file.clone());
            }
            if let Some(prefab) = &origin.prefab {
                self.played.insert(format!("prefabs/{prefab}.toml"));
            }
        }
    }
    /// What was played is made of further files: a scene includes others, and a prefab begins with another one.
    fn add_parts(&mut self, base: &Base) {
        let mut left: Vec<_> = self.played.iter().cloned().collect();
        while let Some(file) = left.pop() {
            let parts = parts_of(base.scenes.text(&file).unwrap_or_default());
            left.extend(parts.into_iter().filter(|part| self.played.insert(part.clone())));
        }
    }
    /// Take away what the other one has too. Gives the faults that it has with other numbers: that can be the same one
    /// in another line, or another one in its place.
    fn subtract(&mut self, other: &Self) -> Vec<(u64, String)> {
        let shape = |text: &str| text.replace(|c: char| c.is_ascii_digit(), "");
        let known = |all: &[(u64, String)]| all.iter().map(|(_, text)| shape(text)).collect::<BTreeSet<_>>();
        let (faults, notes) = (known(&other.faults), known(&other.notes));
        self.notes.retain(|(_, text)| !notes.contains(&shape(text)));
        self.faults.retain(|(_, text)| !other.faults.iter().any(|(_, known)| known == text));
        self.faults.extract_if(.., |(_, text)| faults.contains(&shape(text))).collect()
    }
}

/// `name` is the mod, and `ticks` is how long it plays, in `scene` if there is one. `play` can be the file of a recording:
/// then the game gets its commands, and is played at least to its end. On are also the mods that it needs.
pub(super) fn check<G: Game>(asked: &Value, folder: &Path) -> Result<Value> {
    let name = asked["name"].as_str().unwrap_or_default();
    let settings = Settings::of::<G>();
    let all = Choosing::new(folder, None, GameKind::of::<G>(), settings.mods, Selection::default()).list();
    let on = with_all_it_needs(&all, name)?;
    let ticks = asked["ticks"].as_u64().unwrap_or(0);
    if ticks == 0 {
        return Err(Fault::new("`check` has to play the game").fix("give it a tick or more, such as `--ticks 600`"));
    }
    let scene = asked["scene"].as_str();
    let mut hands = asked["play"].as_str().map_or_else(|| Ok(Hands::none(scene)), Hands::read)?;
    let ticks = hands.replay.as_ref().map_or(ticks, |replay| ticks.max(replay.until.0));
    let has_code = |name: &str| {
        all.iter().any(|one| one.name == name && one.manifest.as_ref().is_some_and(|manifest| manifest.code.is_some()))
    };
    let (found, _) = package::candidates(folder, None, None);
    let is_own =
        |name: &str| found.get(&name.to_ascii_lowercase()).is_some_and(|one| one.name == name && one.path.is_dir());
    let runs = |name: &str| settings.mods.code && has_code(name) && is_own(name);
    if hands.replay.is_some() || on.iter().any(|name| runs(name)) {
        hands.hold(ticks);
    }
    let begin = |on: &[String]| -> Result<Session<G>> {
        let choice = |name: &String| if runs(name) { Choice::with_code(name) } else { Choice::files(name) };
        let choices = Selection { active: on.iter().map(choice).collect() };
        let (seed, scene) = (hands.seed, hands.scene.as_deref());
        let mut session =
            guard(|| Session::<G>::selected(seed, scene, folder.to_owned(), hands.player.clone(), &choices))??;
        // Nobody edits, saves or wants to know more of it afterwards.
        (session.files, session.saves, session.keeps) = (Files::none(), shared(Saves::memory()), false);
        if let Some(replay) = &hands.replay {
            session.follow(replay.clone());
        }
        Ok(session)
    };
    // Then nobody can tell what the mod does.
    let own = |fault: Fault, more: &str| {
        let cause = format!("the game has this fault also without `{name}`{more}: {}", fault.cause);
        Fault { cause, ..fault }
    };
    let others: Vec<_> = on.iter().filter(|other| *other != name).cloned().collect();
    let (session, before) = begin(&others).map(|new| played(new, ticks, None)).map_err(|fault| own(fault, ""))?;
    if let Some(fault) = session.broken.clone() {
        return Err(own(fault, ""));
    }
    drop(session);
    let said = |all: Vec<(u64, String)>| -> Value {
        all.into_iter().take(TOLD).map(|(tick, text)| json!({"tick": tick, "text": text})).collect()
    };
    let anew = || begin(&on);
    let mut watched = hands.replay.as_ref().filter(|_| runs(name)).map(|replay| Watched::new(name, &anew, replay));
    let (session, mut heard) = match begin(&on) {
        Ok(new) => played(new, ticks, watched.as_mut()),
        // It does not even start.
        Err(fault) => {
            // With a mod the game refuses mistakes that it only tells without one.
            let plain = || Session::<G>::selected_files(folder, None, &Selection::default(), &settings).map(drop);
            let refused = guard(plain).and_then(|plain| plain).err().map(|fault| fault.to_string());
            let text = fault.to_string();
            if refused.as_ref() == Some(&text) || before.faults.iter().any(|(_, known)| *known == text) {
                return Err(own(fault, ", and starts with no mod until it is repaired"));
            }
            let faults = said(vec![(0, text)]);
            let none = json!([]);
            return Ok(json!({
                "mod": name, "good": false, "ticks": 0, "files": none, "faults": faults, "notes": none, "unsure": none,
            }));
        }
    };
    let mut unsure = Vec::new();
    for (_, text) in heard.subtract(&before).into_iter().take(TOLD) {
        unsure.push(
            Fault::new(format!("without `{name}` the game has a fault like this one, with other numbers: {text}"))
                .fix("repair it in the game first. Then all that is told comes from the mod"),
        );
    }
    let code = all.iter().find(|one| one.name == name && settings.mods.code);
    let code = code.and_then(|one| one.manifest.as_ref()?.code.as_ref());
    let judged =
        code.map_or_else(Vec::new, |code| judge(code, &[], session.base(), &session.state.game, settings.mods));
    // The game tells some of them too when it starts the code, and with other advice.
    heard.faults.retain(|(_, text)| !judged.iter().any(|fault| text.contains(&fault.cause)));
    for fault in judged {
        let file = format!("mods/{name}/{}", fault.file);
        heard.add(0, true, Fault { file, ..fault }.to_string());
    }
    let end = session.tick.0;
    if let Some(fault) = &session.broken {
        // It breaks only with the mod, whatever was heard before in the same words.
        heard.add(end, true, fault.to_string());
    } else if end < ticks {
        let cause = format!("the game has ended by itself in tick {end} of {ticks}, and nobody saw what comes later");
        unsure.push(Fault::new(cause).fix(format!("if it should end there, play only so long: `--ticks {end}`")));
    }
    for name in on.iter().filter(|name| has_code(name) && !runs(name)) {
        unsure.push(if settings.mods.code {
            Fault::new(format!("`{name}` is a pack with code, and that did not run here, so nobody saw what it does"))
                .fix(format!(
                    "whoever makes it can check it in its folder. If you trust it, play with it: `cargo run -- \
                     --with-mods {name} --headless --ticks 600`"
                ))
        } else {
            Fault::new(format!("`{name}` has code, and this game runs no code of mods"))
                .fix("write `settings.mods.code = true;` into `Game::settings`, or take `[code]` out of its mod.toml")
        });
    }
    let base = session.base();
    let (mut files, mut added) = (Vec::new(), BTreeMap::new());
    if let Some(layers) = &base.layers {
        added = layers.added(name, &base.library);
        files = layers.changes(name, &base.library, &settings.tables);
        // Its surfaces are a part of what it wants to show.
        if let Some(full) = layers.full.get(name) {
            heard.notes.retain(|(_, text)| *text != full.to_string());
            heard.add(0, true, full.to_string().replacen("warning: ", "", 1));
        }
    }
    if files.is_empty() && has_code(name) {
        // It has only code, and that stands there already.
    } else if files.iter().all(|(_, how)| *how == SAME) {
        unsure.push(Fault::new("it changes nothing in the game").fix(format!(
            "give a file in mods/{name} the path that it has below assets in the game, and write into it what is to be \
             different"
        )));
    } else if !files.iter().any(|(_, how)| [ADDS, REPLACES].contains(how))
        && !watched.as_ref().is_some_and(Watched::is_proven)
    {
        let cause = "it has only new files. The code of the game can ask for them, and nobody sees that here";
        let fix = format!("switch {name} on in the game and look, or name them in a scene or prefab of the game");
        unsure.push(Fault::new(cause).fix(fix));
    }
    heard.add_parts(base);
    let is_made = |file: &str| ["scenes/", "prefabs/"].iter().any(|folder| file.starts_with(folder));
    let own = files.iter().filter(|(file, how)| *how != SAME && is_made(file)).map(|(file, _)| target(file));
    let scene = hands.scene.as_ref().map(|name| format!("scenes/{name}.toml"));
    let missed: BTreeSet<_> = own.chain(scene.clone()).filter(|file| !heard.played.contains(file)).collect();
    if !missed.is_empty() {
        let mut names: Vec<_> = missed.iter().take(TOLD).map(String::as_str).collect();
        names.extend((missed.len() > TOLD).then_some("and others"));
        let names = names.join(", ");
        let fault = Fault::new(format!("not in the game while it was played, so nobody saw how it does: {names}"))
            .fix("`--scene NAME` begins in a scene, if the game lets it, and `--ticks` plays longer");
        // Whoever asks for a scene and gets it does not ask for the others.
        match scene.filter(|scene| !missed.contains(scene)) {
            Some(_) => heard.add(0, false, fault.to_string()),
            None => unsure.push(fault),
        }
    }
    let mut of_code = json!({});
    if let Some(watched) = watched {
        watched.tell(&session, &mut of_code, &mut heard, &mut unsure);
    }
    // The session also names one that was asked for and never came.
    let seen = session.seen().filter(|name| heard.played.contains(&format!("scenes/{name}.toml")));
    let unsure: Vec<_> = unsure.iter().map(|one| json!({"cause": one.cause, "fix": one.fix})).collect();
    let mut says = json!({
        "mod": name, "good": heard.faults.is_empty() && unsure.is_empty(), "scene": seen, "ticks": end,
        "files": told(&files, &added), "faults": said(heard.faults), "notes": said(heard.notes), "unsure": unsure,
    });
    if let (Some(says), Value::Object(mut more)) = (says.as_object_mut(), of_code) {
        says.append(&mut more);
    }
    Ok(says)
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

/// Let time pass, while somebody looks at the code of a mod or not.
fn played<G: Game>(
    mut session: Session<G>,
    ticks: u64,
    mut watched: Option<&mut Watched<'_, G>>,
) -> (Session<G>, Heard) {
    let mut heard = Heard::default();
    if let Some(watched) = &mut watched {
        watched.begin(&session);
    }
    let (errors, warnings) = crate::absent::mistakes(session.base());
    errors.iter().for_each(|fault| heard.add(0, true, fault.to_string()));
    warnings.iter().for_each(|fault| heard.add(0, false, fault.to_string()));
    loop {
        let is_end = session.tick.0 >= ticks || session.broken.is_some() || session.quit;
        // Before the first tick no physics has seen anything.
        if session.tick.0 > 0 && (is_end || session.tick.0 == 1 || session.tick.0.is_multiple_of(LOOK)) {
            heard.look(&session);
        }
        for (tick, event) in session.log(session.tick) {
            let level = event["level"].as_str().unwrap_or_default();
            if ["error", "warn"].contains(&level) {
                heard.add(tick.0, level == "error", event["text"].as_str().unwrap_or_default().to_owned());
            }
        }
        if is_end {
            return (session, heard);
        }
        if let Some(watched) = &mut watched {
            watched.step(&mut session, &mut heard);
        } else {
            session.step();
            session.forget_told();
        }
    }
}

/// The files that a scene or prefab is made of. What only a component of it names may never come into the game.
fn parts_of(text: &str) -> Vec<String> {
    fn search(node: &toml::Table, found: &mut Vec<String>) {
        let names = ["prefab", "extends"].into_iter().filter_map(|key| node.get(key)?.as_str());
        found.extend(names.map(|name| format!("prefabs/{name}.toml")));
        let inner = ["parts", "entities"].into_iter().filter_map(|key| node.get(key)?.as_table());
        inner.flatten().filter_map(|(_, one)| one.as_table()).for_each(|one| search(one, found));
    }
    let (root, mut found) = (text.parse::<toml::Table>().unwrap_or_default(), Vec::new());
    search(&root, &mut found);
    let scenes = root.get("include").and_then(toml::Value::as_array).into_iter().flatten();
    found.extend(scenes.filter_map(|name| Some(format!("scenes/{}.toml", name.as_str()?))));
    found
}

#[test]
fn a_fault_with_other_numbers_is_neither_hidden_nor_blamed() {
    let heard =
        |faults: &[&str]| Heard { faults: faults.iter().map(|text| (0, (*text).into())).collect(), ..Heard::default() };
    let before = heard(&["a.toml:3: no `tap`", "b.toml:3: no `tap`"]);
    let mut now = heard(&["a.toml:3: no `tap`", "a.toml:9: no `tap`", "c.toml:3: no `tap`"]);
    assert_eq!(now.subtract(&before), [(0, "a.toml:9: no `tap`".to_owned())]);
    assert_eq!(now.faults, [(0, "c.toml:3: no `tap`".to_owned())]);
}

#[test]
fn only_what_makes_entities_is_a_part_of_a_file() {
    let text = "include = ['base']\nextends = 'thing'\n[parts.lid]\nprefab = 'lid'\n[entities.gun]\nprefab = 'gun'\n\
        gun = { prefab = 'shot' }    # prefab = 'none'";
    let parts = ["prefabs/thing.toml", "prefabs/lid.toml", "prefabs/gun.toml", "scenes/base.toml"];
    assert_eq!(parts_of(text), parts);
}
