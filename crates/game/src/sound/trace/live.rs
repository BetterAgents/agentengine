//! A measurement, the newest request and the accepted filters have different
//! lifetimes. Keep one worker per location and coalesce changes while it runs.
use super::{Materials, Rays, Survey, Tracer};
use crate::library::Library;
use crate::sound::space::{Answer, Whose};
use crate::sound::ways::Paths;
use crate::sound::{Now, Surface};
use agentengine_audio::{Place, Response, Reverb};
use agentengine_core::{Aabb, Result, Vec3};
use agentengine_world::{Entity, World};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{Receiver, TryRecvError};

/// One of the two proposed owners, as seen from this picture.
#[derive(Clone, Copy)]
pub(in crate::sound) struct Target {
    pub answer: Answer,
    pub at: Vec3,
    pub via: Option<Entity>,
    pub turn: Vec3,
}

/// The last accepted model. Published with the sound picture, never computed by inspection.
#[derive(Clone, Copy, Debug)]
pub(in crate::sound) struct Info {
    pub whose: Whose,
    pub model: &'static str,
    pub size: [f32; 3],
    pub decay: [f32; 4],
    pub seconds: f32,
    pub limited: bool,
    pub open: f32,
    pub rays: u32,
    pub first_rays: u32,
    pub age: u32,
    pub from: Vec3,
    pub via: Option<Entity>,
    pub turn: Vec3,
}

pub(in crate::sound) struct Choice {
    pub place: Option<Place>,
    pub info: Info,
    pub unchanged: bool,
}

#[derive(Default)]
pub(in crate::sound) struct Scene {
    world: Weak<()>,
    version: Option<u32>,
    surfaces: u64,
    materials: Rc<Materials>,
    rate: u32,
    metre: f32,
    flat: bool,
    walls: Vec<((usize, Entity), u64)>,
    next: Vec<((usize, Entity), u64)>,
    lanes: Vec<Lane>,
    busy: bool,
    doors: Option<Box<Paths>>,
    // A slot may change owners repeatedly, so keep the rate limit above it.
    launches: [f32; 4],
    pub passes: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Change {
    Same,
    Geometry,
    Context,
}

struct Lane {
    target: Target,
    anchor: Vec3,
    tracer: Tracer,
    // Invalidating a worker never waits. Its version must still match when
    // the receiver is drained, including after the same ear comes back.
    revision: u64,
    building: Option<(u64, Receiver<Result<Response>>)>,
    wanted: Option<Survey>,
    ready: Option<Prepared>,
    cooldown: f32,
    refine_after: f32,
    age: u32,
    urgent: bool,
}

struct Prepared {
    survey: Survey,
    response: Response,
    slot: Option<usize>,
    age: u32,
}

impl Scene {
    /// Without source routing, ask the same graph only about the next room.
    /// This pass shares the echo allowance with the two measurements.
    pub fn doors(&mut self, ask: &Rays, rooms: &[crate::sound::space::Box3]) -> Option<&Paths> {
        ask.around.world?.first::<crate::Opening>()?;
        let paths = self.doors.get_or_insert_with(Box::default);
        paths.work(&ask.share(64), rooms, std::iter::empty(), 1.);
        Some(paths)
    }

    /// Compare synchronized collider poses, even with a stationary listener.
    /// The query uses the broad phase. Only first_hit spends a ray.
    fn changed(&mut self, ask: &Rays, ear: Vec3, library: &Library, rate: u32) -> Change {
        let world = ask.around.now.map(Now::room_world).unwrap_or_default();
        let edition = library.version();
        let reload = !self.world.ptr_eq(&world) || self.version != Some(edition);
        if reload {
            match Materials::read(library) {
                Ok(materials) => self.materials = Rc::new(materials),
                Err(fault) => library.fault(fault),
            }
            self.world = world;
            self.version = Some(edition);
        }
        let surfaces = ask.around.world.map_or(0, World::version::<Surface>);
        self.next.clear();
        let area = Aabb::new(ear, Vec3::ZERO).grow(f64::from(super::FAR * ask.metre));
        ask.walls_in(area, |id, key, _| self.next.push((id, key)));
        self.next.sort_unstable();
        let changed = if reload
            || self.surfaces != surfaces
            || self.rate != rate
            || self.metre != ask.metre
            || self.flat != ask.flat
        {
            Change::Context
        } else if self.walls != self.next {
            Change::Geometry
        } else {
            Change::Same
        };
        std::mem::swap(&mut self.walls, &mut self.next);
        self.surfaces = surfaces;
        self.rate = rate;
        self.metre = ask.metre;
        self.flat = ask.flat;
        changed
    }

