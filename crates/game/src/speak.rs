//! The recording and the movements of a speaking figure.
use crate::animation::{Animator, Face, Mouth, Saying};
use crate::figures::Figures;
use crate::library::Library;
use crate::{Sound, Step, sound};
use agentengine_assets::Kind;
use agentengine_core::{Fault, Result, Tick, closest, table::Problems};
use agentengine_reflect::json;
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

const ENDING: &str = ".mouth.toml";

fn stem(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

fn made() -> impl Iterator<Item = &'static str> {
    sound::SOUNDS.iter().chain(&sound::LOOPS).map(|&(name, _)| name)
}

/// Keep the full name in the save. A short name must not choose another take when the game resumes.
fn recording(library: &Library, name: &str) -> Result<String> {
    if let Some(take) = library.takes(name).first() {
        return Err(Fault::new(format!("the spoken line `{name}` has variants"))
            .fix(format!("name one recording, for example `{take}`, so the mouth can follow it")));
    }
    if let Some(path) = library.path(Kind::Sound, name) {
        return Ok(path);
    }
    sound::find(name, library).map_err(|mut fault| {
        if !library.is_sound(name) {
            let files = library.list(Kind::Sound, "");
            let mut paths: Vec<_> = files.iter().flat_map(|file| [file.as_str(), stem(file)]).collect();
            for sound in made() {
                paths.push(sound);
            }
            let near = closest(name, paths.into_iter());
            if !near.is_empty() {
                fault.fix = near;
            }
        }
        fault
    })?;
    Ok(name.into()) // A sound made by the engine.
}

fn read(file: &str, text: &str) -> Result<(Mouth, Option<String>)> {
    let (mouth, head) = Mouth::read_with_head(file, text)?;
    if mouth.keys.is_empty() {
        let mut issues = Problems::default();
        issues.at("keys", "the mouth has no keys", "give it keys such as `0 aa, .2 sil`");
        if let Some(fault) = issues.faults(file, text).pop() {
            return Err(fault);
        }
    }
    Ok((mouth, head.sound))
}

/// Check unused recordings too. Comparing source bytes belongs here, never in the tick.
pub(crate) fn mistakes(library: &Library) -> Vec<Fault> {
    let mut files = library.list(Kind::Text, "").into_iter().filter(|path| path.ends_with(ENDING)).peekable();
    if files.peek().is_none() {
        return Vec::new();
    }
    let mut recordings = BTreeMap::<String, Vec<String>>::new();
    for file in library.list(Kind::Sound, "") {
        recordings.entry(stem(&file).to_owned()).or_default().push(file);
    }
    let check = |path: String| -> Result {
        let name = path.strip_suffix(ENDING).unwrap_or(&path);
        let file = format!("assets/{path}");
        let short = name.strip_prefix("sounds/").unwrap_or(name);
        let line = match recordings.get(name).map(Vec::as_slice) {
            Some([one]) => one.as_str(),
            None if made().any(|sound| sound == short) && !library.is_sound(short) => short,
            Some(several) => {
                return Err(Fault::new(format!("several recordings have the same mouth file: {}", several.join(", ")))
                    .at(&file, 0)
                    .fix("give each recording and its mouth file a distinct name"));
            }
            None => {
                let near = closest(name, recordings.keys().map(String::as_str));
                return Err(Fault::new(format!("there is no recording `{name}` for this mouth"))
                    .at(&file, 0)
                    .fix(format!("{near} put the mouth file beside its recording with the same name").trim()));
            }
        };
        let Some(text) = library.text(&path)? else { return Ok(()) };
        let (_, expected) = read(&file, &text)?;
        let mut issues = Problems::default();
        if let Some(expected) = expected {
            if !recordings.contains_key(name) {
                issues.at(
                    "sound",
                    format!("`{line}` is made by the engine and has no source file"),
                    "remove `sound` to keep the keys written by hand",
                );
            } else if let Some(actual) = library.source_hash(Kind::Sound, line)?
                && expected != actual
            {
                issues.at(
                    "sound",
                    format!("the mouth is out of date for `{line}`"),
                    format!("run `agentengine mouths assets/{line}` again, or remove `sound` to keep hand edits"),
                );
            }
        }
        issues.faults(&file, &text).pop().map_or(Ok(()), Err)
    };
    files.map(check).filter_map(Result::err).collect()
}

