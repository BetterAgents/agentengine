//! Meshes that bend with bones, and shapes that blend into each other.
//!
//! A [`Skin`] is made once for each model. Every [`Figure`] of it has a pose of its own and gives a [`Mesh`]
//! that any node, material and shader can use. The graphics card bends the vertices before the first pass, so
//! shadows and shaders see an ordinary mesh.
//!
//! ```
//! use agentengine_core::{Result, Transform3D, Vec3};
//! use agentengine_render::{Bends, Scene, Skin, library};
//! # fn main() -> Result<()> {
//! let flag = library::plane(agentengine_core::Vec2::ONE)?;
//! let count = flag.surfaces()[0].positions.len();
//! // All of it follows the first of two joints.
//! let bends = Bends { joints: vec![[0; 4]; count], weights: vec![[1., 0., 0., 0.]; count], ..Default::default() };
//! let skin = Skin::new(flag, vec![bends], 2)?;
//!
//! let mut scene = Scene::new();
//! let figure = skin.figure();
//! scene.add(figure.mesh());
//! // Before each picture:
//! let lifted = Transform3D { origin: Vec3::UP, ..Transform3D::IDENTITY };
//! figure.pose(&[lifted, Transform3D::IDENTITY], &[])?;
//! assert_eq!(figure.bounds().position.y, 1.);
//! # Ok(())
//! # }
//! ```
use crate::Mesh;
use agentengine_core::{Aabb, Fault, Quat, Result, Transform3D, Vec3};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

/// How a skin combines the joints that move a vertex.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    #[default]
    Linear,
    Dual,
}

/// How the vertices of one surface move. All lists have one entry for each vertex, or none.
#[derive(Clone, Debug, Default)]
pub struct Bends {
    /// Up to four joints that a vertex follows.
    pub joints: Vec<[u16; 4]>,
    /// How much it follows each of them. They are scaled to add up to one. A vertex without weight, and a
    /// surface without joints, follows joint 0.
    pub weights: Vec<[f32; 4]>,
    /// Joints and weights five to eight. Empty for four joints.
    pub more: Vec<([u16; 4], [f32; 4])>,
    /// Share of dual quaternion blending per vertex, from 0 to 255. With [`Blend::Dual`], empty means 255.
    pub dual: Vec<u8>,
    /// For each morph target how far it moves each vertex and how it changes its normal. An empty list is a
    /// target that leaves this surface alone.
    pub morphs: Vec<Vec<(Vec3, Vec3)>>,
}

/// A complete row that changes when choosing another blend. Seam reconciliation
/// can replace the second quartet and the weights as well as the first four IDs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Influences {
    pub joints: [u16; 4],
    weights: [f32; 4],
    more: Option<([u16; 4], [f32; 4])>,
}

pub(crate) type Alternates = BTreeMap<(usize, usize), Influences>;

impl Influences {
    #[cfg(feature = "models")]
    pub(crate) fn slots(self) -> ([u16; 8], [f32; 8]) {
        let (j, w) = self.more.unwrap_or_default();
        (bytemuck::cast([self.joints, j]), bytemuck::cast([self.weights, w]))
    }

    #[cfg(feature = "models")]
    pub(crate) fn edit(&mut self, apply: impl FnOnce(&mut [u16], &mut [f32])) {
        if let Some((more, weights)) = &mut self.more {
            let mut j: [u16; 8] = bytemuck::cast([self.joints, *more]);
            let mut w: [f32; 8] = bytemuck::cast([self.weights, *weights]);
            apply(&mut j, &mut w);
            [self.joints, *more] = bytemuck::cast(j);
            [self.weights, *weights] = bytemuck::cast(w);
        } else {
            apply(&mut self.joints, &mut self.weights);
        }
    }

    pub(crate) fn swap(&mut self, own: &mut Bends, i: usize) {
        std::mem::swap(&mut self.joints, &mut own.joints[i]);
        std::mem::swap(&mut self.weights, &mut own.weights[i]);
        if let Some(more) = &mut self.more {
            std::mem::swap(more, &mut own.more[i]);
        }
    }

