//! Many fixed things in one place. Each body there touches all of them, and it may leave out none that holds it.
//!
//! A fixed collider is **spare** if at least [`HOLD`] others that are not spare fill all of its place: solid shapes
//! around it, or the same shape at nearly the same place. Whatever would touch it touches those. So bodies leave it out.
//! What is hollow, a sensor, a one-way platform or in a [group](super::Body::group) neither is spare nor makes another
//! one so. That things overlap says nothing: a house overlaps with all that stands in it.
use super::crowd::{notices, renew};
use super::dim::*;
use super::events::owner;
use super::physics::{Physics, State};
use agentengine_world::Entity;
use rapier::geometry::{Aabb, Collider as Solid};
use rapier::parry::partitioning::{Bvh, BvhBuildStrategy};

/// Fewer in one place are common, such as two floors, and cost little.
const HOLD: usize = 8;
/// So far something may reach out of what holds it, as a part of its own thinnest side.
const NEAR: f32 = 0.01;

/// What a spare one and those that leave it out no longer do. Any other fixed one still does it with them.
pub(super) const GROUND: ActiveCollisionTypes =
    ActiveCollisionTypes::DYNAMIC_FIXED.union(ActiveCollisionTypes::KINEMATIC_FIXED);

/// Of a fixed one: it is spare.
pub(super) fn leaves_ground(solid: &Solid) -> bool {
    !solid.active_collision_types().contains(ActiveCollisionTypes::DYNAMIC_FIXED)
}

struct Fixed<'a> {
    handle: ColliderHandle,
    solid: &'a Solid,
    /// Of the entity and its shape.
    look: Option<(u64, Vector)>,
    around: Aabb,
    /// Half of its box, and the largest is first.
    half: Vector,
}

impl Fixed<'_> {
    fn reaches(&self) -> f32 {
        2. * NEAR * self.half.min_element()
    }
    /// Whether it fills all of the place of another one.
    fn holds(&self, other: &Self) -> bool {
        let reach = other.reaches();
        if !self.around.loosened(reach).contains(&other.around)
            || self.solid.collision_groups() != other.solid.collision_groups()
        {
            return false;
        }
        let seen = self.solid.position().inv_mul(other.solid.position());
        let bounds = other.solid.shape().compute_local_aabb();
        let corners = bounds.vertices();
        let same = self.look.is_some() && self.look == other.look;
        (same && corners.iter().all(|&corner| (seen * corner).distance(corner) <= reach))
            || (self.solid.shape().is_convex()
                && corners.iter().all(|&corner| {
                    let at = seen * corner;
                    let near = self.solid.shape().project_local_point(at, true);
                    near.is_inside || near.point.distance(at) <= reach
                }))
    }
}

