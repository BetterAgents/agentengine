//! The recording and the movements of a speaking figure.
use crate::animation::{Animator, Face, Mouth, Saying};
use crate::figures::Figures;
use crate::library::Library;
use crate::{Sound, Step, sound};
use agentengine_assets::Kind;
use agentengine_core::{Fault, Result, Tick, closest, table::Problems};
use agentengine_reflect::{Component, Reflect, json};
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
    let mut prepare = || -> Result {
        let mut path = format!("{}{ENDING}", stem(line));
        let mut text = library.text(&path)?;
        if text.is_none() && own {
            path = format!("sounds/{path}");
            text = library.text(&path)?;
        }
        if let Some(text) = text {
            let (mouth, _) = read(&format!("assets/{path}"), &text)?;
            figures.library.add_mouth(line, mouth);
        }
        Ok(())
    };
    if let Err(fault) = prepare() {
        library.fault(fault);
    }
    // A recording also has a lifetime when there are no keys or the figure has no mouth.
    let end = if own {
        sound::duration(line, library).map(|seconds| (seconds * f64::from(Tick::RATE)).ceil() as u64)
    } else {
        library
            .sound(line)
            .map_err(|fault| library.fault(fault))
            .ok()
            .map(|sound| (u64::from(sound.frames) * u64::from(Tick::RATE)).div_ceil(u64::from(sound.rate)))
    };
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

fn source(world: &World, actor: Entity, from_parent: bool) -> Entity {
    if from_parent
        && let Some(parent) = world.parent(actor)
        && figure(world, parent) == actor
    {
        return parent;
    }
    actor
}

/// Keep the selected part even when the game draws its own world. The root and the part
/// share one mouth, but the sound still comes from the entity that called `say`.
#[derive(Clone, Copy)]
pub(crate) struct Speech {
    pub actor: Entity,
    pub root: Entity,
    pub began: u64,
}

impl Speech {
    fn new(world: &World, who: Entity, began: u64) -> Self {
        let actor = figure(world, who);
        Self { actor, root: source(world, actor, true), began }
    }
}

/// A recording without a moving mouth, or the next recording while a guest still shows this one.
/// The bool in each pair says whether it comes from the parent, as on Face.
#[derive(Clone, Default, Component, Reflect)]
#[reflect(default)]
pub(crate) struct SpokenLine {
    current: Option<(Saying, bool)>,
    next: Option<(Saying, bool)>,
    /// Either word can have received its reliable stop before the guest gets to that tick.
    #[reflect(added)]
    until: Option<u64>,
    #[reflect(added)]
    next_until: Option<u64>,
}

fn available<T: Component>(world: &World) -> bool {
    !world.types().contains(T::NAME) || crate::brief::is_known(world.types(), T::NAME)
}

fn current(world: &World, actor: Entity) -> Option<(Entity, &Saying)> {
    if let Some(face) = world.get::<Face>(actor)
        && let Some(saying) = &face.says
    {
        return Some((source(world, actor, face.voice_from_parent), saying));
    }
    let (saying, parent) = world.get::<SpokenLine>(actor)?.current.as_ref()?;
    Some((source(world, actor, *parent), saying))
}

/// A guest can know its next word before it reaches its first tick.
fn latest(world: &World, actor: Entity) -> Option<(Entity, &Saying)> {
    if let Some((saying, parent)) = world.get::<SpokenLine>(actor).and_then(|line| line.next.as_ref()) {
        return Some((source(world, actor, *parent), saying));
    }
    current(world, actor)
}

fn speakers(world: &World) -> impl Iterator<Item = Entity> + '_ {
    let faces = world.all::<Face>().filter_map(|(actor, face)| face.says.is_some().then_some(actor));
    let other = world
        .all::<SpokenLine>()
        .filter_map(|(actor, _)| world.get::<Face>(actor).is_none_or(|face| face.says.is_none()).then_some(actor));
    faces.chain(other)
}

/// The game may already own the name `face`. Leave that component alone, also on a guest.
pub(crate) fn assign(world: &mut World, figure: Entity, saying: Option<Saying>, from_parent: bool) -> bool {
    let voice_from_parent = from_parent && saying.is_some() && world.parent(figure).is_some();
    if let Some(face) = world.get_mut::<Face>(figure) {
        face.says = saying;
        face.voice_from_parent = voice_from_parent;
    } else if saying.is_some() {
        if !available::<Face>(world) {
            return false;
        }
        world.insert(figure, Face { says: saying, voice_from_parent, ..Face::default() });
    }
    true
}

