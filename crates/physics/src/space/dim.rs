//! What differs between space and the plane. `flat/dim.rs` has the same names.
pub(super) use super::groups::{Groups, forget_pairs, passes};
pub(super) use super::limb::{configure_limb, remove_joint, steer_limb};
use super::parts::{Axis, Body, Character, Collider, JointKind, Shape};
pub(super) use super::saved::stored_body;
use crate::common::{Refusal, positive, refuse};
use agentengine_core::{Quat, Transform3D, Vec3};
pub use agentengine_world::Transform as Place;
use rapier::parry::shape::TypedShape;
use rapier::parry::utils::Array2;
pub use rapier::prelude::*;
pub use rapier3d as rapier;

/// What the engine calls a place. `Vector` is the one of Rapier.
pub type Point = Vec3;
pub type Spin = Vec3;
pub type Matrix = Transform3D;
pub const NAME: &str = "physics";
pub const UP: Point = Vec3::UP;

pub fn in_space(p: Point) -> Vec3 {
    p
}
pub fn from_space(p: Vec3) -> Point {
    p
}
pub const FLAT: bool = false;
pub fn inward(p: Point) -> Vector {
    Vector::new(p.x, p.y, p.z)
}
pub fn outward(v: Vector) -> Point {
    Vec3::new(v.x, v.y, v.z)
}
pub fn spin_inward(degrees: Spin) -> AngVector {
    inward(degrees) * (std::f32::consts::PI / 180.)
}
pub fn spin_outward(radians: AngVector) -> Spin {
    outward(radians * (180. / std::f32::consts::PI))
}
/// The part of a vector that is not up or down.
pub fn level(v: Vector) -> Vector {
    Vector::new(v.x, 0., v.z)
}
/// If the ray lies just outside the chosen cell, look in its neighbour across X or Z or both.
pub fn ground_edge(field: &HeightField, ray: &Ray, length: f32) -> Option<RayIntersection> {
    let (i, j) = field.cell_at_point(ray.origin)?;
    let next = |index: usize, x: f32, low: f32, high: f32| {
        if x < low {
            index.saturating_sub(1)
        } else if x > high {
            index + 1
        } else {
            index
        }
    };
    let row = next(i, ray.origin.z, field.z_at(i), field.z_at(i + 1));
    let column = next(j, ray.origin.x, field.x_at(j), field.x_at(j + 1));
    if (row, column) == (i, j) {
        return None;
    }
    let (a, b) = field.triangles_at(row, column);
    [a, b].into_iter().flatten().find_map(|face| face.cast_local_ray_and_get_normal(ray, length, true))
}
pub type Sides = [Vector; 3];
/// Half of the box around a shape, by its sides.
pub fn sides(half: Vector) -> Sides {
    [Vector::X * half.x, Vector::Y * half.y, Vector::Z * half.z]
}
/// Where two boxes can pass each other beside the directions of their sides.
pub fn between(a: &Sides, b: &Sides) -> impl Iterator<Item = Vector> {
    a.iter().flat_map(move |a| b.iter().map(move |b| a.cross(*b)))
}
/// The twelve edges of a box around the middle.
pub fn box_edges(half: Vector) -> impl Iterator<Item = [Vector; 2]> {
    (0..12).map(move |i| {
        let sign = |bit: usize| if i & bit == 0 { -1. } else { 1. };
        let (first, second) = (sign(1), sign(2));
        let ends = match i / 4 {
            0 => [Vector::new(-1., first, second), Vector::new(1., first, second)],
            1 => [Vector::new(first, -1., second), Vector::new(first, 1., second)],
            _ => [Vector::new(first, second, -1.), Vector::new(first, second, 1.)],
        };
        ends.map(|end| end * half)
    })
}
/// Gives the place of a triangle that is the nearest to a point. `None` if it has no face.
pub fn onto_triangle(&Triangle { a, b, c }: &Triangle) -> Option<impl Fn(Vector) -> Vector> {
    let (ab, bc, ca) = (b - a, c - b, a - c);
    let normal = ab.cross(bc).try_normalize()?;
    Some(move |at: Vector| {
        let mut nearest = None;
        for (from, side) in [(a, ab), (b, bc), (c, ca)] {
            let here = at - from;
            // The normal and this side span a wall. Who is outside of one is nearest to a side.
            if normal.cross(side).dot(here) < 0. {
                let on = from + side * (here.dot(side) / side.length_squared()).clamp(0., 1.);
                let far = on.distance_squared(at);
                if nearest.is_none_or(|(least, _)| far < least) {
                    nearest = Some((far, on));
                }
            }
        }
        nearest.map_or_else(|| at - normal * (at - a).dot(normal), |(_, on)| on)
    })
}
/// Whether a line goes through a triangle.
pub fn pierces([from, to]: [Vector; 2], &Triangle { a, b, c }: &Triangle) -> bool {
    let normal = (b - a).cross(c - a);
    let (above, below) = ((from - a).dot(normal), (to - a).dot(normal));
    if above * below > 0. || above == below {
        return false;
    }
    let at = from + (to - from) * (above / (above - below));
    [(a, b), (b, c), (c, a)].iter().all(|(one, other)| normal.cross(*other - *one).dot(at - *one) >= 0.)
}
/// The parts of ground from heights that come near the box.
pub fn each_field_part(field: &HeightField, near: &rapier::geometry::Aabb, look: &mut dyn FnMut(&Triangle)) {
    field.map_elements_in_local_aabb(near, &mut |_, part| {
        // It gives all of a cell.
        if part.local_aabb().intersects(near) {
            look(part);
        }
    });
}
/// Newton metres have no degrees.
pub fn torque_inward(torque: Spin) -> AngVector {
    inward(torque)
}
pub fn spin_is_finite(spin: Spin) -> bool {
    spin.is_finite()
}

