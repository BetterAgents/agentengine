//! The collider can be on a child of a body. A pair always names the two bodies.
use super::Physics;
use super::dim::*;
use agentengine_world::{Entity, World};
use rapier::pipeline::PairFilterContext;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

type Pairs = BTreeSet<(u64, u64)>;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename = "PhysicsGroups")]
pub(super) struct Groups {
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Box<Tables>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Tables {
    pairs: BTreeMap<u64, Pairs>,
    solved: PhysicsJointSteps,
}

/// Last solved substep count for joints with extra iterations. One more
/// sync can change every body of a chain before the next solve. A table of
/// collision pairs alone still ends at the last pair.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct PhysicsJointSteps {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    steps: BTreeMap<u64, u8>,
}

impl Groups {
    fn trim(&mut self) {
        if self.data.as_ref().is_some_and(|table| table.pairs.is_empty() && table.solved.steps.is_empty()) {
            self.data = None;
        }
    }
}

fn pair(a: u64, b: u64) -> (u64, u64) {
    (a.min(b), a.max(b))
}

impl Physics {
    /// Groups of bodies active at the end of the last solve. A group can
    /// occur more than once. Use this immediately after stepping.
    pub fn active_groups(&self) -> impl Iterator<Item = Entity> + '_ {
        self.state.islands.active_bodies().filter_map(|handle| {
            let body = self.state.bodies.get(handle)?;
            let entity = Entity::from_bits(body.user_data as u64);
            let link = self.link(entity)?;
            let group = link.body.as_ref()?.group?;
            (link.rigid == Some(handle)).then_some(group)
        })
    }

    /// Replace the pairs of bodies in `group` that pass through each other. Both
    /// must have that [group](super::Body::group). An empty slice clears the list.
    pub fn apart(&mut self, group: Entity, pairs: &[(Entity, Entity)]) {
        let pairs: Pairs = pairs.iter().filter(|(a, b)| a != b).map(|(a, b)| pair(a.to_bits(), b.to_bits())).collect();
        let key = group.to_bits();
        let empty = Pairs::new();
        let old = self.state.groups.data.as_ref().and_then(|table| table.pairs.get(&key)).unwrap_or(&empty);
        if old == &pairs {
            return;
        }
        self.work.unchanged = None;
        // A contact may already be cached, even between sleeping bodies.
        let changed = old.symmetric_difference(&pairs).flat_map(|&(a, b)| [a, b]).collect::<BTreeSet<_>>();
        for bits in changed {
            let Some(link) = self.link(Entity::from_bits(bits)) else { continue };
            if link.body.as_ref().and_then(group_of) != Some(group) {
                continue;
            }
            let Some(handle) = link.rigid else { continue };
            let state = &mut *self.state;
            if let Some(body) = state.bodies.get(handle) {
                for &handle in body.colliders() {
                    if let Some(solid) = state.colliders.get_mut(handle) {
                        solid.set_shape(solid.shared_shape().clone());
                    }
                }
                state.islands.wake_up(&mut state.bodies, handle, true);
            }
        }
        let groups = &mut self.state.groups;
        let table = groups.data.get_or_insert_default();
        if pairs.is_empty() {
            table.pairs.remove(&key);
            groups.trim();
        } else {
            table.pairs.insert(key, pairs);
        }
    }

    /// Rapier gives a connected set of dynamic bodies the largest iteration
    /// count among them. Fixed and kinematic neighbours do not join two sets.
    fn extra_steps(&self, joint: &ImpulseJoint, known: &mut BTreeMap<(u32, u32), usize>) -> usize {
        let most = self.most_extra as usize;
        if most == 0 {
            return 0;
        }
        let state = &self.state;
        let dynamic = |handle| state.bodies.get(handle).filter(|body| body.is_dynamic() && !body.is_sleeping());
        let ends = [joint.body1(), joint.body2()];
        let mut extra =
            ends.into_iter().filter_map(dynamic).map(RigidBody::additional_solver_iterations).max().unwrap_or(0);
        if extra == most {
            return extra;
        }
        // Only mixed counts need a walk. A long chain next to a tuned body
        // should not be traversed from scratch once for every joint.
        if let Some(&count) = ends.iter().find_map(|body| known.get(&body.into_raw_parts())) {
            return count;
        }
        let mut todo = Vec::from(ends);
        let mut seen = BTreeSet::new();
        while let Some(handle) = todo.pop() {
            let Some(body) = dynamic(handle) else { continue };
            if !seen.insert(handle.into_raw_parts()) {
                continue;
            }
            if let Some(&count) = known.get(&handle.into_raw_parts()) {
                extra = count;
                break;
            }
            extra = extra.max(body.additional_solver_iterations());
            if extra == most {
                break;
            }
            for (a, b, ..) in state.joints.attached_joints(handle) {
                todo.push(if a == handle { b } else { a });
            }
            for &solid in body.colliders() {
                for pair in state.narrow.contact_pairs_with(solid).filter(|pair| pair.has_any_active_contact()) {
                    let other = if solid == pair.collider1 { pair.collider2 } else { pair.collider1 };
                    todo.extend(state.colliders.get(other).and_then(|collider| collider.parent()));
                }
            }
        }
        known.extend(seen.into_iter().map(|id| (id, extra)));
        extra
    }

    pub(super) fn solved_steps(&self, entity: u64, base: usize) -> usize {
        self.state
            .groups
            .data
            .as_ref()
            .and_then(|table| table.solved.steps.get(&entity))
            .map_or(base, |&n| usize::from(n))
    }

    pub(super) fn forget_steps(&mut self, entity: u64) {
        let groups = &mut self.state.groups;
        if let Some(table) = &mut groups.data {
            table.solved.steps.remove(&entity);
            groups.trim();
        }
    }

    pub(super) fn remember_steps(&mut self, base: usize) {
        if (self.most_extra == 0 && self.state.groups.data.as_ref().is_none_or(|t| t.solved.steps.is_empty()))
            || self.state.islands.num_active_bodies() == 0
        {
            return;
        }
        let mut steps =
            self.state.groups.data.as_mut().map(|t| std::mem::take(&mut t.solved.steps)).unwrap_or_default();
        let mut known = BTreeMap::new();
        for link in self.state.links.iter().flatten() {
            let Some(joint) = link.held().and_then(|handle| self.state.joints.get(handle)) else { continue };
            if ![joint.body1(), joint.body2()]
                .iter()
                .any(|&body| self.state.bodies.get(body).is_some_and(|b| b.is_dynamic() && !b.is_sleeping()))
            {
                continue;
            }
            let extra = self.extra_steps(joint, &mut known);
            if extra == 0 {
                steps.remove(&link.entity);
            } else {
                // Both counts are limited to 100.
                steps.insert(link.entity, (base + extra) as u8);
            }
        }
        let groups = &mut self.state.groups;
        if steps.is_empty() {
            groups.trim();
        } else {
            groups.data.get_or_insert_default().solved.steps = steps;
        }
    }
}

pub(super) fn forget_pairs(groups: &mut Groups, world: &World) {
    let Some(table) = &mut groups.data else { return };
    let live = |id| world.contains(Entity::from_bits(id));
    table.pairs.retain(|_, pairs| {
        pairs.retain(|&(a, b)| live(a) && live(b));
        !pairs.is_empty()
    });
    groups.trim();
}

pub(super) fn passes(groups: &Groups, context: &PairFilterContext) -> bool {
    let Some(table) = &groups.data else { return false };
    let body = |collider: ColliderHandle| {
        let solid = context.colliders.get(collider)?;
        // A group can itself be entity 0v0. The hook bit distinguishes that
        // group from a body without one. Both halves keep the full generation.
        if !solid.active_hooks().contains(ActiveHooks::FILTER_CONTACT_PAIRS) {
            return None;
        }
        let bits = context.bodies.get(solid.parent()?)?.user_data;
        Some(((bits >> 64) as u64, bits as u64))
    };
    let (Some((one, a)), Some((other, b))) = (body(context.collider1), body(context.collider2)) else { return false };
    one == other && table.pairs.get(&one).is_some_and(|pairs| pairs.contains(&pair(a, b)))
}