fn clear(world: &mut World, actor: Entity) {
    world.remove::<SpokenLine>(actor);
    if world.get::<Face>(actor).is_some_and(|face| face.says.is_some()) {
        assign(world, actor, None, false);
    }
}

/// The same speaker may have gained, lost or changed its animated part since its last word.
/// Leave any child that spoke for itself alone.
fn replace(world: &mut World, actor: Entity, who: Entity) {
    if who != actor {
        clear(world, who);
    }
    for i in 0..world.children(who).len() {
        let part = world.children(who)[i];
        if part != actor
            && (world.get::<Face>(part).is_some_and(|face| face.voice_from_parent)
                || world
                    .get::<SpokenLine>(part)
                    .is_some_and(|line| line.current.iter().chain(&line.next).any(|(_, from_parent)| *from_parent)))
        {
            clear(world, part);
        }
    }
}

/// Return the reason for speaking without a mouth, if any. Keep just one voice per figure.
fn begin(world: &mut World, library: &Library, actor: Entity, saying: Saying, parent: bool) -> Option<String> {
    replace(world, actor, source(world, actor, true));
    world.remove::<SpokenLine>(actor);
    let end = library.prepare_mouth(&saying.line);
    let moves = world.get::<Animator>(actor).is_some_and(|a| library.figures_of(world).can_speak(&a.model, &a.graph));
    let why = if !moves {
        "the figure has no face with a movable mouth".into()
    } else if library.figures().mouth(&saying.line).is_none() {
        format!("there is no `{}{ENDING}`", stem(&saying.line))
    } else if !available::<Face>(world) {
        "the game has its own `face` component".into()
    } else {
        assign(world, actor, Some(saying), parent);
        return None;
    };
    assign(world, actor, None, false);
    if end.is_some() && available::<SpokenLine>(world) {
        world.insert(actor, SpokenLine { current: Some((saying, parent)), ..Default::default() });
    }
    Some(why)
}

#[cfg(feature = "multiplayer")]
pub(crate) fn install(world: &mut World, actor: Entity, saying: Option<Saying>, parent: bool, tick: Tick) {
    let Some(saying) = saying else {
        if latest(world, actor).is_some() {
            stop_at(world, actor, tick.0);
        }
        return;
    };
    if latest(world, actor) == Some((source(world, actor, parent), &saying))
        && stop_tick(world, actor, saying.began).is_none()
    {
        return;
    }
    if let Some(line) = world.get_mut::<SpokenLine>(actor) {
        line.next = Some((saying, parent));
        line.next_until = None;
    } else if available::<SpokenLine>(world) {
        world.insert(actor, SpokenLine { next: Some((saying, parent)), ..Default::default() });
    } else {
        assign(world, actor, Some(saying), parent);
    }
}

fn stop_at(world: &mut World, actor: Entity, tick: u64) {
    if let Some(line) = world.get_mut::<SpokenLine>(actor) {
        let end = if line.next.is_some() { &mut line.next_until } else { &mut line.until };
        *end = Some(end.map_or(tick, |prev| prev.min(tick)));
    } else if available::<SpokenLine>(world) {
        world.insert(actor, SpokenLine { until: Some(tick), ..Default::default() });
    } else {
        // The game has given the component's name to a type of its own.
        clear(world, actor);
    }
}

pub(crate) fn stop_tick(world: &World, actor: Entity, began: u64) -> Option<u64> {
    let line = world.get::<SpokenLine>(actor)?;
    if line.next.as_ref().is_some_and(|(next, _)| next.began == began) { line.next_until } else { line.until }
}

fn active(library: &Library, saying: &Saying, tick: Tick) -> bool {
    let Some(age) = tick.0.checked_sub(saying.began) else { return true };
    library.prepare_mouth(&saying.line).is_some_and(|end| age < end)
}