pub(super) fn turn_inward(q: Quat) -> Rotation {
    let q = Rotation::from_xyzw(q.x, q.y, q.z, q.w);
    // What comes back from the physics has to stay the same to the last digit.
    match q.length_squared() {
        same if (same - 1.).abs() < 1e-5 => q,
        length if length > 1e-12 => q.normalize(),
        _ => Rotation::IDENTITY,
    }
}

pub fn pose_of(place: &Place) -> Pose {
    Pose::from_parts(inward(place.position), turn_inward(place.rotation))
}
pub fn place_is_finite(place: &Place) -> bool {
    let q = place.rotation;
    place.position.is_finite() && place.scale.is_finite() && [q.x, q.y, q.z, q.w].iter().all(|n| n.is_finite())
}
/// For the save.
pub type Parts = (Vec3, Quat, Vec3);
pub fn parts(place: &Place) -> Parts {
    (place.position, place.rotation, place.scale)
}
pub fn whole((position, rotation, scale): Parts) -> Place {
    Place { position, rotation, scale }
}
/// Move a place. Its scale stays.
pub fn put(place: &mut Place, pose: &Pose) {
    let q = pose.rotation;
    place.position = outward(pose.translation);
    place.rotation = Quat { x: q.x, y: q.y, z: q.z, w: q.w };
}
pub fn matrix(pose: &Pose, scale: Vector) -> Matrix {
    let mut place = Place { scale: outward(scale), ..Place::default() };
    put(&mut place, pose);
    place.matrix()
}
pub fn split(matrix: Matrix) -> (Pose, Vector) {
    let rotation = turn_inward(matrix.basis.get_rotation_quaternion());
    (Pose::from_parts(inward(matrix.origin), rotation), inward(matrix.basis.get_scale()))
}
/// Go on for a time.
pub fn advance(pose: &Pose, velocity: Point, spin: Spin, seconds: f32) -> Pose {
    let turn = Rotation::from_scaled_axis(spin_inward(spin) * seconds);
    Pose::from_parts(pose.translation + inward(velocity) * seconds, (turn * pose.rotation).normalize())
}
/// About the origin of the entity.
pub fn offset(collider: &Collider) -> Pose {
    Pose::from_parts(inward(collider.offset), turn_inward(collider.rotation))
}
pub fn piece_offset(piece: &super::Piece) -> Pose {
    Pose::from_parts(inward(piece.offset), turn_inward(piece.rotation))
}

