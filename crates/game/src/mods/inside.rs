//! How many triangles bodies lie in. The physics compares a body in each tick with every triangle in the box around it. For
//! one that goes through the body this takes about a microsecond, and a quarter of that for one that only lies near, such as
//! the floor below a box. So a few boxes in a fine statue cost more than all others.
//!
//! This depends on the place, so it is looked up in a tree for each mesh.
use super::bodies::TRIANGLE;
use agentengine_core::{Basis, Quat, Transform3D, Vec3};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A triangle that is only near takes two steps of the search, and one that goes through has the others too.
const THROUGH: usize = TRIANGLE - 2;
/// So much of a box counts as its inside, so that nothing goes through one that lies on the ground.
const INNER: f64 = 0.9;

/// What bodies touch of a model from a file, or of a mesh in the world.
#[derive(Debug, Default)]
pub(crate) struct Solid {
    /// How far it goes from its origin, in metres. 0 if there is none.
    pub(super) reach: f64,
    /// Its corners, each place once.
    pub(super) corners: usize,
    pub(super) place: Option<super::shapes::Place>,
    /// Those that a file has are nowhere else.
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// A box around some triangles, then the first half of these and then the other.
    tree: Vec<Node>,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    middle: Vec3,
    half: Vec3,
    /// How many nodes are below it.
    below: u32,
    /// The one that it holds if there are none.
    triangle: u32,
}

