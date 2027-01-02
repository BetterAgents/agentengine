//! What differs between space and the plane. `space/dim.rs` has the same names.
use super::parts::{Axis2, Body2, Character2, Collider2, JointKind2, Piece2, Shape2};
use crate::common::{Refusal, positive, refuse};
use agentengine_core::math::real;
use agentengine_core::{Transform2D, Vec2, Vec3};
pub use agentengine_world::Transform2 as Place;
use rapier::parry::shape::TypedShape;
pub use rapier::prelude::*;
pub use rapier2d as rapier;

/// What the engine calls a place. `Vector` is the one of Rapier.
pub type Point = Vec2;
pub type Spin = f32;
pub type Matrix = Transform2D;
pub const NAME: &str = "physics2";
/// Not `Vec2::UP`, which is up on a screen.
pub const UP: Point = Vec2::new(0., 1.);

pub fn in_space(p: Point) -> Vec3 {
    Vec3::new(p.x, p.y, 0.)
}
pub fn from_space(p: Vec3) -> Point {
    Vec2::new(p.x, p.y)
}
pub const FLAT: bool = true;
pub fn inward(p: Point) -> Vector {
    Vector::new(p.x, p.y)
}
pub fn outward(v: Vector) -> Point {
    Vec2::new(v.x, v.y)
}
pub fn spin_inward(degrees: Spin) -> AngVector {
    degrees.to_radians()
}
pub fn spin_outward(radians: AngVector) -> Spin {
    radians.to_degrees()
}
/// The plane is seen from above here.
pub fn level(v: Vector) -> Vector {
    v
}
/// Test just the neighbour across the rounded endpoint.
pub fn ground_edge(field: &HeightField, ray: &Ray, length: f32) -> Option<RayIntersection> {
    let i = field.cell_at_point(ray.origin)?;
    let span = field.segment_at(i)?;
    let j = if ray.origin.x < span.a.x {
        i.checked_sub(1)?
    } else if ray.origin.x > span.b.x {
        i + 1
    } else {
        return None;
    };
    let span = field.segment_at(j)?;
    let mut hit = span.cast_local_ray_and_get_normal(ray, length, true)?;
    // The heightfield always uses the segment's own normal, even from behind.
    hit.normal = span.normal()?;
    Some(hit)
}
pub type Sides = [Vector; 2];
/// Half of the box around a shape, by its sides.
pub fn sides(half: Vector) -> Sides {
    [Vector::X * half.x, Vector::Y * half.y]
}
/// Where two boxes can pass each other beside the directions of their sides: nowhere in the plane.
pub fn between(_: &Sides, _: &Sides) -> impl Iterator<Item = Vector> {
    std::iter::empty()
}
/// The four sides of a box around the middle.
pub fn box_edges(half: Vector) -> impl Iterator<Item = [Vector; 2]> {
    let corners = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| Vector::new(x, y) * half);
    (0..4).map(move |i| [corners[i], corners[(i + 1) % 4]])
}
/// A triangle is full in the plane, so Rapier is asked about it.
pub fn onto_triangle(_: &Triangle) -> Option<fn(Vector) -> Vector> {
    None
}
pub fn pierces(_: [Vector; 2], _: &Triangle) -> bool {
    true
}
/// The parts of ground from heights that come near the box.
pub fn each_field_part(field: &HeightField, near: &rapier::geometry::Aabb, look: &mut dyn FnMut(&Segment)) {
    field.map_elements_in_local_aabb(near, &mut |_, part| look(part));
}
/// Newton metres have no degrees.
pub fn torque_inward(torque: Spin) -> AngVector {
    torque
}
pub fn spin_is_finite(spin: Spin) -> bool {
    spin.is_finite()
}

