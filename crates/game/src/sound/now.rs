//! What can be heard at the moment, for the loudspeaker and for somebody who has none.
use super::ear::{Heard, is_everywhere};
use super::motion::{Flight, Motion, Moving};
use super::names::{Turns, find, is_own, lasting};
use super::rays::Rays;
use super::response::{self, Model};
use super::score::{Score, Tune, VOLUME};
use super::space::{Answer, Around, Box3, Whose};
use super::trace::{Info, Survey, Target, survey};
use super::ways::{Paths, Route, Shared};
use super::{Ear, EchoMode, Hearing, Music, Room, SoundSource};
use crate::game::{Place, Sound, Told};
use crate::inspect::round;
use crate::library::Library;
use crate::speak::speakers;
use agentengine_audio::ROOMS;
use agentengine_core::{Fault, Tick, Vec2, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_world::{Entity, Transform, Transform2, World};
use std::cell::{Cell, OnceCell, Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::{Rc, Weak};

/// So many ticks after its beginning a short sound still counts as one of the moment.
const RECENT: u64 = 60;

/// Where the sounds of an entity come from. An entity without a place takes that of the one that it belongs to.
pub fn place_of(world: &World, entity: Entity) -> Place {
    let mut above = Some(entity);
    while let Some(one) = above {
        if world.has::<Transform>(one) {
            return Place::At(world.global(one).origin);
        }
        if world.has::<Transform2>(one) {
            return Place::Flat(flat(world, one));
        }
        above = world.parent(one);
    }
    Place::Everywhere
}
fn flat(world: &World, entity: Entity) -> Vec2 {
    let mut at = Vec2::ZERO;
    let mut above = Some(entity);
    while let Some(one) = above {
        if let Some(place) = world.get::<Transform2>(one) {
            at = place.matrix() * at;
        }
        above = world.parent(one);
    }
    at
}

/// The sound that an entity makes all the time.
pub fn source(world: &World, entity: Entity, source: &SoundSource) -> Sound {
    Sound {
        volume: source.volume,
        pitch: source.pitch,
        range: source.range,
        by: Some(entity),
        follows: source.repeat,
        ..Sound::new(&source.file, place_of(world, entity))
    }
}

/// Shared by inspection, queued sounds and the loudspeaker. The mixer only gets the value.
pub(super) type Following = Rc<Cell<Place>>;

/// The voice of a spoken line. It can wait several ticks for its first picture.
#[derive(Debug)]
pub(super) struct Line {
    file: String,
    began: u64,
    /// The end of the recording, as long as nobody cuts it short.
    until: u64,
    place: Following,
    /// In ticks. None once nobody says it any more.
    age: Cell<Option<u64>>,
    /// It has ended before its time.
    cut: Cell<bool>,
}

impl Line {
    /// Whether nobody says it any more: it is over, was hushed or replaced, or the state is another one.
    pub fn ended(&self) -> bool {
        self.age.get().is_none()
    }
    /// Whether the voice has to stop. One that has come to its end finishes the last samples by itself.
    pub fn cut(&self) -> bool {
        self.cut.get()
    }
    pub fn offset(&self) -> Option<f64> {
        self.age.get().map(|age| age as f64 / f64::from(Tick::RATE))
    }
}

fn follow(world: Option<&World>, entity: Entity, place: &Weak<Cell<Place>>) -> bool {
    let Some(place) = place.upgrade() else { return false };
    let Some(world) = world.filter(|world| world.contains(entity)) else { return false };
    place.set(place_of(world, entity));
    true
}

/// A short sound that begins, for the loudspeaker.
#[derive(Clone, Debug)]
pub struct Cue {
    pub sound: Sound,
    /// Which of its files it is this time, or its name.
    pub file: String,
    pub(super) following: Option<Following>,
    /// Not for a line: its voice gets one when it begins, and until then the line itself tells whether it is current.
    pub(super) flight: Option<Flight>,
    /// Shared with the loudspeaker, never sent to the mixer.
    pub(super) line: Option<Rc<Line>>,
}
impl Cue {
    /// One of the interface.
    pub fn plain(sound: Sound, library: &Library) -> Self {
        let file = lasting(&sound.name, None, library);
        Self { sound, file, following: None, flight: None, line: None }
    }

    /// Whether it is the voice of a spoken line. Everybody has one at most, and it may wait but never get lost.
    pub(crate) fn is_line(&self) -> bool {
        self.line.is_some()
    }
    pub(crate) fn current(&self) -> bool {
        self.line.as_ref().is_none_or(|line| !line.ended())
    }
}

/// What a tick has asked of the music.
#[derive(Clone, Copy, Default)]
pub struct Asked<'a> {
    pub music: Option<&'a Option<String>>,
    pub heat: Option<f32>,
    pub stingers: &'a [String],
}

/// A named response in a slot of the mixer.
struct Playing {
    whose: Whose,
    name: String,
    model: Model,
}

/// A sound as somebody hears it. `inspect` tells it and the overlay draws it, so that both say the same.
pub(crate) struct Sounding {
    pub name: String,
    /// The entity, or nothing.
    pub by: String,
    /// Whether it goes on, or how long ago it began.
    when: Option<(&'static str, Value)>,
    /// Where it is.
    pub place: Place,
    /// From where it arrives, if that is somewhere else.
    from: Option<Vec3>,
    pub heard: Heard,
    pub loud: f64,
    /// Why nobody hears it.
    pub silent: Option<String>,
    /// It is silent because it is out of its range.
    pub far: bool,
    /// What is left after its volume, the distance, the way with its walls, and what the player has set.
    parts: [f64; 4],
    /// How far it is heard, if not everywhere.
    range: Option<f32>,
    pub moving: Option<Moving>,
    /// No ray was left for it yet.
    pub pending: bool,
    pub wall: f32,
    pub route: Option<Route>,
    mesh: bool,
}

impl Sounding {
    fn told(&self, world: Option<&World>) -> Value {
        let mut entry = json!({"sound": self.name, "loud": round(self.loud, 3)});
        if let Some(silent) = &self.silent {
            entry["silent"] = silent.as_str().into();
        } else {
            // Short, or the table of `agentengine inspect` falls apart. A part that is missing is 0.
            for (key, part) in ["volume", "distance", "way", "settings"].into_iter().zip(self.parts) {
                let db = 20. * part.log10();
                let db = if db > -9.95 { json!(round(db, 1)) } else { json!(db.round() as i64) };
                if db != 0. {
                    entry["db"][key] = db;
                }
            }
        }
        let place = |at: Vec3| json!(at.to_array().map(|x| round(x.into(), 2)));
        if let Some(moving) = &self.moving {
            entry["pitch"] = json!(round(moving.pitch.into(), 3));
            entry["speed"] = json!(round(moving.speed.into(), 2));
            entry["late"] = json!(round(moving.late.into(), 3));
            if let Some(at) = self.from {
                entry["from"] = place(at);
            }
        }
        if self.pending {
            entry["pending"] = true.into();
        }
        if let Some(route) = &self.route {
            let via: Vec<_> = route.via.iter().flatten().filter_map(|id| world.map(|w| w.label(*id))).collect();
            entry["via"] = match via.as_slice() {
                [] if self.mesh => "mesh".into(),
                [] => "gap".into(),
                [one] => one.as_str().into(),
                _ => json!(via),
            };
            entry["from"] = place(route.from);
            entry["way"] = json!(round(route.length.into(), 2));
            entry["detour"] = json!(round(route.detour.into(), 2));
            entry["open"] = json!(round(route.open.into(), 2));
            entry["loss"] = json!(route.loss.map(|db| round(db.into(), 2)));
        } else if self.wall > 0.02 {
            entry["muffled"] = json!(round(self.wall.into(), 2));
        }
        if !self.by.is_empty() {
            entry["by"] = self.by.as_str().into();
        }
        if let Some(distance) = self.heard.distance {
            entry["distance"] = json!(round(distance, 2));
            entry["side"] = match self.heard.side {
                side if side < -0.15 => "left".into(),
                side if side > 0.15 => "right".into(),
                _ => "middle".into(),
            };
        }
        if let Some(range) = self.range {
            entry["range"] = json!(round(range.into(), 2));
        }
        if let Some((name, value)) = &self.when {
            entry[*name] = value.clone();
        }
        entry
    }
}

/// Why nobody hears a file that cannot be played, in a line. The log has all of the advice.
fn missing(fault: &Fault) -> String {
    let near = fault.fix.split("; or ").next().filter(|near| near.starts_with("did you mean"));
    near.map_or_else(|| fault.cause.clone(), |near| format!("{}, {near}", fault.cause))
}

/// Whether the volume of a kind of sounds is 0. The player sets it, or the game.
fn turned_off(all_of_it: f64, own: f64, kind: &str) -> Option<String> {
    let kind = if all_of_it <= 0. { "everything" } else { kind };
    (all_of_it * own <= 0.).then(|| format!("the settings have the volume of {kind} at 0"))
}

/// Not a part of the state: it only looks at that.
#[derive(Default)]
pub struct Now {
    /// The speaker publishes its picture here. Inspect can only read it.
    pub(super) paths: Shared,
    /// Graph validation and on-demand answers without a speaker. An inspector
    /// must never advance live probes or snap a voice to the end of its glide.
    preview: Shared,
    /// Another one for each world and each cut of the ear. What the rooms have heard before it is gone.
    room_world: OnceCell<Rc<()>>,
    /// The rooms and names of the responses that the mixer has taken into its slots. `None` without a speaker.
    responses: RefCell<Option<[Option<Playing>; ROOMS]>>,
    /// How much is heard of each slot that has the echo of the scene. `None` without a speaker.
    pub(super) echoes: RefCell<Option<[Option<(f32, Info)>; ROOMS]>>,
    /// By how many dB voice chat lowers the music now, and the setting that says so. `None` without a speaker.
    pub(crate) lowered: Cell<Option<(f32, &'static str)>>,
    /// The loops that found no free voice in the last picture. Those that nobody would hear anyway are among them.
    pub(super) unvoiced: RefCell<Vec<Entity>>,
    /// Only while the scene asks for motion or the time sound takes.
    pub motion: Option<Box<Motion>>,
    /// Every sound on its way holds this weakly. Another world drops it.
    scene: Rc<()>,
    /// Whether any individual source asks for Doppler, by component version.
    source_motion: (u64, bool),
    /// The entities whose [`SoundSource`] plays, with its file.
    playing: BTreeMap<Entity, String>,
    /// Whose loop has begun since the last picture. Only that takes time to arrive.
    pub(super) begun: RefCell<BTreeSet<Entity>>,
    /// Whether a tick of this world was heard. What its first one finds has sounded before.
    runs: bool,
    recent: VecDeque<(Tick, String, Cue)>,
    /// One place per moving entity, only while somebody can still hear it.
    followers: BTreeMap<Entity, Weak<Cell<Place>>>,
    /// The spoken line of each entity whose voice has begun, also when nobody listens.
    lines: BTreeMap<Entity, Rc<Line>>,
    turns: Turns,
    /// What the scene wants to be played, or else the code.
    pub tune: Option<Tune>,
    asked: Option<String>,
    heat: f32,
    /// Files that are known to exist, or not.
    looked: BTreeSet<String>,
    library: u32,
}

impl Now {
    /// Only `cut_all`, a load or another world ends it early.
    pub(super) fn flight(&self) -> Flight {
        Flight::new(&self.scene)
    }

    pub(crate) fn source_motion(&mut self, world: Option<&World>) -> bool {
        let Some(world) = world else { return false };
        let version = world.version::<SoundSource>();
        if self.source_motion.0 != version {
            let active = world.all::<SoundSource>().any(|(_, own)| {
                own.plays() && !is_everywhere(own.range) && own.doppler.is_some_and(|strength| strength > 0.)
            });
            self.source_motion = (version, active);
        }
        self.source_motion.1
    }

    /// A following sound can outlast both the tick which asked for it and
    /// the short list in inspect. Its last listener owns the last reference.
    pub(super) fn followed(&self) -> impl Iterator<Item = Entity> + '_ {
        self.followers.iter().filter_map(|(&who, place)| (place.strong_count() > 0).then_some(who))
    }

    pub(super) fn room_world(&self) -> Weak<()> {
        Rc::downgrade(self.room_world.get_or_init(Rc::default))
    }

    /// The speaker tells what the mixer has accepted, and nothing that it has only asked for.
    pub(super) fn accepted(&self, slot: usize, response: Option<(Whose, &str, Model)>) {
        let mut slots = self.responses.borrow_mut();
        let own = &mut slots.get_or_insert_default()[slot];
        match (own, response) {
            (Some(own), Some((whose, name, model))) if own.whose == whose && own.name == name => own.model = model,
            (own, new) => *own = new.map(|(whose, name, model)| Playing { whose, name: name.to_owned(), model }),
        }
    }

    /// Edits can move entities even while the game is paused.
    pub fn refresh_followers(&self, world: Option<&World>) {
        for (entity, place) in &self.followers {
            follow(world, *entity, place);
        }
    }

    /// The next world can reuse every entity number. Leave old sounds at their last place.
    pub fn leave_world(&mut self) {
        self.motion = None;
        self.begun.get_mut().clear();
        self.runs = false;
        self.scene = Rc::default();
        self.followers.clear();
        self.unvoiced.get_mut().clear();
        self.room_world = OnceCell::new();
        *self.responses.get_mut() = None;
        *self.echoes.get_mut() = None;
        self.forget_paths();
    }

    /// After a tick: a cut of the ear or its camera ends the echo, but no sound that is on its way.
    pub(crate) fn follow_cuts(&mut self, world: &World, hearing: Option<Hearing>, told: &Told) {
        if super::motion::cuts_ear(world, hearing.and_then(|hearing| hearing.ear), told) {
            self.room_world = OnceCell::new();
        }
    }

    /// After a jump to another moment the same line begins again at another place in its recording.
    pub(crate) fn end_lines(&mut self) {
        for line in std::mem::take(&mut self.lines).into_values() {
            line.age.set(None);
            line.cut.set(true);
        }
    }

    /// Let the voices follow what the world says is spoken, after a tick, a load, a rewind or a picture of a guest. One
    /// that nobody says any more ends, and one that does not play yet begins as far in as it is.
    pub(crate) fn speak(&mut self, world: Option<&World>, tick: Tick, told: &mut Vec<Value>) -> Vec<Cue> {
        self.pass(world, tick);
        let Some(world) = world else {
            self.end_lines();
            return Vec::new();
        };
        let mut new: BTreeMap<_, _> = speakers(world, tick).collect();
        self.lines.retain(|who, line| {
            let goes_on = new.get(who).is_some_and(|now| now.began == line.began && now.line == line.file);
            line.age.set(goes_on.then(|| tick.0 - line.began));
            if goes_on {
                new.remove(who);
                // A cut has forgotten who moves, but here the speaker is still the same.
                self.followers.entry(*who).or_insert_with(|| Rc::downgrade(&line.place));
            } else {
                line.cut.set(tick.0 < line.until);
            }
            goes_on
        });
        let mut cues = Vec::with_capacity(new.len());
        for (who, now) in new {
            let age = tick.0 - now.began;
            let sound = Sound {
                by: Some(who),
                speech: true,
                follows: true,
                // Multiplication by a rounded tick length can seek one sample early, even at exactly the end.
                from: age as f64 / f64::from(Tick::RATE),
                ..Sound::new(&now.line, Place::Everywhere)
            };
            let line = Rc::new(Line {
                file: now.line.clone(),
                began: now.began,
                until: now.until,
                place: self.following(world, who),
                age: Cell::new(Some(age)),
                cut: Cell::new(false),
            });
            self.lines.insert(who, line.clone());
            cues.push(self.cue(Some(world), tick, (sound, now.line.clone()), Some(line), told));
        }
        cues
    }

    pub(crate) fn forget_paths(&mut self) {
        *self.paths.get_mut() = None;
        *self.preview.get_mut() = None;
    }

    /// The places used by the next inspection, including followers that
    /// have moved while paused or kept the last place of a removed entity.
    fn preview_places<'a>(&'a self, world: Option<&'a World>) -> impl Iterator<Item = (Entity, Place)> + 'a {
        let loops = world.into_iter().flat_map(|world| {
            world
                .all::<SoundSource>()
                .filter(|(_, sound)| sound.repeat && sound.plays())
                .map(move |(entity, _)| (entity, place_of(world, entity)))
        });
        let following = self
            .recent
            .iter()
            .filter(|(_, _, cue)| cue.current())
            .filter_map(|(_, _, cue)| Some((cue.sound.by?, cue.following.as_ref()?.get())));
        loops.chain(following)
    }

    /// The loudspeaker hears an interpolated camera. Keep that listener and
    /// its answers together, even when the inspector sees the exact tick.
    /// Only a headless preview is computed for the inspector's own camera.
    fn picture<'a>(&self, around: &Around<'a>) -> (Around<'a>, Option<Ref<'_, Paths>>) {
        let live = self.paths.borrow();
        if live.is_some() {
            let current =
                Ref::filter_map(live, |cache| cache.as_deref().filter(|p| p.current && p.hearing == around.hearing()))
                    .ok();
            let ear = current.as_ref().map_or(around.ear, |paths| paths.ear);
            return (Around { ear, ..*around }, current);
        }
        let preview = Ref::filter_map(self.preview.borrow(), |cache| {
            cache.as_deref().filter(|p| p.fresh(around, self.preview_places(around.world)))
        })
        .ok();
        (*around, preview)
    }

    /// Bad marks are reported through the same log as bad sound names, even
    /// when there is no device or the game is being tested without a window.
    pub(crate) fn openings(&self, around: &Around, map: Option<&crate::Map>) -> Vec<Fault> {
        let ear = match around.ear {
            Ear::Nowhere
                if around
                    .world
                    .is_some_and(|w| w.first::<Transform2>().is_some() && w.first::<Transform>().is_none()) =>
            {
                Ear::Flat { center: Vec2::ZERO, height: 12. }
            }
            Ear::Nowhere => Ear::Space(agentengine_core::Transform3D::IDENTITY),
            ear => ear,
        };
        let around = Around { ear, ..*around };
        let mut cache = self.preview.borrow_mut();
        let paths = cache.get_or_insert_with(Box::default);
        paths.prepare(&Rays::limited(&around, &Cell::new(0), 0), &around.rooms());
        paths.doors.take_faults(map)
    }

    /// After a jump to another moment: what plays there is not new.
    pub fn jump(&mut self, world: Option<&World>) {
        self.recent.clear();
        self.leave_world();
        self.turns = Turns::default();
        self.playing = world.map(playing).unwrap_or_default();
    }

    /// After each tick. Returns what begins, spoken lines first, with the sounds of entities that are new, and what the log
    /// should tell.
    pub fn hear(
        &mut self,
        world: Option<&World>,
        tick: Tick,
        mut sounds: Vec<Sound>,
        asked: Asked,
        library: &Library,
    ) -> (Vec<Cue>, Vec<Value>) {
        if let Some(paths) = self.preview.get_mut() {
            paths.current = false;
        }
        let mut told = Vec::new();
        if let Some(music) = asked.music {
            self.asked.clone_from(music);
        }
        self.heat = asked.heat.map_or(self.heat, |heat| if heat.is_finite() { heat.clamp(0., 1.) } else { 0. });
        let tune = match world.and_then(|world| world.first::<Music>()) {
            Some((_, music)) => Tune::of(music),
            None => self.asked.clone().map(|name| Tune { heat: self.heat, ..Tune::new(name) }),
        };
        let name = |tune: &Option<Tune>| tune.as_ref().map(|tune| tune.name.clone());
        if name(&tune) != name(&self.tune) {
            told.push(json!({"level": "debug", "music": name(&tune)}));
        }
        self.tune = tune;
        told.extend(asked.stingers.iter().map(|name| json!({"level": "debug", "stinger": name})));
        if let Some(world) = world
            && !self.is_same(world)
        {
            let now = playing(world);
            for (entity, file) in now.iter().filter(|(entity, file)| self.playing.get(entity) != Some(file)) {
                let Some(own) = world.get::<SoundSource>(*entity) else { continue };
                let sound = source(world, *entity, own);
                if own.repeat {
                    let mut event = event(&sound, &world.label(*entity));
                    event["goes_on"] = true.into();
                    told.push(event);
                    if self.runs && self.motion.is_some() {
                        self.begun.get_mut().insert(*entity);
                    }
                } else {
                    debug_assert_eq!(sound.name, *file);
                    sounds.push(sound);
                }
            }
            for (entity, file) in self.playing.iter().filter(|(entity, _)| !now.contains_key(entity)) {
                let name = if world.contains(*entity) { world.label(*entity) } else { "an entity that is gone".into() };
                told.push(json!({"level": "debug", "sound": file, "by": name, "ends": true}));
            }
            self.begun.get_mut().retain(|entity| now.contains_key(entity));
            self.playing = now;
        }
        self.runs = true;
        let mut cues = self.speak(world, tick, &mut told);
        for sound in sounds {
            let file = self.turns.next(&sound.name, library);
            if sound.from > 0. && duration(&file, library).is_some_and(|end| sound.from >= end) {
                continue;
            }
            cues.push(self.cue(world, tick, (sound, file), None, &mut told));
        }
        (cues, told)
    }

    /// Forget what has long begun, and move what follows somebody.
    fn pass(&mut self, world: Option<&World>, tick: Tick) {
        if let Some(motion) = self.motion.as_deref() {
            // One that is late is still to come when its time in the list would be over.
            self.recent.retain(|(at, _, cue)| {
                let late = if cue.flight.is_some() { motion.ticks(cue.sound.place) } else { 0 };
                at.0 + RECENT + late > tick.0
            });
        } else {
            while self.recent.front().is_some_and(|(at, ..)| at.0 + RECENT <= tick.0) {
                self.recent.pop_front();
            }
        }
        // Several ticks can pass before the next picture, and a voice can outlast `recent`.
        if !self.followers.is_empty() {
            self.followers.retain(|entity, place| follow(world, *entity, place));
        }
    }

    /// The place that all sounds of an entity share while they follow it.
    fn following(&mut self, world: &World, entity: Entity) -> Following {
        self.followers.get(&entity).and_then(Weak::upgrade).unwrap_or_else(|| {
            let place = Rc::new(Cell::new(place_of(world, entity)));
            self.followers.insert(entity, Rc::downgrade(&place));
            place
        })
    }

    fn cue(
        &mut self,
        world: Option<&World>,
        tick: Tick,
        (mut sound, file): (Sound, String),
        line: Option<Rc<Line>>,
        told: &mut Vec<Value>,
    ) -> Cue {
        let by = sound.by.zip(world).filter(|(entity, world)| world.contains(*entity));
        let following = by.filter(|_| sound.follows).map(|(entity, world)| self.following(world, entity));
        if let Some(place) = &following {
            sound.place = place.get();
        }
        let by = by.map(|(entity, world)| world.label(entity)).unwrap_or_default();
        let delayed = line.is_none() && self.motion.as_deref().is_some_and(|motion| motion.delayed(&sound));
        let flight = delayed.then(|| self.flight());
        let cue = Cue { file, sound, following, flight, line };
        let mut event = event(&cue.sound, &by);
        if cue.file != cue.sound.name {
            event["file"] = cue.file.as_str().into();
        }
        told.push(event);
        self.recent.push_back((tick, by, cue.clone()));
        cue
    }

    /// Whether nothing has begun or ended, as in most ticks.
    fn is_same(&self, world: &World) -> bool {
        let mut count = 0;
        world.all::<SoundSource>().filter(|(_, own)| own.plays()).all(|(entity, own)| {
            count += 1;
            self.playing.get(&entity) == Some(&own.file)
        }) && count == self.playing.len()
    }

    /// Files that are named and do not exist or cannot be read, each once.
    pub fn problems(
        &mut self,
        world: Option<&World>,
        sounds: &[Cue],
        stingers: &[String],
        library: &Library,
    ) -> Vec<Fault> {
        if self.library != library.version() {
            self.library = library.version();
            self.looked.clear();
        }
        let short = sounds.iter().map(|cue| (&cue.sound.name, cue.sound.by));
        let long = self.playing.iter().map(|(entity, file)| (file, Some(*entity)));
        let mut faults = Vec::new();
        if let Some(tune) = &self.tune {
            let score = |looked: &mut BTreeSet<String>, faults: &mut Vec<Fault>| {
                // Another key than the sound of this name.
                let new = looked.insert(format!("music {}", tune.name));
                let score = if new || !stingers.is_empty() { Score::read(&tune.name, library) } else { return None };
                score
                    .map_err(|all| {
                        if new {
                            faults.extend(all)
                        }
                    })
                    .ok()
                    .map(|score| score.piece())
            };
            let piece = score(&mut self.looked, &mut faults);
            for name in stingers {
                let known = piece.as_ref().is_some_and(|piece| piece.stingers.contains_key(name));
                if !known && self.looked.insert(format!("stinger {name}")) && find(name, library).is_err() {
                    let known = piece.iter().flat_map(|piece| piece.stingers.keys()).map(String::as_str);
                    let advice = agentengine_reflect::closest(name, known);
                    let fix =
                        format!("write it below `[stingers]` of `assets/music/{}.toml`, or name a file", tune.name);
                    let fix = if advice.is_empty() { fix } else { format!("{advice}; or {fix}") };
                    faults.push(Fault::new(format!("the music `{}` has no stinger `{name}`", tune.name)).fix(fix));
                }
            }
        }
        for (file, by) in short.chain(long) {
            if self.looked.contains(file) {
                continue;
            }
            self.looked.insert(file.clone());
            if let Err(fault) = find(file, library) {
                let by = by.zip(world).map(|(entity, world)| format!("the sound of `{}`: ", world.label(entity)));
                faults.push(Fault { cause: format!("{}{}", by.unwrap_or_default(), fault.cause), ..fault });
            }
        }
        faults
    }

    /// What somebody at this place hears, the loudest first. The player has chosen how loud everything, the music, the
    /// sounds and the speech are.
    pub fn list(&self, around: &Around, tick: Tick, library: &Library, loudness: [f32; 4], most: usize) -> Vec<Value> {
        let ([all_of_it, music, ..], world) = (loudness.map(f64::from), around.world);
        let mut all: Vec<(f64, Value)> = Vec::new();
        if let Some(tune) = &self.tune {
            let lowered = self.lowered.get();
            let chat = lowered.map_or(1., |(db, _)| 10f64.powf(f64::from(db) / 20.));
            let whole = f64::from(VOLUME * tune.volume) * music * all_of_it * chat;
            let mut silent = if tune.volume <= 0. {
                Some("its `volume` is 0".into())
            } else {
                turned_off(all_of_it, music, "music")
            };
            match Score::read(&tune.name, library) {
                Ok(Score::Piece(piece)) => {
                    let layers: Vec<_> = piece.levels(tune.heat).map(|(name, own)| (name, f64::from(own))).collect();
                    let loud = layers.iter().map(|(_, own)| own * own).sum::<f64>().sqrt() * whole;
                    let layers: serde_json::Map<String, Value> =
                        layers.into_iter().map(|(name, own)| (name.into(), round(own, 2).into())).collect();
                    let heat = round(tune.heat.into(), 2);
                    if loud <= 0. {
                        silent.get_or_insert_with(|| "none of its layers plays at this `heat`".into());
                    }
                    all.push((
                        loud,
                        json!({"music": tune.name, "loud": round(loud, 2), "heat": heat, "layers": layers}),
                    ));
                }
                Ok(Score::File(_)) => all.push((whole, json!({"music": tune.name, "loud": round(whole, 2)}))),
                Err(faults) => {
                    silent = faults.first().map(missing);
                    all.push((0., json!({"music": tune.name, "loud": 0.})));
                }
            }
            if let (Some(silent), Some((_, music))) = (silent, all.last_mut()) {
                music["silent"] = silent.into();
            }
            if let (Some((db, by)), Some((_, music))) = (lowered, all.last_mut()) {
                music["lowered"] = json!({"db": round(db.into(), 1), "by": by});
            }
        }
        all.extend(self.sounds(around, tick, library, loudness).1.iter().map(|one| (one.loud, one.told(world))));
        // Equal ones stay in their order.
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        all.into_iter().map(|(_, entry)| entry).take(most).collect()
    }

    /// The rays of the last picture, if sounds look for a way through doors. Ask after [`Self::list`].
    pub fn cost(&self, around: &Around) -> Option<Value> {
        let hearing = around.hearing().filter(|hearing| hearing.routes())?;
        let (_, paths) = self.picture(around);
        let mut cost = json!({"rays": paths.as_ref().map_or(0, |p| p.rays), "of": hearing.rays});
        if hearing.echo == EchoMode::Scene {
            cost["echo_rays"] = json!(paths.as_ref().map_or(0, |p| p.echo_rays));
        }
        Some(cost)
    }

    /// Where the ear is, and all sounds of the moment, also those that nobody hears, with the reason. In no order.
    pub(crate) fn sounds(
        &self,
        around: &Around,
        tick: Tick,
        library: &Library,
        [all_of_it, _, sounds, speech]: [f32; 4],
    ) -> (Option<Vec3>, Vec<Sounding>) {
        let world = around.world;
        let mut all = Vec::new();
        // Flow, width and terrain can move a landing or change its range
        // without writing a transform or SoundSource. Use the same falls
        // for the preview key, the search and the report.
        let falls = world.map(|world| crate::water::Falls::default().sounds(world, library)).unwrap_or_default();
        let landings = || falls.iter().map(|(entity, sound)| (*entity, sound.place, sound.range));
        let visit = |add: &mut dyn FnMut(&Sound, &str, (&'static str, Value))| {
            for (entity, own) in world.into_iter().flat_map(World::all::<SoundSource>) {
                if let Some(world) = world.filter(|_| own.repeat && own.plays()) {
                    add(&source(world, entity, own), &world.label(entity), ("goes_on", true.into()));
                }
            }
            if let Some(world) = world {
                for (entity, sound) in &falls {
                    add(sound, &world.label(*entity), ("goes_on", true.into()));
                }
            }
            for (at, by, cue) in &self.recent {
                if !cue.current() || cue.flight.as_ref().is_some_and(Flight::cancelled) {
                    continue;
                }
                let when = ("ticks_ago", tick.0.saturating_sub(at.0).into());
                if let Some(place) = &cue.following {
                    add(&Sound { place: place.get(), ..cue.sound.clone() }, by, when);
                } else {
                    add(&cue.sound, by, when);
                }
            }
        };
        let hearing = around.hearing().filter(|hearing| hearing.walls);
        let routed = hearing.filter(|h| h.routes());
        if let Some(hearing) = routed
            && self.paths.borrow().is_none()
        {
            let mut held = self.preview.borrow_mut();
            let paths = held.get_or_insert_with(Box::default);
            let spent = Cell::new(0);
            let ask = Rays::limited(around, &spent, hearing.rays);
            let rooms = around.rooms();
            if !paths.fresh(around, self.preview_places(world)) || !landings().eq(paths.landings.iter().copied()) {
                let mut batch = Vec::new();
                visit(&mut |sound, _, _| batch.push(sound.clone()));
                paths.work(&ask, &rooms, batch.iter(), 1.);
                paths.remember_places(self.preview_places(world));
                paths.landings.clear();
                paths.landings.extend(landings());
                paths.measured = if hearing.measure && ask.remaining() >= if ask.flat { 8 } else { 13 } {
                    around.measure_with(&ask)
                } else {
                    None
                };
                paths.rays = spent.get();
            }
        }
        let (around, held) = if routed.is_some() { self.picture(around) } else { (*around, None) };
        let paths = held.as_deref();
        let ear = paths.and_then(|paths| paths.head).or_else(|| around.head());
        let head = ear.filter(|_| around.motion.is_some());
        let unvoiced = self.unvoiced.borrow();
        let mut add = |sound: &Sound, by: &str, when: (&'static str, Value)| {
            let track = paths.and_then(|paths| paths.get(sound));
            let route = track.and_then(|track| track.route);
            let moving = around.motion.and_then(|motion| motion.for_sound(sound, head, route.as_ref(), world));
            let earlier = moving.as_ref().filter(|m| m.late > 0.).map(|m| m.place);
            let from = track.and_then(|path| path.air.from).or(earlier);
            let heard = if let Some(at) = from {
                let place = match sound.place {
                    Place::Flat(_) => Place::Flat(Vec2::new(at.x, at.y)),
                    _ => Place::At(at),
                };
                around.hears(&Sound { place, ..sound.clone() })
            } else {
                around.hears(sound)
            };
            let own = if sound.speech { speech } else { sounds };
            let settings = f64::from(all_of_it) * f64::from(own);
            let loud = heard.loud * settings;
            let pending = routed.is_some() && track.is_none() && heard.distance.is_some() && loud > 0.;
            let wall = if pending {
                1.
            } else if routed.is_none() && hearing.is_some() && loud > 0. {
                let place = earlier.map_or(sound.place, |at| super::motion::located(sound.place, at));
                around.wall(place, &Cell::new(0))
            } else {
                track.map_or(0., |track| track.wall)
            };
            let way = track.map_or_else(|| agentengine_audio::db_to_linear(-14. * wall), |track| track.air.gain);
            let range = around.ear.range(sound);
            let mut far = false;
            let silent = if let Err(fault) = find(&sound.name, library) {
                Some(missing(&fault))
            } else if sound.volume <= 0. {
                Some("its `volume` is 0".into())
            } else if let (true, Some(range), Some(distance)) = (heard.loud <= 0., range, heard.distance) {
                far = true;
                Some(format!(
                    "it is {} away and heard up to {}, its `range`",
                    round(distance, 1),
                    round(range.into(), 1)
                ))
            } else if let Some(why) =
                turned_off(all_of_it.into(), own.into(), if sound.speech { "speech" } else { "sounds" })
            {
                Some(why)
            } else if way <= 0. {
                Some("nothing comes through the wall".into())
            } else if when.0 == "goes_on" && sound.by.is_some_and(|by| unvoiced.contains(&by)) {
                Some("no voice is free, too many loops play already".into())
            } else {
                None
            };
            let volume = f64::from(sound.volume);
            all.push(Sounding {
                name: sound.name.clone(),
                by: by.to_owned(),
                when: Some(when),
                place: sound.place,
                from,
                heard,
                loud: if silent.is_some() { 0. } else { loud * f64::from(way) },
                silent,
                far,
                parts: [volume, heard.loud / volume, way.into(), settings],
                range,
                moving,
                pending,
                wall,
                route,
                mesh: track.is_some_and(|track| track.via_mesh),
            });
        };
        visit(&mut add);
        let off = |own: &SoundSource| !own.on && !own.file.is_empty();
        for (entity, own) in world.into_iter().flat_map(World::all::<SoundSource>).filter(|(_, own)| off(own)) {
            let Some(world) = world else { break };
            let sound = source(world, entity, own);
            all.push(Sounding {
                heard: Heard { distance: None, ..around.hears(&sound) },
                name: sound.name,
                by: world.label(entity),
                when: None,
                place: sound.place,
                from: None,
                loud: 0.,
                silent: Some("its `on` is false".into()),
                far: false,
                parts: [0.; 4],
                range: None,
                moving: None,
                pending: false,
                wall: 0.,
                route: None,
                mesh: false,
            });
        }
        (ear.map(|(at, _)| at), all)
    }

    /// Without a speaker: go on as one does in so many pictures. The sounds, the doors and the room share the
    /// rays of a picture, so the first one does not know everything.
    #[cfg(not(feature = "packaged"))]
    pub(super) fn settle(&self, pictures: u32, around: &Around, tick: Tick, library: &Library) {
        let mut measured = None;
        for _ in 0..pictures {
            if let Some(paths) = self.preview.borrow_mut().as_deref_mut() {
                paths.current = false;
            }
            drop(self.list(around, tick, library, [1.; 4], 1));
            if let Some(paths) = self.preview.borrow_mut().as_deref_mut() {
                // As the speaker, which keeps the room in a picture that has no rays left for it.
                measured = paths.measured.or(measured);
                paths.measured = measured;
            }
        }
    }

    /// Which response a room has, and what is heard of it. Without a speaker, what one would play.
    fn response(around: &Around, whose: Whose, library: &Library, told: &mut Value) {
        let Whose::Room(entity) = whose else { return };
        let Some(room) = around.world.and_then(|world| world.get::<Room>(entity)) else { return };
        let Some(name) = &room.response else { return };
        told["response"] = name.as_str().into();
        // The size and the time are those of the kind, which a response replaces.
        for key in ["seconds", "size"] {
            told.as_object_mut().map(|told| told.remove(key));
        }
        let file = library.echo(name);
        if let Ok(file) = &file {
            told["seconds"] = json!(round(file.fit.decay[1].into(), 2));
        }
        let slots = around.now.map(|now| now.responses.borrow());
        let model = match slots.as_deref() {
            Some(Some(slots)) => {
                slots.iter().flatten().find(|own| own.whose == whose && own.name == *name).map(|own| own.model)
            }
            _ => Some(file.as_ref().map_or(Model::Missing, |file| response::wanted(file, room.response_exact))),
        };
        match model {
            // The mixer still has what was there before.
            None => told["pending"] = true.into(),
            Some(Model::Missing) => {
                told["plays"] = "nothing".into();
                if let Err(fault) = file {
                    told["problem"] = fault.to_string().into();
                }
            }
            Some(Model::Fitted { reason, .. }) => {
                told["plays"] = "fitted".into();
                told["because"] = reason.into();
            }
            Some(Model::Exact { source, seconds, limited }) => {
                told["plays"] = source.into();
                told["length"] = json!(round(seconds.into(), 2));
                if limited {
                    told["limited"] = true.into();
                }
            }
        }
    }

    /// The rooms that the ear is in, the one that is heard most first.
    pub fn echo(around: &Around, library: &Library) -> Vec<Value> {
        let measures = around.hearing().is_some_and(|hearing| hearing.measure);
        let routes = around.hearing().is_some_and(Hearing::routes);
        let (around, held) = around.now.filter(|_| routes).map_or((*around, None), |now| now.picture(around));
        let paths = held.as_deref();
        let measured = if routes {
            paths.and_then(|p| p.measured)
        } else if measures {
            around.measure(&Cell::new(0))
        } else {
            None
        };
        let Some((ear, _)) = paths.and_then(|p| p.head).or_else(|| around.head()) else { return Vec::new() };
        let rooms = around.rooms();
        let mut answers = around.answers_at(ear, &rooms, measured.map(|measured| (0, measured)));
        let mut scene = Vec::new();
        if around.hearing().is_some_and(|hearing| hearing.echo == EchoMode::Scene) {
            scene = Self::scene(&around, library, ear, &rooms, &mut answers, paths);
            answers.retain(|answer| around.names_response(answer.whose));
        }
        let told = answers.into_iter().map(|answer| {
            let name = match answer.whose {
                Whose::Room(entity) => around.world.map(|world| world.label(entity)).unwrap_or_default(),
                Whose::Measured(_) => "measured".into(),
            };
            let mut room = json!({
                "room": name,
                "part": round(answer.part.into(), 2),
                "seconds": round(answer.reverb.decay[1].into(), 2),
                "size": answer.reverb.size.map(|side| round(side.into(), 1)),
            });
            Self::response(&around, answer.whose, library, &mut room);
            if let (Some(paths), Some(world)) = (paths, around.world)
                && let Some(next) = paths.doors.neighbor(ear)
            {
                room["neighbor"] = json!({"room": world.label(next.room), "via": world.label(next.opening),
                    "open": round(next.open.into(), 2), "at": next.center.to_array().map(|x| round(x.into(), 2))});
            }
            room
        });
        told.chain(scene).collect()
    }

    /// What is heard of the scene itself. Without a speaker, what one would play after a moment.
    fn scene(
        around: &Around,
        library: &Library,
        ear: Vec3,
        rooms: &[Box3],
        answers: &mut Vec<Answer>,
        paths: Option<&Paths>,
    ) -> Vec<Value> {
        let held = around.now.and_then(|now| *now.echoes.borrow());
        let slots: Vec<_> = if let Some(slots) = held {
            slots.into_iter().flatten().collect()
        } else {
            let metre = around.unit().unwrap_or_else(|| around.metre());
            let targets = around.scene_targets(rooms, answers, paths, ear, metre);
            let heard = |target: &Target| {
                let heard = survey(around, library, target.at, false).ok();
                let mut info = Info::new(target, heard.as_ref());
                if let Some(heard) = heard.filter(Survey::audible) {
                    (info.plays, info.length) = ("scene", heard.seconds);
                }
                (target.answer.part, info)
            };
            targets.iter().map(heard).collect()
        };
        let label = |id| around.world.map(|world| world.label(id)).unwrap_or_default();
        let near = |x: f32| round(x.into(), 2);
        let told = slots.into_iter().map(|(part, info)| {
            let mut told = json!({
                "room": match info.whose {
                    Whose::Room(id) => label(id),
                    Whose::Measured(_) => "measured".into(),
                },
                "part": near(part),
                "plays": info.plays,
                "seconds": near(info.decay[1]),
                "decay": info.decay.map(near),
                "size": info.size.map(|side| round(side.into(), 1)),
                "open": near(info.open),
            });
            if let Some(because) = info.because {
                told["because"] = because.into();
            }
            if info.length > 0. {
                told["length"] = json!(near(info.length));
            }
            if info.limited {
                told["limited"] = true.into();
            }
            if let Some(door) = info.via {
                told["via"] = label(door).into();
            }
            told
        });
        told.collect()
    }
}

/// Read the length of the selected take without making or decoding its samples.
pub(crate) fn duration(file: &str, library: &Library) -> Option<f64> {
    if is_own(file, library) {
        super::made::duration(file)
    } else {
        library.sound(file).ok().map(|sound| sound.seconds())
    }
}

fn playing(world: &World) -> BTreeMap<Entity, String> {
    let all = world.all::<SoundSource>().filter(|(_, source)| source.plays());
    all.map(|(entity, source)| (entity, source.file.clone())).collect()
}

fn event(sound: &Sound, by: &str) -> Value {
    let mut event = json!({"level": "debug", "sound": sound.name});
    if !by.is_empty() {
        event["by"] = by.into();
    }
    match sound.place {
        Place::Everywhere => {}
        Place::At(at) => event["at"] = json!([round(at.x(), 2), round(at.y(), 2), round(at.z(), 2)]),
        Place::Flat(at) => event["at"] = json!([round(at.x(), 2), round(at.y(), 2)]),
    }
    if sound.volume != 1. {
        event["volume"] = json!(round(sound.volume.into(), 2));
    }
    event
}

#[test]
fn inspect_follows_a_flat_parent_and_keeps_the_last_place() -> agentengine_core::Result<()> {
    use super::Ear;

    let folder = tempfile::tempdir()?;
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let parent = world.spawn("parent");
    world.with(parent, Transform2::at(Vec2::new(-5., 0.)));
    let child = world.spawn("child");
    world.attach(child, Some(parent))?;
    let mut now = Now::default();
    let mut heard = |world: &World, tick, sounds| {
        now.hear(Some(world), Tick(tick), sounds, Asked::default(), &library);
        let around = Around {
            world: Some(world),
            ear: Ear::Flat { center: Vec2::ZERO, height: 10. },
            walls: &|_, _, _| None,
            more: &[],
            hits: &|_, _, _, _| None,
            motion: None,
            game: None,
            now: None,
            usual: None,
        };
        now.list(&around, Tick(tick), &library, [1.; 4], 1)
    };
    let sound = Sound { by: Some(child), follows: true, ..Sound::new("step", ()) };
    assert_eq!(heard(&world, 1, vec![sound])[0]["side"], "left");
    world.get_mut::<Transform2>(parent).unwrap().position.x = 5.;
    assert_eq!(heard(&world, 2, vec![])[0]["side"], "right");
    world.despawn(child);
    assert_eq!(heard(&world, 3, vec![])[0]["side"], "right");
    assert!(heard(&world, 1 + RECENT, vec![]).is_empty());
    Ok(())
}

#[test]
fn a_follower_can_outlast_inspection_and_is_forgotten_when_nobody_listens() -> agentengine_core::Result<()> {
    let folder = tempfile::tempdir()?;
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let who = world.spawn("runner");
    world.with(who, Transform::default());
    let sound = Sound { by: Some(who), follows: true, ..Sound::new("win", ()) };
    let mut now = Now::default();
    let (cues, _) = now.hear(Some(&world), Tick(1), vec![sound; 2], Asked::default(), &library);
    assert_eq!(now.followers.len(), 1);
    world.get_mut::<Transform>(who).unwrap().position.x = 6.;
    now.hear(Some(&world), Tick(1 + RECENT), vec![], Asked::default(), &library);
    assert!(now.recent.is_empty());
    for cue in &cues {
        assert_eq!(cue.following.as_ref().unwrap().get(), Place::At(agentengine_core::Vec3::new(6., 0., 0.)));
    }
    drop(cues);
    now.hear(Some(&world), Tick(2 + RECENT), vec![], Asked::default(), &library);
    assert!(now.followers.is_empty());
    Ok(())
}

#[test]
fn invalid_short_sounds_are_reported_without_a_device() -> agentengine_core::Result<()> {
    use crate::prelude::*;
    #[derive(Clone, Reflect)]
    struct Bells {
        count: u32,
    }
    impl Game for Bells {
        const NAME: &str = "bells";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { count: 0 })
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.sound("click", ()).follows = true;
            step.sound("coin", ()).from = -0.1;
            step.sound("jump", ()).from = f64::NAN;
        }
    }
    let mut play = Play::<Bells>::new(1)?;
    play.step(1);
    let log = play.log();
    assert!(log.iter().any(|s| s.contains("click") && s.contains("`follows`") && s.contains("`by`")), "{log:?}");
    for file in ["coin", "jump"] {
        assert!(log.iter().any(|s| s.contains(file) && s.contains("`from`")), "{log:?}");
    }
    assert!(play.heard().is_empty());
    Ok(())
}

#[test]
fn inspect_tells_why_voice_chat_lowers_the_music() {
    let folder = tempfile::tempdir().unwrap();
    let library = Library::new(folder.path().to_owned());
    let around = Around {
        world: None,
        ear: Ear::Nowhere,
        more: &[],
        walls: &|_, _, _| None,
        hits: &|_, _, _, _| None,
        motion: None,
        game: None,
        now: None,
        usual: None,
    };
    let now = Now { tune: Tune::of(&Music { name: "wind".into(), ..Music::default() }), ..Now::default() };
    let music = || now.list(&around, Tick(1), &library, [1.; 4], 1).remove(0);
    let before = music();
    assert!(before.get("lowered").is_none());
    now.lowered.set(Some((-12.04, "settings.voice.talk_duck_db")));
    let after = music();
    assert_eq!(after["lowered"], json!({"db": -12.0, "by": "settings.voice.talk_duck_db"}));
    let ratio = after["loud"].as_f64().unwrap() / before["loud"].as_f64().unwrap();
    assert!((0.2..0.3).contains(&ratio), "{ratio}");
}
