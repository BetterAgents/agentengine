//! Ground from heights that belongs to no component: a large terrain would make every look at its collider slow.
use super::Physics;
use super::dim::*;
use crate::common::{Model, Refusal, positive, refuse};
use agentengine_core::{Basis, Transform3D, Vec2, Vec3};
use agentengine_world::Entity;
use rapier::parry::shape::{HeightField, HeightFieldCellStatus, HeightFieldFlags};
use rapier::parry::utils::Array2;

/// In place of a corner that a triangle cannot have, so that saves keep their form.
const HEIGHTS: u32 = u32::MAX;

/// Ground from heights in the world, as [`Physics::add_heights`] takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Heights {
    pub place: Transform3D,
    /// Along x and z.
    pub size: Vec2,
    pub columns: u32,
    pub heights: Vec<f32>,
}

impl Physics {
    /// The same as [`add_model`](Self::add_model) for ground from heights: rows from north to south with `columns`
    /// heights each, over `size` metres along x and z around the entity.
    /// Bodies stay on its upper side, and come through from below. So do they below a parent that mirrors it.
    pub fn add_heights(&mut self, name: &str, size: Vec2, columns: u32, heights: &[f32]) {
        let rows = heights.len() as u32 / columns.max(1);
        let mut points = vec![Vec3::new(size.x, 0., size.y)];
        points.extend(heights.chunks(3).map(|three| {
            let at = |i: usize| three.get(i).copied().unwrap_or(0.);
            Vec3::new(at(0), at(1), at(2))
        }));
        self.add_model(name, points, vec![[columns, rows, HEIGHTS]]);
    }
    /// The collider of an entity if it is ground from heights. [`surface`](Self::surface) gives the same as triangles.
    pub fn heights(&self, entity: Entity) -> Option<Heights> {
        let solid = self.state.colliders.get(self.link(entity)?.collider.as_ref()?.handle?)?;
        let field = solid.shape().as_heightfield()?;
        let (rows, columns, scale) = (field.nrows() + 1, field.ncols() + 1, field.scale());
        let heights = (0..rows).flat_map(|r| (0..columns).map(move |c| field.heights()[(r, c)] * scale.y)).collect();
        let pose = solid.position();
        let axis = |axis: Vector| outward(pose.rotation * axis);
        let basis = Basis::from_columns(axis(Vector::X), axis(Vector::Y), axis(Vector::Z));
        let place = Transform3D::new(basis, outward(pose.translation));
        Some(Heights { place, size: Vec2::new(scale.x, scale.z), columns: columns as u32, heights })
    }
}

/// The shape of a model from [`Physics::add_heights`]. Nothing for one with triangles.
pub fn ground(model: &Model<Point>, scale: Vector) -> Option<Result<SharedShape, Refusal>> {
    let [[columns, rows, HEIGHTS]] = model.triangles[..] else { return None };
    let (columns, rows) = (columns as usize, rows as usize);
    let (size, heights) = model.points.split_first()?;
    if let Err(why) = positive("width", size.x).and_then(|_| positive("depth", size.z)) {
        return Some(Err(why));
    }
    let heights: Vec<f32> = heights.iter().flat_map(|three| three.to_array()).take(columns * rows).collect();
    if columns < 2 || rows < 2 || heights.len() < columns * rows || !heights.iter().all(|height| height.is_finite()) {
        return Some(refuse("the heights of the ground do not fill it", "check how they are made"));
    }
    let scale = Vector::new(size.x, 1., size.z) * scale;
    // Nobody stumbles over the edges between its triangles.
    Some(Ok(field([rows, columns], &heights, scale, HeightFieldFlags::FIX_INTERNAL_EDGES)))
}

/// What belongs to the place of ground from heights below a mirrored parent, where `turn` is how it lies in the world. A
/// mirrored matrix is a turn and a mirror in all three directions, or half a turn more and a mirror in one. Only the side of
/// the ground along its own Y is solid, so take the one of the two with which that is above.
pub fn upright(model: &Model<Point>, turn: Rotation, scale: Vector) -> Option<(Rotation, Vector)> {
    let is_over = scale.max_element() < 0. && (turn * Vector::Y).y < 0.;
    let is_ground = matches!(model.triangles[..], [[_, _, HEIGHTS]]);
    (is_ground && is_over).then(|| (Rotation::from_xyzw(1., 0., 0., 0.), scale * Vector::new(1., -1., -1.)))
}

/// Ground from rows of heights. Rapier finds nothing on one with a scale below 0, so the heights themselves are mirrored.
pub fn field([rows, columns]: [usize; 2], heights: &[f32], scale: Vector, flags: HeightFieldFlags) -> SharedShape {
    let from = |i: usize, all: usize, scale: f32| if scale < 0. { all - 1 - i } else { i };
    let sign = if scale.y < 0. { -1. } else { 1. };
    let height = |r, c| sign * heights[from(r, rows, scale.z) * columns + from(c, columns, scale.x)];
    // One column after the other.
    let turned = (0..columns).flat_map(|c| (0..rows).map(move |r| (r, c))).map(|(r, c)| height(r, c)).collect();
    let mut field = HeightField::with_flags(Array2::new(rows, columns, turned), scale.abs(), flags);
    if scale.x * scale.z < 0. {
        // In the mirror each cell is cut along its other diagonal.
        let cells = (0..rows - 1).flat_map(|r| (0..columns - 1).map(move |c| (r, c)));
        cells.for_each(|(r, c)| field.set_cell_status(r, c, HeightFieldCellStatus::ZIGZAG_SUBDIVISION));
    }
    SharedShape::new(field)
}
