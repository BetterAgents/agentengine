//! Shapes of Rapier from those of the components, with the scale of the entity.
use super::dim::*;
use super::{Piece, Shape};
use crate::common::{LARGEST, Model, Models, Refusal, positive, refuse};
use rapier::parry::shape::TriMeshFlags;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Already built collision shapes. Give several simulations the same store with
/// [`Physics::use_shapes`](super::Physics::use_shapes) to reuse the acceleration structures of
/// scenery on a restart. Holds only immutable shapes, never a body, contact or entity.
#[derive(Clone, Default)]
pub struct ModelShapes(Arc<Mutex<Store>>);

type Key = (u64, [u32; Vector::ZERO.to_array().len()], bool);

#[derive(Default)]
struct Store {
    shapes: BTreeMap<Key, (Arc<Model<Point>>, SharedShape)>,
    used: usize,
}

// Count points and faces, including an allowance for the overhead of many little meshes.
// Keep a lid on editing sessions, where even a small change can produce entirely new geometry.
const CAPACITY: usize = 512 * 1024;

fn cost(model: &Model<Point>) -> usize {
    128 + model.points.len() + model.triangles.len()
}

/// A hash only finds a candidate. Even a colliding model in a save has to be identical.
pub(super) fn same_model(a: &Arc<Model<Point>>, b: &Arc<Model<Point>>) -> bool {
    Arc::ptr_eq(a, b)
        || a.hash == b.hash
            && a.triangles == b.triangles
            && a.points.len() == b.points.len()
            && a.points
                .iter()
                .zip(&b.points)
                .all(|(a, b)| a.to_array().map(f32::to_bits) == b.to_array().map(f32::to_bits))
}

impl ModelShapes {
    pub(super) fn make(&self, shape: &Shape, scale: Vector, models: &Models<Point>) -> Result<SharedShape, Refusal> {
        let Shape::Model { name, hull } = shape else { return build(shape, scale, models) };
        let Some(model) = models.get(name) else { return build(shape, scale, models) };
        let key = (model.hash, scale.to_array().map(f32::to_bits), *hull);
        let table = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let store = table();
            if let Some((known, made)) = store.shapes.get(&key)
                && same_model(known, model)
            {
                return Ok(made.clone());
            }
        }
        // Several worlds can start together. Never hold the lock while building the mesh.
        let made = build(shape, scale, models)?;
        let space = cost(model);
        if space <= CAPACITY {
            let mut store = table();
            if store.used + space > CAPACITY {
                store.shapes.clear();
                store.used = 0;
            }
            if let Some((old, _)) = store.shapes.insert(key, (model.clone(), made.clone())) {
                store.used -= cost(&old);
            }
            store.used += space;
        }
        Ok(made)
    }
}

#[test]
fn shapes_reuse_an_exact_match_even_under_a_different_name() {
    let shapes = ModelShapes::default();
    let build = |name: &str, up: f64, scale: Vector, triangle: [u32; 3]| {
        let points = vec![Point::ZERO, Point::RIGHT, Point::UP * up];
        // Force a collision even on different triangles and points.
        let model = Model { points, triangles: vec![triangle], hash: 7 };
        let shape = Shape::Model { name: name.into(), hull: false };
        shapes.make(&shape, scale, &Models::from([(name.to_owned(), model.into())]))
    };
    let first = build("stone", 1., Vector::ONE, [0, 1, 2]).unwrap();
    let same = |other: SharedShape| Arc::ptr_eq(&first.0, &other.0);
    assert!(same(build("another", 1., Vector::ONE, [0, 1, 2]).unwrap()));
    assert!(!same(build("stone", 1., -Vector::ONE, [0, 1, 2]).unwrap()));
    assert!(build("stone", 1., Vector::ONE, [0, 1, 3]).is_err());
    assert!(!same(build("stone", 2., Vector::ONE, [0, 1, 2]).unwrap()));
}

/// A pose under a scale, and the scale that is left for what is there.
pub fn scaled(scale: Vector, pose: &Pose) -> (Pose, Vector) {
    let place = pose.translation * scale;
    if scale == Vector::splat(scale.x) || pose.rotation == Rotation::IDENTITY {
        return (Pose::from_parts(place, pose.rotation), scale);
    }
    // Something oblique is not possible: the nearest box takes its place.
    split(matrix(&Pose::IDENTITY, scale) * matrix(pose, Vector::ONE))
}