pub fn locked(body: &Body) -> LockedAxes {
    body.lock.iter().fold(LockedAxes::empty(), |all, axis| {
        all | match axis {
            Axis::MoveX => LockedAxes::TRANSLATION_LOCKED_X,
            Axis::MoveY => LockedAxes::TRANSLATION_LOCKED_Y,
            Axis::MoveZ => LockedAxes::TRANSLATION_LOCKED_Z,
            Axis::TurnX => LockedAxes::ROTATION_LOCKED_X,
            Axis::TurnY => LockedAxes::ROTATION_LOCKED_Y,
            Axis::TurnZ => LockedAxes::ROTATION_LOCKED_Z,
        }
    })
}

/// A velocity without what is locked. Rapier would let it go on for ever.
pub fn unlocked(body: &Body, mut velocity: Point, mut spin: Spin) -> (Point, Spin) {
    for axis in &body.lock {
        *match axis {
            Axis::MoveX => &mut velocity.x,
            Axis::MoveY => &mut velocity.y,
            Axis::MoveZ => &mut velocity.z,
            Axis::TurnX => &mut spin.x,
            Axis::TurnY => &mut spin.y,
            Axis::TurnZ => &mut spin.z,
        } = 0.;
    }
    (velocity, spin)
}

/// The larger scale across an upright shape.
pub fn across(scale: Vector) -> f32 {
    scale.x.max(scale.z)
}
/// The part of a motion that is left between two walls.
pub fn crease(motion: Vector, a: Vector, b: Vector) -> Vector {
    let along = a.cross(b).normalize_or_zero();
    along * motion.dot(along)
}
/// Tell a character of ground that is too steep for it.
pub fn slides(character: &mut Character, normal: Option<Vector>) {
    character.steep = normal.map(outward);
}
/// Only somebody in the plane slips past edges and feels walls: it has two sides.
pub fn help(_: &Character) -> [f32; 2] {
    [0.; 2]
}
/// In space there is always an up, from wherever it is seen.
pub fn from_above(_: &Character) -> bool {
    false
}
/// Turns X to an axis. A joint is about its X.
pub fn facing(axis: Vector) -> Rotation {
    Rotation::from_rotation_arc(Vector::X, axis)
}
/// The angle about X in radians.
pub fn angle(turn: Rotation) -> f32 {
    2. * agentengine_core::math::real::atan2f(turn.x, turn.w)
}
/// The axis that a joint has.
pub fn axis_of(kind: &JointKind) -> Option<Point> {
    match kind {
        JointKind::Hinge { axis, .. } | JointKind::Slider { axis, .. } | JointKind::Limb { axis, .. } => Some(*axis),
        _ => None,
    }
}
/// What a joint keeps in its place.
pub fn held_axes(kind: &JointKind) -> JointAxesMask {
    match kind {
        JointKind::Hinge { .. } => JointAxesMask::LOCKED_REVOLUTE_AXES,
        JointKind::Slider { .. } => JointAxesMask::LOCKED_PRISMATIC_AXES,
        JointKind::Ball | JointKind::Limb { .. } => JointAxesMask::LOCKED_SPHERICAL_AXES,
        _ => JointAxesMask::LOCKED_FIXED_AXES,
    }
}
pub fn group_of(body: &Body) -> Option<agentengine_world::Entity> {
    body.group
}
pub fn extra_iterations(body: &Body) -> usize {
    body.iterations.min(100) as usize
}
pub fn inertia(body: &Body) -> f32 {
    body.inertia
}
pub fn add_inertia(extra: &mut MassProperties, value: f32) {
    *extra += MassProperties::new(Vector::ZERO, 0., Vector::splat(value));
}
/// The mass of a ball that behaves like something with this radius.
pub fn like_a_ball(mass: f32, radius: f32) -> MassProperties {
    MassProperties::new(Vector::ZERO, mass, Vector::splat(0.4 * mass * radius * radius))
}

pub use super::heights::ground;