/// A speaker need not have an animator. Run on saved games and on guests before posing the new tick.
pub(crate) fn advance(world: &mut World, library: &Library, tick: Tick) {
    let mut changes = Vec::new();
    for (actor, face) in world.all::<Face>() {
        if face.says.as_ref().is_some_and(|saying| !active(library, saying, tick)) {
            changes.push(actor);
        }
    }
    for actor in changes.drain(..) {
        assign(world, actor, None, false);
    }
    let stopped = |end: Option<u64>| end.is_some_and(|until| until <= tick.0);
    for (actor, line) in world.all::<SpokenLine>() {
        if stopped(line.until)
            || stopped(line.next_until)
            || line.next.as_ref().is_some_and(|(saying, _)| saying.began <= tick.0)
            || line.current.as_ref().is_some_and(|(saying, _)| !active(library, saying, tick))
        {
            changes.push(actor);
        }
    }
    for actor in changes {
        let Some(line) = world.remove::<SpokenLine>(actor) else { continue };
        if stopped(line.until) || stopped(line.next_until) {
            assign(world, actor, None, false);
        }
        if stopped(line.next_until) {
            continue;
        }
        let Some((saying, parent)) = line.next else { continue };
        if saying.began > tick.0 {
            // Keep the silence between the old stop and a replacement already on the way.
            world.insert(
                actor,
                SpokenLine { next: Some((saying, parent)), next_until: line.next_until, ..Default::default() },
            );
        } else if active(library, &saying, tick) {
            begin(world, library, actor, saying, parent);
            if let Some(until) = line.next_until {
                stop_at(world, actor, until);
            }
        } else {
            assign(world, actor, None, false);
        }
    }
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
        let speech = Speech::new(world, who, self.tick.0);
        self.told.said.push((self.told.sounds.len(), speech));
        let voice = self.speech(&file, sound::place_of(world, who));
        voice.by = Some(who);
        voice.follows = true;
        let figure = speech.actor;
        let saying = Saying { line: file, began: self.tick.0 };
        let Some(why) = begin(world, &self.base.library, figure, saying, figure != who) else { return };
        let who = world.label(who);
        let text = format!("{who} speaks `{line}` without moving the mouth because {why}");
        self.log(json!({"level": "info", "text": text}));
    }

    /// Whether the recording started by this speaker is still playing at this tick.
    /// A figure without a moving mouth speaks for the duration of its recording too.
    pub fn speaking(&self, world: &World, who: Entity) -> bool {
        let at = |actor| {
            let latest = latest(world, actor)?;
            let (by, word) = if latest.1.began <= self.tick.0 { latest } else { current(world, actor)? };
            Some((actor, by, word))
        };
        let part = figure(world, who);
        // A speaker can gain a body in the middle of a word that began without one.
        let heard = at(part).or_else(|| if who != part { at(who) } else { None });
        let Some((actor, by, saying)) = heard else { return false };
        by == who
            && saying.began <= self.tick.0
            && stop_tick(world, actor, saying.began).is_none_or(|end| self.tick.0 < end)
            && active(&self.base.library, saying, self.tick)
    }

    pub(crate) fn animate_speech(&mut self, world: &mut World) {
        advance(world, &self.base.library, self.tick);
    }
}

fn voice(world: &World, library: &Library, who: Entity, saying: &Saying, tick: Tick) -> Option<(Sound, Speech)> {
    let age = tick.0.checked_sub(saying.began)?;
    if !active(library, saying, tick) {
        return None;
    }
    let sound = Sound {
        by: Some(who),
        speech: true,
        follows: true,
        // Multiplication by a rounded tick length can seek one sample early, even at exactly the end.
        from: age as f64 / f64::from(Tick::RATE),
        ..Sound::new(&saying.line, sound::place_of(world, who))
    };
    Some((sound, Speech::new(world, who, saying.began)))
}

/// Only these voices start. Running the rest of Now::hear here would start unrelated sound sources.
fn enqueue(
    world: &World,
    library: &Library,
    tick: Tick,
    now: &mut sound::Now,
    sounds: &mut Vec<sound::Cue>,
    voices: Vec<(Sound, Speech)>,
) {
    let wanted = voices.into_iter().map(|(sound, speech)| (sound, Some(speech)));
    let cues = now.collect_cues(Some(world), tick, wanted, library, &mut Vec::new());
    // A previous word on this figure may have been queued for the very same picture.
    sounds.retain(sound::Cue::current);
    let available = 256usize.saturating_sub(sounds.len());
    sounds.extend(cues.into_iter().filter(sound::Cue::current).take(available));
}

