//! Shapes that change while others touch them.
//!
//! Rapier 0.36.1 keeps the contacts of a pair when one of its shapes changes: `process_pair` only forgets their
//! workspace. That is enough for a shape with parts, whose contacts it then finds anew. Between two without parts the
//! old points count until something moves, so whatever rests there hangs in the air or stays sunk in. And those of the
//! parts that are gone stay for good, or the step panics. Once Rapier sees to this itself, this file can go.
use super::dim::*;
use crate::codec::RESHAPED;
use rapier::geometry::{ContactData, ContactManifold, ContactManifoldData};
use rapier::parry::query::details::{NormalConstraints, VoxelsShapeContactManifoldsWorkspace};
use rapier::parry::query::{
    ClosestPoints, Contact, ContactManifoldsWorkspace, DefaultQueryDispatcher, NonlinearRigidMotion,
    PersistentQueryDispatcher, QueryDispatcher, ShapeCastHit, ShapeCastOptions, ShapeDistance, ShapeIntersection,
    Unsupported,
};
use rapier::parry::shape::Shape as Form;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

/// Colliders without parts that have another shape since the last step. Nothing at all in the save if there are none.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename = "PhysicsReshaped")]
pub(super) struct Reshaped {
    #[serde(skip_serializing_if = "BTreeSet::is_empty", with = "marked")]
    solids: BTreeSet<(u32, u32)>,
}

/// With a number of its own in front, because the groups that follow can be missing too.
mod marked {
    use super::*;

    pub fn serialize<S: serde::Serializer>(solids: &BTreeSet<(u32, u32)>, to: S) -> Result<S::Ok, S::Error> {
        (RESHAPED, solids).serialize(to)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<BTreeSet<(u32, u32)>, D::Error> {
        <(u8, BTreeSet<(u32, u32)>)>::deserialize(from).map(|(_, solids)| solids)
    }
}

impl Reshaped {
    /// Gives a collider another shape. One without parts is then its own, by which the next step knows it.
    pub fn set(&mut self, handle: ColliderHandle, solid: &mut rapier::geometry::Collider, mut made: SharedShape) {
        if !has_parts(&*made) {
            made.make_mut();
            self.solids.insert(handle.into_raw_parts());
        }
        solid.set_shape(made);
    }

    /// What the next step finds contacts with.
    pub fn dispatcher(
        &self,
        colliders: &ColliderSet,
    ) -> impl PersistentQueryDispatcher<ContactManifoldData, ContactData> + use<> {
        let shape = |&(index, generation): &(u32, u32)| {
            Some(address(colliders.get(ColliderHandle::from_raw_parts(index, generation))?.shape()))
        };
        Anew(self.solids.iter().filter_map(shape).collect()).chain(DefaultQueryDispatcher)
    }

    /// After a step that has come to its end.
    pub fn clear(&mut self) {
        self.solids.clear();
    }
}

/// Whether the contacts of a shape are found part by part.
fn has_parts(shape: &dyn Form) -> bool {
    shape.as_composite_shape().is_some() || shape.as_heightfield().is_some()
}

fn address(shape: &dyn Form) -> usize {
    std::ptr::from_ref(shape).cast::<()>() as usize
}

/// The addresses of shapes that have changed. It sees only to contacts, and leaves all else to the next in the chain.
struct Anew(HashSet<usize>);

impl PersistentQueryDispatcher<ContactManifoldData, ContactData> for Anew {
    fn contact_manifolds(
        &self,
        place: &Pose,
        one: &dyn Form,
        other: &dyn Form,
        prediction: f32,
        manifolds: &mut Vec<ContactManifold>,
        workspace: &mut Option<ContactManifoldsWorkspace>,
    ) -> Result<(), Unsupported> {
        let find = |to: &mut _, workspace: &mut _| {
            DefaultQueryDispatcher.contact_manifolds(place, one, other, prediction, to, workspace)
        };
        if has_parts(one) || has_parts(other) {
            return find(manifolds, workspace);
        }
        let lost_parts = manifolds.len() > 1;
        manifolds.truncate(1);
        if lost_parts || self.0.contains(&address(one)) || self.0.contains(&address(other)) {
            for manifold in manifolds.iter_mut() {
                // It keeps its impulses, and what the hooks have noted.
                manifold.mark_shapes_deformed();
                (manifold.subshape1, manifold.subshape2, manifold.subshape_poses) = (0, 0, None);
            }
        }
        find(manifolds, workspace)?;
        // Rapier takes a pair with a workspace for one with parts, and then puts the list of all contacts together anew.
        // That has to happen once when some are gone.
        *workspace = lost_parts.then(|| VoxelsShapeContactManifoldsWorkspace::<2>::new().into());
        Ok(())
    }
    fn contact_manifold_convex_convex(
        &self,
        _: &Pose,
        _: &dyn Form,
        _: &dyn Form,
        _: Option<&dyn NormalConstraints>,
        _: Option<&dyn NormalConstraints>,
        _: f32,
        _: &mut ContactManifold,
    ) -> Result<(), Unsupported> {
        Err(Unsupported)
    }
}

macro_rules! answers_nothing {
    ($($name:ident($($arg:ty),*) -> $answer:ty;)*) => {
        $(fn $name(&self, $(_: $arg),*) -> Result<$answer, Unsupported> {
            Err(Unsupported)
        })*
    };
}

impl QueryDispatcher for Anew {
    answers_nothing! {
        intersection_test(&Pose, &dyn Form, &dyn Form) -> ShapeIntersection;
        distance(&Pose, &dyn Form, &dyn Form) -> ShapeDistance;
        contact(&Pose, &dyn Form, &dyn Form, f32) -> Option<Contact>;
        closest_points(&Pose, &dyn Form, &dyn Form, f32) -> ClosestPoints;
        cast_shapes(&Pose, Vector, &dyn Form, &dyn Form, ShapeCastOptions) -> Option<ShapeCastHit>;
        cast_shapes_nonlinear(
            &NonlinearRigidMotion, &dyn Form, &NonlinearRigidMotion, &dyn Form, f32, f32, bool
        ) -> Option<ShapeCastHit>;
    }
}
