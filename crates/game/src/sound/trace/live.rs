//! Measure all the time, a few rays in each picture. A pass always comes to its end and is used, whatever
//! moves meanwhile. Four passes take turns, and the echo is that of the last four together, or else a door
//! that only one ray in a pass finds would come and go. Each sends the very same rays again, so a scene
//! that has not changed keeps its filter, and nobody has to find out what has moved.
use super::field::steady;
use super::{FIRST, Materials, PARTS, Rays, Round, Survey};
use crate::library::{Library, SeenFiles};
use crate::sound::Now;
use crate::sound::response::network;
use crate::sound::space::{Answer, Whose};
use agentengine_assets::echo;
use agentengine_audio::{Place, ROOMS, Response, Reverb};
use agentengine_core::{Fault, Result, Vec3};
use agentengine_world::Entity;
use std::rc::Weak;
use std::sync::mpsc::{Receiver, TryRecvError};

/// In a second, for both places together, and the most in a slow picture. A pass takes up to 1,050.
const RAYS: f32 = 17_280.;
pub(in crate::sound) const MOST: u32 = 768;
/// Seconds between two new filters of a room.
const REST: f32 = 0.25;
/// Metres after which the ear is at another place, and in one picture so many that nobody has walked there.
const STEP: f64 = 1.;
const LEAP: f64 = 10.;
/// Seconds for which the next room stays when nobody could ask its door, also if a smaller one could be.
const HELD: f32 = 0.3;

/// The ear or the next room, and from where it is measured.
#[derive(Clone, Copy)]
pub(in crate::sound) struct Target {
    pub answer: Answer,
    /// The room to tell of. The echo at the ear is one, whatever rooms are marked there.
    pub room: Whose,
    pub at: Vec3,
    /// The next room is heard through this door, and from that direction.
    pub via: Option<Entity>,
    pub turn: Vec3,
}

/// What plays in a slot, for the loudspeaker and for inspection.
#[derive(Clone, Copy, Debug)]
pub(in crate::sound) struct Info {
    /// Of the lane. A response that follows one of another lane must not answer to what that has heard.
    pub lane: u64,
    pub whose: Whose,
    /// `scene`, `fitted`, `measuring` or `nothing`.
    pub plays: &'static str,
    /// Why it is only fitted.
    pub because: Option<&'static str>,
    /// Length of the response in seconds.
    pub length: f32,
    pub limited: bool,
    pub size: [f32; 3],
    pub decay: [f32; 4],
    pub open: f32,
    pub via: Option<Entity>,
    pub turn: Vec3,
}

#[derive(Default)]
pub(in crate::sound) struct Scene {
    world: Weak<()>,
    flat: bool,
    ear: Vec3,
    /// The table of the surfaces, and the files that it was read from.
    materials: Option<Materials>,
    files: SeenFiles,
    lanes: Vec<Lane>,
    count: u64,
    busy: bool,
}

/// One place: the pass that runs, the last ones, what they say, the filter being made of it, and the one that plays.
struct Lane {
    id: u64,
    target: Target,
    at: Option<Vec3>,
    pass: Option<Box<Round>>,
    last: [Option<Box<Round>>; PARTS],
    turn: usize,
    heard: Option<Survey>,
    building: Option<(Survey, Receiver<Result<Response>>)>,
    ready: Option<(Survey, Response)>,
    /// Instead of the filter, with its level. It stays while it is about right, because each new one begins silent.
    network: Option<Reverb>,
    rest: f32,
    /// Seconds since somebody wanted this place.
    missed: f32,
}

/// How many rays a picture of this length may send. So a slow computer hears a door as soon as a fast one.
pub(in crate::sound) fn allowance(seconds: f32) -> u32 {
    ((RAYS * seconds).round() as u32).clamp(96, MOST)
}