/// Only a line that is in use needs its keys. Use the full path, since two speakers can have
/// recordings with the same short name. The last key can be well before the end of the sound.
pub(crate) fn load(library: &Library, figures: &mut Figures, line: &str) -> Option<u64> {
    if let Some(end) = figures.ends.get(line) {
        return *end;
    }
    let own = made().any(|name| name == line) && !library.is_sound(line);
    if !own && library.path(Kind::Sound, line).as_deref() != Some(line) {
        return None;
    }
    let mut prepare = || -> Result<Option<u64>> {
        let mut path = format!("{}{ENDING}", stem(line));
        let mut text = library.text(&path)?;
        if text.is_none() && own {
            path = format!("sounds/{path}");
            text = library.text(&path)?;
        }
        let Some(text) = text else { return Ok(None) };
        let (mouth, _) = read(&format!("assets/{path}"), &text)?;
        let end = if own {
            let Some(seconds) = sound::duration(line, library) else { return Ok(None) };
            (seconds * f64::from(Tick::RATE)).ceil() as u64
        } else {
            let sound = library.sound(line)?;
            (u64::from(sound.frames) * u64::from(Tick::RATE)).div_ceil(u64::from(sound.rate))
        };
        figures.library.add_mouth(line, mouth);
        Ok(Some(end))
    };
    let end = prepare().unwrap_or_else(|fault| {
        library.fault(fault);
        None
    });
    figures.ends.insert(line.into(), end);
    end
}

/// The figure of a speaker, in the same order as the gestures of the dialogue kit.
pub(crate) fn figure(world: &World, speaker: Entity) -> Entity {
    std::iter::once(speaker)
        .chain(world.children(speaker).iter().copied())
        .find(|&part| world.has::<Animator>(part))
        .unwrap_or(speaker)
}

fn source(world: &World, actor: Entity, face: &Face) -> Entity {
    if face.voice_from_parent
        && let Some(parent) = world.parent(actor)
        && figure(world, parent) == actor
    {
        return parent;
    }
    actor
}

/// The game may already own the name `face`. Leave that component alone, also on a guest.
pub(crate) fn assign(world: &mut World, figure: Entity, saying: Option<Saying>, from_parent: bool) -> bool {
    let voice_from_parent = from_parent && saying.is_some() && world.parent(figure).is_some();
    if let Some(face) = world.get_mut::<Face>(figure) {
        face.says = saying;
        face.voice_from_parent = voice_from_parent;
    } else if saying.is_some() {
        if world.types().contains("face") && !crate::brief::is_known(world.types(), "face") {
            return false;
        }
        world.insert(figure, Face { says: saying, voice_from_parent, ..Face::default() });
    }
    true
}

fn active(library: &Library, saying: &Saying, tick: Tick) -> bool {
    let Some(age) = tick.0.checked_sub(saying.began) else { return true };
    library.prepare_mouth(&saying.line).is_some_and(|end| age < end)
}