/// The shapes that the plane does not have.
pub fn special(shape: &Shape, scale: Vector) -> Result<SharedShape, Refusal> {
    let size = scale.abs();
    let upright = |radius: f32, height: f32| -> Result<(f32, f32), Refusal> {
        Ok((positive("height", height * size.y)? / 2., positive("radius", radius * across(size))?))
    };
    match shape {
        Shape::Cylinder { radius, height } => {
            let (half, radius) = upright(*radius, *height)?;
            Ok(SharedShape::cylinder(half, radius))
        }
        Shape::Cone { radius, height } => {
            let (half, radius) = upright(*radius, *height)?;
            Ok(SharedShape::cone(half, radius))
        }
        Shape::Heights { size, columns, heights } => {
            let columns = *columns as usize;
            let rows = heights.len() / columns.max(1);
            if columns < 2 || rows < 2 || rows * columns != heights.len() {
                let cause = format!("{} heights do not make rows of {columns}", heights.len());
                return refuse(cause, "give at least 2 rows with at least 2 heights in each");
            }
            if !heights.iter().all(|height| height.is_finite()) {
                return refuse("a height of the ground is not a number", "check how the heights are made");
            }
            let (x, z) = (positive("width", size.x)?, positive("depth", size.y)?);
            // One column after the other.
            let turned = (0..columns).flat_map(|c| (0..rows).map(move |r| heights[r * columns + c])).collect();
            Ok(SharedShape::heightfield(Array2::new(rows, columns, turned), Vector::new(x, 1., z) * scale))
        }
        _ => refuse("this shape has no rule", "use another one"),
    }
}
pub fn is_hollow(shape: &Shape) -> bool {
    matches!(shape, Shape::Mesh { .. } | Shape::Heights { .. } | Shape::Model { hull: false, .. })
}
pub fn hull(points: &[Vector]) -> Option<SharedShape> {
    SharedShape::convex_hull(points)
}

/// The edges of a shape around its origin.
pub fn edges(shape: &dyn rapier::geometry::Shape, visit: &mut dyn FnMut(Vector, Vector)) {
    let mut list = |(points, edges): (Vec<Vector>, Vec<[u32; 2]>)| {
        edges.iter().for_each(|[a, b]| visit(points[*a as usize], points[*b as usize]));
    };
    match shape.as_typed_shape() {
        TypedShape::Ball(shape) => list(shape.to_outline(24)),
        TypedShape::Cuboid(shape) => list(shape.to_outline()),
        TypedShape::Capsule(shape) => list(shape.to_outline(24)),
        TypedShape::Cylinder(shape) => list(shape.to_outline(24)),
        TypedShape::Cone(shape) => list(shape.to_outline(24)),
        TypedShape::HeightField(shape) => {
            let (heights, scale) = (shape.heights(), shape.scale());
            let point = |i, j| Vector::new(shape.x_at(j), heights[(i, j)] * scale.y, shape.z_at(i));
            for (i, j) in (0..=shape.nrows()).flat_map(|i| (0..=shape.ncols()).map(move |j| (i, j))) {
                if j < shape.ncols() {
                    visit(point(i, j), point(i, j + 1));
                }
                if i < shape.nrows() {
                    visit(point(i, j), point(i + 1, j));
                }
            }
        }
        TypedShape::ConvexPolyhedron(shape) => {
            list((shape.points().to_vec(), shape.edges().iter().map(|edge| edge.vertices).collect()));
        }
        TypedShape::TriMesh(shape) => {
            let sides = |[a, b, c]: &[u32; 3]| [[*a, *b], [*b, *c], [*c, *a]].map(|[a, b]| [a.min(b), a.max(b)]);
            let mut edges: Vec<[u32; 2]> = shape.indices().iter().flat_map(sides).collect();
            edges.sort_unstable();
            edges.dedup();
            list((shape.vertices().to_vec(), edges));
        }
        TypedShape::Compound(shape) => {
            for (pose, part) in shape.shapes() {
                edges(&**part, &mut |a, b| visit(pose.transform_point(a), pose.transform_point(b)));
            }
        }
        _ => {}
    }
}
