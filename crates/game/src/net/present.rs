//! What a guest draws, independently from the corrected state used by movement and aim.
use super::figure::{self, Follower, Move};
use super::plan::When;
use super::replicate::Replica;
use super::{Multiplayer, Plan};
use crate::session::Session;
use agentengine_animation::Animator;
use agentengine_core::{Quat, Tick, Vec2, Vec3};
use agentengine_net::predict::INTERVAL;
use agentengine_reflect::Component;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, PartialEq)]
enum Pose {
    Space(Transform),
    Flat(Transform2),
}
impl Pose {
    fn position(self) -> Vec3 {
        match self {
            Self::Space(t) => t.position,
            Self::Flat(t) => Vec3::new(t.position.x, t.position.y, 0.),
        }
    }
    fn turned(self) -> (Vec3, Quat) {
        let turn = if let Self::Space(t) = self { t.rotation } else { Quat::IDENTITY };
        (self.position(), turn)
    }
    fn shifted(self, offset: Vec3) -> Self {
        match self {
            Self::Space(mut t) => {
                t.position += offset;
                Self::Space(t)
            }
            Self::Flat(mut t) => {
                t.position += Vec2::new(offset.x, offset.y);
                Self::Flat(t)
            }
        }
    }
    fn between(self, other: Self, weight: f64) -> Self {
        if weight > 1. {
            return other.shifted((other.position() - self.position()) * (weight - 1.));
        }
        match (self, other) {
            (Self::Space(a), Self::Space(b)) => Self::Space(a.between(&b, weight)),
            (Self::Flat(a), Self::Flat(b)) => Self::Flat(a.between(&b, weight)),
            _ => other,
        }
    }
}

#[derive(Default)]
struct Track {
    history: VecDeque<(Tick, Pose)>,
    shown: Option<Pose>,
}
impl Track {
    fn add(&mut self, tick: Tick, pose: Pose) {
        if self.history.back().is_some_and(|(old, _)| *old >= tick) {
            return;
        }
        if self.history.len() == 32 {
            self.history.pop_front();
        }
        self.history.push_back((tick, pose));
    }
    /// The two samples around this tick. Nothing if there is only one that counts.
    fn around(&self, tick: u64) -> Option<[(Tick, Pose); 2]> {
        if tick <= self.history[0].0.0 || self.history.len() < 2 {
            return None;
        }
        let index = self.history.partition_point(|(t, _)| t.0 < tick).min(self.history.len() - 1);
        let (mut a, from) = self.history[index - 1];
        let (b, to) = self.history[index];
        // The host seldom repeats where something stands. So it has moved just before this one.
        let stood = index > 1 && self.history[index - 2].1 == from;
        if stood && b.0 - a.0 > INTERVAL {
            a = Tick(b.0 - INTERVAL);
        }
        Some([(a, from), (b, to)])
    }
    fn at(&self, tick: u64) -> (Pose, bool) {
        let Some([(a, from), (b, to)]) = self.around(tick) else { return (self.history[0].1, false) };
        let bound = b.0.saturating_add(INTERVAL);
        let weight = tick.min(bound).saturating_sub(a.0) as f64 / (b.0 - a.0) as f64;
        // What stands still is where it should be, however old its place is.
        (from.between(to, weight), tick > bound && from != to)
    }
    /// How it moves at this tick, for its figure. What waits for the next sample stands, and so does what moves later.
    fn way(&self, tick: u64, way: Move) -> Move {
        match self.around(tick) {
            Some([(a, from), (b, to)]) if a.0 < tick && tick <= b.0.saturating_add(INTERVAL) => {
                way.between(from.turned(), to.turned(), b.0 - a.0)
            }
            _ => way,
        }
    }
}