/// A game can draw its own scene. Only look for speech in a saved world after accepting the
/// state, and only when there is exactly one. The same entity number can occur in two scenes.
pub(crate) fn with_world(game: &dyn crate::any::AnyGame, mut use_world: impl FnMut(Option<&World>)) {
    if let Some(world) = game.world() {
        return use_world(Some(world));
    }
    fn worlds(item: &dyn Reflect, visit: &mut dyn FnMut(&World)) {
        if let Some(any) = item.as_any() {
            if let Some(world) = any.downcast_ref::<World>() {
                visit(world);
            }
        } else if item.part_kind() != agentengine_reflect::Kind::Leaf {
            item.each_part(&mut |part| {
                if part.saved {
                    worlds(part.item, visit);
                }
            });
        }
    }
    // A reflected borrow lasts only for the visit. Count first without reading any components.
    let mut count = 0;
    worlds(game, &mut |_| count += 1);
    if count == 1 {
        worlds(game, &mut |world| use_world(Some(world)));
    } else {
        use_world(None);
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
    let mut voices = Vec::new();
    let mut waiting = BTreeMap::new();
    for actor in speakers(world) {
        let Some((who, saying)) = latest(world, actor) else { continue };
        // Older saves can still have the previous word on a root that gained an animated child.
        // Prefer the word on the mouth without rewriting the accepted state.
        let selected = figure(world, who);
        if selected != actor
            && current(world, selected).is_some_and(|(_, word)| saying.began <= word.began && word.began <= tick.0)
        {
            continue;
        }
        let playing = if tick.0 < saying.began {
            waiting.insert(actor, (who, saying.clone()));
            current(world, actor)
        } else {
            Some((who, saying))
        };
        if voices.len() < 256
            && let Some((by, line)) = playing
            && let Some(found) = voice(world, library, by, line, tick)
        {
            voices.push(found);
        }
    }
    enqueue(world, library, tick, now, sounds, voices);
    // Starting the previous word must not revoke a later word on the same figure.
    now.waiting = waiting;
}

/// A reliable change can arrive before the snapshot that reaches its tick. A save or recording
/// taken in between must still hear it once, even if the next picture comes several ticks late.
pub(crate) fn due(world: &World, library: &Library, tick: Tick, now: &mut sound::Now, sounds: &mut Vec<sound::Cue>) {
    let mut voices = Vec::new();
    now.waiting.retain(|&actor, (who, saying)| {
        if latest(world, actor) != Some((*who, &*saying)) {
            return false;
        }
        if tick.0 < saying.began {
            return true;
        }
        if voices.len() < 256
            && let Some(sound) = voice(world, library, *who, saying, tick)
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
    heard: BTreeMap<Entity, (Entity, Entity, Saying)>,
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
        for actor in speakers(world) {
            if let Some((who, saying)) = latest(world, actor) {
                let root =
                    world.parent(actor).filter(|p| roots.contains(p) && figure(world, *p) == actor).unwrap_or(who);
                self.heard.insert(root, (actor, who, saying.clone()));
            }
        }
    }

    pub(crate) fn present(
        &mut self,
        world: &mut World,
        library: &Library,
        tick: Tick,
        now: &mut sound::Now,
        sounds: &mut Vec<sound::Cue>,
    ) {
        advance(world, library, tick);
        if self.last.replace(tick) != Some(tick) {
            now.advance_cues(Some(world), tick);
            sounds.retain(sound::Cue::current);
        }
        if self.pending.is_empty() {
            return;
        }
        let mut voices = Vec::new();
        self.pending.retain(|&root| {
            let actor = figure(world, root);
            let next = latest(world, actor);
            let stopping = next.is_some_and(|(_, saying)| stop_tick(world, actor, saying.began).is_some());
            if let Some((who, saying)) = next {
                if tick.0 < saying.began {
                    if current(world, actor).is_none()
                        && let Some((part, ..)) = self.heard.remove(&root)
                    {
                        now.end_line(part);
                    }
                    return true;
                }
                if self
                    .heard
                    .get(&root)
                    .is_some_and(|(part, by, previous)| *part == actor && *by == who && previous == saying)
                {
                    return stopping;
                }
            }
            if let Some((part, ..)) = self.heard.remove(&root) {
                now.end_line(part);
            }
            if let Some((who, saying)) = next
                && let Some(sound) = voice(world, library, who, saying, tick)
            {
                self.heard.insert(root, (actor, who, saying.clone()));
                if voices.len() < 256 {
                    voices.push(sound);
                }
            }
            stopping
        });
        enqueue(world, library, tick, now, sounds, voices);
    }
}

#[cfg(feature = "multiplayer")]
pub(crate) fn encode(world: &World, root: Entity) -> Result<Vec<u8>> {
    use agentengine_net::{Wire, stream::put};
    let mut bytes = Vec::new();
    let actor = figure(world, root);
    // Verify the installed value even while presentation is still showing an earlier word.
    let saying = latest(world, actor).filter(|(_, saying)| stop_tick(world, actor, saying.began).is_none());
    saying.is_some().write(&mut bytes)?;
    if let Some((by, saying)) = saying {
        saying.began.write(&mut bytes)?;
        (actor != root && by == root).write(&mut bytes)?;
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