    fn normalize(&mut self, surface: usize, vertex: usize, joints: usize) -> Result<()> {
        let more = self.more.iter().flat_map(|(j, w)| j.iter().zip(w));
        let mut parts = self.joints.iter().zip(&self.weights).chain(more);
        let sum: f32 = parts.clone().map(|(_, w)| w).sum();
        if !sum.is_finite() || parts.any(|(&j, &w)| w < 0. || (w > 0. && usize::from(j) >= joints)) {
            return Err(Fault::new(format!(
                "Surface {surface} of the skin has invalid joints or weights at vertex {vertex} for {joints} joints"
            ))
            .fix("Give one row per vertex, with finite non-negative weights on joints of this skin"));
        }
        if sum > 0. {
            self.weights = self.weights.map(|w| w / sum);
            if let Some((_, weights)) = &mut self.more {
                *weights = weights.map(|w| w / sum);
            }
        } else {
            (self.weights, self.joints) = ([1., 0., 0., 0.], [0; 4]);
        }
        Ok(())
    }
}

impl Bends {
    pub(crate) fn row(&self, i: usize) -> Influences {
        Influences { joints: self.joints[i], weights: self.weights[i], more: self.more.get(i).copied() }
    }

    pub(crate) fn parts(&self, i: usize) -> impl Clone + Iterator<Item = (u16, f32)> + '_ {
        let more = self.more.get(i).into_iter().flat_map(|(j, w)| j.iter().zip(w));
        self.joints[i].iter().zip(&self.weights[i]).chain(more).filter_map(|(&j, &w)| (w > 0.).then_some((j, w)))
    }

    /// Procedural or redistributed weights can be in any order. Keep the first of a tie.
    fn strongest(&self, i: usize) -> u16 {
        self.parts(i).fold((0, 0.), |a, b| if b.1 > a.1 { b } else { a }).0
    }

    pub(crate) fn share(&self, i: usize) -> u8 {
        self.dual.get(i).copied().unwrap_or(255)
    }

    /// The same unorm16 weights for the upload and for queries on a bent mesh.
    pub(crate) fn packed(&self, i: usize) -> [[u16; 4]; 2] {
        let first = self.weights[i];
        if let Some(&(_, extra)) = self.more.get(i) {
            let both: [f32; 8] = bytemuck::cast([first, extra]);
            bytemuck::cast(sixteen_bits(both))
        } else {
            [sixteen_bits(first), [0; 4]]
        }
    }

    fn packed_parts(&self, i: usize) -> impl Clone + Iterator<Item = (u16, f32)> + '_ {
        let more = self.more.get(i).into_iter().flat_map(|(j, _)| j);
        let weights = self.packed(i).into_iter().flatten();
        self.joints[i]
            .iter()
            .chain(more)
            .zip(weights)
            .filter_map(|(&j, w)| (w != 0).then_some((j, f32::from(w) / 65535.)))
    }
}

/// Weights that add up to 65535, so that a figure at rest is exactly the mesh.
fn sixteen_bits<const N: usize>(weights: [f32; N]) -> [u16; N] {
    let mut out = weights.map(|w| (w * 65535.) as u16);
    let missing = 65535 - out.iter().map(|w| u32::from(*w)).sum::<u32>().min(65535);
    if N == 4 {
        // Preserve the four-joint rounding, including its tie break, for existing pictures.
        let widest = (0..N).fold(0, |a, b| if out[b] > out[a] { b } else { a });
        out[widest] = (u32::from(out[widest]) + missing).min(65535) as u16;
    } else {
        // Putting as many as seven units on one joint can move an outstretched hand. Give
        // one unit each to the largest remainders, keeping the first of equal ones.
        let mut order: [usize; N] = std::array::from_fn(|i| i);
        let fraction = |i: usize| weights[i] * 65535. - f32::from(out[i]);
        order.sort_by(|&a, &b| fraction(b).total_cmp(&fraction(a)));
        for i in order.into_iter().take(missing as usize) {
            out[i] += 1;
        }
    }
    out
}

/// A mesh with joints. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Skin(pub(crate) Arc<Rest>);

#[derive(Clone, Debug)]
pub(crate) struct Rest {
    pub mesh: Mesh,
    pub surfaces: Vec<Bends>,
    pub joints: usize,
    pub targets: usize,
    pub blend: Blend,
    /// Only palette edits that can change the source winner need another comparison.
    /// No mask is needed without a palette. Procedural skins have no source order.
    redistributed: Option<Vec<Vec<bool>>>,
    alternate: Alternates,
    /// Defer the seam pass until a linear skin first asks for dual blending.
    #[cfg(feature = "models")]
    pending: Option<Vec<u16>>,
    /// What each joint moves: the lowest and the highest corner before it is bent.
    boxes: Vec<Option<[Vec3; 2]>>,
    /// The points bent by the same joints, with the strongest joint first. Only for dual blending.
    shared: BTreeMap<Vec<u16>, [Vec3; 2]>,
    /// The lowest and the highest offset of each target.
    reach: Vec<[Vec3; 2]>,
}

