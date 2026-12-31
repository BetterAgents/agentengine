//! Short rays through still surfaces for offline inspections, even without physics.
use crate::library::Library;
use crate::places::Places;
use crate::probes::Mask;
use crate::stage::Stage;
use crate::{Light, Material, Mesh, Sway};
use agentengine_core::{Aabb, Basis, Color, Fault, Result, Transform3D, Vec2, Vec3};
use agentengine_land::Terrain;
use agentengine_world::{Entity, World};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Storage allowance for the two levels of search trees and their shape and instance records.
/// Reserve the full trees even for the surfaces that may never be reached by a ray.
const LIMIT: usize = 48 * 1024 * 1024;
/// A leaf of the local tree covers this many consecutive triangles of the original mesh.
const BATCH: usize = 16;

pub(super) fn stage(world: &World, library: &Library) -> Result<Stage> {
    let mut stage = Stage::default();
    let sky = world.first::<crate::Sky>().map_or_else(crate::Sky::default, |(_, sky)| sky.styled());
    stage.sync((world, &sky), &Places::default(), 1., &[], library, true);
    stage.faults.pop().map_or(Ok(stage), Err)
}

/// A tree in depth-first order. A miss skips to `next`. In a leaf that is the very next entry.
struct Node {
    bounds: Aabb,
    next: u32,
    index: u32,
}
struct Tree(Vec<Node>);
impl Tree {
    /// Two nodes per leaf at most and a temporary copy of the leaves for partitioning.
    fn bytes(leaves: usize) -> usize {
        leaves * 3 * size_of::<Node>()
    }
    fn new(count: usize, bounds: impl Fn(usize) -> Aabb) -> Self {
        let mut leaves: Vec<_> =
            (0..count).map(|i| Node { bounds: bounds(i).grow(0.001), next: 0, index: i as u32 }).collect();
        let mut tree = Self(Vec::with_capacity(2 * count));
        if count != 0 {
            tree.add(&mut leaves);
        }
        tree
    }
    /// Split at the median to keep the depth bounded, even for many copies in the same place.
    fn add(&mut self, leaves: &mut [Node]) {
        let bounds = leaves[1..].iter().fold(leaves[0].bounds, |all, leaf| all.merge(leaf.bounds));
        let next = (self.0.len() + 2 * leaves.len() - 1) as u32;
        self.0.push(Node { bounds, next, index: leaves[0].index });
        if leaves.len() > 1 {
            let axis = bounds.get_longest_axis_index();
            let center = |node: &Node| node.bounds.get_center()[axis];
            let middle = leaves.len() / 2;
            leaves.select_nth_unstable_by(middle, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = leaves.split_at_mut(middle);
            self.add(left);
            self.add(right);
        }
    }
    fn along(&self, from: Vec3, to: Vec3, mut visit: impl FnMut(usize)) {
        let mut i = 0;
        while let Some(node) = self.0.get(i) {
            if node.bounds.intersects_segment(from, to).is_none() {
                i = node.next as usize;
            } else {
                i += 1;
                if i == node.next as usize {
                    visit(node.index as usize);
                }
            }
        }
    }
}

/// The stage already owns the vertices and indices. Only build a local tree when a ray first
/// reaches an instance. Every copy, including a rotated or mirrored one, shares that tree.
struct Shape<'a> {
    points: Cow<'a, [Vec3]>,
    indices: &'a [u32],
    uv: &'a [Vec2],
    uv2: &'a [Vec2],
    colors: &'a [Color],
    /// The stage gives one box for a whole scatter. Index the actual copies for short rays.
    bounds: Option<Aabb>,
    tree: OnceCell<Tree>,
}
impl Shape<'_> {
    fn count(&self) -> usize {
        if self.indices.is_empty() { self.points.len() / 3 } else { self.indices.len() / 3 }
    }
    fn batch(&self, i: usize) -> std::ops::Range<usize> {
        let first = i * BATCH;
        first..self.count().min(first + BATCH)
    }
    fn indices(&self, i: usize) -> [usize; 3] {
        std::array::from_fn(|k| {
            let j = i * 3 + k;
            if self.indices.is_empty() { j } else { self.indices[j] as usize }
        })
    }
    fn corners(&self, i: usize) -> [Vec3; 3] {
        // The stage holds validated render meshes.
        self.indices(i).map(|j| self.points[j])
    }
    fn tree(&self) -> &Tree {
        self.tree.get_or_init(|| {
            Tree::new(self.count().div_ceil(BATCH), |i| {
                let mut points = self.batch(i).flat_map(|j| self.corners(j));
                let first = points.next().unwrap_or_default();
                points.fold(Aabb::new(first, Vec3::ZERO), Aabb::expand)
            })
        })
    }
}

