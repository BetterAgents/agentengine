//! One observation per game tick, even when several pass between two pictures.
use super::ear::is_everywhere;
use super::space::point;
use super::ways::Route;
use super::{Around, Ear, Hearing, SoundSource, place_of};
use crate::game::{Place, Sound, Told};
use crate::{Rig, RigKind, rig};
use agentengine_audio::Controller;
use agentengine_core::{Fault, Tick, Vec2, Vec3};
use agentengine_sprite::Camera2;
use agentengine_world::{Entity, World};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::{Rc, Weak};

const SOUND_SPEED: f32 = 343.;
const PAST: usize = 3 * Tick::RATE as usize;
/// The mixer can have at most this many independent voices.
const SOURCES: usize = 256;

/// A position in world units and the velocity there in metres per game second.
#[derive(Clone, Copy, Default)]
struct Sample {
    at: Vec3,
    velocity: Vec3,
}

#[derive(Clone, Default)]
struct Travel {
    now: Sample,
    previous: [Vec3; 2],
    count: u8,
    still: usize,
    history: VecDeque<Sample>,
}

impl Travel {
    fn at(at: Vec3) -> Self {
        Self { now: Sample { at, velocity: Vec3::ZERO }, ..Self::default() }
    }

    /// A jump forgets the speed and the history. An unmarked one can also be
    /// the first tick of fast travel. Require a second step in the same
    /// direction to tell.
    fn step(&mut self, at: Vec3, metre: f32, remember: bool) {
        let velocity = (at - self.now.at) * (f64::from(Tick::RATE) / f64::from(metre));
        let squared = velocity.length_squared();
        let previous = self.previous[0];
        let jump = squared > 60. * 60.
            && (previous.length_squared() < squared * 0.25
                || self.count == 0
                    && (previous.dot(velocity) < squared * 0.5 || previous.length_squared() > squared * 4.));
        if !squared.is_finite() || jump {
            *self = Self::at(at);
            if squared.is_finite() {
                self.previous[0] = velocity;
            }
            return;
        }
        if remember {
            self.remember(at);
        } else if !self.history.is_empty() {
            self.history = VecDeque::new();
        }
        let mut sum = velocity;
        for old in &self.previous[..usize::from(self.count)] {
            sum += *old;
        }
        self.now = Sample { at, velocity: sum / f64::from(1 + self.count) };
        self.previous = [velocity, self.previous[0]];
        self.count = (self.count + 1).min(2);
    }

    /// No time passes, so nothing enters the history. Afterwards the speed
    /// is measured anew.
    fn pause(&mut self, at: Vec3) {
        if at == self.now.at {
            self.count = 0;
        } else {
            *self = Self::at(at);
        }
    }

    /// A stationary stretch before the first move is represented by one
    /// observation. Once every sample is identical the ring can go away.
    fn remember(&mut self, at: Vec3) {
        if self.now.at == at && self.now.velocity == Vec3::ZERO {
            if self.history.is_empty() {
                return;
            }
            self.still += 1;
            if self.still >= PAST {
                self.history = VecDeque::new();
                return;
            }
        } else {
            self.still = 0;
        }
        if self.history.is_empty() {
            self.history.reserve_exact(PAST);
        }
        if self.history.len() == PAST {
            self.history.pop_front();
        }
        self.history.push_back(self.now);
    }

    /// The oldest observation stands in for time before this source moved.
    fn ago(&self, seconds: f32) -> Sample {
        let ticks = (seconds * Tick::RATE as f32).min(self.history.len() as f32);
        let at = |age: usize| {
            let index = self.history.len().saturating_sub(age);
            self.history.get(index).copied().unwrap_or(self.now)
        };
        let newer = at(ticks as usize);
        let older = at(ticks.ceil() as usize);
        let blend = f64::from(ticks.fract());
        Sample { at: newer.at.lerp(older.at, blend), velocity: newer.velocity.lerp(older.velocity, blend) }
    }
}

/// The one that moves the ear. Looking around, leaning and shaking the camera
/// do not move the target. A detached eye has no velocity of its own.
#[derive(Default, Clone, Copy, PartialEq)]
struct Listener {
    flat: bool,
    camera: Option<Entity>,
    target: Option<Entity>,
}