impl Rest {
    pub(crate) fn pivot(&self, surface: usize, i: usize) -> u16 {
        let own = &self.surfaces[surface];
        if let Some(changed) = &self.redistributed
            && changed.get(surface).is_none_or(|row| !row[i])
            && own.weights[i][0] > 0.
        {
            // The cooker gives the rounding residual to the first joint. Comparing
            // the rounded weights again can point the blend into another hemisphere.
            return own.joints[i][0];
        }
        own.strongest(i)
    }
}

/// More vertices than this in one surface need too many groups of a compute pass.
const MOST: usize = 64 * 65_535;

impl Skin {
    /// `mesh` is the shape without a pose. There is one entry in `surfaces` for each of its surfaces, and
    /// `joints` matrices will come with each pose.
    pub fn new(mesh: Mesh, surfaces: Vec<Bends>, joints: usize) -> Result<Self> {
        Self::prepare(mesh, surfaces, joints, None)
    }

    pub(crate) fn prepare(
        mesh: Mesh,
        mut surfaces: Vec<Bends>,
        joints: usize,
        redistributed: Option<Vec<Vec<bool>>>,
    ) -> Result<Self> {
        if surfaces.len() != mesh.surfaces().len() || mesh.bent().is_some() {
            let cause = format!("{} surfaces of a mesh with {}", surfaces.len(), mesh.surfaces().len());
            return Err(Fault::new(cause).fix("Give one `Bends` for each surface of a mesh that is no figure"));
        }
        let joints = joints.max(1);
        let targets = surfaces.iter().map(|s| s.morphs.len()).max().unwrap_or(0);
        let mut boxes: Vec<Option<[Vec3; 2]>> = vec![None; joints];
        let mut reach = vec![[Vec3::ZERO; 2]; targets];
        for (i, (own, shape)) in surfaces.iter_mut().zip(mesh.surfaces()).enumerate() {
            let count = shape.positions.len();
            let wrong = |what: &str| {
                Err(Fault::new(format!("Surface {i} of the skin has {what}"))
                    .fix("Give one row per vertex, with finite non-negative weights on joints of this skin"))
            };
            if own.joints.is_empty() && own.weights.is_empty() {
                own.joints = vec![[0; 4]; count];
                own.weights = vec![[0.; 4]; count];
            }
            if own.joints.len() != count || own.weights.len() != count || count > MOST {
                return wrong(&format!(
                    "{} joints and {} weights for {count} vertices",
                    own.joints.len(),
                    own.weights.len()
                ));
            }
            if own.morphs.iter().any(|m| !m.is_empty() && m.len() != count) {
                return wrong("a morph target with another number of vertices");
            }
            if (!own.more.is_empty() && own.more.len() != count) || (!own.dual.is_empty() && own.dual.len() != count) {
                return wrong("a second set of joints or blend shares with another number of vertices");
            }
            for (k, point) in shape.positions.iter().enumerate() {
                let mut row = own.row(k);
                row.normalize(i, k, joints)?;
                row.swap(own, k);
                include(&mut boxes, own, k, *point);
            }
            for (reach, offsets) in reach.iter_mut().zip(&own.morphs) {
                *reach = offsets.iter().fold(*reach, |[low, high], (offset, _)| [low.min(*offset), high.max(*offset)]);
            }
            own.morphs.resize(targets, Vec::new());
        }
        Ok(Self(Arc::new(Rest {
            mesh,
            surfaces,
            joints,
            targets,
            blend: Blend::Linear,
            redistributed,
            alternate: Alternates::new(),
            #[cfg(feature = "models")]
            pending: None,
            boxes,
            shared: BTreeMap::new(),
            reach,
        })))
    }

    #[cfg(feature = "models")]
    pub(crate) fn with_alternate(mut self, mut rows: Alternates, pending: Option<Vec<u16>>) -> Result<Self> {
        let rest = Arc::make_mut(&mut self.0);
        for (&(s, i), row) in &mut rows {
            row.normalize(s, i, rest.joints)?;
        }
        rest.alternate = rows;
        rest.pending = pending;
        Ok(self)
    }