    pub fn work(
        &mut self,
        ask: &Rays,
        ear: Vec3,
        targets: &[Target],
        library: &Library,
        rate: u32,
        load: f32,
        seconds: f32,
    ) {
        let changed = self.changed(ask, ear, library, rate);
        self.busy = load > 0.75 || self.busy && load > 0.5;
        for remaining in &mut self.launches {
            *remaining = (*remaining - seconds).max(0.);
        }
        self.lanes.retain(|lane| targets.iter().any(|t| t.answer.whose == lane.target.answer.whose));
        for target in targets {
            let index = self.lanes.iter().position(|lane| lane.target.answer.whose == target.answer.whose);
            let lane = match index {
                Some(i) => &mut self.lanes[i],
                None => {
                    self.lanes.push(Lane::new(*target, self.materials.clone()));
                    self.lanes.last_mut().unwrap()
                }
            };
            let distance = lane.anchor.distance_to(target.at) / f64::from(ask.metre);
            if changed != Change::Same
                || distance >= 1.
                || lane.target.via != target.via
                || lane.target.answer.level != target.answer.level
            {
                let keep = changed != Change::Context
                    && distance < 4.
                    && lane.target.via == target.via
                    && lane.target.answer.level == target.answer.level;
                lane.restart(*target, self.materials.clone(), keep);
            }
            lane.target = *target;
        }
        // Leave room for high-cost colliders. Two measurements share one
        // allowance even when both start and finish on the same picture.
        let budget = if self.lanes.iter().any(|lane| lane.urgent) { 288 } else { 144 };
        let share = budget / targets.len().max(1) as u32;
        for lane in &mut self.lanes {
            let before = lane.tracer.sequence;
            lane.advance(&ask.share(share), seconds, library);
            self.passes += lane.tracer.sequence - before;
            if !self.busy
                && let Some(permit) = self.launches.iter_mut().find(|time| **time <= 1e-6)
                && lane.submit(rate, load, library, Response::prepare)
            {
                *permit = 1.;
            }
        }
    }

    pub fn choice(&self, slot: usize, whose: Whose) -> Option<Choice> {
        let lane = self.lanes.iter().find(|lane| lane.target.answer.whose == whose)?;
        Some(lane.choice(slot, self.busy))
    }

    pub fn accepted(&mut self, slot: usize, info: Option<Info>) {
        for lane in &mut self.lanes {
            if let Some(ready) = &mut lane.ready {
                if info.is_some_and(|i| i.whose == lane.target.answer.whose && i.model == "scene") {
                    if ready.slot.is_none() {
                        // A fresh convolver has no history of earlier sends.
                        // Give an unchanged room one tail before replacing
                        // its first estimate with the four-pass average.
                        lane.refine_after = ready.response.seconds();
                    }
                    ready.slot = Some(slot);
                } else if ready.slot == Some(slot) {
                    ready.slot = None;
                    if ready.response.limited() {
                        // A subsequent admission at low load can recover the full tail.
                        lane.ready = None;
                    }
                }
            }
        }
    }
}

impl Lane {
    fn new(target: Target, surfaces: Rc<Materials>) -> Self {
        Self {
            target,
            anchor: target.at,
            tracer: Tracer { surfaces, ..Tracer::default() },
            revision: 0,
            building: None,
            wanted: None,
            ready: None,
            cooldown: 0.,
            refine_after: 0.,
            age: 0,
            urgent: false,
        }
    }

    fn restart(&mut self, target: Target, surfaces: Rc<Materials>, keep: bool) {
        self.revision = self.revision.wrapping_add(1);
        self.anchor = target.at;
        self.urgent = self.tracer.sequence == 0 && self.tracer.round.is_some();
        self.tracer = Tracer { surfaces, ..Tracer::default() };
        self.wanted = None;
        self.refine_after = 0.;
        // Only an already sounding filter may bridge a short walk or an
        // opening door. A waiting response must never become audible later.
        if !keep || self.ready.as_ref().is_some_and(|r| r.slot.is_none()) {
            self.ready = None;
        }
        self.age = 0;
    }

    fn advance(&mut self, ask: &Rays, seconds: f32, library: &Library) {
        self.cooldown = (self.cooldown - seconds).max(0.);
        self.refine_after = (self.refine_after - seconds).max(0.);
        self.age = self.age.saturating_add(1);
        if let Some(ready) = &mut self.ready {
            ready.age = ready.age.saturating_add(1);
        }
        // Repeated identical pictures cost no rays after four strata.
        if self.tracer.sequence < 4
            && let Some(mut survey) = self.tracer.measure(ask, self.anchor)
            && matches!(self.tracer.sequence, 1 | 4)
        {
            self.urgent = false;
            survey.scale(self.target.answer.level);
            if self.wanted.as_ref().is_none_or(|old| old.differs(&survey)) {
                self.revision = self.revision.wrapping_add(1);
                self.age = 0;
                if !survey.audible() || self.ready.as_ref().is_some_and(|r| r.slot.is_none()) {
                    self.ready = None;
                }
                self.wanted = Some(survey);
            }
        }
        self.drain(library);
    }