impl Listener {
    fn of(world: &World, flat: bool, ear: Option<Entity>) -> Self {
        let (camera, target) = if flat {
            match agentengine_sprite::seen(world, 0).and_then(|id| Some((id, world.get::<Camera2>(id)?))) {
                Some((id, look)) => (Some(id), look.follow.or(Some(id))),
                None => (None, None),
            }
        } else if let Some((id, _)) = rig::front(world) {
            let target = match world.get::<Rig>(id) {
                Some(rig) if rig.kind == RigKind::Free => None,
                // A still rig with no target does not follow its parent.
                Some(rig) if rig.kind == RigKind::Still && rig.target.is_none() => Some(id),
                Some(rig) => rig.target.or_else(|| world.parent(id)).or(Some(id)),
                None => Some(id),
            };
            (Some(id), target)
        } else {
            (None, None)
        };
        let available =
            |id: &Entity| world.contains(*id) && point(place_of(world, *id)).is_some_and(|(_, f)| f == flat);
        Self { flat, camera, target: ear.filter(available).or_else(|| target.filter(available)) }
    }
}

fn cut(world: &World, mut who: Entity, told: &Told) -> bool {
    if told.cuts.is_empty() {
        return false;
    }
    loop {
        if told.cuts.contains(&who) {
            return true;
        }
        let Some(parent) = world.parent(who) else { return false };
        who = parent;
    }
}

/// Whether the listener of the scene or its camera jumps.
pub(super) fn cuts_ear(world: &World, ear: Option<Entity>, told: &Told) -> bool {
    !told.cuts.is_empty()
        && [false, true].into_iter().any(|flat| {
            let Listener { camera, target, .. } = Listener::of(world, flat, ear);
            [camera, target].into_iter().flatten().any(|who| cut(world, who, told))
        })
}

/// The seconds that sound takes for so many metres.
fn takes(metres: f32) -> f32 {
    (metres / SOUND_SPEED).min(10.)
}

/// How much of its delay a moving sound lags behind its source: nothing up to
/// 50 metres and all of it from 100 metres on, without a step in between.
fn lag(metres: f32) -> f32 {
    ((metres - 50.) / 50.).clamp(0., 1.)
}

#[derive(Default)]
struct Emitter {
    travel: Option<Travel>,
    doppler: Option<f32>,
    play: RefCell<Option<Playing>>,
    keep: u8,
}

/// Only the loop that made it to the mixer can leave a tail. An entity
/// can stop and restart the very same file between pictures.
struct Playing {
    id: u32,
    file: Box<str>,
}

/// How a source moved until the tick that ended its loop.
struct Ended {
    travel: Travel,
    strength: f32,
}

/// A sound on its way to the ear. It arrives whatever happens to the camera
/// or to its source, unless another world begins before that.
#[derive(Clone, Debug)]
pub(super) struct Flight {
    world: Weak<()>,
    sent: bool,
}

impl Flight {
    pub(super) fn new(world: &Rc<()>) -> Self {
        Self { world: Rc::downgrade(world), sent: false }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.world.strong_count() == 0
    }

    /// Keep publishing the samples still in flight. Never restart a stop
    /// the mixer has accepted. Only an immediate stop retires the handle.
    pub(super) fn stop(&mut self, controller: &mut Controller, id: u32, after: f32, fade: f32) -> bool {
        if self.cancelled() {
            return controller.stop(id).is_ok();
        }
        if !self.sent {
            self.sent = controller.stop_after(id, after, fade).is_ok();
        }
        false
    }
}

/// The last stretch belongs to a particular play. A new loop can begin
/// on the same entity while these samples are still crossing the room.
pub(super) struct Departure {
    end: Ended,
    delay: f32,
    elapsed: f32,
}

impl Departure {
    pub(super) fn advance(&mut self, seconds: f32, sound: &mut Sound) {
        self.elapsed += seconds;
        sound.place = located(sound.place, self.sample().at);
    }

    pub(super) fn remaining(&self) -> f32 {
        (self.delay - self.elapsed).max(0.)
    }

    fn sample(&self) -> Sample {
        self.end.travel.ago(self.remaining() * lag(self.delay * SOUND_SPEED))
    }

    pub(super) fn heard(&self, motion: &Motion, head: Vec3, route: Option<&Route>) -> Moving {
        motion.at_emission(self.sample(), self.end.strength, head, route, self.remaining())
    }
}

/// Observations belong to the presentation, never to a save or recording.
#[derive(Default)]
pub struct Motion {
    places: BTreeMap<Entity, Emitter>,
    listener: Listener,
    ear: Option<Travel>,
    head: Option<Vec3>,
    hearing: Hearing,
    metre: Option<f32>,
    paused: bool,
    held: Cell<bool>,
    /// Loops can outlast a swing out of earshot even without a delay.
    playing: RefCell<Vec<Entity>>,
    /// A stop can be several ticks old when a picture takes it up. Keep what
    /// the play needs, by its number, instead of a dead entity in the world.
    ended: RefCell<BTreeMap<u32, Ended>>,
}