    /// Choose the blend when preparing the skin, before making its figures.
    pub fn blend(mut self, blend: Blend) -> Self {
        if self.0.blend != blend {
            let rest = Arc::make_mut(&mut self.0);
            rest.blend = blend;
            rest.shared.clear();
            let changed = !rest.alternate.is_empty();
            for (&(s, i), row) in &mut rest.alternate {
                row.swap(&mut rest.surfaces[s], i);
            }
            #[cfg(feature = "models")]
            if let Some(bindings) = rest.pending.take() {
                crate::models::reconcile(
                    rest.mesh.surfaces(),
                    &mut rest.surfaces,
                    &bindings,
                    &mut rest.alternate,
                    crate::models::Seams::Prepared(rest.redistributed.as_deref_mut().filter(|m| !m.is_empty())),
                );
            }
            if changed || !rest.alternate.is_empty() {
                // A tie across fourth place can change the set of bones, too.
                rest.boxes.fill(None);
                for (own, shape) in rest.surfaces.iter().zip(rest.mesh.surfaces()) {
                    for (i, &p) in shape.positions.iter().enumerate() {
                        include(&mut rest.boxes, own, i, p);
                    }
                }
            }
            if blend == Blend::Dual {
                for (s, (own, shape)) in rest.surfaces.iter().zip(rest.mesh.surfaces()).enumerate() {
                    for (i, &p) in shape.positions.iter().enumerate().filter(|(i, _)| own.share(*i) != 0) {
                        let pivot = rest.pivot(s, i);
                        let mut together: Vec<_> = own.parts(i).map(|(j, _)| j).collect();
                        together.sort_unstable_by_key(|&j| (j != pivot, j));
                        if together.last().is_some_and(|&j| j != pivot) {
                            let bounds = rest.shared.entry(together).or_insert([p; 2]);
                            *bounds = [bounds[0].min(p), bounds[1].max(p)];
                        }
                    }
                }
            }
        }
        self
    }

    /// One more figure. It stands as the mesh was made until it gets a pose.
    pub fn figure(&self) -> Figure {
        let still = Pose {
            joints: vec![rows(&Transform3D::IDENTITY); self.0.joints],
            turns: vec![Quat::IDENTITY; if self.0.blend == Blend::Dual { self.0.joints } else { 0 }],
            morphs: Vec::new(),
        };
        Figure(Mesh::figure(Bent { rest: self.0.clone(), now: RwLock::new(Now::new(&self.0, still)) }))
    }

    /// The shape without a pose.
    pub fn mesh(&self) -> &Mesh {
        &self.0.mesh
    }

    /// How each surface follows the joints, with weights that add up to one.
    pub fn surfaces(&self) -> &[Bends] {
        &self.0.surfaces
    }

    /// How many matrices a pose has.
    pub fn joints(&self) -> usize {
        self.0.joints
    }

    /// How many weights of morph targets a pose can have.
    pub fn targets(&self) -> usize {
        self.0.targets
    }
}

fn include(boxes: &mut [Option<[Vec3; 2]>], own: &Bends, i: usize, point: Vec3) {
    for (joint, _) in own.parts(i) {
        let known = boxes[usize::from(joint)].get_or_insert([point; 2]);
        *known = [known[0].min(point), known[1].max(point)];
    }
}

/// One of the figures that share a [`Skin`]. Clones have the same pose.
#[derive(Clone, Debug)]
pub struct Figure(Mesh);

impl Figure {
    /// For a node of a scene: `scene.add(figure.mesh())`. Several nodes can show it.
    pub fn mesh(&self) -> Mesh {
        self.0.clone()
    }

    /// The pose for the next picture: for each joint the matrix from the shape without a pose to where it is
    /// now, in the space of the node, and the weights of the morph targets. This needs no edit of the scene.
    /// It also clears any request for motion in the last picture.
    pub fn pose(&self, joints: &[Transform3D], morphs: &[f32]) -> Result<()> {
        let Some(bent) = self.0.bent() else { return Ok(()) };
        let next = Now::new(&bent.rest, Pose::new(&bent.rest, joints, morphs)?);
        *bent.now.write().unwrap_or_else(PoisonError::into_inner) = next;
        Ok(())
    }

    /// Ask for previous positions too, after [`Self::pose`]. For a new figure or a cut, pass `None` to
    /// use the current pose twice. A view that needs no motion can leave this call out.
    pub fn previous_pose(&self, before: Option<(&[Transform3D], &[f32])>) -> Result<()> {
        let Some(bent) = self.0.bent() else { return Ok(()) };
        let previous = match before {
            Some((joints, morphs)) => Previous::Pose(Box::new(Pose::new(&bent.rest, joints, morphs)?)),
            None => Previous::Current,
        };
        let mut now = bent.now.write().unwrap_or_else(PoisonError::into_inner);
        now.previous = Some(previous);
        now.revision = revision();
        Ok(())
    }