fn turn_inward(degrees: f32) -> Rotation {
    let (sin, cos) = real::sincosf(degrees.to_radians());
    Rotation::from_cos_sin_unchecked(cos, sin)
}
pub fn pose_of(place: &Place) -> Pose {
    Pose::from_parts(inward(place.position), turn_inward(place.degrees))
}
pub fn place_is_finite(place: &Place) -> bool {
    place.position.is_finite() && place.scale.is_finite() && place.degrees.is_finite()
}
/// For the save.
pub type Parts = (Vec2, f32, Vec2);
pub fn parts(place: &Place) -> Parts {
    (place.position, place.degrees, place.scale)
}
pub fn whole((position, degrees, scale): Parts) -> Place {
    Place { position, degrees, scale }
}
/// Move a place. Its scale stays, and so does an angle outside of -180 to 180 that is still right.
pub fn put(place: &mut Place, pose: &Pose) {
    place.position = outward(pose.translation);
    if turned(turn_inward(place.degrees), pose.rotation) > 1e-6 {
        place.degrees = real::atan2f(pose.rotation.im, pose.rotation.re).to_degrees();
    }
}
pub fn matrix(pose: &Pose, scale: Vector) -> Matrix {
    let (x, y) = (pose.rotation * Vector::X * scale.x, pose.rotation * Vector::Y * scale.y);
    Transform2D::new(outward(x), outward(y), outward(pose.translation))
}
pub fn split(matrix: Matrix) -> (Pose, Vector) {
    let x = inward(matrix.x);
    let (length, y) = (x.length(), inward(matrix.y).length());
    let turn =
        if length > 0. { Rotation::from_cos_sin_unchecked(x.x / length, x.y / length) } else { Rotation::identity() };
    // A mirrored one is mirrored along Y.
    let scale = Vector::new(length, if matrix.determinant() < 0. { -y } else { y });
    (Pose::from_parts(inward(matrix.origin), turn), scale)
}
/// Go on for a time.
pub fn advance(pose: &Pose, velocity: Point, spin: Spin, seconds: f32) -> Pose {
    let turn = turn_inward(spin * seconds);
    Pose::from_parts(pose.translation + inward(velocity) * seconds, (turn * pose.rotation).normalize())
}
/// About the origin of the entity.
pub fn offset(collider: &Collider2) -> Pose {
    Pose::from_parts(inward(collider.offset), turn_inward(collider.degrees))
}
pub fn piece_offset(piece: &Piece2) -> Pose {
    Pose::from_parts(inward(piece.offset), turn_inward(piece.degrees))
}

pub fn locked(body: &Body2) -> LockedAxes {
    body.lock.iter().fold(LockedAxes::empty(), |all, axis| {
        all | match axis {
            Axis2::MoveX => LockedAxes::TRANSLATION_LOCKED_X,
            Axis2::MoveY => LockedAxes::TRANSLATION_LOCKED_Y,
            Axis2::Turn => LockedAxes::ROTATION_LOCKED,
        }
    })
}

/// A velocity without what is locked. Rapier would let it go on for ever.
pub fn unlocked(body: &Body2, mut velocity: Point, mut spin: Spin) -> (Point, Spin) {
    for axis in &body.lock {
        *match axis {
            Axis2::MoveX => &mut velocity.x,
            Axis2::MoveY => &mut velocity.y,
            Axis2::Turn => &mut spin,
        } = 0.;
    }
    (velocity, spin)
}