impl Solid {
    pub fn of(made: Option<(Vec<Vec3>, Vec<[u32; 3]>)>) -> Self {
        made.map_or_else(Self::default, |(points, triangles)| Self::new(points, triangles))
    }
    fn new(points: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Self {
        let mut boxes: Vec<_> = (0..triangles.len() as u32)
            .map(|at| {
                let three = corners(&points, triangles[at as usize]);
                let low = three.into_iter().reduce(Vec3::min).unwrap_or_default();
                (at, low, three.into_iter().reduce(Vec3::max).unwrap_or_default())
            })
            .collect();
        let mut tree = Vec::with_capacity(boxes.len() * 2);
        if !boxes.is_empty() {
            grow(&mut boxes, &mut tree);
        }
        Self {
            reach: points.iter().map(|point| point.length()).fold(0., f64::max),
            corners: super::shapes::distinct(points.iter().map(|point| point.to_array())),
            place: Some(super::shapes::triangles(&points, &triangles)),
            points,
            triangles,
            tree,
        }
    }
    /// The middle and half of the size of a box around all of it.
    pub(super) fn bounds(&self) -> (Vec3, Vec3) {
        self.tree.first().map_or_else(Default::default, |all| (all.middle, all.half))
    }

    /// In how many steps it is compared with this box, and no more than `most`.
    fn steps(&self, at: &Transform3D, own: &Block, most: usize) -> usize {
        let (mut steps, mut next) = (0, 0);
        while let Some(node) = self.tree.get(next).filter(|_| steps < most) {
            let far = (*at * node.middle - own.middle).abs() - spread(&at.basis, node.half) - own.around;
            // What is no number counts as near.
            if far.x > 0. || far.y > 0. || far.z > 0. {
                next += node.below as usize + 1;
                continue;
            }
            next += 1;
            steps += 1;
            if node.below == 0 {
                let three = corners(&self.points, self.triangles[node.triangle as usize]);
                if own.meets(three.map(|corner| *at * corner - own.middle)) {
                    steps += THROUGH;
                }
            }
        }
        steps.min(most)
    }
}

fn corners(points: &[Vec3], three: [u32; 3]) -> [Vec3; 3] {
    three.map(|at| points.get(at as usize).copied().unwrap_or_default())
}

fn grow(boxes: &mut [(u32, Vec3, Vec3)], tree: &mut Vec<Node>) {
    let (low, high) = boxes.iter().fold((boxes[0].1, boxes[0].2), |(low, high), one| (low.min(one.1), high.max(one.2)));
    let (at, half) = (tree.len(), (high - low) * 0.5);
    tree.push(Node { middle: low + half, half, below: 0, triangle: boxes[0].0 });
    if boxes.len() == 1 {
        return;
    }
    let axis = (0..3).max_by(|a, b| half[*a].total_cmp(&half[*b])).unwrap_or(0);
    let along = |one: &(u32, Vec3, Vec3)| one.1[axis] + one.2[axis];
    let middle = boxes.len() / 2;
    boxes.select_nth_unstable_by(middle, |a, b| along(a).total_cmp(&along(b)).then(a.0.cmp(&b.0)));
    let (first, second) = boxes.split_at_mut(middle);
    grow(first, tree);
    grow(second, tree);
    tree[at].below = (tree.len() - at - 1) as u32;
}

/// How far a turned box goes along the axes of the world.
fn spread(basis: &Basis, half: Vec3) -> Vec3 {
    let row = |row: Vec3| (row.x * half.x).abs() + (row.y * half.y).abs() + (row.z * half.z).abs();
    Vec3::new(row(basis.rows[0]), row(basis.rows[1]), row(basis.rows[2]))
}

/// The box of a shape at its place in the world.
#[derive(Clone, Debug)]
pub(super) struct Block {
    middle: Vec3,
    /// Along the axes of the world.
    around: Vec3,
    /// From the middle to three of its sides, a little less far than they are.
    sides: [Vec3; 3],
}

impl Block {
    pub fn new(at: &Transform3D, middle: Vec3, half: Vec3) -> Self {
        let [x, y, z] = half.to_array();
        let along = [Vec3::new(x, 0., 0.), Vec3::new(0., y, 0.), Vec3::new(0., 0., z)];
        Self { middle: *at * middle, around: spread(&at.basis, half), sides: along.map(|way| (at.basis * way) * INNER) }
    }
    /// Whether this triangle goes through its inside. It is compared along each way that can lie between the two.
    fn meets(&self, three: [Vec3; 3]) -> bool {
        let [a, b, c] = three;
        let [x, y, z] = self.sides;
        let edges = [b - a, c - b, a - c];
        let apart = |way: Vec3| {
            let far = self.sides.iter().map(|side| way.dot(*side).abs()).sum::<f64>();
            let [a, b, c] = three.map(|corner| way.dot(corner));
            a.min(b).min(c) > far || a.max(b).max(c) < -far
        };
        !([x.cross(y), y.cross(z), z.cross(x), edges[0].cross(edges[1])].into_iter().any(apart)
            || self.sides.into_iter().any(|side| edges.into_iter().any(|edge| apart(side.cross(edge)))))
    }
}

/// A mesh at its place in the world.
#[derive(Clone, Debug)]
pub(super) struct Hollow {
    pub solid: Arc<Solid>,
    pub at: Transform3D,
}
impl PartialEq for Hollow {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.solid, &other.solid) && self.at == other.at
    }
}

/// The boxes of one that moves, and for how many each counts.
#[derive(Clone, Debug, Default)]
pub(super) struct Blocks {
    pub all: Vec<Block>,
    pub count: usize,
}
impl Blocks {
    /// In how many steps all of them are compared with these meshes, and no more than `most`.
    pub fn steps<'a>(&self, hollows: impl Iterator<Item = &'a Hollow>, most: usize) -> usize {
        if self.count == 0 {
            return 0;
        }
        let mut steps = 0;
        for hollow in hollows {
            for own in &self.all {
                steps += hollow.solid.steps(&hollow.at, own, most.div_ceil(self.count).saturating_sub(steps));
            }
        }
        steps.saturating_mul(self.count).min(most)
    }
}

/// Where something lies on another.
pub(super) fn placed(at: &Transform3D, offset: Vec3, rotation: Quat) -> Transform3D {
    *at * Transform3D { basis: Basis::from(rotation), origin: offset }
}