    /// Around the figure in its pose, in the space of the node.
    pub fn bounds(&self) -> Aabb {
        self.0.bounds()
    }
}

#[derive(Debug)]
pub(crate) struct Pose {
    pub joints: Vec<Row>,
    /// The rotation of each joint, only for dual blending.
    pub turns: Vec<Quat>,
    /// Targets that count, with their weights.
    pub morphs: Vec<(u32, f32)>,
}

impl Pose {
    fn new(rest: &Rest, joints: &[Transform3D], morphs: &[f32]) -> Result<Self> {
        if joints.len() != rest.joints || morphs.len() > rest.targets {
            let (own, targets) = (rest.joints, rest.targets);
            return Err(Fault::new(format!(
                "The pose has {} joints and {} morph weights, and the skin {own} and {targets}",
                joints.len(),
                morphs.len()
            ))
            .fix("Use the pose of the model from which the skin was made"));
        }
        let rows: Vec<Row> = joints.iter().map(rows).collect();
        if !rows.iter().flatten().flatten().chain(morphs).all(|v| v.is_finite()) {
            return Err(Fault::new("The pose has a number that is not finite")
                .fix("Check the transforms and morph weights of the figure"));
        }
        let active = |(i, weight): (usize, &f32)| (*weight != 0.).then_some((i as u32, *weight));
        let turns = if rest.blend == Blend::Dual {
            joints.iter().map(|m| m.basis.get_rotation_quaternion().normalized()).collect()
        } else {
            Vec::new()
        };
        Ok(Self { joints: rows, turns, morphs: morphs.iter().enumerate().filter_map(active).collect() })
    }

    fn point(&self, rest: &Rest, surface: usize, i: usize, p: Vec3) -> Vec3 {
        let own = &rest.surfaces[surface];
        let add = |sum, (joint, w): (u16, f32)| sum + place(&self.joints[usize::from(joint)], p) * f64::from(w);
        // Keep existing linear queries at their original precision. With dual blending even
        // one packed weight unit can change the direction of nearly cancelling turns.
        if self.turns.is_empty() && own.more.is_empty() {
            return own.parts(i).fold(Vec3::ZERO, add);
        }
        let parts = own.packed_parts(i);
        // Blend the matrix first, as on the card. Large opposing translations can
        // cancel, but applying them to each point first would lose its small offset.
        let mut matrix = [[0.; 4]; 3];
        for (joint, w) in parts.clone() {
            let source = &self.joints[usize::from(joint)];
            for (to, from) in matrix.iter_mut().flatten().zip(source.iter().flatten()) {
                *to += w * from;
            }
        }
        let linear = place(&matrix, p);
        if self.turns.is_empty() || own.share(i) == 0 {
            return linear;
        }
        let pivot = self.turns[usize::from(rest.pivot(surface, i))];
        let mut turn = Quat::ZERO;
        let mut twice = turn;
        let mut scaled = Vec3::ZERO;
        for (joint, w) in parts {
            let (j, weight) = (usize::from(joint), f64::from(w));
            let (q, row) = (self.turns[j], &self.joints[j]);
            let origin = Vec3::new(row[0][3], row[1][3], row[2][3]);
            let side = if q.dot(pivot) < 0. { -weight } else { weight };
            turn += q * side;
            twice += (Quat::new(origin.x, origin.y, origin.z, 0.) * q) * side;
            scaled += (q.inverse() * vector(row, p)) * weight;
        }
        let length = turn.length();
        let q = turn / length;
        let offset = (twice / length) * q.inverse();
        let dual = q * scaled + Vec3::new(offset.x, offset.y, offset.z);
        linear.lerp(dual, f64::from(own.share(i)) / 255.)
    }