impl State {
    fn is_fixed(&self, solid: &Solid) -> bool {
        solid.parent().and_then(|body| self.bodies.get(body)).is_none_or(RigidBody::is_fixed)
    }
    pub(super) fn is_spare(&self, solid: &Solid) -> bool {
        leaves_ground(solid) && self.is_fixed(solid)
    }
    /// A fixed one that can be spare or make others so.
    fn fixed(&self, handle: ColliderHandle) -> Option<Fixed<'_>> {
        let solid = self.colliders.get(handle)?;
        let shape = solid.shape();
        let hollow = shape.as_composite_shape().is_some() && shape.as_compound().is_none();
        if !self.is_fixed(solid) || hollow || solid.is_sensor() || !solid.active_hooks().is_empty() {
            return None;
        }
        let link = self.links.get(Entity::from_bits(owner(solid)).index()).and_then(Option::as_ref);
        let look = link.and_then(|link| link.collider.as_ref()).map(|outfit| (outfit.shape, outfit.scale));
        let half = shape.compute_local_aabb().half_extents();
        Some(Fixed { handle, solid, look, around: solid.compute_aabb(), half })
    }

    /// The fixed ones whose boxes touch this one.
    fn beside(&self, one: &Fixed) -> impl Iterator<Item = Fixed<'_>> {
        let dispatcher = self.narrow.query_dispatcher();
        let filter = QueryFilter::only_fixed().exclude_sensors();
        let query = self.broad.as_query_pipeline(dispatcher, &self.bodies, &self.colliders, filter);
        let (around, handle) = (one.around, one.handle);
        let near: Vec<_> = query.intersect_aabb_conservative(around).map(|(other, _)| other).collect();
        near.into_iter().filter(move |&other| other != handle).filter_map(|other| self.fixed(other))
    }

    /// Whether so many are around a new one, or in it, that somebody can be spare.
    fn is_stacked(&self, new: &Fixed) -> bool {
        let near = self.beside(new).filter(|other| {
            other.around.loosened(new.reaches()).contains(&new.around)
                || new.around.loosened(other.reaches()).contains(&other.around)
        });
        near.take(HOLD).count() == HOLD
    }

    /// Whether each spare one still has enough that hold it.
    fn is_held(&self) -> bool {
        let mut spare = self.colliders.iter().filter(|(_, solid)| self.is_spare(solid));
        spare.all(|(handle, _)| {
            self.fixed(handle).is_some_and(|one| {
                let hold = self.beside(&one).filter(|other| !leaves_ground(other.solid) && other.holds(&one));
                hold.take(HOLD).count() == HOLD
            })
        })
    }

    fn find_spare(&self) -> Vec<(ColliderHandle, bool)> {
        let mut all: Vec<_> = self.colliders.iter().filter_map(|(handle, _)| self.fixed(handle)).collect();
        // The largest first, as only they can hold others. Then by entity, so that a load changes nothing.
        let size = |one: &Fixed| one.half.to_array().iter().product::<f32>();
        all.sort_by_cached_key(|one| (std::cmp::Reverse(size(one).to_bits()), owner(one.solid)));
        let around: Vec<_> = all.iter().map(|one| one.around).collect();
        let tree = Bvh::from_leaves(BvhBuildStrategy::Binned, &around);
        let mut spare = vec![false; all.len()];
        for (i, one) in all.iter().enumerate() {
            let middle = Aabb::new(one.around.center(), one.around.center());
            let hold =
                tree.intersect_aabb(&middle).map(|j| j as usize).filter(|&j| j < i && !spare[j] && all[j].holds(one));
            spare[i] = hold.take(HOLD).count() == HOLD;
        }
        all.iter().zip(spare).map(|(one, spare)| (one.handle, spare)).collect()
    }
}

impl Physics {
    /// Look who is spare after fixed things have changed. A save between this and the step has it.
    pub(super) fn spare(&mut self, changed: &[ColliderHandle], gone: bool) {
        let state = &mut *self.state;
        let known = state.spares.unwrap_or_else(|| state.colliders.iter().any(|(_, solid)| leaves_ground(solid)));
        state.spares = Some(known);
        let off = self.crowd_limit == 0;
        if off && !known {
            return;
        }
        let fixed = |handle: &ColliderHandle| state.colliders.get(*handle).is_some_and(|solid| state.is_fixed(solid));
        // One that stays spare where it is does not get here.
        let is_new = |one: Fixed| leaves_ground(one.solid) || state.is_stacked(&one);
        let look = off
            || changed.iter().filter_map(|&handle| state.fixed(handle)).any(is_new)
            || (known && (gone || changed.iter().any(fixed)) && !state.is_held());
        if !look {
            return;
        }
        state.spares = Some(false);
        for (handle, spare) in state.find_spare() {
            let spare = spare && !off;
            state.spares = Some(state.spares == Some(true) || spare);
            if spare != leaves_ground(&state.colliders[handle]) {
                let solid = state.colliders.get_mut(handle).expect("it was just there");
                let all = notices(false, false);
                renew(solid, if spare { all & !GROUND } else { all });
            }
        }
        if known && state.spares == Some(false) {
            // Nobody has to leave out anything any more.
            let left = state.colliders.iter().filter(|(_, solid)| leaves_ground(solid)).map(|(handle, _)| handle);
            for handle in left.collect::<Vec<_>>() {
                let types = state.notices(&state.colliders[handle])
                    & (state.colliders[handle].active_collision_types() | GROUND);
                renew(state.colliders.get_mut(handle).expect("it was just there"), types);
            }
        }
    }
}