struct Instance {
    owner: Entity,
    shape: usize,
    bounds: Aabb,
    place: Transform3D,
    inverse: Option<Basis>,
    mirrored: bool,
    ground: bool,
    plane: bool,
    foliage: bool,
    mask: Option<Arc<Mask>>,
}

pub(super) struct Walls<'a> {
    tree: Tree,
    items: Vec<Instance>,
    shapes: Vec<Shape<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct Hit {
    pub owner: Entity,
    pub distance: f64,
    /// Inward normal, before normalization, for a front face.
    pub inward: Vec3,
    pub back: bool,
    pub ground: bool,
    pub plane: bool,
    pub foliage: bool,
}

impl<'a> Walls<'a> {
    pub fn new(stage: &'a Stage, world: &World, library: &Library, near: Aabb) -> Result<Self> {
        Self::build(stage, world, library, near, LIMIT)
    }
    fn build(stage: &'a Stage, world: &World, library: &Library, near: Aabb, limit: usize) -> Result<Self> {
        let help = ("probe preview", "ask about a shorter route or split a large mesh into separate nearby pieces");
        Self::selected(stage, world, library, limit, help, Some(near.get_center()), |_, bounds| near.intersects(bounds))
    }

    #[cfg(not(feature = "packaged"))]
    pub fn ground(stage: &'a Stage, world: &World, library: &Library, only: &BTreeSet<Entity>) -> Result<Self> {
        Self::named(stage, world, library, only, "ground")
    }

    #[cfg(not(feature = "packaged"))]
    pub fn named(
        stage: &'a Stage,
        world: &World,
        library: &Library,
        only: &BTreeSet<Entity>,
        role: &str,
    ) -> Result<Self> {
        let help = ("footing", "select fewer ground surfaces or split a large mesh into smaller pieces");
        let walls = Self::selected(stage, world, library, LIMIT, help, None, |owner, _| only.contains(&owner))?;
        let seen: BTreeSet<_> = walls.items.iter().map(|i| i.owner).collect();
        if let Some(missing) = only.difference(&seen).next() {
            return Err(Fault::new(format!("no {role} triangles for `{}`", world.label(*missing)))
                .fix("choose a visible, still, opaque terrain or mesh"));
        }
        Ok(walls)
    }