pub fn build(shape: &Shape, scale: Vector, models: &Models<Point>) -> Result<SharedShape, Refusal> {
    let size = scale.abs();
    match shape {
        Shape::Box { size: edges } => {
            let half = inward(*edges) * size / 2.;
            for edge in half.to_array() {
                positive("size", edge)?;
            }
            Ok(SharedShape::new(Cuboid::new(half)))
        }
        Shape::Ball { radius } => Ok(SharedShape::ball(positive("radius", radius * size.max_element())?)),
        Shape::Capsule { radius, height } => {
            let radius = positive("radius", radius * across(size))?;
            let straight = positive("height", height * size.y)? / 2. - radius;
            Ok(if straight > 0. { SharedShape::capsule_y(straight, radius) } else { SharedShape::ball(radius) })
        }
        Shape::Hull { points } => hull_of(points, scale),
        Shape::Mesh { points, triangles } => mesh(points, triangles, scale),
        Shape::Model { name, hull } => {
            let Some(model) = models.get(name) else {
                let known = models.keys().map(String::as_str);
                let fix = agentengine_reflect::closest(name, known);
                return refuse(format!("there is no model `{name}`"), format!("call `add_model` first; {fix}"));
            };
            if let Some(made) = ground(model, scale) {
                return made;
            }
            if *hull { hull_of(&model.points, scale) } else { mesh(&model.points, &model.triangles, scale) }
        }
        Shape::Compound { parts } => {
            if parts.is_empty() {
                return refuse("a compound shape has no parts", "give it at least one");
            }
            let part = |piece: &Piece| {
                if is_hollow(&piece.shape) || matches!(piece.shape, Shape::Compound { .. }) {
                    let fix = "give an attached entity a collider with that shape instead";
                    return refuse("a compound shape can only hold simple, convex shapes", fix);
                }
                let (pose, scale) = scaled(scale, &piece_offset(piece));
                if !(pose.is_finite() && is_near(pose.translation) && scale.is_finite()) {
                    return refuse("a part of the compound has a bad place", "check its offset, rotation and scale");
                }
                let shape = build(&piece.shape, scale, models)?;
                // A named model can hold a height field even when asked for a hull.
                if !shape.is_convex() {
                    return refuse("a part of the compound is not convex", "use a separate collider for it");
                }
                Ok((pose, shape))
            };
            Ok(SharedShape::compound(parts.iter().map(part).collect::<Result<_, _>>()?))
        }
        other => special(other, scale),
    }
}

fn hull_of(points: &[Point], scale: Vector) -> Result<SharedShape, Refusal> {
    let points = finite(points, scale)?;
    let made = if points.len() < 3 { None } else { hull(&points) };
    made.map_or_else(
        || {
            refuse(
                "the points have no convex shape around them",
                "give more points, not all on one line and, in space, not all in one plane",
            )
        },
        Ok,
    )
}

fn mesh(points: &[Point], triangles: &[[u32; 3]], scale: Vector) -> Result<SharedShape, Refusal> {
    let points = finite(points, scale)?;
    if let Some(wrong) = triangles.iter().flatten().find(|place| **place as usize >= points.len()) {
        let cause = format!("a triangle uses point {wrong} of {}", points.len());
        return refuse(cause, "count the points from 0");
    }
    // Both sides count, because nobody sees on which side a wrong triangle is.
    let flags = TriMeshFlags::FIX_INTERNAL_EDGES_TWO_SIDED | TriMeshFlags::DELETE_DEGENERATE_TRIANGLES;
    let mut triangles = triangles.to_vec();
    if scale.to_array().iter().filter(|s| **s < 0.).count() % 2 == 1 {
        triangles.iter_mut().for_each(|t| t.swap(1, 2));
    }
    let made = SharedShape::trimesh_with_flags(points, triangles, flags);
    let made = made.ok().filter(|made| made.as_trimesh().is_some_and(|mesh| !mesh.indices().is_empty()));
    made.map_or_else(|| refuse("the mesh has no triangle with an area", "give it triangles"), Ok)
}

fn finite(points: &[Point], scale: Vector) -> Result<Vec<Vector>, Refusal> {
    let points: Vec<Vector> = points.iter().map(|point| inward(*point) * scale).collect();
    if let Some(place) = points.iter().position(|point| !is_near(*point)) {
        let cause = format!("point {place} of the shape is too far away or not a number");
        return refuse(cause, "check how the points are made");
    }
    Ok(points)
}

/// Whether it can be a place, see [`LARGEST`].
pub fn is_near(place: Vector) -> bool {
    place.is_finite() && place.abs().max_element() <= LARGEST
}