/// Two endpoints for the current display interval. Attached parts, Frame, camera and sprites use
/// the same interval and the same frame weight.
#[derive(Default)]
pub(crate) struct Display {
    space: BTreeMap<Entity, [Transform; 2]>,
    flat: BTreeMap<Entity, [Transform2; 2]>,
    /// The figures of roots, and whether the game moves their clips.
    pub figures: Vec<(Entity, bool)>,
}
impl Display {
    // Camera controllers sample the same poses that a picture uses. Restore the simulation poses
    // before sampling aim or taking another step. Attached cameras use Places directly.
    fn follow<G: Multiplayer>(&self, session: &mut Session<G>, cuts: &[Entity]) {
        let game = &mut session.state.game;
        let Some(world) = game.world_mut() else { return };
        let flat = world.first::<agentengine_sprite::Camera2>().is_some();
        let space = world.first::<crate::Rig>().is_some();
        if !flat && !space {
            return;
        }
        let mut restore = Vec::new();
        if flat {
            for (&e, [_, after]) in &self.flat {
                if let Some(t) = world.get_mut::<Transform2>(e) {
                    restore.push((e, Pose::Flat(*t)));
                    *t = *after;
                }
            }
            for e in agentengine_sprite::follow_cuts(world, Tick::DT, cuts) {
                session.past.forget(e);
            }
        }
        if space {
            for (&e, [_, after]) in &self.space {
                if let Some(t) = world.get_mut::<Transform>(e) {
                    restore.push((e, Pose::Space(*t)));
                    *t = *after;
                }
            }
            crate::rig::follow(game, &session.state.base.library, cuts);
        }
        if let Some(world) = game.world_mut() {
            for (e, pose) in restore {
                match pose {
                    Pose::Space(p) => {
                        world.insert(e, p);
                    }
                    Pose::Flat(p) => {
                        world.insert(e, p);
                    }
                }
            }
        }
    }
    pub fn space(&self, e: Entity, w: f64) -> Option<Transform> {
        let [a, b] = self.space.get(&e)?;
        Some(a.between(b, w))
    }
    pub fn flat(&self, e: Entity, w: f64) -> Option<Transform2> {
        let [a, b] = self.flat.get(&e)?;
        Some(a.between(b, w))
    }
    pub fn cut(&mut self, e: Entity) {
        self.space.remove(&e);
        self.flat.remove(&e);
    }
}

#[derive(Default)]
pub(super) struct Presentation {
    tracks: BTreeMap<Entity, Track>,
    figures: BTreeMap<Entity, Follower>,
    offset: Option<(Entity, Vec3, u8)>,
    pub underruns: u64,
    pub largest: f64,
    pub shown: u64,
    extra: u64,
    stable: u32,
}