/// The meshes that stand in worlds themselves. They have no name, so they are known by what they are.
#[derive(Default)]
pub(crate) struct Meshes {
    all: BTreeMap<u64, Vec<(Arc<Solid>, u32)>>,
    round: u32,
}
/// Whoever was not there in so many rounds is forgotten.
const KEPT: u32 = 16;

impl Meshes {
    /// Before somebody looks at a whole world.
    pub fn turn(&mut self) {
        self.round = self.round.wrapping_add(1);
        let round = self.round;
        self.all.retain(|_, same| {
            same.retain(|(_, seen)| round.wrapping_sub(*seen) < KEPT);
            !same.is_empty()
        });
    }
    pub fn get(&mut self, points: &[Vec3], triangles: &[[u32; 3]]) -> Arc<Solid> {
        let numbers = points.iter().flat_map(|point| point.to_array().map(f32::to_bits));
        let numbers = numbers.chain(triangles.iter().flatten().copied());
        let hash = numbers
            .fold(0, |hash: u64, one| (hash.rotate_left(5) ^ u64::from(one)).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let same = self.all.entry(hash).or_default();
        // Points that are no numbers are never the same, and then it is made anew.
        if let Some((solid, seen)) = same.iter_mut().find(|(one, _)| one.points == points && one.triangles == triangles)
        {
            *seen = self.round;
            return solid.clone();
        }
        let solid = Arc::new(Solid::new(points.to_vec(), triangles.to_vec()));
        same.push((solid.clone(), self.round));
        solid
    }
}

#[test]
fn a_tree_finds_all_triangles_that_go_through_a_box() {
    let mut dice = agentengine_world::Random::new(3);
    let mut place =
        |far: f64| Vec3::new(dice.range(-far, far) as f32, dice.range(-far, far) as f32, dice.range(-far, far) as f32);
    let (mut hits, mut misses) = (0, 0);
    for round in 0..60 {
        let points: Vec<_> = (0..90).map(|at| place(if at % 9 == 0 { 9. } else { 3. })).collect();
        let triangles: Vec<[u32; 3]> = (0..30).map(|at| [at * 3, at * 3 + 1, at * 3 + 2]).collect();
        let turned = |a: Vec3, by: Vec3| Transform3D { basis: Basis::from_euler(a), origin: by };
        let (at, own) = (turned(place(3.), place(1.)), turned(place(3.), place(2.)));
        let half = place(1.).abs() + Vec3::splat(0.1);
        let block = Block::new(&own, Vec3::ZERO, half);
        let whole = Solid::new(points.clone(), triangles.clone());
        let mut sum = 0;
        for three in &triangles {
            let steps = Solid::new(points.clone(), vec![*three]).steps(&at, &block, usize::MAX);
            sum += steps;
            // Some points of the triangle, as the box has them.
            let corners = corners(&points, *three).map(|corner| own.affine_inverse() * (at * corner));
            let is_in = (0..=20).flat_map(|a| (0..=20 - a).map(move |b| (f64::from(a) / 20., f64::from(b) / 20.))).any(
                |(a, b)| {
                    let point = (corners[0] * a + corners[1] * b + corners[2] * (1. - a - b)).abs();
                    let inner = half * INNER;
                    point.x < inner.x && point.y < inner.y && point.z < inner.z
                },
            );
            assert!(!is_in || steps > THROUGH, "round {round}: {three:?}");
            hits += usize::from(steps > THROUGH);
            misses += usize::from(steps <= THROUGH);
        }
        let steps = whole.steps(&at, &block, usize::MAX);
        assert!((sum..=sum + triangles.len()).contains(&steps), "round {round}: {steps} and {sum}");
        assert_eq!(whole.steps(&at, &block, 5), steps.min(5));
    }
    assert!(hits > 200 && misses > 200, "{hits} and {misses}");
}