    /// Visit each instance in world space. A top-down bake need not build the per-shape trees.
    #[cfg(not(feature = "packaged"))]
    pub fn triangles(&self) -> impl Iterator<Item = (Entity, [Vec3; 3])> + '_ {
        self.items.iter().flat_map(|item| {
            let shape = &self.shapes[item.shape];
            (0..shape.count()).map(move |i| (item.owner, shape.corners(i).map(|p| item.place * p)))
        })
    }

    fn selected(
        stage: &'a Stage,
        world: &World,
        library: &Library,
        limit: usize,
        (label, fix): (&str, &str),
        probes: Option<Vec3>,
        include: impl Fn(Entity, Aabb) -> bool,
    ) -> Result<Self> {
        let mut left = limit;
        let materials = library.materials();
        let terrain = probes.map(|_| stage.scenery.terrain_items().collect::<BTreeSet<_>>());
        let woods = stage.scenery.scatter_items();
        let mut cuts = HashMap::new();
        if probes.is_some() {
            for (owners, mesh, material) in stage.probe_materials() {
                if let Some(mask) = Mask::new(material) {
                    for &owner in owners {
                        for surface in mesh.surfaces() {
                            cuts.insert((owner, std::ptr::from_ref(surface)), mask.clone());
                        }
                    }
                }
            }
        }
        let mut checked = BTreeSet::new();
        let mut known = HashMap::new();
        let mut items = Vec::new();
        let mut shapes = Vec::new();
        for shell in probes.map_or_else(|| stage.surfaces(), |at| stage.probe_surfaces(at)) {
            let item = stage.items[shell.owner];
            let owner = item.entity;
            let ground = terrain.as_ref().map_or_else(|| world.has::<Terrain>(owner), |ids| ids.contains(&shell.owner));
            let mesh = world.get::<Mesh>(owner);
            let has_mesh = crate::made::has_mesh(world, owner);
            let scattered = probes.is_some() && woods.contains(&shell.owner);
            if shell.glass
                || !include(owner, item.around())
                || !has_mesh && !ground && !scattered
                || world.has::<Light>(owner)
                || crate::scenery::is_mover(world, owner)
            {
                continue;
            }
            // A leaf catches light but cannot carry a foot. Keep the ground queries opaque.
            let mut mask = cuts.get(&(shell.owner, std::ptr::from_ref(shell.surface))).cloned();
            if scattered {
                mask = shell.surface.material.as_ref().and_then(Mask::new);
            }
            if probes.is_none() && world.get::<Material>(owner).is_some_and(|own| materials.whole(own).cut > 0.)
                || !scattered && mask.is_none() && world.has::<Sway>(owner)
            {
                continue;
            }
            // The stage shows a placeholder where a file is missing. It cannot tell us about a room.
            if let Some(Mesh::Model { file, .. }) = mesh
                && file != "mannequin"
                && checked.insert(file)
            {
                library.find::<agentengine_assets::Model>(file)?;
            }
            let mut reserve = |bytes| -> Result<()> {
                left = left.checked_sub(bytes).ok_or_else(|| {
                    Fault::new(format!("the {label} index exceeds {limit} bytes at `{}`", world.label(owner))).fix(fix)
                })?;
                Ok(())
            };
            // The surface and the points it uses both live until the end of this preview.
            let key = (std::ptr::from_ref(shell.surface), shell.points.as_ptr());
            let shape = if let Some(&id) = known.get(&key) {
                id
            } else {
                let bounds = if scattered {
                    let Some(&first) = shell.points.first() else { continue };
                    Some(shell.points.iter().copied().fold(Aabb::new(first, Vec3::ZERO), Aabb::expand))
                } else {
                    None
                };
                let shape = Shape {
                    points: shell.points,
                    indices: &shell.surface.indices,
                    uv: &shell.surface.uv,
                    uv2: &shell.surface.uv2,
                    colors: &shell.surface.colors,
                    bounds,
                    tree: OnceCell::new(),
                };
                reserve(Tree::bytes(shape.count().div_ceil(BATCH)) + size_of::<Shape>())?;
                let id = shapes.len();
                shapes.push(shape);
                known.insert(key, id);
                id
            };
            let bounds = shapes[shape].bounds.map_or_else(|| item.around(), |b| crate::stage::around(shell.place, b));
            if !include(owner, bounds.grow(0.001)) {
                continue;
            }
            reserve(Tree::bytes(1) + size_of::<Instance>())?;
            // Imported sheets have slightly padded bounds. A thickness ray can start beyond a thin sheet.
            let width = |i: usize| f64::from(item.bounds.size[i]) * item.place.basis.column(i).length();
            let plane = has_mesh && (item.flat || (0..3).any(|i| width(i) <= 0.001));
            let place = shell.place;
            let det = place.basis.determinant();
            let inverse = (det != 0.).then(|| place.basis.inverse()).filter(Basis::is_finite);
            items.push(Instance {
                owner,
                shape,
                bounds,
                foliage: scattered || mask.is_some(),
                mask,
                place,
                inverse,
                mirrored: det < 0.,
                ground,
                plane,
            });
        }
        let tree = Tree::new(items.len(), |i| items[i].bounds);
        Ok(Self { tree, items, shapes })
    }

    /// First surface along a unit direction, counting both sides of each wall.
    pub fn hit(&self, at: Vec3, way: Vec3, far: f64) -> Option<Hit> {
        self.trace(at, way, far, true)
    }

    /// Ignore leaves and loose scatter when finding places a walker can stand or a roof can fit.
    pub fn solid(&self, at: Vec3, way: Vec3, far: f64) -> Option<Hit> {
        self.trace(at, way, far, false)
    }

    fn trace(&self, at: Vec3, way: Vec3, far: f64, foliage: bool) -> Option<Hit> {
        let mut nearest = None;
        let mut end = far;
        self.tree.along(at, at + way * far, |i| {
            let item = &self.items[i];
            if item.foliage && !foliage {
                return;
            }
            let shape = &self.shapes[item.shape];
            let to = at + way * end;
            let mut check = |triangle| {
                let mut corners = shape.corners(triangle);
                if item.mirrored {
                    corners.swap(1, 2);
                }
                if let Some((hit, u, v)) = item.hit(corners, at, way, end) {
                    if let Some(mask) = &item.mask {
                        let indices = shape.indices(triangle);
                        let [a, b, c] = indices.map(|j| shape.uv.get(j).copied().unwrap_or(Vec2::ZERO));
                        let [x, y, z] = indices.map(|j| shape.colors.get(j).map_or(1., |c| c.a));
                        let (u, v) = if item.mirrored { (v, u) } else { (u, v) };
                        let uv = a + (b - a) * u + (c - a) * v;
                        let alpha = x + (y - x) * u as f32 + (z - x) * v as f32;
                        if !mask.covers(uv, alpha, shape.uv2.get(indices[0]).copied()) {
                            return;
                        }
                    }
                    end = hit.distance;
                    nearest = Some(hit);
                }
            };
            // Only pruning happens in local space. Measuring the original triangles in world space
            // keeps distances and normals correct under nonuniform scaling, reflection and shear.
            if let Some(inverse) = item.inverse {
                let local = |p| inverse * (p - item.place.origin);
                shape.tree().along(local(at), local(to), |i| shape.batch(i).for_each(&mut check));
            } else {
                // A transform flattened onto a plane can still stop light.
                (0..shape.count()).for_each(check);
            }
        });
        nearest
    }

    pub fn clear(&self, from: Vec3, to: Vec3) -> bool {
        let length = (to - from).length();
        length < 0.001 || self.hit(from, (to - from) / length, length).is_none()
    }
}