/// The larger scale across an upright shape.
pub fn across(scale: Vector) -> f32 {
    scale.x
}
/// The part of a motion that is left between two walls.
pub fn crease(_: Vector, _: Vector, _: Vector) -> Vector {
    Vector::ZERO
}
/// How far a character slips past an edge in the air, and from how far it feels a wall.
pub fn help(character: &Character2) -> [f32; 2] {
    [character.corner, character.reach]
}
/// Whether it is seen from above, so that nothing is up.
pub fn from_above(character: &Character2) -> bool {
    character.top_down
}
/// Only in space a character is told of ground that is too steep for it, and can crouch.
pub fn slides(_: &mut Character2, _: Option<Vector>) {}
/// What a step has to know beside the world.
#[derive(Clone, Copy, Default)]
pub struct Around<'a> {
    pub suspended: &'a [agentengine_world::Entity],
}
impl<'a> Around<'a> {
    pub fn without(suspended: &'a [agentengine_world::Entity]) -> Self {
        Self { suspended }
    }
}
pub fn is_busy(_: &agentengine_world::World, _: agentengine_world::Entity) -> bool {
    false
}
pub fn walks_only(_: &mut agentengine_world::World, _: agentengine_world::Entity) {}
impl super::Physics {
    pub(super) fn duck(&self, _: &mut agentengine_world::World) {}
    /// In the plane all that a character does is walking.
    pub(super) fn traverse(
        &self,
        _: &mut agentengine_world::World,
        _: &Around,
        _: agentengine_world::Entity,
        _: (RigidBodyHandle, ColliderHandle),
        _: &mut Character2,
        _: &mut super::walk::Walker,
    ) -> Option<Pose> {
        None
    }
}
/// Turns X to an axis. A joint is about its X.
pub fn facing(axis: Vector) -> Rotation {
    Rotation::from_cos_sin_unchecked(axis.x, axis.y)
}
pub fn angle(turn: Rotation) -> f32 {
    real::atan2f(turn.im, turn.re)
}
/// Compare turns, from 0 for the same.
pub fn turned(a: Rotation, b: Rotation) -> f32 {
    1. - (a.re * b.re + a.im * b.im)
}
/// The axis that a joint has.
pub fn axis_of(kind: &JointKind2) -> Option<Point> {
    match kind {
        JointKind2::Slider { axis, .. } => Some(*axis),
        _ => None,
    }
}
/// What a joint keeps in its place.
pub fn held_axes(kind: &JointKind2) -> JointAxesMask {
    match kind {
        JointKind2::Hinge { .. } => JointAxesMask::LOCKED_REVOLUTE_AXES,
        JointKind2::Slider { .. } => JointAxesMask::LOCKED_PRISMATIC_AXES,
        _ => JointAxesMask::LOCKED_FIXED_AXES,
    }
}
// Groups, extra inertia and the cone joint are for space.
pub(super) mod stored_body {
    use super::Body2;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(body: &Option<Body2>, to: S) -> Result<S::Ok, S::Error> {
        body.serialize(to)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Body2>, D::Error> {
        Option::deserialize(from)
    }
}
pub type Groups = ();
impl super::Physics {
    pub(super) fn solved_steps(&self, _: u64, base: usize) -> usize {
        base
    }
    pub(super) fn remember_steps(&mut self, _: usize) {}
    pub(super) fn forget_steps(&mut self, _: u64) {}
}
pub fn passes(_: &Groups, _: &rapier::pipeline::PairFilterContext) -> bool {
    false
}
pub fn forget_pairs(_: &mut Groups, _: &agentengine_world::World) {}
pub fn group_of(_: &Body2) -> Option<agentengine_world::Entity> {
    None
}
pub fn extra_iterations(_: &Body2) -> usize {
    0
}
pub fn inertia(_: &Body2) -> f32 {
    0.
}
pub fn add_inertia(_: &mut MassProperties, _: f32) {}
pub fn configure_limb(
    _: &JointKind2,
    _: &mut GenericJoint,
    _: (&mut RigidBodySet, &mut ColliderSet, &mut ImpulseJointSet),
    _: RigidBodyHandle,
    _: RigidBodyHandle,
    _: f32,
) -> Result<bool, Refusal> {
    Ok(false)
}
pub fn remove_joint(joints: &mut ImpulseJointSet, handle: ImpulseJointHandle) {
    joints.remove(handle, true);
}
pub fn steer_limb(_: &JointKind2, _: ImpulseJointHandle, _: &RigidBodySet, _: &mut ImpulseJointSet) {}
/// The mass of a disc that behaves like something with this radius.
pub fn like_a_ball(mass: f32, radius: f32) -> MassProperties {
    MassProperties::new(Vector::ZERO, mass, 0.5 * mass * radius * radius)
}

/// Space has models that are ground.
pub fn ground(_: &crate::common::Model<Point>, _: Vector) -> Option<Result<SharedShape, Refusal>> {
    None
}
pub fn upright(_: &crate::common::Model<Point>, _: Rotation, _: Vector) -> Option<(Rotation, Vector)> {
    None
}

/// The shapes that space does not have.
pub fn special(shape: &Shape2, scale: Vector) -> Result<SharedShape, Refusal> {
    match shape {
        Shape2::Line { points } => {
            if points.len() < 2 || !points.iter().all(|point| point.is_finite()) {
                return refuse(format!("{} points do not make a line", points.len()), "give at least 2 finite points");
            }
            Ok(SharedShape::polyline(points.iter().map(|point| inward(*point) * scale).collect(), None))
        }
        Shape2::Heights { width, heights } => {
            if heights.len() < 2 || !heights.iter().all(|height| height.is_finite()) {
                return refuse(
                    format!("{} heights do not make ground", heights.len()),
                    "give at least 2 finite heights",
                );
            }
            let width = positive("width", *width)?;
            // Rapier finds nothing on ground with a scale below 0, so the heights themselves are mirrored.
            let mut heights = heights.clone();
            if scale.x < 0. {
                heights.reverse();
            }
            if scale.y < 0. {
                heights.iter_mut().for_each(|height| *height = -*height);
            }
            Ok(SharedShape::heightfield(heights, Vector::new(width, 1.) * scale.abs()))
        }
        _ => refuse("this shape has no rule", "use another one"),
    }
}
pub fn is_hollow(shape: &Shape2) -> bool {
    matches!(
        shape,
        Shape2::Mesh { .. } | Shape2::Line { .. } | Shape2::Heights { .. } | Shape2::Model { hull: false, .. }
    )
}
pub fn hull(points: &[Vector]) -> Option<SharedShape> {
    // Rapier panics when all points are on one line.
    let far = points.iter().map(|p| *p - points[0]).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))?;
    let wide = points.iter().any(|p| far.perp_dot(*p - points[0]).abs() > 1e-5 * far.length_squared());
    wide.then(|| SharedShape::convex_hull(points)).flatten()
}

