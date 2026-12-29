//! What can be heard at the moment, for the loudspeaker and for somebody who has none.
use super::motion::Motion;
use super::names::{Turns, find, is_own, lasting};
use super::score::{Score, Tune, VOLUME};
use super::space::{Around, Whose};
use super::{Music, SoundSource};
use crate::game::{Place, Sound};
use crate::inspect::round;
use crate::library::Library;
use agentengine_core::{Fault, Tick, Vec2};
use agentengine_reflect::{Value, json};
use agentengine_world::{Entity, Transform, Transform2, World};
use std::cell::Cell;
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
        ..Sound::new(&source.file, place_of(world, entity))
    }
}

/// Shared by inspection, queued sounds and the loudspeaker. The mixer only gets the value.
pub(super) type Following = Rc<Cell<Place>>;

/// A queued line can wait several ticks for its first picture. After playback starts only
/// revocation matters, so following a moving speaker never seeks a running voice.
#[derive(Debug)]
pub(super) struct Line {
    by: Entity,
    began: u64,
    duration: u64,
    age: Cell<Option<u64>>,
}

impl Line {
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
    /// Shared with the loudspeaker, never sent to the mixer. Only Step::say can replace a line.
    pub(super) line: Option<Rc<Line>>,
}
impl Cue {
    /// One of the interface.
    pub fn plain(sound: Sound, library: &Library) -> Self {
        let file = lasting(&sound.name, None, library);
        Self { sound, file, following: None, line: None }
    }

    pub(crate) fn current(&self) -> bool {
        self.line.as_ref().is_none_or(|line| line.age.get().is_some())
    }
}

/// What a tick has asked of the music.
#[derive(Clone, Copy, Default)]
pub struct Asked<'a> {
    pub music: Option<&'a Option<String>>,
    pub heat: Option<f32>,
    pub stingers: &'a [String],
    pub said: &'a [usize],
}

/// Not a part of the state: it only looks at that.
#[derive(Default)]
pub struct Now {
    /// Only while the scene asks for motion or the time sound takes.
    pub motion: Option<Box<Motion>>,
    /// The entities whose [`SoundSource`] plays, with its file.
    playing: BTreeMap<Entity, String>,
    recent: VecDeque<(Tick, String, Cue)>,
    /// One place per moving entity, only while somebody can still hear it.
    followers: BTreeMap<Entity, Weak<Cell<Place>>>,
    /// Keyed by the animated part. Its parent and the part can both speak through this mouth.
    lines: BTreeMap<Entity, Weak<Line>>,
    /// A restored figure whose line begins after the saved tick, with its emitter.
    pub(crate) waiting: BTreeMap<Entity, (Entity, crate::animation::Saying)>,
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
    /// Edits can move entities even while the game is paused.
    pub fn refresh_followers(&self, world: Option<&World>) {
        for (entity, place) in &self.followers {
            follow(world, *entity, place);
        }
    }

    /// The next world can reuse every entity number. Leave old sounds at their last place.
    pub fn leave_world(&mut self) {
        self.followers.clear();
        self.waiting.clear();
        for line in std::mem::take(&mut self.lines).into_values().filter_map(|weak| weak.upgrade()) {
            line.age.set(None);
        }
    }

    pub(crate) fn speaking(&self) -> bool {
        !self.lines.is_empty()
    }

    /// Revoke this figure's line, even after its cue has left the session.
    pub(crate) fn end_line(&mut self, actor: Entity) {
        self.waiting.remove(&actor);
        if let Some(line) = self.lines.remove(&actor).and_then(|weak| weak.upgrade()) {
            line.age.set(None);
        }
    }

    /// After a jump to another moment: what plays there is not new.
    pub fn jump(&mut self, world: Option<&World>) {
        self.motion = None;
        self.recent.clear();
        self.leave_world();
        self.turns = Turns::default();
        self.playing = world.map(playing).unwrap_or_default();
    }