impl Instance {
    fn hit(&self, corners: [Vec3; 3], at: Vec3, way: Vec3, end: f64) -> Option<(Hit, f64, f64)> {
        let [a, b, c] = corners.map(|point| self.place * point);
        let (edge, side, to) = (b - a, c - a, at - a);
        let across = way.cross(side);
        let area = edge.dot(across);
        if area.abs() < 1e-12 {
            return None;
        }
        let u = to.dot(across) / area;
        if !(-1e-6..=1.000001).contains(&u) {
            return None;
        }
        let over = to.cross(edge);
        let v = way.dot(over) / area;
        let distance = side.dot(over) / area;
        // Front faces go around clockwise, like those of the critic.
        (v >= -1e-6 && u + v <= 1.000001 && distance > 0.0001 && distance < end).then(|| {
            (
                Hit {
                    owner: self.owner,
                    distance,
                    inward: edge.cross(side),
                    back: area > 0.,
                    ground: self.ground,
                    plane: self.plane,
                    foliage: self.foliage,
                },
                u,
                v,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_world::Transform;

    #[test]
    fn hundreds_of_instances_share_one_local_tree_only_when_reached() {
        let library = Library::new(Default::default());
        let mut world = World::new();
        for x in -12..=12 {
            for z in -12..=12 {
                let ball = world.spawn(&format!("ball_{x}_{z}"));
                let place = Transform::at(Vec3::new(x as f32 * 0.5, 0., z as f32 * 0.5));
                world.with(ball, Mesh::ball(0.2)).with(ball, place);
            }
        }
        let other = world.spawn("other");
        world.with(other, Mesh::cube(1.)).with(other, Transform::at(Vec3::RIGHT * 8.));
        let stage = stage(&world, &library).unwrap();
        let walls = Walls::new(&stage, &world, &library, Aabb::new(Vec3::splat(-10.), Vec3::splat(20.))).unwrap();
        assert_eq!(walls.shapes.len(), 2);
        let expanded: usize = walls.items.iter().map(|item| walls.shapes[item.shape].count()).sum();
        assert!(expanded > 1_000_000);
        let built = || walls.shapes.iter().filter(|shape| shape.tree.get().is_some()).count();
        assert_eq!(built(), 0);
        for x in [0, -8, 12] {
            let from = Vec3::new(x as f32 * 0.5 + 0.03, 2., 0.07);
            let hit = walls.hit(from, Vec3::DOWN, 3.).unwrap();
            assert_eq!(world.label(hit.owner), format!("ball_{x}_0"));
            assert!((1.8..1.85).contains(&hit.distance));
        }
        assert_eq!(built(), 1);
    }

    #[test]
    fn the_index_limit_names_the_piece_instead_of_returning_partial_coverage() {
        let library = Library::new(Default::default());
        let mut world = World::new();
        for (name, x) in [("near", 1.), ("far", 20.)] {
            let wall = world.spawn(name);
            world.with(wall, Mesh::cube(1.)).with(wall, Transform::at(Vec3::RIGHT * x));
        }
        let stage = stage(&world, &library).unwrap();
        let one = Tree::bytes(2) + size_of::<Shape>() + size_of::<Instance>();
        let near = Aabb::new(Vec3::splat(-2.), Vec3::splat(4.));
        let walls = Walls::build(&stage, &world, &library, near, one).unwrap();
        assert!(!walls.clear(Vec3::ZERO, Vec3::RIGHT * 2.));
        let fault = Walls::build(&stage, &world, &library, near.grow(30.), one).err().unwrap();
        assert!(fault.cause.contains("far") && fault.fix.contains("shorter route"), "{fault}");
    }

    #[test]
    fn a_mirrored_wall_and_a_flattened_one_still_stop_light() {
        let library = Library::new(Default::default());
        let mut world = World::new();
        let left = world.spawn("left");
        let flat = world.spawn("flat");
        let place = Transform::default().turned(Vec3::UP, 38.).scaled(Vec3::new(-0.1, 2., 3.));
        world.with(left, Mesh::cube(1.)).with(left, place);
        let floor = Transform::at(Vec3::RIGHT * 4.).scaled(Vec3::new(1., 0., 1.));
        world.with(flat, Mesh::cube(1.)).with(flat, floor);
        let stage = stage(&world, &library).unwrap();
        let walls = Walls::new(&stage, &world, &library, Aabb::new(Vec3::splat(-6.), Vec3::splat(12.))).unwrap();
        let way = place.right();
        let hit = walls.hit(-way * 2., way, 4.).unwrap();
        assert!(!hit.back && hit.inward.normalized().dot(way) > 0.99);
        assert!((hit.distance - 1.95).abs() < 0.0001);
        assert!(walls.hit(Vec3::ZERO, way, 2.).unwrap().back);
        assert!(!walls.clear(floor.position + Vec3::UP, floor.position + Vec3::DOWN));
    }
}
