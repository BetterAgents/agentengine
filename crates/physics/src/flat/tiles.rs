//! Tiles are for space: in the plane every entity has one collider.
use super::dim::*;
use super::physics::{Link, Physics};
use super::sync::Later;
use super::{Collider, PreparedColliders, Shape};
use crate::common::Models;
use agentengine_world::Entity;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Tiles;

impl Tiles {
    pub fn hash_of(&self, _: &str, _: &Models<Point>) -> u64 {
        0
    }
    pub fn has(&self, _: u64) -> bool {
        false
    }
    pub fn without_colliders(self) -> Self {
        self
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Sheets;

impl Sheets {
    pub fn leave(&mut self, _: &impl Fn(&str) -> bool) {}
    pub fn install(&self, _: &mut Physics) {}
    pub fn extend(&mut self, _: &Self) {}
}

impl PreparedColliders {
    pub(super) fn add_tiles_of(&mut self, _: &Physics, _: &Shape, _: Vector) -> agentengine_core::Result<bool> {
        Ok(false)
    }
}

impl Physics {
    pub(super) fn handles(&self, entity: Entity) -> impl Iterator<Item = ColliderHandle> + '_ {
        self.link(entity).and_then(|link| link.collider.as_ref()?.handle).into_iter()
    }
    pub(super) fn take_up(&mut self, _: u64) -> Vec<ColliderHandle> {
        Vec::new()
    }
    pub(super) fn has_tiles_of(&self, _: &Shape) -> bool {
        false
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lay(
        &mut self,
        _: &mut Link,
        _: &Collider,
        _: Option<RigidBodyHandle>,
        _: (Pose, Vector),
        _: (u32, u32),
        _: (bool, bool),
        _: &PreparedColliders,
        _: &mut Later,
    ) {
    }
}
