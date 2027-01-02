//! Skip comparisons only when repeating them would find no change. The solver
//! still runs with all its bodies, joints and contacts, including sleeping ones.
use super::super::JointKind;
use super::*;
use agentengine_world::Names;
use std::sync::{Arc, Weak};

pub struct Unchanged {
    versions: [u64; 5],
    /// Before any number of writes of places and velocities by the solver.
    membership: [u64; 5],
    names: Weak<Names>,
    roots: Vec<Entity>,
    suspended: Vec<Entity>,
    driven: bool,
    motors: bool,
    /// The caller has checked the projections for this set of sleeping carriers.
    grounded: Option<u64>,
}

fn versions(world: &World) -> [u64; 5] {
    [
        world.version::<Place>(),
        world.version::<Body>(),
        world.version::<Collider>(),
        world.version::<Joint>(),
        world.version::<Character>(),
    ]
}

impl Unchanged {
    // Only after a sync and a fastening that both found nothing to do.
    // Nobody notices here when something without physics above a parented link gets another parent, so none can be here.
    fn of(state: &State, world: &World, suspended: &[Entity]) -> Option<Box<Self>> {
        let mut roots = Vec::new();
        let mut driven = false;
        let mut motors = false;
        for link in state.links.iter().flatten() {
            if link.walks || link.parent.is_some() || !link.problems.is_empty() {
                return None;
            }
            // A broken joint leaves its handle for the next fastening pass.
            if link.fastened.is_some() && link.joint.is_none() {
                return None;
            }
            if let Some(joint) = &link.joint {
                if joint.strength.is_some() {
                    return None;
                }
                motors |= matches!(
                    joint.kind,
                    JointKind::Hinge { motor: Some(_), .. } | JointKind::Slider { motor: Some(_), .. }
                );
            }
            driven |= link.body.as_ref().is_some_and(|body| body.kind == BodyKind::Kinematic);
            roots.push(Entity::from_bits(link.entity));
        }
        let versions = versions(world);
        Some(Box::new(Self {
            versions,
            membership: versions,
            names: Arc::downgrade(&world.names()),
            roots,
            suspended: suspended.to_vec(),
            driven,
            motors,
            grounded: None,
        }))
    }

    fn matches(&self, world: &World, suspended: &[Entity]) -> bool {
        self.suspended == suspended
            && self.versions == versions(world)
            // Neither reparenting nor renaming touches a component column.
            && self.names.ptr_eq(&Arc::downgrade(&world.names()))
            && self.roots.iter().all(|&entity| world.parent(entity).is_none())
    }
}

impl Physics {
    /// An equality key for component membership, body groups and joint
    /// endpoints. Moving an unrelated body in the solver changes none of them.
    /// This says nothing about actual positions, velocities, names or parents.
    #[doc(hidden)]
    pub fn membership(&self, world: &World) -> [u64; 5] {
        let current = versions(world);
        self.work.unchanged.as_ref().filter(|seen| seen.versions == current).map_or(current, |seen| seen.membership)
    }

    /// Check suspended carriers against the ground immediately after a step.
    /// The key changes with the source points. Only a wholly still solve can
    /// reuse the result. Every ordinary sync drops the entire record.
    #[doc(hidden)]
    pub fn checked_ground(&mut self, version: u64, check: impl FnOnce(&Self) -> bool) -> bool {
        if self.work.unchanged.as_ref().is_some_and(|seen| seen.grounded == Some(version)) {
            return true;
        }
        let grounded = check(self);
        if let Some(seen) = &mut self.work.unchanged {
            seen.grounded = grounded.then_some(version);
        }
        grounded
    }

    /// A step with the listed character controllers temporarily set aside.
    /// Their own colliders remain in the simulation as sensors. The components
    /// are restored before returning, and queries see the shapes used for the step.
    pub fn step_with_suspended(&mut self, world: &mut World, suspended: &[Entity]) {
        self.step_among(world, &Around::without(suspended));
    }

    pub(in super::super) fn step_among(&mut self, world: &mut World, around: &Around) {
        let suspended = around.suspended;
        if suspended.is_empty() && (FLAT || self.most_extra == 0) {
            self.step_world(world, around);
            return;
        }
        if !FLAT
            && self.most_extra != 0
            && self.colliders_seen.is_some()
            && self.state.pushes.is_empty()
            && self.state.felt == inward(self.gravity)
            && let Some(seen) = &self.work.unchanged
            && seen.matches(world, suspended)
        {
            let (driven, motors) = (seen.driven, seen.motors);
            // There are no walking controllers, no pending pushes, no
            // breakable joints and no edits for the world passes to apply.
            self.state.problems.clear();
            if driven {
                self.drive(world);
            }
            let crowd = self.part_crowds();
            self.limit_extra(crowd);
            let active = self.state.islands.num_active_bodies() != 0;
            if active || motors {
                self.steer();
            }
            let listener = self.solve();
            if active || self.state.islands.num_active_bodies() != 0 {
                self.write_back(world);
            }
            if active || driven || self.state.islands.num_active_bodies() != 0 {
                // drive and write_back update the links and the world together.
                if let Some(seen) = &mut self.work.unchanged {
                    seen.versions = versions(world);
                    // Membership survives solver motion. Positions and ground rays do not.
                    seen.grounded = None;
                }
            }
            self.take_events(listener);
            return;
        }

        let mut held = Vec::new();
        for &entity in suspended {
            let character = world.remove::<Character>(entity);
            let solid = world.get::<Collider>(entity).is_some_and(|c| !c.sensor);
            if solid && let Some(collider) = world.get_mut::<Collider>(entity) {
                collider.sensor = true;
            }
            held.push((entity, character, solid));
        }
        let same = self.step_world(world, around);
        for (entity, character, solid) in held {
            if solid && let Some(collider) = world.get_mut::<Collider>(entity) {
                collider.sensor = false;
            }
            if let Some(character) = character {
                world.insert(entity, character);
            }
        }
        if !FLAT && same && self.most_extra != 0 {
            self.work.unchanged = Unchanged::of(&self.state, world, suspended);
        }
    }
}