    /// After each tick. Returns what begins, with the sounds of entities that are new, and what the log should tell.
    pub fn hear(
        &mut self,
        world: Option<&World>,
        tick: Tick,
        mut sounds: Vec<Sound>,
        asked: Asked,
        library: &Library,
    ) -> (Vec<Cue>, Vec<Value>) {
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
                } else {
                    debug_assert_eq!(sound.name, *file);
                    sounds.push(sound);
                }
            }
            for (entity, file) in self.playing.iter().filter(|(entity, _)| !now.contains_key(entity)) {
                let name = if world.contains(*entity) { world.label(*entity) } else { "an entity that is gone".into() };
                told.push(json!({"level": "debug", "sound": file, "by": name, "ends": true}));
            }
            self.playing = now;
        }
        self.advance_cues(world, tick);
        let sounds = sounds
            .into_iter()
            .enumerate()
            .map(|(i, sound)| (sound, asked.said.binary_search(&i).is_ok().then_some(tick.0)));
        let cues = self.collect_cues(world, tick, sounds, library, &mut told);
        (cues, told)
    }

    /// Guests present the same tick several times, and do not run the host's sound sources or music.
    pub(crate) fn advance_cues(&mut self, world: Option<&World>, tick: Tick) {
        while self.recent.front().is_some_and(|(at, ..)| tick.0.saturating_sub(at.0) >= RECENT) {
            self.recent.pop_front();
        }
        // Several ticks can pass before the next picture, and a voice can outlast `recent`.
        if !self.followers.is_empty() {
            self.followers.retain(|entity, place| follow(world, *entity, place));
        }
        self.lines.retain(|entity, weak| {
            let Some(line) = weak.upgrade() else { return false };
            let age = tick.0.checked_sub(line.began).filter(|&age| {
                age < line.duration && world.is_none_or(|world| world.contains(*entity) && world.contains(line.by))
            });
            line.age.set(age);
            age.is_some()
        });
    }

    pub(crate) fn collect_cues(
        &mut self,
        world: Option<&World>,
        tick: Tick,
        sounds: impl ExactSizeIterator<Item = (Sound, Option<u64>)>,
        library: &Library,
        told: &mut Vec<Value>,
    ) -> Vec<Cue> {
        let mut cues = Vec::with_capacity(sounds.len());
        for (mut sound, began) in sounds {
            let file = self.turns.next(&sound.name, library);
            if sound.from > 0. && duration(&file, library).is_some_and(|end| sound.from >= end) {
                continue;
            }
            let by = sound.by.zip(world).filter(|(entity, world)| world.contains(*entity));
            let line = if let Some(began) = began {
                // A game can draw its own world. The step already supplied its speaker and place.
                let Some(speaker) = sound.by else { continue };
                if world.is_some() && by.is_none() {
                    continue;
                }
                let actor = world.map_or(speaker, |world| crate::speak::figure(world, speaker));
                self.end_line(actor);
                if speaker != actor {
                    self.end_line(speaker);
                }
                if let Some(world) = world {
                    for &child in world.children(speaker) {
                        if self.lines.get(&child).and_then(Weak::upgrade).is_some_and(|line| line.by == speaker) {
                            self.end_line(child);
                        }
                    }
                }
                let Some(duration) = library.prepare_mouth(&file) else { continue };
                let duration = world
                    .and_then(|w| crate::speak::stop_tick(w, actor, began))
                    .map_or(duration, |until| duration.min(until.saturating_sub(began)));
                let Some(age) = tick.0.checked_sub(began).filter(|&age| age < duration) else { continue };
                let line = Rc::new(Line { by: speaker, began, duration, age: Cell::new(Some(age)) });
                self.lines.insert(actor, Rc::downgrade(&line));
                Some(line)
            } else {
                None
            };
            let following = if sound.follows
                && let Some((entity, world)) = by
            {
                let place = self.followers.get(&entity).and_then(Weak::upgrade).unwrap_or_else(|| {
                    let place = Rc::new(Cell::new(place_of(world, entity)));
                    self.followers.insert(entity, Rc::downgrade(&place));
                    place
                });
                sound.place = place.get();
                Some(place)
            } else {
                None
            };
            let by = by.map(|(entity, world)| world.label(entity)).unwrap_or_default();
            let cue = Cue { file, sound, following, line };
            let mut event = event(&cue.sound, &by);
            if cue.file != cue.sound.name {
                event["file"] = cue.file.as_str().into();
            }
            told.push(event);
            self.recent.push_back((tick, by, cue.clone()));
            cues.push(cue);
        }
        cues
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
    pub fn list(
        &self,
        around: &Around,
        tick: Tick,
        library: &Library,
        [all_of_it, music, sounds, speech]: [f32; 4],
        most: usize,
    ) -> Vec<Value> {
        let (world, all_of_it) = (around.world, f64::from(all_of_it));
        let mut all: Vec<(f64, Value)> = Vec::new();
        if let Some(tune) = &self.tune {
            let whole = f64::from(VOLUME * music * tune.volume) * all_of_it;
            match Score::read(&tune.name, library) {
                Ok(Score::Piece(piece)) => {
                    let layers: Vec<_> = piece.levels(tune.heat).map(|(name, own)| (name, f64::from(own))).collect();
                    let loud = layers.iter().map(|(_, own)| own * own).sum::<f64>().sqrt() * whole;
                    let layers: serde_json::Map<String, Value> =
                        layers.into_iter().map(|(name, own)| (name.into(), round(own, 2).into())).collect();
                    let heat = round(tune.heat.into(), 2);
                    all.push((
                        loud,
                        json!({"music": tune.name, "loud": round(loud, 2), "heat": heat, "layers": layers}),
                    ));
                }
                _ => all.push((whole, json!({"music": tune.name, "loud": round(whole, 2)}))),
            }
        }
        let hearing = around.hearing().filter(|hearing| hearing.walls);
        let mut add = |sound: &Sound, by: &str, when: (&str, Value)| {
            let heard = around.ear.hears(sound);
            let mut loud = heard.loud * all_of_it * f64::from(if sound.speech { speech } else { sounds });
            let wall = if hearing.is_some() && loud > 0. { around.wall(sound.place, &Cell::new(0)) } else { 0. };
            loud *= f64::from(agentengine_audio::db_to_linear(-14. * wall));
            let mut entry = json!({"sound": sound.name, "loud": round(loud, 3)});
            if wall > 0.02 {
                entry["muffled"] = json!(round(wall.into(), 2));
            }
            if !by.is_empty() {
                entry["by"] = by.into();
            }
            if let Some(distance) = heard.distance {
                entry["distance"] = json!(round(distance, 2));
                entry["side"] = match heard.side {
                    side if side < -0.15 => "left".into(),
                    side if side > 0.15 => "right".into(),
                    _ => "middle".into(),
                };
            }
            entry[when.0] = when.1;
            all.push((loud, entry));
        };
        for (entity, own) in world.into_iter().flat_map(World::all::<SoundSource>) {
            if let Some(world) = world.filter(|_| own.repeat && own.plays()) {
                add(&source(world, entity, own), &world.label(entity), ("goes_on", true.into()));
            }
        }
        if let Some(world) = world {
            for (entity, sound) in crate::water::Falls::default().sounds(world, library) {
                add(&sound, &world.label(entity), ("goes_on", true.into()));
            }
        }
        for (at, by, cue) in &self.recent {
            if !cue.current() {
                continue;
            }
            let when = ("ticks_ago", tick.0.saturating_sub(at.0).into());
            if let Some(place) = &cue.following {
                add(&Sound { place: place.get(), ..cue.sound.clone() }, by, when);
            } else {
                add(&cue.sound, by, when);
            }
        }
        // Equal ones stay in their order.
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        all.into_iter().map(|(_, entry)| entry).take(most).collect()
    }

    /// The rooms that the ear is in, the one that is heard most first.
    pub fn echo(around: &Around) -> Vec<Value> {
        let measures = around.hearing().is_some_and(|hearing| hearing.measure);
        let measured = if measures { around.measure(&Cell::new(0)) } else { None };
        let answers = around.answers(&around.rooms(), measured.map(|measured| (0, measured)));
        let told = answers.into_iter().map(|answer| {
            let name = match answer.whose {
                Whose::Room(entity) => around.world.map(|world| world.label(entity)).unwrap_or_default(),
                Whose::Measured(_) => "measured".into(),
            };
            json!({
                "room": name,
                "part": round(answer.part.into(), 2),
                "seconds": round(answer.reverb.decay[1].into(), 2),
                "size": answer.reverb.size.map(|side| round(side.into(), 1)),
            })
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
            hits: &|_, _, _, _| None,
            motion: None,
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
