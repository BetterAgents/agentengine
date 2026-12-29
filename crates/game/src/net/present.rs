//! What a guest draws, independently from the corrected state used by movement and aim.
use super::plan::When;
use super::replicate::Replica;
use super::{Multiplayer, Plan};
use crate::session::Session;
use agentengine_core::{Tick, Vec2, Vec3};
use agentengine_net::predict::INTERVAL;
use agentengine_reflect::Component;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy)]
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
    fn at(&self, tick: u64) -> (Pose, bool) {
        let (first, pose) = self.history[0];
        if tick <= first.0 || self.history.len() < 2 {
            return (pose, false);
        }
        let index = self.history.partition_point(|(t, _)| t.0 < tick).min(self.history.len() - 1);
        let (a, from) = self.history[index - 1];
        let (b, to) = self.history[index];
        let bound = b.0.saturating_add(INTERVAL);
        let weight = (tick.min(bound) - a.0) as f64 / (b.0 - a.0) as f64;
        (from.between(to, weight), tick > bound)
    }
}

/// Two endpoints for the current display interval. Attached parts, Frame, camera and sprites use
/// the same interval and the same frame weight.
#[derive(Default)]
pub(crate) struct Display {
    space: BTreeMap<Entity, [Transform; 2]>,
    flat: BTreeMap<Entity, [Transform2; 2]>,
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
    /// Full handles prevent a final attachment refresh reaching a reused index.
    previous_figures: Vec<Entity>,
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
        replica: &Replica,
        owner: Option<Entity>,
        now: Tick,
        delay: u64,
    ) {
        self.shown = self.shown.max(now.0.saturating_sub(delay + 2 * INTERVAL + self.extra));
        if (!self.previous_figures.is_empty() || !replica.dolls.is_empty())
            && let Some(world) = session.state.game.world_mut()
        {
            for track in replica.dolls.values() {
                track.show(world, Tick(self.shown));
            }
            // Follow the union once. Retain just this frame's figures for
            // the next presentation, even when no new packet arrived.
            let previous = self.previous_figures.len();
            if world.first::<agentengine_animation::Attached>().is_some()
                || world.first::<agentengine_animation::Spans>().is_some()
            {
                self.previous_figures.extend(replica.dolls.values().map(|track| track.figure()));
                session.state.base.library.figures_of(world).follow_sampled(world, &self.previous_figures);
            }
            self.previous_figures.drain(..previous);
        }
        let Some(world) = session.state.game.world() else { return };
        let mut display = Display::default();
        let mut missed = false;
        for (&id, &e) in &replica.local {
            let kind = &plan.kinds[replica.kinds[&id] as usize];
            // The doll track places its root and limbs together. A resting
            // figure has no periodic samples, so it cannot underrun.
            if kind.doll.is_some() && replica.dolls.contains_key(&id) {
                continue;
            }
            let sample = |name| kind.fields.iter().any(|f| f.when == When::Sample && f.name == name);
            let pose = if sample(Transform::NAME) {
                world.get::<Transform>(e).copied().map(Pose::Space)
            } else if sample(Transform2::NAME) {
                world.get::<Transform2>(e).copied().map(Pose::Flat)
            } else {
                None
            };
            let Some(pose) = pose else {
                self.forget(e);
                continue;
            };
            let local = owner == Some(e);
            let offset = self.displacement(e);
            let track = self.tracks.entry(e).or_default();
            let current = if local {
                pose.shifted(offset)
            } else {
                track.add(replica.last[&id], pose);
                let (shown, held) = track.at(self.shown);
                missed |= held;
                shown
            };
            let previous = track.shown.replace(current).unwrap_or(current);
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