impl Scene {
    pub fn work(
        &mut self,
        ask: &Rays,
        ear: Vec3,
        (mut targets, wanted): (Vec<Target>, &mut Vec<Answer>),
        library: &Library,
        load: f32,
        seconds: f32,
    ) {
        let world = ask.around.now.map(Now::room_world).unwrap_or_default();
        let leap = self.ear.distance_to(ear) > LEAP * f64::from(ask.metre);
        if leap || self.flat != ask.flat || !self.world.ptr_eq(&world) {
            self.lanes.clear();
        }
        (self.world, self.flat, self.ear) = (world, ask.flat, ear);
        if library.changed_since(&mut self.files) || self.materials.is_none() {
            let rows = Materials::read(library).unwrap_or_else(|fault| {
                library.fault(fault);
                self.materials.take().unwrap_or_default()
            });
            self.materials = Some(rows);
        }
        let Some(materials) = &self.materials else { return };
        // As for a response that a room names: half load is where a new one can have its full length again.
        self.busy = load > 0.75 || self.busy && load > 0.5;
        self.lanes.retain_mut(|lane| {
            lane.missed += seconds;
            let whose = lane.target.answer.whose;
            if targets.iter().any(|t| t.answer.whose == whose) {
                lane.missed = 0.;
                return true;
            }
            // The ear may have gone into it. Otherwise it stays, and a smaller room whose door is known waits.
            if lane.target.via.is_none() || lane.missed >= HELD || targets.iter().any(|t| t.room == whose) {
                return false;
            }
            if let Some(other) = targets.iter().position(|t| t.via.is_some()) {
                let other = targets.remove(other).answer.whose;
                wanted.retain(|answer| answer.whose != other);
            }
            let free = wanted.len() < ROOMS;
            if free {
                wanted.push(lane.target.answer);
                targets.push(lane.target);
            }
            free
        });
        for target in &targets {
            if let Some(lane) = self.lanes.iter_mut().find(|lane| lane.target.answer.whose == target.answer.whose) {
                lane.target = *target;
            } else {
                self.count += 1;
                self.lanes.push(Lane {
                    id: self.count,
                    target: *target,
                    at: None,
                    pass: None,
                    last: Default::default(),
                    turn: 0,
                    heard: None,
                    building: None,
                    ready: None,
                    network: None,
                    rest: 0.,
                    missed: 0.,
                });
            }
        }
        let share = ask.remaining() / self.lanes.len().max(1) as u32;
        for lane in &mut self.lanes {
            lane.measure(&ask.share(share), materials);
            lane.build(library, load, self.busy, seconds);
        }
    }

    /// What a slot plays now. `None` for one that is not measured.
    pub fn choice(&self, whose: Whose) -> Option<(Option<Place>, Info)> {
        let lane = self.lanes.iter().find(|lane| lane.target.answer.whose == whose)?;
        let ready = lane.ready.as_ref().filter(|_| !self.busy);
        let mut info = Info { lane: lane.id, ..Info::new(&lane.target, lane.heard.as_ref()) };
        let answer = lane.target.answer;
        let place = match (&lane.heard, ready) {
            // A room has its kind until the first pass has ended. Of any other place nothing is known.
            (None, _) => matches!(info.whose, Whose::Room(_)).then(|| network(answer.reverb, answer.level)),
            (Some(heard), _) if !heard.audible() => None,
            (_, Some((_, response))) => {
                (info.plays, info.length, info.limited) = ("scene", response.seconds(), response.limited());
                response.with_level(answer.level).ok().map(Place::Response)
            }
            (_, None) => {
                info.because = Some(if self.busy { "mixer load" } else { "preparing" });
                lane.network.map(Place::Network)
            }
        };
        Some((place, info))
    }
}

impl Lane {
    fn measure(&mut self, ask: &Rays, materials: &Materials) {
        let Target { at, via, .. } = self.target;
        let pass = self.pass.get_or_insert_with(|| {
            // Small steps of the ear keep the filter, but not one through a wall.
            let old = self.at.filter(|old| {
                old.distance_to(at) < STEP * f64::from(ask.metre)
                    && ask.wall_between(*old, at).is_none_or(|wall| !wall.parts())
            });
            let part = (self.turn as u32, PARTS as u32);
            Box::new(Round::new(*self.at.insert(old.unwrap_or(at)), FIRST, part, via.is_none()))
        });
        if !pass.advance(ask, materials) {
            return;
        }
        self.last[self.turn] = self.pass.take();
        let passes = self.last.iter().flatten().map(|pass| &**pass);
        self.heard = self.last[self.turn].as_deref().map(|last| Survey::of(last, passes));
        self.turn = (self.turn + 1) % PARTS;
    }