    /// A dual blend can leave the linear hull. For two joints allow half their widest separation.
    /// Count the separation before turning too, since different scales can give the same final point.
    fn allowance(&self, group: &[u16], [low, high]: [Vec3; 2]) -> f64 {
        let mut widest = 0_f64;
        for x in [low.x, high.x] {
            for y in [low.y, high.y] {
                for z in [low.z, high.z] {
                    let p = Vec3::new(x, y, z);
                    let mut corners = [(Vec3::ZERO, Vec3::ZERO); 8];
                    for (i, &j) in group.iter().enumerate() {
                        let j = usize::from(j);
                        let row = &self.joints[j];
                        let direction = vector(row, p);
                        let bent = direction + Vec3::new(row[0][3], row[1][3], row[2][3]);
                        let scaled = self.turns[j].inverse() * direction;
                        for &(a, b) in &corners[..i] {
                            widest = widest.max((bent - a).length() + (scaled - b).length());
                        }
                        corners[i] = (bent, scaled);
                    }
                }
            }
        }
        // Three or more rotations can nearly cancel. For the signed sum r of unit turns, the
        // projection on the strongest turn bounds |r| below. By Cauchy-Schwarz the sum of
        // w_i w_j |q_i - q_j| / |r| over pairs is at most sqrt((1 - 1/n) (1/|r|² - 1) / 2).
        let mut factor = 0.5_f64;
        if group.len() > 2 {
            let pivot = self.turns[usize::from(group[0])];
            let least = group[1..].iter().map(|&j| pivot.dot(self.turns[usize::from(j)]).abs()).fold(1., f64::min);
            let others = 1. - 1. / group.len() as f64;
            let length = 1. - others * (1. - least);
            factor = factor.max((0.5 * others * (1. / (length * length) - 1.)).sqrt());
        }
        factor * widest
    }
}

/// Three rows of a matrix, as the shader reads them.
type Row = [[f32; 4]; 3];

fn rows(m: &Transform3D) -> Row {
    let (b, o) = (&m.basis.rows, m.origin);
    [[b[0].x, b[0].y, b[0].z, o.x], [b[1].x, b[1].y, b[1].z, o.y], [b[2].x, b[2].y, b[2].z, o.z]]
}

fn vector(row: &Row, p: Vec3) -> Vec3 {
    let one = |r: &[f32; 4]| r[0] * p.x + r[1] * p.y + r[2] * p.z;
    Vec3::new(one(&row[0]), one(&row[1]), one(&row[2]))
}

fn place(row: &Row, p: Vec3) -> Vec3 {
    vector(row, p) + Vec3::new(row[0][3], row[1][3], row[2][3])
}

/// The part of a mesh that makes it a figure.
#[derive(Debug)]
pub(crate) struct Bent {
    pub rest: Arc<Rest>,
    now: RwLock<Now>,
}

#[derive(Debug)]
enum Previous {
    Current,
    Pose(Box<Pose>),
}

#[derive(Debug)]
pub(crate) struct Now {
    pub pose: Pose,
    previous: Option<Previous>,
    pub bounds: Aabb,
    /// Another one for each pose of any figure.
    pub revision: u64,
}

fn revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Now {
    pub fn previous(&self) -> Option<&Pose> {
        match self.previous.as_ref()? {
            Previous::Current => Some(&self.pose),
            Previous::Pose(pose) => Some(pose),
        }
    }

    fn new(rest: &Rest, pose: Pose) -> Self {
        // Each vertex is a mean of the places that its joints give it, so it is inside a box around them.
        let more = pose.morphs.iter().fold([Vec3::ZERO; 2], |[low, high], (target, weight)| {
            let [a, b] = rest.reach[*target as usize].map(|way| way * f64::from(*weight));
            [low + a.min(b), high + a.max(b)]
        });
        let mut limits: Option<[Vec3; 2]> = None;
        for (row, bounds) in pose.joints.iter().zip(&rest.boxes) {
            let Some([low, high]) = bounds else { continue };
            let (low, high) = (*low + more[0], *high + more[1]);
            let (center, half) = ((low + high) * 0.5, (high - low) * 0.5);
            let side = |r: &[f32; 4]| r[0].abs() * half.x + r[1].abs() * half.y + r[2].abs() * half.z;
            let (center, half) = (place(row, center), Vec3::new(side(&row[0]), side(&row[1]), side(&row[2])));
            let [a, b] = limits.unwrap_or([center - half, center + half]);
            limits = Some([a.min(center - half), b.max(center + half)]);
        }
        let [low, high] = limits.unwrap_or_default();
        let mut bounds = Aabb::new(low, high - low);
        if !rest.shared.is_empty() {
            let allowance =
                rest.shared.iter().map(|(group, [lo, hi])| pose.allowance(group, [*lo + more[0], *hi + more[1]]));
            bounds = bounds.grow(allowance.fold(0., f64::max));
        }
        Self { pose, previous: None, bounds, revision: revision() }
    }
}

