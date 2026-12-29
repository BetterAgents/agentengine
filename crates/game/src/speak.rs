//! The recording and the movements of a speaking figure.
use crate::animation::{Animator, Face, Mouth, MouthHead, Saying};
use crate::figures::Figures;
use crate::library::Library;
use crate::{Sound, Step, sound};
use agentengine_assets::Kind;
use agentengine_core::{Fault, Result, Tick, closest, table::Problems};
#[cfg(feature = "multiplayer")]
use agentengine_net::{Wire, stream};
use agentengine_reflect::{Component, Reflect, json};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

pub(crate) const ENDING: &str = ".mouth.toml";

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

/// How a fault names the mouth file.
fn named(library: &Library, path: &str) -> String {
    #[cfg(feature = "mods")]
    if let Some(file) = library.mods().and_then(|layers| layers.file_of(path)) {
        return file;
    }
    #[cfg(not(feature = "mods"))]
    let _ = library;
    format!("assets/{path}")
}

/// The mouth files of mods that nobody can read. Such a mod is refused as a whole.
#[cfg(feature = "mods")]
pub(crate) fn check_layers(library: &Library) -> Vec<Fault> {
    let Some(layers) = library.mods() else { return Vec::new() };
    let files = layers.texts.iter().filter(|(path, _)| path.ends_with(ENDING));
    files.filter_map(|(path, text)| read(&named(library, path), text).err()).collect()
}