/// The pitch multiplier, closing speed in m/s, travel time in seconds and
/// position at emission in world units.
#[derive(Debug)]
pub struct Moving {
    pub pitch: f32,
    pub speed: f32,
    pub late: f32,
    pub place: Vec3,
}

impl Motion {
    /// A window hold can skip ticks entirely. There can also be several
    /// pictures per tick during ordinary play, including slow motion.
    pub(crate) fn hold(&self, held: bool) {
        self.held.set(held);
    }

    pub(super) fn delayed(&self, sound: &Sound) -> bool {
        self.hearing.late
            && self.metre.is_some()
            && !is_everywhere(sound.range)
            && point(sound.place).is_some_and(|(_, flat)| flat == self.listener.flat)
    }

    /// The seconds that a sound from this place takes, if there is an ear for it.
    pub(super) fn delay(&self, from: Place, head: Option<(Vec3, bool)>, route: Option<&Route>) -> Option<f32> {
        let ((from, flat), (head, plane)) = point(from).zip(head)?;
        let metre = self.metre.filter(|_| self.hearing.late && flat == plane)?;
        let length = route.map_or(head.distance_to(from) as f32 / metre, |way| way.length);
        length.is_finite().then(|| takes(length))
    }

    /// The same in ticks, to where the ear was at the last one.
    pub(super) fn ticks(&self, from: Place) -> u64 {
        let head = self.head.map(|head| (head, self.listener.flat));
        self.delay(from, head, None).map_or(0, |late| (late * Tick::RATE as f32).ceil() as u64)
    }