impl<C> Step<'_, C> {
    /// Whether a recorded line has a companion mouth file, even before a speaker has been animated.
    pub fn has_mouth(&self, line: &str) -> bool {
        let library = &self.base.library;
        let exists = |name: &str| {
            let path = format!("{name}{ENDING}");
            !matches!(library.text(&path), Ok(None))
        };
        if library.takes(line).iter().any(|path| exists(stem(path))) {
            return true;
        }
        if let Some(file) = library.path(Kind::Sound, line) {
            return exists(stem(&file));
        }
        exists(line) || exists(&format!("sounds/{line}"))
    }

    /// Speak one recording and make room for it in the music. The figure follows the keys by tick,
    /// even without a sound card. With several takes, give the name of the one to play.
    /// When the speaker has an animated part instead of bones of its own, the voice stays with the speaker.
    pub fn say(&mut self, world: &mut World, who: Entity, line: &str) {
        let library = &self.base.library;
        let file = match recording(library, line) {
            Ok(file) => file,
            Err(fault) => return self.fault(fault),
        };
        self.told.said.push(self.told.sounds.len());
        let voice = self.speech(&file, sound::place_of(world, who));
        voice.by = Some(who);
        voice.follows = true;
        let figure = figure(world, who);
        let speaker = world
            .get::<Animator>(figure)
            .is_some_and(|a| self.base.library.figures_of(world).can_speak(&a.model, &a.graph));
        let why = if !speaker {
            "the figure has no face with a movable mouth".into()
        } else if self.base.library.prepare_mouth(&file).is_none() {
            format!("there is no `{}{ENDING}`", stem(&file))
        } else if assign(world, figure, Some(Saying { line: file, began: self.tick.0 }), figure != who) {
            return;
        } else {
            "the game has its own `face` component".into()
        };
        assign(world, figure, None, false);
        let who = world.label(who);
        let text = format!("{who} speaks `{line}` without moving the mouth because {why}");
        self.log(json!({"level": "info", "text": text}));
    }

    pub(crate) fn animate_speech(&mut self, world: &mut World) {
        if world.first::<Face>().is_none() {
            return;
        }
        let mut ended = Vec::new();
        for (figure, face) in world.all::<Face>() {
            if face.says.as_ref().is_some_and(|saying| !active(&self.base.library, saying, self.tick)) {
                ended.push(figure);
            }
        }
        for figure in ended {
            assign(world, figure, None, false);
        }
    }
}

fn voice(world: &World, library: &Library, who: Entity, saying: &Saying, tick: Tick) -> Option<Sound> {
    let age = tick.0.checked_sub(saying.began)?;
    if !active(library, saying, tick) {
        return None;
    }
    Some(Sound {
        by: Some(who),
        speech: true,
        follows: true,
        // Multiplication by a rounded tick length can seek one sample early, even at exactly the end.
        from: age as f64 / f64::from(Tick::RATE),
        ..Sound::new(&saying.line, sound::place_of(world, who))
    })
}

/// Only these voices start. Running the rest of Now::hear here would start unrelated sound sources.
fn enqueue(
    world: &World,
    library: &Library,
    tick: Tick,
    now: &mut sound::Now,
    sounds: &mut Vec<sound::Cue>,
    voices: Vec<Sound>,
) {
    sounds.retain(sound::Cue::current);
    let available = 256usize.saturating_sub(sounds.len());
    if available != 0 && !voices.is_empty() {
        let wanted = voices.into_iter().take(available).map(|sound| (sound, true));
        let cues = now.collect_cues(Some(world), tick, wanted, library, &mut Vec::new());
        sounds.extend(cues.into_iter().filter(sound::Cue::current));
    }
}

/// A restored voice must enter the ordinary follower list, just like one begun by Step::say.
pub(crate) fn resume(
    world: Option<&World>,
    library: &Library,
    tick: Tick,
    now: &mut sound::Now,
    sounds: &mut Vec<sound::Cue>,
) {
    let Some(world) = world else { return sounds.retain(sound::Cue::current) };
    let voices = world
        .all::<Face>()
        .filter_map(|(actor, face)| {
            let saying = face.says.as_ref()?;
            let who = source(world, actor, face);
            if tick.0 < saying.began {
                now.waiting.insert(who, (actor, saying.clone()));
                return None;
            }
            voice(world, library, who, saying, tick)
        })
        .take(256)
        .collect();
    enqueue(world, library, tick, now, sounds, voices);
}

/// A reliable change can arrive before the snapshot that reaches its tick. A save or recording
/// taken in between must still hear it once, even if the next picture comes several ticks late.
pub(crate) fn due(world: &World, library: &Library, tick: Tick, now: &mut sound::Now, sounds: &mut Vec<sound::Cue>) {
    let mut voices = Vec::new();
    now.waiting.retain(|&who, (actor, saying)| {
        let Some(face) = world.get::<Face>(*actor) else { return false };
        if face.says.as_ref() != Some(saying) || source(world, *actor, face) != who {
            return false;
        }
        if tick.0 < saying.began {
            return true;
        }
        if voices.len() < 256
            && let Some(sound) = voice(world, library, who, saying, tick)
        {
            voices.push(sound);
        }
        false
    });
    if !voices.is_empty() {
        enqueue(world, library, tick, now, sounds, voices);
    }
}