    fn build(&mut self, library: &Library, load: f32, busy: bool, seconds: f32) {
        self.rest = (self.rest - seconds).max(0.);
        if let Some((_, worker)) = &self.building {
            let result = match worker.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    Err(Fault::new("the echo worker stopped").fix("the engine tries again by itself"))
                }
                Ok(result) => result,
            };
            let survey = self.building.take().map(|(survey, _)| survey);
            match result {
                Ok(response) => self.ready = survey.map(|survey| (survey, response)),
                Err(fault) => {
                    library.fault(fault);
                    self.rest = 1.;
                }
            }
        }
        let Some(new) = self.heard.as_ref().filter(|new| new.audible()) else { return };
        let fit = new.fit(self.target.answer.level);
        // While a filter plays, the network can follow without a sound.
        let free = if busy { self.rest <= 0. } else { self.ready.is_some() };
        if self.network.is_none_or(|old| free && !alike(&old, &fit)) {
            self.network = Some(fit);
            if busy {
                self.rest = REST;
            }
        }
        let done = self.ready.as_ref().is_some_and(|(old, response)| {
            let longer = response.limited() && load <= 0.5;
            !longer && !old.differs(new)
        });
        if done || busy || self.rest > 0. {
            return;
        }
        // The mixer converts to the rate of the device, and a new response can follow an old one of the same rate.
        match Response::prepare(new.energy.clone(), new.early.clone(), echo::RATE, new.seconds, load) {
            Ok(worker) => {
                self.building = Some((new.clone(), worker));
                self.rest = REST;
            }
            Err(fault) if fault.cause == "both echo workers are busy" => {}
            Err(fault) => {
                library.fault(fault);
                self.rest = 1.;
            }
        }
    }
}

impl Info {
    pub fn new(target: &Target, heard: Option<&Survey>) -> Self {
        Self {
            lane: 0,
            whose: target.room,
            plays: heard.map_or("measuring", |heard| if heard.audible() { "fitted" } else { "nothing" }),
            because: None,
            length: 0.,
            limited: false,
            size: heard.map_or(target.answer.reverb.size, |heard| heard.size),
            decay: heard.map_or([0.; 4], |heard| heard.decay),
            open: heard.map_or(0., |heard| heard.open),
            via: target.via,
            turn: target.turn,
        }
    }
}

impl Survey {
    pub fn audible(&self) -> bool {
        !self.early.is_empty()
            || self.energy.early.iter().flatten().flatten().chain(self.energy.late.iter().flatten()).any(|&n| n > 0)
    }

    /// By more than 1 dB, which is three steps, in anything that is not at the end of its tail.
    fn differs(&self, other: &Self) -> bool {
        let bytes = |of: &Self| {
            let early = of.energy.early.into_iter().flatten().flatten();
            early.chain(of.energy.late.into_iter().flatten())
        };
        self.early != other.early
            || self.energy.from != other.energy.from
            || bytes(self).zip(bytes(other)).any(|(a, b)| a.max(b) > 48 && a.abs_diff(b) >= 3)
    }

    /// A delay network that is about like it, until the filter is ready or while the mixer is too busy for one.
    fn fit(&self, level: f32) -> Reverb {
        let base = Reverb::HALL.sized(self.size);
        let early = self.early.iter().map(|tap| tap.gain[1].powi(2)).sum::<f32>().sqrt();
        let [low, a, b, high] = self.decay;
        let decay = [low, (a + b) * 0.5, high].map(|t| t.clamp(0.05, 30.));
        let late = steady(&self.energy).sqrt();
        Reverb { decay, early: (early * level).min(4.), late: (late * level).min(4.), ..base }
    }
}

/// Whether nobody would hear the difference well enough to want a new network for it. The size comes from
/// six rays, which a pillar in the way changes, and counts for little next to the rest.
fn alike(old: &Reverb, new: &Reverb) -> bool {
    let near = |a: f32, b: f32, most: f32| a.max(0.01) < b.max(0.01) * most && b.max(0.01) < a.max(0.01) * most;
    old.decay.iter().zip(&new.decay).all(|(&a, &b)| near(a, b, 1.4))
        && near(old.early, new.early, 1.6)
        && near(old.late, new.late, 1.4)
}

#[cfg(test)]
impl Scene {
    /// A picture of a test takes no time. Let the workers have theirs, and leave the result to the next picture.
    pub(in crate::sound) fn wait_for_workers(&mut self) {
        for (_, worker) in self.lanes.iter_mut().filter_map(|lane| lane.building.as_mut()) {
            let result = worker.recv_timeout(std::time::Duration::from_secs(15)).unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            send.send(result).unwrap();
            *worker = receive;
        }
    }
}