pub(crate) fn read(file: &str, text: &str) -> Result<(Mouth, MouthHead)> {
    let (mouth, head) = Mouth::read_with_head(file, text)?;
    if mouth.keys.is_empty() {
        let mut issues = Problems::default();
        issues.at("keys", "the mouth has no keys", "give it keys such as `0 aa, .2 sil`");
        if let Some(fault) = issues.faults(file, text).pop() {
            return Err(fault);
        }
    }
    Ok((mouth, head))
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
        let file = named(library, &path);
        let short = name.strip_prefix("sounds/").unwrap_or(name);
        let line = match recordings.get(name).map(Vec::as_slice) {
            Some([one]) => one.clone(),
            None if made().any(|sound| sound == short) && !library.is_sound(short) => short.to_owned(),
            Some(several) => {
                // That of a mod hides the others, also with another ending.
                let first = library.path(Kind::Sound, name).filter(|one| several.contains(one));
                first.ok_or_else(|| {
                    Fault::new(format!("several recordings have the same mouth file: {}", several.join(", ")))
                        .at(&file, 0)
                        .fix("give each recording and its mouth file a distinct name")
                })?
            }
            None => {
                let near = closest(name, recordings.keys().map(String::as_str));
                return Err(Fault::new(format!("there is no recording `{name}` for this mouth"))
                    .at(&file, 0)
                    .fix(format!("{near} put the mouth file beside its recording with the same name").trim()));
            }
        };
        let Some(text) = library.text(&path)? else { return Ok(()) };
        let (_, head) = read(&file, &text)?;
        #[cfg(feature = "mods")]
        if let Some(layers) = library.mods()
            && let Some(owner) = layers.without_text(Kind::Sound, &line, &path)
        {
            let cause =
                format!("warning: the mod `{owner}` replaces `{line}` and not the mouth, which follows another voice");
            let fix = format!("run `agentengine mouths` for the recording in the mod, which writes its own `{path}`");
            return Err(Fault::new(cause).at(&file, 0).fix(fix));
        }
        let mut issues = Problems::default();
        if let Some(expected) = head.sound {
            if !recordings.contains_key(name) {
                issues.at(
                    "sound",
                    format!("`{line}` is made by the engine and has no source file"),
                    "remove `sound` to keep the keys written by hand",
                );
            } else if let Some((source, actual)) = library.source_hash(Kind::Sound, &line)? {
                if expected != actual {
                    issues.at(
                        "sound",
                        format!("the mouth is out of date for `{line}`"),
                        format!("run `agentengine mouths {source}` again, or remove `sound` to keep hand edits"),
                    );
                } else if head.text.is_none() {
                    issues.at(
                        "sound",
                        format!("the mouth for `{line}` does not say which words it was made for"),
                        format!("run `agentengine mouths {source} --text \"...\"` with the words of the line"),
                    );
                }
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
            let (mouth, _) = read(&named(library, &path), &text)?;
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

/// Who moves for this entity: itself, or its first child with an animation.
pub(crate) fn figure(world: &World, speaker: Entity) -> Entity {
    std::iter::once(speaker)
        .chain(world.children(speaker).iter().copied())
        .find(|&part| world.has::<Animator>(part))
        .unwrap_or(speaker)
}

/// A recording from its first tick to the one on which it is over.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub(crate) struct Spoken {
    pub line: String,
    pub began: u64,
    pub until: u64,
}

/// What an entity says, kept where `say` was called. Its voice and the mouth of its figure both follow from this and
/// from nothing else: after a step, a load and a rewind, and for a guest.
#[derive(Clone, Debug, PartialEq, Component, Reflect)]
pub(crate) struct SpokenLine {
    pub last: Spoken,
    /// The one that it has replaced. A guest hears of the new one while it still shows an earlier tick.
    pub before: Option<Spoken>,
}

/// An ended line stays for so many ticks, because a guest that shows an earlier one still needs its end.
const KEPT: u64 = Tick::RATE as u64;

impl SpokenLine {
    pub fn at(&self, tick: Tick) -> Option<&Spoken> {
        let mut lines = std::iter::once(&self.last).chain(&self.before);
        lines.find(|line| line.began <= tick.0 && tick.0 < line.until)
    }
    fn end(&mut self, tick: Tick) {
        for line in std::iter::once(&mut self.last).chain(&mut self.before) {
            if line.began <= tick.0 {
                line.until = line.until.min(tick.0);
            }
        }
    }
}

/// Everybody who speaks at this tick.
pub(crate) fn speakers(world: &World, tick: Tick) -> impl Iterator<Item = (Entity, &Spoken)> {
    world.all::<SpokenLine>().filter_map(move |(who, own)| Some((who, own.at(tick)?)))
}

/// Which world a line was said in, for the rest of the tick. A new level in its place has the same one.
fn home(world: &World) -> usize {
    std::ptr::from_ref(world).addr()
}

/// A line that `say` has begun in this tick, as a sound of its own if the engine does not see the world of the speaker.
/// In the one that it sees the record begins the voice, or nothing does because the speaker is gone again.
pub(crate) fn unseen(world: Option<&World>, (sound, said_in): (Sound, usize)) -> Option<Sound> {
    if world.is_some_and(|world| home(world) == said_in && available::<SpokenLine>(world)) {
        return None;
    }
    Some(Sound { by: None, follows: false, ..sound })
}

/// The game may have a component of its own with this name. Leave that alone.
fn available<T: Component>(world: &World) -> bool {
    !world.types().contains(T::NAME) || crate::brief::is_known(world.types(), T::NAME)
}

fn has_keys(library: &Library, line: &str) -> bool {
    library.prepare_mouth(line);
    library.figures().mouth(line).is_some()
}

/// Why the mouth of a figure stays still during this line, if it does.
fn stays_still(world: &World, library: &Library, figure: Entity, line: &str) -> Option<String> {
    let own = world.get::<Animator>(figure);
    if !own.is_some_and(|own| library.figures_of(world).can_speak(&own.model, &own.graph)) {
        return Some("the figure has no face with a movable mouth".into());
    }
    if !has_keys(library, line) {
        let stem = stem(line);
        return Some(if stem == line {
            format!("there is no `assets/{line}{ENDING}`. Write one with keys such as `keys = \"0 aa, .2 sil\"`")
        } else {
            format!(
                "there is no `assets/{stem}{ENDING}`. Make it with `agentengine mouths assets/{line} --text \"...\"` and the \
                 words of the line"
            )
        });
    }
    (!available::<Face>(world)).then(|| "the game has its own `face` component".into())
}

/// Move the mouths to this tick. The figure is looked up each time, so a speaker can get another body in a word.
pub(crate) fn advance(world: &mut World, library: &Library, tick: Tick) {
    let over = |own: &SpokenLine| own.last.until.saturating_add(KEPT) <= tick.0;
    let over: Vec<_> = world.all::<SpokenLine>().filter(|(_, own)| over(own)).map(|(who, _)| who).collect();
    for who in over {
        world.remove::<SpokenLine>(who);
    }
    // Two that have come to share a figure have one mouth. It belongs to whoever began last.
    let mut mouths = BTreeMap::<Entity, (Entity, Saying)>::new();
    let mut silent = Vec::new();
    for (who, line) in speakers(world, tick) {
        let figure = figure(world, who);
        if mouths.get(&figure).is_some_and(|(_, other)| other.began > line.began) {
            silent.push(who);
            continue;
        }
        let saying = Saying { line: line.line.clone(), began: line.began };
        silent.extend(mouths.insert(figure, (who, saying)).map(|(other, _)| other));
    }
    for who in silent {
        world.get_mut::<SpokenLine>(who).into_iter().for_each(|own| own.end(tick));
    }
    // A face that is there keeps its line, even while the figure has no graph that could move it.
    mouths.retain(|figure, (_, saying)| {
        let line = &saying.line;
        if world.has::<Face>(*figure) {
            has_keys(library, line)
        } else {
            stays_still(world, library, *figure, line).is_none()
        }
    });
    let says = |figure: Entity| mouths.get(&figure).map(|(_, saying)| saying);
    let old = world.all::<Face>().filter(|(figure, face)| face.says.as_ref() != says(*figure));
    for figure in old.map(|(figure, _)| figure).collect::<Vec<_>>() {
        world.get_mut::<Face>(figure).into_iter().for_each(|face| face.says = says(figure).cloned());
    }
    for (figure, (_, saying)) in mouths {
        if !world.has::<Face>(figure) {
            world.insert(figure, Face { says: Some(saying), ..Face::default() });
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

    /// Speak a recording: `step.say(&mut self.world, guard, "halt")`. The voice comes from the entity and moves with it,
    /// the music makes room, and the mouth of its figure, or of its animated child, follows the keys of
    /// `halt.mouth.toml`, which `agentengine mouths` makes. The log tells if the mouth stays still, and why. With several
    /// takes, give the name of the one to play.
    ///
    /// The voice keeps time with the ticks: it waits while the game is held, and with [`Game::speed`](crate::Game::speed)
    /// it is slower and deeper, or faster and higher. It stops when its speaker is despawned or the level changes.
    ///
    /// The next line of the same figure takes the place of this one, and [`hush`](Self::hush) ends it. After a load or a
    /// rewind both voice and mouth go on in the middle of the word, and so they do for the guests
    /// of a root with `plan.prefab(..).speech()`. For that the game has to give its world through
    /// [`Game::world`](crate::Game::world) and `world_mut`. In any other world the voice plays once, does not go on after
    /// a load, and nothing can end it.
    pub fn say(&mut self, world: &mut World, who: Entity, line: &str) {
        if !world.contains(who) {
            return self.fault(
                Fault::new(format!("nobody says `{line}`: the speaker is not in this world"))
                    .fix("name an entity that is still there, and give the world that it is in"),
            );
        }
        let file = match recording(&self.base.library, line) {
            Ok(file) => file,
            Err(fault) => return self.fault(fault),
        };
        let figure = figure(world, who);
        // One figure has one mouth, whether the line was given to it or to what it belongs to.
        let above = world.parent(figure).filter(|&above| self::figure(world, above) == figure);
        for one in [Some(who), Some(figure), above].into_iter().flatten() {
            self.hush(world, one);
        }
        // The library has told what is wrong with the file.
        let Some(length) = self.base.library.prepare_mouth(&file) else { return };
        if let Some(why) = stays_still(world, &self.base.library, figure, &file) {
            let text = format!("{} speaks `{line}` without moving the mouth because {why}", world.label(who));
            self.log(json!({"level": "info", "text": text}));
        }
        let place = sound::place_of(world, who);
        let sound = Sound { by: Some(who), speech: true, follows: true, ..Sound::new(&file, place) };
        self.told.said.push((sound, home(world)));
        if available::<SpokenLine>(world) {
            let began = self.tick.0;
            let before = world.remove::<SpokenLine>(who);
            let before = before.and_then(|own| if own.last.began < began { Some(own.last) } else { own.before });
            let last = Spoken { line: file, began, until: began + length };
            world.insert(who, SpokenLine { last, before });
        }
    }

    /// End the line that this entity [says](Self::say), if there is one: the voice stops, and the mouth closes.
    pub fn hush(&mut self, world: &mut World, who: Entity) {
        self.told.said.retain(|(sound, _)| sound.by != Some(who));
        if self.speaking(world, who)
            && let Some(own) = world.get_mut::<SpokenLine>(who)
        {
            own.end(self.tick);
        }
    }

    /// Whether the recording that this entity [says](Self::say) still plays in this tick, with or without a mouth.
    pub fn speaking(&self, world: &World, who: Entity) -> bool {
        world.get::<SpokenLine>(who).is_some_and(|own| own.at(self.tick).is_some())
    }

    pub(crate) fn animate_speech(&mut self, world: &mut World) {
        advance(world, &self.base.library, self.tick);
    }
}

/// Whose line a guest gets for a root: its own or that of its animated child. Only one of them can still go on, and that
/// one ends last. Of two that end together, the one that began first has something to be heard.
#[cfg(feature = "multiplayer")]
pub(crate) fn speaker(world: &World, root: Entity) -> Entity {
    let part = figure(world, root);
    let end = |who| world.get::<SpokenLine>(who).map(|own| (own.last.until, std::cmp::Reverse(own.last.began)));
    if end(part) > end(root) { part } else { root }
}

#[cfg(feature = "multiplayer")]
impl Wire for Spoken {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        self.began.write(out)?;
        self.until.write(out)?;
        stream::put(out, self.line.as_bytes())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let (began, until) = (u64::read(bytes)?, u64::read(bytes)?);
        let line = std::str::from_utf8(stream::get(bytes)?).map_err(|_| stream::malformed())?;
        Ok(Self { line: line.into(), began, until })
    }
    fn schema() -> String {
        "Spoken{began:u64,until:u64,length:u16,line:utf8}".into()
    }
}

#[cfg(feature = "multiplayer")]
impl Wire for SpokenLine {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        self.last.write(out)?;
        self.before.write(out)
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        Ok(Self { last: Spoken::read(bytes)?, before: Option::read(bytes)? })
    }
    fn schema() -> String {
        format!("SpokenLine{{last:{0},before:Option<{0}>}}", Spoken::schema())
    }
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