impl Bent {
    pub fn now(&self) -> RwLockReadGuard<'_, Now> {
        self.now.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn points(&self, surface: usize) -> Vec<Vec3> {
        let now = self.now();
        let own = &self.rest.surfaces[surface];
        let points = self.rest.mesh.surfaces()[surface].positions.iter().enumerate();
        points
            .map(|(i, point)| {
                let offsets =
                    now.pose.morphs.iter().filter_map(|(target, weight)| {
                        Some(own.morphs[*target as usize].get(i)?.0 * f64::from(*weight))
                    });
                let point = offsets.fold(*point, |a, b| a + b);
                now.pose.point(&self.rest, surface, i, point)
            })
            .collect()
    }
}

impl Mesh {
    /// The vertices of a surface where they are drawn now: bent for a [`Figure`], else those of the surface.
    /// This is for rays and tests. It works on the processor and is slow for many figures.
    pub fn points(&self, surface: usize) -> Cow<'_, [Vec3]> {
        match (self.bent(), self.surfaces().get(surface)) {
            (_, None) => Cow::Borrowed(&[]),
            (None, Some(own)) => Cow::Borrowed(&own.positions),
            (Some(bent), Some(_)) => Cow::Owned(bent.points(surface)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Surface;
    use agentengine_core::Basis;

    fn triangle() -> Result<Mesh> {
        Mesh::single(Surface { positions: vec![Vec3::RIGHT, Vec3::UP, Vec3::BACK], ..Surface::default() })
    }

    #[test]
    fn four_keep_their_bits_and_eight_round_each_weight_within_one_unit() {
        assert_eq!(sixteen_bits([0.25; 4]), [16386, 16383, 16383, 16383]);
        assert_eq!(sixteen_bits([0.125; 8]), [8192, 8192, 8192, 8192, 8192, 8192, 8192, 8191]);
        let weights = [0.42, 0.22, 0.11, 0.08, 0.07, 0.05, 0.03, 0.02];
        let code = sixteen_bits(weights);
        assert_eq!(code.iter().copied().map(u32::from).sum::<u32>(), 65535);
        for (packed, w) in code.into_iter().zip(weights) {
            assert!((f32::from(packed) - w * 65535.).abs() < 1.);
        }
    }

    #[test]
    fn all_eight_weights_have_one_sum_and_one_strongest_joint() -> Result<()> {
        let mut own = Bends {
            joints: vec![[0, 1, 2, 3]; 3],
            weights: vec![[1.; 4]; 3],
            more: vec![([4, 5, 6, 7], [1., 1., 1., 3.]); 3],
            ..Default::default()
        };
        let skin = Skin::new(triangle()?, vec![own.clone()], 8)?;
        assert_eq!(skin.surfaces()[0].strongest(0), 7);
        let figure = skin.figure();
        let mut pose = [Transform3D::IDENTITY; 8];
        pose[7].origin = Vec3::UP * 10.;
        figure.pose(&pose, &[])?;
        // The last weight rounds down after the first four take the remaining units.
        assert!(figure.mesh().points(0)[0].is_equal_approx(Vec3::new(1., 10. * 19660. / 65535., 0.)));
        assert!(figure.previous_pose(Some((&pose[..4], &[]))).is_err());
        assert!(figure.previous_pose(Some((&pose, &[1.]))).is_err());
        pose[0].origin.x = f32::NAN;
        assert!(figure.previous_pose(Some((&pose, &[]))).is_err());
        assert!(Skin::new(triangle()?, vec![own.clone()], 7).is_err());
        own.more[0].1[0] = -1.;
        assert!(Skin::new(triangle()?, vec![own.clone()], 8).is_err());
        own.more[0].1[0] = f32::NAN;
        assert!(Skin::new(triangle()?, vec![own.clone()], 8).is_err());
        own.more.clear();
        own.dual.push(23);
        assert!(Skin::new(triangle()?, vec![own], 8).is_err());
        Ok(())
    }

    #[test]
    fn linear_four_queries_keep_their_original_precision() -> Result<()> {
        let own = Bends {
            joints: vec![[0, 1, 2, 3]; 3],
            weights: vec![[0.25; 4]; 3],
            dual: vec![0; 3],
            ..Default::default()
        };
        let plain = Skin::new(triangle()?, vec![own], 4)?;
        let dual = plain.clone().blend(Blend::Dual);
        let mut pose = [Transform3D::IDENTITY; 4];
        pose[0].origin = Vec3::UP * 8.;
        let height = |skin: &Skin| -> Result<f32> {
            let figure = skin.figure();
            figure.pose(&pose, &[])?;
            Ok(figure.mesh().points(0)[0].y)
        };
        assert_eq!(height(&plain)?, 2.);
        assert_eq!(height(&dual)?, 8. * 16386. / 65535.);
        assert_eq!(height(&dual.blend(Blend::Linear))?, 2.);
        Ok(())
    }

    #[test]
    fn a_dual_blend_keeps_the_radius_of_a_turn() -> Result<()> {
        let own = Bends {
            joints: vec![[0, 1, 0, 0]; 3],
            weights: vec![[1., 1., 0., 0.]; 3],
            dual: vec![255, 0, 128],
            ..Default::default()
        };
        let figure = Skin::new(triangle()?, vec![own], 2)?.blend(Blend::Dual).figure();
        // Near opposite ends of the angle range the short way passes through half a turn.
        let turns = [-2.8, 2.8]
            .map(|angle| Transform3D { basis: Quat::from_axis_angle(Vec3::BACK, angle).into(), origin: Vec3::ZERO });
        figure.pose(&turns, &[])?;
        let mesh = figure.mesh();
        let points = mesh.points(0);
        assert!(points[0].is_equal_approx(Vec3::LEFT));
        assert!(points[1].length() < 0.95);
        assert!(points[2].is_equal_approx(Vec3::BACK));
        Ok(())
    }

    #[test]
    fn scale_and_translation_can_cancel_at_both_ends_of_a_dual_blend() -> Result<()> {
        let mesh = Mesh::single(Surface { positions: vec![Vec3::RIGHT; 3], ..Surface::default() })?;
        let own = Bends { joints: vec![[0, 1, 0, 0]; 3], weights: vec![[1., 1., 0., 0.]; 3], ..Default::default() };
        let figure = Skin::new(mesh, vec![own], 2)?.blend(Blend::Dual).figure();
        let twice = Transform3D { basis: Basis::from_scale(Vec3::new(-2., -1., 1.)), origin: Vec3::RIGHT * 3. };
        figure.pose(&[Transform3D::IDENTITY, twice], &[])?;
        let p = figure.mesh().points(0)[0];
        assert!(p.is_equal_approx(Vec3::RIGHT * 1.5), "{p:?}");
        assert!(figure.bounds().grow(1e-5).has_point(p));
        Ok(())
    }

    #[test]
    fn three_turns_that_nearly_cancel_stay_inside_the_bounds() -> Result<()> {
        let mesh = Mesh::single(Surface { positions: vec![Vec3::ZERO; 3], ..Surface::default() })?;
        let own = Bends { joints: vec![[0, 1, 2, 0]; 3], weights: vec![[1., 1., 1., 0.]; 3], ..Default::default() };
        let figure = Skin::new(mesh, vec![own], 3)?.blend(Blend::Dual).figure();
        let pose = [0., 1., -1.]
            .map(|s| Transform3D { basis: Quat::from_axis_angle(Vec3::RIGHT, s * 3.13).into(), origin: Vec3::UP * s });
        figure.pose(&pose, &[])?;
        let p = figure.mesh().points(0)[0];
        assert!(p.z.abs() > 1.9, "{p:?}");
        assert!(figure.bounds().has_point(p));
        Ok(())
    }

    #[test]
    fn ten_thousand_dual_poses_stay_inside_their_bounds() -> Result<()> {
        let own = Bends {
            joints: vec![[0, 1, 2, 3]; 3],
            weights: vec![[1., 1., 0., 0.], [1., 2., 3., 4.], [1.; 4]],
            more: vec![Default::default(), Default::default(), ([4, 5, 6, 7], [1., 1., 1., 2.])],
            morphs: vec![vec![(Vec3::new(-0.1, 0.2, 0.1), Vec3::ZERO); 3]],
            ..Default::default()
        };
        let figure = Skin::new(triangle()?, vec![own], 8)?.blend(Blend::Dual).figure();
        let mut seed = 7_u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / u32::MAX as f32 * 2. - 1.
        };
        for i in 0..10_000 {
            let joints: [_; 8] = std::array::from_fn(|_| {
                let angles = Vec3::new(next(), next(), next()) * std::f64::consts::PI;
                let scale = Vec3::ONE + Vec3::new(next(), next(), next()) * 0.7;
                Transform3D {
                    basis: Basis::from(Quat::from_euler(angles)).scaled_local(scale),
                    origin: Vec3::new(next(), next(), next()),
                }
            });
            figure.pose(&joints, &[next()])?;
            let bounds = figure.bounds().grow(1e-5);
            for &p in figure.mesh().points(0).iter() {
                assert!(bounds.has_point(p), "pose {i}: {p:?} left {bounds:?}");
            }
        }
        Ok(())
    }
}