    pub(super) fn playing<'a>(&self, loops: impl Iterator<Item = (Entity, u32, &'a str)>) {
        // Every stop has now been taken up or its player has gone away.
        self.ended.borrow_mut().clear();
        let mut playing = self.playing.borrow_mut();
        playing.clear();
        for (who, id, file) in loops {
            playing.push(who);
            if self.hearing.late
                && let Some(source) = self.places.get(&who)
            {
                let mut play = source.play.borrow_mut();
                if play.as_ref().is_none_or(|old| old.id != id) {
                    *play = Some(Playing { id, file: file.into() });
                }
            }
        }
        playing.sort_unstable();
    }

    pub(super) fn ended(&self, id: u32) -> bool {
        self.ended.borrow().contains_key(&id)
    }

    pub(crate) fn problem(&self) -> Option<Fault> {
        self.metre.is_none().then(|| {
            Fault::new("a metre is unknown here")
                .fix("set the scale of the physics with Physics2::with_unit(units_per_metre)")
        })
    }

    /// The last picture can still belong to the previous scene. Prefer the
    /// camera of the new one.
    fn flat_at_tick(&self, around: &Around) -> bool {
        let previous = match around.ear {
            Ear::Flat { .. } => true,
            Ear::Space(_) => false,
            Ear::Nowhere => self.listener.flat,
        };
        if let Some(world) = around.world {
            let flat = world.all::<Camera2>().any(|(_, camera)| camera.active);
            if flat != rig::front(world).is_some() {
                return flat;
            }
        }
        previous
    }

    /// Capture each game tick, even when the next picture is several ticks away.
    pub fn tick(&mut self, around: &Around, told: &Told) {
        // A tick can precede the first picture. Choose which physics supplies
        // the scale now, but leave placement to the eventual listener.
        let flat = self.flat_at_tick(around);
        if flat != matches!(around.ear, Ear::Flat { .. }) {
            let ear = if flat { Ear::Flat { center: Vec2::ZERO, height: 1. } } else { Ear::Nowhere };
            let plane = Around { ear, ..*around };
            self.observe(&plane, told, plane.unit().or_else(|| (!flat).then_some(1.)));
            self.head = None;
            return;
        }
        let metre = around.unit().or_else(|| (!matches!(around.ear, Ear::Flat { .. })).then_some(1.));
        self.observe(around, told, metre);
    }

    fn observe(&mut self, around: &Around, told: &Told, metre: Option<f32>) {
        let metre = metre.filter(|m| m.is_finite() && *m > 0.);
        let flat = matches!(around.ear, Ear::Flat { .. });
        // Places in another plane or at another scale cannot be compared.
        if self.listener.flat != flat || self.metre != metre {
            self.places.clear();
            self.ear = None;
        }
        self.metre = metre;
        let previous_strength = self.hearing.doppler;
        self.hearing = around.hearing().unwrap_or_default();
        self.head = around.head().map(|(head, _)| head).filter(|head| head.is_finite());
        self.paused = told.ran.waits;
        let Some((world, metre)) = around.world.zip(metre) else {
            self.places.clear();
            self.ear = None;
            self.listener = Listener { flat, ..Listener::default() };
            return;
        };
        let paused = self.paused;
        let follow = |slot: &mut Option<Travel>, at, cut: bool, remember| match slot {
            Some(travel) if paused => travel.pause(at),
            Some(travel) if !cut => travel.step(at, metre, remember),
            _ => *slot = Some(Travel::at(at)),
        };
        // Another ear, or a cut of this one, says nothing about the sources.
        let listener = Listener::of(world, flat, self.hearing.ear);
        let is_cut = |who: Option<Entity>| who.is_some_and(|who| cut(world, who, told));
        let jump = listener != self.listener || is_cut(listener.camera) || is_cut(listener.target);
        self.listener = listener;
        if jump {
            self.ear = None;
        }
        if let Some((at, _)) = listener.target.and_then(|id| point(place_of(world, id))) {
            follow(&mut self.ear, at, jump, false);
        }

        // A row of silent distant loops must not use all the histories.
        // A play already in flight can still arrive from inside its range.
        let picture = if around.ear == Ear::Nowhere
            && let Some(id) = listener.camera
        {
            Ear::Space(world.global(id))
        } else {
            around.ear
        };
        let camera = picture.listener().position;
        let playing = self.playing.get_mut();
        let loops = world.all::<SoundSource>().filter_map(|(id, own)| {
            if !own.repeat || !own.plays() || own.volume <= 0. || is_everywhere(own.range) {
                return None;
            }
            if picture != Ear::Nowhere && playing.binary_search(&id).is_err() {
                let probe = Sound { range: own.range, ..Sound::new("", place_of(world, id)) };
                let spatial = picture.spatial(&probe)?;
                if camera.distance_squared_to(spatial.position) >= f64::from(spatial.max_distance).powi(2) {
                    return None;
                }
            }
            Some(id)
        });
        let following = around.now.into_iter().flat_map(super::Now::followed);
        let cues = told.sounds.iter().filter_map(|sound| {
            if is_everywhere(sound.range) || !sound.follows && point(sound.place).is_none() { None } else { sound.by }
        });
        // Keep the tick that requested a cue and the one in which the
        // presentation takes it up. Labels on their own never persist.
        // Any number of short sounds leaves room for the loops.
        let loops = loops.map(|id| (id, 1, 2 * SOURCES));
        let short = cues.map(|id| (id, 2)).chain(following.map(|id| (id, 1)));
        for (who, keep, most) in loops.chain(short.map(|(id, keep)| (id, keep, SOURCES))) {
            if self.places.len() < most || self.places.contains_key(&who) {
                let source = self.places.entry(who).or_default();
                source.keep = source.keep.max(keep);
            }
        }
        let ended = self.ended.get_mut();
        self.places.retain(|&who, source| {
            let at = point(place_of(world, who)).filter(|(at, plane)| at.is_finite() && *plane == flat);
            if let Some((at, _)) = at {
                follow(&mut source.travel, at, cut(world, who, told), self.hearing.late);
            }
            // Record the stop on its game tick. By the next picture the
            // emitter may have travelled several more steps in silence.
            let own = world.get::<SoundSource>(who);
            let goes_on = |play: &Playing| own.is_some_and(|own| own.repeat && own.plays() && *own.file == *play.file);
            if let Some(play) = source.play.get_mut().take_if(|play| !goes_on(play))
                && let Some(travel) = source.travel.clone()
            {
                let strength = source.doppler.unwrap_or(previous_strength);
                ended.insert(play.id, Ended { travel, strength });
            }
            source.doppler = own.and_then(|own| own.doppler);
            let keep = source.keep > 0 && at.is_some();
            source.keep = source.keep.saturating_sub(1);
            keep
        });
    }

    /// What is left of a loop that has ended. The final position belongs to
    /// the emission, even for a nearby loop whose delay needs no history.
    /// The last way that was known decides when the end arrives.
    pub(super) fn departure(&self, id: u32, sound: &mut Sound, head: Vec3, detour: f32) -> Option<Box<Departure>> {
        let metre = self.metre.filter(|_| self.hearing.late)?;
        let end = self.ended.borrow_mut().remove(&id)?;
        let distance = head.distance_to(end.travel.now.at) as f32 / metre;
        sound.place = located(sound.place, end.travel.now.at);
        Some(Box::new(Departure { end, delay: takes(distance + detour), elapsed: 0. }))
    }

    /// A label alone does not attach a cue to a moving entity. A fixed sound
    /// still takes time to arrive and can have a moving listener.
    pub(super) fn for_sound(
        &self,
        sound: &Sound,
        head: Option<(Vec3, bool)>,
        route: Option<&Route>,
        world: Option<&World>,
    ) -> Option<Moving> {
        let (at, flat) = point(sound.place)?;
        let (head, plane) = head?;
        if plane != flat
            || flat != self.listener.flat
            || !at.is_finite()
            || !head.is_finite()
            || is_everywhere(sound.range)
        {
            return None;
        }
        // A footstep and an engine loop can both name the same entity. Only
        // the source's own file gets its override, even when it plays once.
        let own = sound.by.and_then(|who| world?.get::<SoundSource>(who)).filter(|own| own.file == sound.name);
        let travel = sound
            .by
            .filter(|_| sound.follows)
            .and_then(|who| self.places.get(&who)?.travel.as_ref())
            .filter(|t| t.now.at == at);
        let strength = own.and_then(|own| own.doppler).unwrap_or(self.hearing.doppler);
        Some(self.arrival(at, travel, strength, Some(head), route))
    }

    /// Use the same source for a wall query and for the audible range.
    /// Keep its current identity and place as the key in the path cache.
    pub(super) fn sounding<'a>(around: &Around, sound: &'a Sound, head: Option<(Vec3, bool)>) -> Cow<'a, Sound> {
        if let Some(motion) = around.motion.filter(|m| m.hearing.late && sound.follows)
            && let Some(heard) = motion.for_sound(sound, head, None, around.world)
            && let Some((at, _)) = point(sound.place)
            && heard.place != at
        {
            return Cow::Owned(Self::elsewhere(sound, located(sound.place, heard.place)));
        }
        Cow::Borrowed(sound)
    }

    /// A distance query only needs the spatial fields. Do not copy a file
    /// name for every moving sound in every picture.
    pub(super) fn elsewhere(sound: &Sound, place: Place) -> Sound {
        Sound { volume: sound.volume, range: sound.range, ..Sound::new("", place) }
    }

    fn arrival(
        &self,
        at: Vec3,
        source: Option<&Travel>,
        strength: f32,
        head: Option<Vec3>,
        route: Option<&Route>,
    ) -> Moving {
        let mut heard = Moving { pitch: 1., speed: 0., late: 0., place: at };
        let Some((head, metre)) = head.zip(self.metre) else { return heard };
        let direct = head.distance_to(at) as f32 / metre;
        let length = route.map_or(direct, |way| way.length);
        if !length.is_finite() {
            return heard;
        }
        if self.hearing.late {
            heard.late = takes(length);
        }
        let then = source.map_or(Sample { at, velocity: Vec3::ZERO }, |source| {
            // A route already aimed at the historical position may be
            // shorter than the line to where the emitter is now.
            source.ago(heard.late * lag(direct.max(length)))
        });
        self.at_emission(then, strength, head, route, heard.late)
    }

    fn at_emission(&self, then: Sample, strength: f32, head: Vec3, route: Option<&Route>, late: f32) -> Moving {
        let mut heard = Moving { pitch: 1., speed: 0., late, place: then.at };
        if self.paused || self.held.get() {
            return heard;
        }
        let ear = self.ear.as_ref().map_or(Sample { at: head, velocity: Vec3::ZERO }, |ear| ear.now);
        // Both directions run from the listener towards the sound. A door
        // opening may change the length abruptly without either end moving.
        let (first, last) = if let Some(way) = route {
            (way.first, way.last)
        } else {
            // A camera that swings around the target changes no tone.
            let straight = ear.at.direction_to(then.at);
            (straight, straight)
        };
        let e = (ear.velocity.dot(first) as f32).clamp(-170., 170.);
        let s = (-then.velocity.dot(last) as f32).clamp(-170., 170.);
        heard.speed = e + s;
        if strength.is_finite() && strength > 0. {
            let ratio = (SOUND_SPEED + e) / (SOUND_SPEED - s);
            heard.pitch = (1. + (ratio - 1.) * strength).clamp(0.5, 2.);
        }
        heard
    }
}

pub(super) fn located(plane: Place, at: Vec3) -> Place {
    match plane {
        Place::Flat(_) => Place::Flat(Vec2::new(at.x, at.y)),
        _ => Place::At(at),
    }
}

#[cfg(test)]
mod tests;