    fn submit(
        &mut self,
        rate: u32,
        load: f32,
        library: &Library,
        prepare: impl FnOnce(
            agentengine_audio::Energy,
            Vec<agentengine_audio::Bounce>,
            u32,
            f32,
            f32,
        ) -> Result<Receiver<Result<Response>>>,
    ) -> bool {
        if self.building.is_some() || self.cooldown > 1e-6 || self.refine_after > 0. {
            return false;
        }
        let Some(wanted) = &self.wanted else { return false };
        if !wanted.audible() || self.ready.as_ref().is_some_and(|r| !r.survey.differs(wanted)) {
            return false;
        }
        match prepare(wanted.energy.clone(), wanted.early.clone(), rate, wanted.seconds, load) {
            Ok(worker) => {
                self.building = Some((self.revision, worker));
                self.cooldown = 0.25;
                true
            }
            Err(fault) if fault.cause == "both echo workers are busy" => false,
            Err(fault) => {
                library.fault(fault);
                self.cooldown = 1.;
                false
            }
        }
    }

    fn drain(&mut self, library: &Library) {
        let Some((revision, worker)) = &self.building else { return };
        let result = match worker.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(agentengine_core::Fault::new("the echo worker stopped")
                .fix("keep the fitted room until its replacement is ready")),
            Ok(result) => result,
        };
        let current = *revision == self.revision;
        self.building = None;
        if current && let Some(survey) = &self.wanted {
            match result {
                Ok(response) => {
                    self.ready = Some(Prepared { survey: survey.clone(), response, slot: None, age: self.age });
                }
                Err(fault) => library.fault(fault),
            }
        }
    }

    fn choice(&self, slot: usize, busy: bool) -> Choice {
        let Target { answer, turn, via, .. } = self.target;
        let mut info = Info {
            whose: answer.whose,
            model: "measuring",
            size: answer.reverb.size,
            decay: [0.; 4],
            seconds: 0.,
            limited: false,
            rays: 0,
            first_rays: 0,
            age: self.age,
            open: 0.,
            from: turn,
            via,
            turn,
        };
        let ready = self.ready.as_ref().filter(|_| !busy);
        let Some(survey) = ready.map(|r| &r.survey).or(self.wanted.as_ref()) else {
            return Choice { place: None, info, unchanged: false };
        };
        info.size = survey.size;
        info.open = survey.open;
        info.decay = survey.decay;
        info.rays = survey.rays;
        info.first_rays = survey.first_rays;
        if via.is_none() {
            info.from = Vec3::from(survey.energy.from.map(|v| f32::from(v) / 127.));
        }
        if let Some(ready) = ready {
            info.model = "scene";
            info.age = ready.age;
            info.seconds = ready.response.seconds();
            info.limited = ready.response.limited();
            return Choice {
                place: Some(Place::Response(ready.response.clone())),
                info,
                unchanged: ready.slot == Some(slot),
            };
        }
        if !survey.audible() {
            info.model = if self.tracer.stats.inside { "inside" } else { "silent" };
            return Choice { place: None, info, unchanged: false };
        }
        info.model = "fitted";
        let reverb = survey.fit(answer.level);
        info.seconds = reverb.decay[1];
        Choice { place: Some(Place::Network(reverb)), info, unchanged: false }
    }
}

impl Survey {
    fn scale(&mut self, level: f32) {
        if level == 1. {
            return;
        }
        let change = (20. / 0.376) * level.log10();
        for sample in self.energy.early.iter_mut().flatten().flatten().chain(self.energy.late.iter_mut().flatten()) {
            if *sample > 0 {
                *sample = (f32::from(*sample) + change).round().clamp(0., 255.) as u8;
            }
        }
        for tap in &mut self.early {
            tap.gain = tap.gain.map(|gain| (gain * level).min(4.));
        }
    }

    fn audible(&self) -> bool {
        self.early.iter().any(|tap| tap.gain.iter().any(|&gain| gain > 0.))
            || self.energy.early.iter().flatten().flatten().chain(self.energy.late.iter().flatten()).any(|&n| n > 0)
    }