/// A reliable change can arrive before its tick, twice in a cut, or followed by a newer line before
/// the next picture. Use the final installed face and the guest's local handle, including its generation.
#[cfg(feature = "multiplayer")]
#[derive(Default)]
pub(crate) struct Guest {
    pending: std::collections::BTreeSet<Entity>,
    /// Lines already started or waiting in Now after a restore. Repeated installs do not restart them.
    heard: BTreeMap<Entity, (Entity, Saying)>,
    last: Option<Tick>,
}

#[cfg(feature = "multiplayer")]
impl Guest {
    pub(crate) fn installed(&mut self, changed: Vec<Entity>, cuts: &[Entity]) {
        self.pending.extend(changed);
        self.pending.extend(cuts.iter().copied().filter(|e| self.heard.contains_key(e)));
    }

    pub(crate) fn restored(&mut self, world: Option<&World>) {
        self.last = None;
        let mut roots = std::mem::take(&mut self.pending);
        roots.extend(std::mem::take(&mut self.heard).into_keys());
        let Some(world) = world else { return };
        for (actor, face) in world.all::<Face>() {
            if let Some(saying) = &face.says {
                let who = source(world, actor, face);
                let root =
                    world.parent(actor).filter(|p| roots.contains(p) && figure(world, *p) == actor).unwrap_or(who);
                self.heard.insert(root, (who, saying.clone()));
            }
        }
    }

    pub(crate) fn present(
        &mut self,
        world: &World,
        library: &Library,
        tick: Tick,
        now: &mut sound::Now,
        sounds: &mut Vec<sound::Cue>,
    ) {
        if self.last.replace(tick) != Some(tick) {
            now.advance_cues(Some(world), tick);
        }
        if self.pending.is_empty() {
            return;
        }
        let mut voices = Vec::new();
        self.pending.retain(|&root| {
            let actor = figure(world, root);
            let next =
                world.get::<Face>(actor).and_then(|face| Some((source(world, actor, face), face.says.as_ref()?)));
            if let Some((who, saying)) = next {
                if tick.0 < saying.began {
                    return true;
                }
                if self.heard.get(&root).is_some_and(|(by, previous)| *by == who && previous == saying) {
                    return false;
                }
            }
            if let Some((by, _)) = self.heard.remove(&root) {
                now.end_line(by);
            }
            if let Some((who, saying)) = next
                && let Some(sound) = voice(world, library, who, saying, tick)
            {
                self.heard.insert(root, (who, saying.clone()));
                if voices.len() < 256 {
                    voices.push(sound);
                }
            }
            false
        });
        enqueue(world, library, tick, now, sounds, voices);
    }
}

#[cfg(feature = "multiplayer")]
pub(crate) fn encode(world: &World, root: Entity) -> Result<Vec<u8>> {
    use agentengine_net::{Wire, stream::put};
    let mut bytes = Vec::new();
    let actor = figure(world, root);
    let saying = world.get::<Face>(actor).and_then(|face| Some((face.says.as_ref()?, face)));
    saying.is_some().write(&mut bytes)?;
    if let Some((saying, face)) = saying {
        saying.began.write(&mut bytes)?;
        (actor != root && source(world, actor, face) == root).write(&mut bytes)?;
        put(&mut bytes, saying.line.as_bytes())?;
    }
    Ok(bytes)
}

#[cfg(feature = "multiplayer")]
pub(crate) fn decode(mut bytes: &[u8]) -> Result<(Option<Saying>, bool)> {
    use agentengine_net::{
        Wire,
        stream::{get, malformed},
    };
    let mut saying = None;
    let mut from_parent = false;
    if bool::read(&mut bytes)? {
        let began = u64::read(&mut bytes)?;
        from_parent = bool::read(&mut bytes)?;
        let line = std::str::from_utf8(get(&mut bytes)?).map_err(|_| malformed())?;
        if line.is_empty() {
            return Err(malformed());
        }
        saying = Some(Saying { line: line.into(), began });
    }
    if !bytes.is_empty() {
        return Err(malformed());
    }
    Ok((saying, from_parent))
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