impl Presentation {
    pub fn forget(&mut self, e: Entity) {
        self.tracks.remove(&e);
        if self.offset.is_some_and(|(who, _, _)| who == e) {
            self.offset = None;
        }
    }
    pub(super) fn displacement(&self, e: Entity) -> Vec3 {
        self.offset
            .filter(|(who, _, _)| *who == e)
            .map_or(Vec3::ZERO, |(_, amount, left)| amount * (f64::from(left) / 6.))
    }
    pub fn position(&self, world: &World, e: Entity) -> Option<Vec3> {
        let position = world
            .get::<Transform>(e)
            .map(|p| p.position)
            .or_else(|| world.get::<Transform2>(e).map(|p| Vec3::new(p.position.x, p.position.y, 0.)))?;
        Some(position + self.displacement(e))
    }
    pub fn correct(&mut self, world: &World, e: Entity, old: Vec3, cut: f64) {
        self.offset = None;
        let Some(now) = self.position(world, e) else { return };
        let change = old - now;
        self.largest = self.largest.max(change.length());
        if change.length() < cut {
            self.offset = Some((e, change, 6));
        } else {
            self.forget(e);
        }
    }
    pub fn show<G: Multiplayer>(
        &mut self,
        session: &mut Session<G>,
        plan: &Plan<G>,
        replica: &mut Replica,
        (owner, ground): (Option<Entity>, Option<bool>),
        now: Tick,
        delay: u64,
    ) {
        let Some(world) = session.state.game.world() else { return };
        self.shown = self.shown.max(now.0.saturating_sub(delay + 2 * INTERVAL + self.extra));
        let mut display = Display::default();
        let mut missed = false;
        let mut limp = Vec::new();
        let animated = world.first::<Animator>().is_some();
        let mut moves = BTreeMap::new();
        for (&id, &e) in &replica.local {
            let kind = &plan.kinds[replica.kinds[&id] as usize];
            let sample = |name| kind.fields.iter().any(|f| f.when == When::Sample && f.name == name);
            let pose = if sample(Transform::NAME) {
                world.get::<Transform>(e).copied().map(Pose::Space)
            } else if sample(Transform2::NAME) {
                world.get::<Transform2>(e).copied().map(Pose::Flat)
            } else {
                None
            };
            let local = owner == Some(e);
            let Some(pose) = pose else {
                self.forget(e);
                if animated {
                    let turn = world.global(e).basis.get_rotation_quaternion();
                    moves.insert(e, Move { own: local.then_some(ground), ..Move::new(id, turn) });
                }
                continue;
            };
            let offset = self.displacement(e);
            let track = self.tracks.entry(e).or_default();
            let current = if local {
                pose.shifted(offset)
            } else {
                track.add(replica.last[&id], pose);
                let (shown, held) = track.at(self.shown);
                missed |= held;
                if let Pose::Space(place) = shown
                    && replica.down.contains_key(&id)
                {
                    limp.push((e, place));
                }
                shown
            };
            let previous = track.shown.replace(current).unwrap_or(current);
            if animated {
                let way = Move::new(id, current.turned().1);
                let way = if local {
                    Move { own: Some(ground), ..way.between(previous.turned(), current.turned(), 1) }
                } else {
                    track.way(self.shown, way)
                };
                moves.insert(e, way);
            }
            match (previous, current) {
                (Pose::Space(a), Pose::Space(b)) => {
                    display.space.insert(e, [a, b]);
                }
                (Pose::Flat(a), Pose::Flat(b)) => {
                    display.flat.insert(e, [a, b]);
                    session.past.show(e, a, b);
                }
                _ => {}
            }
        }
        if !moves.is_empty()
            && let Some(world) = session.state.game.world_mut()
        {
            let library = &session.state.base.library;
            let tracks = &mut replica.figures;
            let faults = figure::show(&mut self.figures, tracks, &moves, world, library, self.shown, now.0);
            faults.iter().for_each(|fault| session.once(fault));
            display.figures = self.figures.iter().map(|(&figure, follower)| (figure, follower.by_game)).collect();
        }
        if !replica.down.is_empty()
            && let Some(world) = session.state.game.world_mut()
        {
            // The limbs have places in the world. The pose has to begin at the root that the picture shows.
            for (e, place) in limp {
                world.insert(e, place);
            }
            let library = &session.state.base.library;
            let faults = super::doll::show(&mut replica.down, &replica.local, world, library, owner, Tick(self.shown));
            faults.iter().for_each(|fault| session.once(fault));
        }
        display.follow(session, &replica.cuts);
        session.places.display = Some(Box::new(display));
        if let Some((_, _, left)) = &mut self.offset {
            *left -= 1;
            if *left == 0 {
                self.offset = None;
            }
        }
        if missed {
            self.underruns += 1;
            self.stable = 0;
            self.extra = (self.extra + 1).min(2 * INTERVAL);
        } else {
            self.stable += 1;
            if self.stable >= 180 {
                self.extra = self.extra.saturating_sub(1);
                self.stable = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(places: &[(u64, f32)]) -> Track {
        let mut track = Track::default();
        for &(tick, x) in places {
            track.add(Tick(tick), Pose::Space(Transform::at(Vec3::new(x, 0., 0.))));
        }
        track
    }

    /// With much to send the host seldom repeats the place of what stands. That is no sign of a bad link.
    #[test]
    fn what_stands_is_not_late_and_starts_without_a_jump() {
        let x = |track: &Track, tick| (track.at(tick).0.position().x, track.at(tick).1);
        let still = path(&[(3, 1.), (39, 1.)]);
        assert_eq!(x(&still, 80), (1., false));
        let begins = path(&[(3, 1.), (39, 1.), (75, 4.)]);
        assert_eq!([60, 72, 73, 75].map(|tick| x(&begins, tick)), [1., 1., 2., 4.].map(|x| (x, false)));
        // Its figure stands as long as its place does.
        let speed = |tick| begins.way(tick, Move::new(1, Quat::IDENTITY)).velocity.x;
        assert_eq!([60, 72, 73, 75].map(|tick| speed(tick) > 0.), [false, false, true, true]);
        // What moves all the time and waits for its turn goes evenly, and is late when nothing comes.
        let moves = path(&[(3, 0.), (33, 30.), (63, 60.)]);
        assert_eq!([48, 66, 67].map(|tick| x(&moves, tick)), [(45., false), (63., false), (63., true)]);
    }
}