/// The edges of a shape around its origin.
pub fn edges(shape: &dyn rapier::geometry::Shape, visit: &mut dyn FnMut(Vector, Vector)) {
    // Points on a part of a circle, from one angle to another in quarters of a turn.
    let arc = |centre: Vector, radius: f32, from: f32, to: f32| {
        let steps = 8 * (to - from) as usize;
        (0..=steps).map(move |i| {
            let (sin, cos) = real::sincosf((from + i as f32 / 8.) * std::f32::consts::FRAC_PI_2);
            centre + Vector::new(cos, sin) * radius
        })
    };
    let mut around = |points: Vec<Vector>| {
        for (i, point) in points.iter().enumerate() {
            visit(*point, points[(i + 1) % points.len()]);
        }
    };
    match shape.as_typed_shape() {
        TypedShape::Ball(ball) => {
            around(arc(Vector::ZERO, ball.radius, 0., 4.).skip(1).collect());
            visit(Vector::ZERO, Vector::X * ball.radius); // So that its turn can be seen.
        }
        TypedShape::Cuboid(shape) => around(shape.to_polyline()),
        TypedShape::Capsule(shape) => {
            let (low, high) = (shape.segment.a.min(shape.segment.b), shape.segment.a.max(shape.segment.b));
            around(arc(high, shape.radius, 0., 2.).chain(arc(low, shape.radius, 2., 4.)).collect());
        }
        TypedShape::ConvexPolygon(shape) => around(shape.points().to_vec()),
        TypedShape::Polyline(shape) => shape.segments().for_each(|line| visit(line.a, line.b)),
        TypedShape::HeightField(shape) => shape.segments().for_each(|line| visit(line.a, line.b)),
        TypedShape::TriMesh(shape) => shape.triangles().for_each(|t| around(vec![t.a, t.b, t.c])),
        TypedShape::Compound(shape) => {
            for (pose, part) in shape.shapes() {
                edges(&**part, &mut |a, b| visit(pose.transform_point(a), pose.transform_point(b)));
            }
        }
        _ => {}
    }
}