    fn differs(&self, other: &Self) -> bool {
        // Three byte steps are just over one dB. Do not rebuild for changes
        // down in the quantization noise of an otherwise silent tail.
        let changed = |(&a, &b): (&u8, &u8)| a.max(b) > 48 && a.abs_diff(b) >= 3;
        self.early != other.early
            || self.energy.from != other.energy.from
            || self
                .energy
                .early
                .iter()
                .flatten()
                .flatten()
                .zip(other.energy.early.iter().flatten().flatten())
                .any(changed)
            || self.energy.late.iter().flatten().zip(other.energy.late.iter().flatten()).any(changed)
    }

    fn fit(&self, level: f32) -> Reverb {
        let loud = level * (1. - self.open).sqrt();
        let base = Reverb::HALL.sized(self.size);
        Reverb {
            decay: [self.decay[0], (self.decay[1] + self.decay[2]) * 0.5, self.decay[3]].map(|t| t.clamp(0.05, 30.)),
            early: base.early * loud,
            late: base.late * loud,
            ..base
        }
    }
}

#[cfg(all(test, feature = "physics"))]
impl Scene {
    /// Let a deterministic offline picture stand for a real interval on the
    /// worker. Leave delivery, validation and admission to the next picture.
    pub(in crate::sound) fn wait_for_workers(&mut self) {
        for lane in &mut self.lanes {
            if let Some((_, worker)) = &mut lane.building {
                let result = worker.recv_timeout(std::time::Duration::from_secs(15)).unwrap();
                let (send, receive) = std::sync::mpsc::channel();
                send.send(result).unwrap();
                *worker = receive;
            }
        }
    }
}

#[cfg(all(test, feature = "physics"))]
mod tests {
    use super::*;
    use agentengine_audio::Energy;

    fn target() -> Target {
        Target {
            answer: Answer { whose: Whose::Measured(0), part: 1., reverb: Reverb::HALL, level: 1., dull: 0. },
            at: Vec3::ZERO,
            via: None,
            turn: Vec3::ZERO,
        }
    }

    fn request() -> Survey {
        Survey {
            energy: Energy { early: [[[0; 4]; 20]; 4], late: [[130; 92]; 4], from: [0; 3] },
            early: Vec::new(),
            size: [4.; 3],
            decay: [0.4; 4],
            open: 0.,
            rays: 1000,
            first_rays: 64,
            seconds: 0.5,
        }
    }

    #[test]
    fn even_a_return_to_the_same_location_cannot_revive_a_cancelled_worker() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().to_owned());
        let mut lane = Lane::new(target(), Rc::default());
        let survey = request();
        let (send, receive) = std::sync::mpsc::channel();
        lane.building = Some((lane.revision, receive));
        lane.wanted = Some(survey.clone());
        for at in [Vec3::UP * 2., Vec3::BACK * 5., Vec3::ZERO] {
            lane.restart(Target { at, ..target() }, Rc::default(), false);
        }
        lane.wanted = Some(survey.clone());
        let old = Response::from_energy(&survey.energy, &survey.early, 44100, survey.seconds);
        send.send(old).unwrap();
        lane.drain(&library);
        assert!(lane.ready.is_none() && lane.building.is_none());
        assert_eq!(lane.choice(0, false).info.model, "fitted");
    }

    #[test]
    fn busy_workers_keep_the_latest_request_and_play_the_fit() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().to_owned());
        let mut lane = Lane::new(target(), Rc::default());
        lane.wanted = Some(request());
        assert!(!lane.submit(48000, 0., &library, |_, _, _, _, _| {
            Err(agentengine_core::Fault::new("both echo workers are busy"))
        }));
        assert!(library.take_faults().is_empty());
        assert!(lane.building.is_none());
        assert_eq!(lane.choice(0, false).info.model, "fitted");
        lane.wanted.as_mut().unwrap().energy.late[1][0] = 180;
        assert!(lane.submit(48000, 0., &library, |energy, taps, rate, seconds, _| {
            assert_eq!(energy.late[1][0], 180);
            let (send, receive) = std::sync::mpsc::channel();
            send.send(Response::from_energy(&energy, &taps, rate, seconds)).unwrap();
            Ok(receive)
        }));
        lane.drain(&library);
        assert_eq!(lane.choice(0, false).info.model, "scene");
        assert_eq!(lane.choice(0, true).info.model, "fitted");
        lane.cooldown = 0.;
        assert!(!lane.submit(48000, 0., &library, |_, _, _, _, _| panic!("duplicate job")));
    }

    #[test]
    fn a_band_must_change_by_more_than_one_decibel() {
        let mut next = request();
        let old = next.clone();
        next.energy.late[2][3] += 2;
        assert!(!old.differs(&next));
        next.energy.late[2][3] += 1;
        assert!(old.differs(&next));
        next.scale(0.);
        assert!(!next.audible());
    }
}
