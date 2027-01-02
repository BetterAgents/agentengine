//! Geometry and objects of a dump on the GPU, and which of them each pass draws.
pub(super) mod assembly;
mod blocks;
pub(super) mod cells;
#[cfg(feature = "models")]
pub(super) mod coalesce;
pub mod compact;
pub(super) mod covers;
mod lamps;
#[cfg(feature = "models")]
mod pages;
pub(super) mod residency;
pub(super) mod rooms;
#[cfg(feature = "models")]
pub(super) mod segments;
mod stream;
pub(super) mod sun;
use super::{
    batch::{Batch, NEVER, Use},
    materials::{Attributes, Materials},
    packing, weld,
};
use crate::{Pass, Shadow, pose::*};
use agentengine_core::{Fault, Result, Vec3, jobs};
use agentengine_gpu::{Gpu, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::cmp::Reverse;
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};
pub(super) use stream::Stream;
pub use stream::Warmup;

/// The structs of `shaders/include/frame.wgsl` in `agentengine-gpu`.
#[derive(Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct Frame {
    pub view: [[f32; 4]; 4],
    pub inv_view: [[f32; 4]; 4],
    pub projection: [[f32; 4]; 4],
    pub inv_projection: [[f32; 4]; 4],
    pub clip: [[f32; 4]; 4],
    pub shadow_near: [[f32; 4]; 4],
    pub shadow_far: [[f32; 4]; 4],
    pub camera: [f32; 3],
    pub time: f32,
    pub viewport: [f32; 2],
    pub pixel: [f32; 2],
    pub ambient: [f32; 3],
    pub reflection: f32,
    pub fog_color: [f32; 3],
    pub fog_density: f32,
    pub fog_begin: f32,
    pub fog_end: f32,
    pub fog_curve: f32,
    pub sun_scatter: f32,
    pub sun: [f32; 3],
    pub sun_specular: f32,
    pub sun_color: [f32; 3],
    pub shadow_opacity: f32,
    pub fill: [f32; 3],
    pub fill_specular: f32,
    pub fill_color: [f32; 3],
    pub fog: f32,
    pub shadow_split: [f32; 2],
    pub shadow_fade: [f32; 2],
    pub shadow_normal_bias: [f32; 2],
    pub shadow_pixel: f32,
    pub shadow_bias: f32,
    pub spot_clip: [[f32; 4]; 4],
    pub origin: [f32; 3],
    /// Only for `passes.rs`.
    pub shown: u32,
    /// Columns, rows and slices of the grid of lamps, all 0 without one.
    pub lamp_grid: [u32; 4],
    /// `Grid::depth`, then one over the width of the atlas.
    pub lamp_depth: [f32; 4],
    pub fog_east: [f32; 4],
    pub fog_south: [f32; 4],
    pub ambient_along: [[f32; 4]; 3],
    pub exposure: f32,
    pub tone: u32,
    /// Bit 0: smoke is in the map of the sun. Bit 1: in that of the single spotlight.
    pub smoke: u32,
    pub shadow_tests: u32,
    pub bloom: [f32; 3],
    pub fast_cutouts: u32,
    pub air: super::air::Numbers,
    pub now_clip: [[f32; 4]; 4],
    pub before_clip: [[f32; 4]; 4],
    pub cover_offset: [f32; 4],
    pub cover: [f32; 4],
    pub cover_height: f32,
    pub time_before: f32,
    pub sharper: f32,
    pub mist_sun: f32,
}

#[derive(Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct Light {
    pub position: [f32; 3],
    pub inv_radius: f32,
    pub color: [f32; 3],
    pub attenuation: f32,
    pub direction: [f32; 3],
    pub specular: f32,
    pub cone: f32,
    pub cone_attenuation: f32,
    /// 1 for the spotlight with a map of its own.
    pub casts_shadow: f32,
    pub layers: u32,
}

#[derive(Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
pub struct Draw {
    model: [[f32; 4]; 3],
    lights: u32,
    first_instance: u32,
    mode: u32,
    layers: u32,
}

#[derive(Clone, Copy, Pod, Zeroable, Default)]
#[repr(C)]
struct Instance {
    model: [[f32; 4]; 3],
    color: [u32; 2],
    custom: [u32; 2],
    draw: u32,
    pad: [u32; 3],
}

/// Keep stationary copies composed in f64. Moving nodes keep their local rows
/// across rebuilds so that a new draw list does not restart their first move.
pub struct Rows {
    pose: Pose,
    data: Vec<Instance>,
}
impl Rows {
    fn new(pose: Pose, items: &[crate::Instance]) -> Self {
        Self { pose, data: copies(pose, items).collect() }
    }
}

/// 1.0 in every half float.
const WHITE: [u32; 2] = [0x3c00_3c00; 2];

/// Where a list of triangles lies in the index buffer.
#[derive(Clone, Default)]
struct Triangles {
    look: Range<u32>,
    /// The same triangles for shadows. These need positions only, so vertices
    /// that differ in nothing else count as one.
    shape: Range<u32>,
}
#[derive(Clone)]
struct Lod {
    edge_length: f64,
    triangles: Triangles,
}
#[derive(Default)]
pub(super) struct Pages {
    surfaces: HashMap<(usize, usize, bool), Weak<Part>>,
    pending: HashMap<usize, stream::Pending>,
    /// How many draw lists have asked for meshes.
    lists: u64,
    pub compute: Option<agentengine_gpu::Pipelines>,
    pub place_copies: Option<ComputePipeline>,
    #[cfg(feature = "models")]
    pub select_pieces: Option<ComputePipeline>,
    #[cfg(feature = "models")]
    pub combine: Option<coalesce::Programs>,
    pub skins: super::skin::Skins,
}
impl Pages {
    /// Let go of the meshes that workers still prepare. Whoever needs one asks for it again.
    pub fn forget(&mut self) {
        self.pending.clear();
    }
    #[cfg(test)]
    pub fn preparing(&self) -> usize {
        self.pending.len()
    }
    pub fn bytes(&self) -> u64 {
        let parts = self.surfaces.values().filter_map(Weak::upgrade).filter(|p| p.figure.is_none());
        parts
            .map(|p| {
                let bytes = p.geometry.size();
                #[cfg(feature = "models")]
                let bytes = bytes + p.output.as_ref().map_or(0, coalesce::Output::bytes);
                bytes
            })
            .sum::<u64>()
            + self.skins.bytes()
    }
}
pub(super) struct Part {
    pub geometry: Buffer,
    pub attributes: u64,
    pub indices: u64,
    pub base_vertex: i32,
    triangles: Triangles,
    lods: Vec<Lod>,
    #[cfg(feature = "models")]
    sections: Vec<pages::Section>,
    #[cfg(feature = "models")]
    output: Option<coalesce::Output>,
    /// Its place among the figures that share the buffer.
    pub figure: Option<super::skin::Place>,
}
impl Part {
    /// The same triangles for vertices in another buffer.
    pub fn at(&self, geometry: Buffer, [attributes, indices]: [u64; 2], figure: super::skin::Place) -> Self {
        let (triangles, lods) = (self.triangles.clone(), self.lods.clone());
        let base_vertex = figure.first_vertex() as i32;
        Self {
            geometry,
            attributes,
            indices,
            base_vertex,
            triangles,
            lods,
            #[cfg(feature = "models")]
            sections: Vec::new(),
            #[cfg(feature = "models")]
            output: None,
            figure: Some(figure),
        }
    }
}

/// The shaders, texture sets, materials and meshes by their first use in the scene. Their numbers follow the cells, whose
/// names say nothing about where things are, so what is solid is drawn in this order instead.
struct Ranks {
    /// For each of `Materials::kinds`.
    kinds: Vec<u32>,
    /// For each of `Materials::groups`. A set can have several.
    sets: Vec<u32>,
    materials: Vec<u32>,
    surfaces: Vec<u32>,
}

impl Ranks {
    fn new(scene: &Batch, materials: &Materials) -> Self {
        let Some(lists) = &scene.lists else {
            // Without cells the numbers follow the scene already.
            let all = |count: usize| (0..count as u32).collect();
            let surfaces = scene.meshes.iter().scan(0, |next, mesh| {
                let first = *next;
                *next += mesh.surfaces().len() as u32;
                Some(first)
            });
            return Self {
                kinds: all(materials.kinds.len()),
                sets: all(materials.groups.len()),
                materials: materials.bound.iter().map(|b| b.as_ref().and_then(|b| b.row).unwrap_or(0)).collect(),
                surfaces: surfaces.collect(),
            };
        };
        // The sky and what replaces a view come after all nodes.
        let used = |uses: &[Use], count| (0..count).map(|i| uses.get(i).copied().unwrap_or(NEVER)).collect::<Vec<_>>();
        let looks = used(&lists.materials, scene.materials.len());
        let meshes = used(&lists.meshes, scene.meshes.len());
        let mut sets = HashMap::new();
        let mut uses = Vec::new();
        let mut set = vec![None; materials.groups.len()];
        // The variants of a shader stay together, as in `Materials::kinds`.
        let mut kinds: Vec<_> = (0..materials.kinds.len()).map(|kind| (NEVER, kind)).collect();
        for (first, bound) in looks.iter().zip(&materials.bound) {
            let Some(bound) = bound else { continue };
            kinds[bound.base].0 = kinds[bound.base].0.min(*first);
            let i = *set[bound.group].get_or_insert_with(|| {
                let next = sets.len();
                *sets.entry(super::materials::rows::set(materials, bound)).or_insert(next)
            });
            if i == uses.len() {
                uses.push(NEVER);
            }
            uses[i] = uses[i].min(*first);
        }
        // The next number is so much higher.
        fn number<T: Ord>(first: &[T], step: impl Fn(usize) -> u32) -> Vec<u32> {
            let mut sorted: Vec<_> = (0..first.len()).collect();
            sorted.sort_unstable_by_key(|&i| (&first[i], i));
            let mut ranks = vec![0; first.len()];
            let mut next = 0;
            for i in sorted {
                ranks[i] = next;
                next += step(i);
            }
            ranks
        }
        for bound in materials.bound.iter().flatten() {
            kinds[bound.kind] = (kinds[bound.base].0, bound.kind);
        }
        let sets = number(&uses, |_| 1);
        Self {
            kinds: number(&kinds, |_| 1),
            sets: set.into_iter().map(|i| i.map_or(0, |i| sets[i])).collect(),
            materials: number(&looks, |_| 1),
            surfaces: number(&meshes, |i| scene.meshes[i].surfaces().len() as u32),
        }
    }

    /// `part` is the surface of the mesh that is drawn with this material.
    fn of(&self, source: &super::batch::Object, surface: usize, part: usize, materials: &Materials) -> [u32; 4] {
        let material = source.materials[surface];
        let bound = material.and_then(|m| materials.bound[m].as_ref());
        let [kind, set] = bound.map_or([0; 2], |b| [self.kinds[b.kind], self.sets[b.group]]);
        [kind, set, material.map_or(0, |m| self.materials[m]), self.surfaces[source.mesh] + part as u32]
    }
}

/// One surface of one object.
#[derive(Clone)]
pub struct Item {
    node: usize,
    part: usize,
    /// Address of the transform record. It need not be the item index.
    draw: u32,
    first_instance: u32,
    /// A non-identity parent was baked into the initial upload. Undo it on first motion.
    pub(super) baked: bool,
    bank: usize,
    commands: Range<u32>,
    instances: u32,
    /// End of the reserved rows, including every shadow view of an assembly.
    rows_end: u32,
    /// Index into `Materials::kinds` and `Materials::groups`, then `Bound::row`. None for
    /// surfaces that only cast shadows.
    pub look: Option<(usize, usize, Option<u32>)>,
    /// Places of the shader, the texture set, the material and the surface in the order of drawing, see [`Ranks`].
    ranks: [u32; 4],
    polish: bool,
    priority: i32,
    /// The place among blended objects at the same distance. In one mesh Godot draws the
    /// last surface first, and the next pass of a material before the material itself.
    order: ((usize, usize), Reverse<usize>, Reverse<usize>),
}
#[derive(Clone)]
struct Node {
    id: crate::NodeId,
    coverage: u16,
    in_range: bool,
    margins: [f64; 2],
    followup: bool,
    pose: Pose,
    plain_normals: bool,
    moved: bool,
    /// Picture in which this node or its copies last changed place.
    changed: u64,
    /// Can move even while the node stands still.
    animated: bool,
    /// Of a [`MultiMesh`](crate::MultiMesh).
    copies: bool,
    bounds_override: Option<agentengine_core::Aabb>,
    bounds: Bounds,
    /// Its own, times `lod_bias`.
    scale: f64,
    lod_bias: f64,
    layers: u32,
    lamp_mask: u32,
    cast_shadow: Shadow,
    sorting_offset: f64,
    range: [f64; 2],
    /// Its entries in `World::items`.
    items: Range<usize>,
    /// Has a surface that casts a shadow, and whether a shader moves that with the time.
    solid: bool,
    waves: bool,
    /// Whether the shadow maps of the lamps show it, and `lamps::key`.
    cast: bool,
    key: u64,
}

/// One draw call.
#[derive(Clone)]
pub struct Call {
    pub page: usize,
    pub kind: usize,
    pub group: usize,
    pub row: Option<u32>,
    /// What sorts it: the ranks of its item, and its place in the scene.
    pub ranks: [u32; 4],
    pub place: (usize, usize),
    /// Only the sun and the fill light reach it.
    pub plain: bool,
    pub polish: bool,
    pub indices: Range<u32>,
    pub base_vertex: i32,
    pub instances: Range<u32>,
    /// For the shadow pass: the material moves the vertices.
    pub own: bool,
    pub shadow_cull: usize,
    /// Indirect command bank, or the cell of a direct run.
    pub bank: usize,
    pub commands: Range<u32>,
    /// Priority and distance of something transparent.
    pub sort: (i32, f64),
}

/// All draw calls of one frame.
#[derive(Default)]
pub struct Plan {
    pub depth: Option<covers::Depth>,
    pub shadow: [Vec<Call>; 3],
    pub opaque: Vec<Call>,
    pub transparent: Vec<Call>,
    /// Triangles of transparent surfaces within reach of the sun's shadow maps. They cast no
    /// shadow in either engine, but Godot adds them to its count before it leaves them out.
    pub clear: u64,
}
/// Triangles, with every instance counted.
pub fn triangles(calls: &[Call]) -> u64 {
    calls.iter().filter(|c| c.commands.is_empty()).map(|c| c.indices.len() as u64 / 3 * c.instances.len() as u64).sum()
}

struct Lamp {
    pose: Pose,
    bounds: Bounds,
    mask: u32,
    spot: bool,
    range: f64,
    /// Sine and cosine of half the angle.
    cone: Option<(f64, f64)>,
    data: Light,
}

pub struct World {
    pub compact: Vec<compact::Compact>,
    #[cfg(feature = "models")]
    pub pieces: Option<segments::Selection>,
    #[cfg(feature = "models")]
    pub combined: Vec<(u32, coalesce::Joined)>,
    motion: Option<compact::Motion>,
    blocks: Option<blocks::Blocks>,

    /// Empties a shadow map of a lamp.
    pub clear: RenderPipeline,
    pub instances: Buffer,
    row_index: OnceLock<HashMap<crate::NodeId, Range<u32>>>,
    row_revision: u64,
    picture: u64,
    moving: OnceLock<Vec<crate::NodeId>>,
    pub table: Buffer,
    pub items: Vec<Item>,
    nodes: Vec<Node>,
    parts: Vec<Arc<Part>>,
    lamps: Vec<Lamp>,
    /// The lamps of this picture, in the order of the scene.
    lit: Vec<usize>,
    draws: Vec<Draw>,
    masks: [u32; 2],
    /// Nodes that show a figure, each with the pose that its bounds and the shadow maps know.
    figures: Vec<(usize, u64)>,
    /// How much of the light of each of `lit` this picture has. Empty if it has all.
    strength: Vec<f32>,
    /// The lamps are sorted into cells, so they are no longer chosen per object.
    grid: bool,
    /// Whether lamps have maps in the atlas, so that somebody asks for `disturbed`.
    tracks: bool,
    /// Where something that casts a shadow has changed since the maps were drawn.
    disturbed: Vec<Bounds>,
    time: Option<f32>,
    /// `Scene::again`.
    pub again: Vec<(crate::NodeId, i32)>,
}

static REVISION: AtomicU64 = AtomicU64::new(1);

impl super::rows::Rows for World {
    fn rows(&self) -> &Buffer {
        &self.instances
    }
    fn row_of(&self, node: crate::NodeId) -> Option<Range<u32>> {
        let index = self.row_index.get_or_init(|| {
            let mut index = HashMap::with_capacity(self.nodes.len());
            // A node's surfaces and passes are consecutive, including the groups of an assembly.
            // For each assembly surface the camera and shadow views each have their own run.
            for item in &self.items {
                let id = self.nodes[item.node].id;
                let at = item.first_instance;
                if at < item.rows_end {
                    index.entry(id).or_insert(at..item.rows_end).end = item.rows_end;
                }
            }
            index
        });
        index.get(&node).cloned()
    }
    fn moved(&self) -> &[crate::NodeId] {
        self.moving.get_or_init(|| {
            let mut ids = Vec::new();
            for node in &self.nodes {
                if (node.animated || node.changed == self.picture) && ids.last() != Some(&node.id) {
                    ids.push(node.id);
                }
            }
            ids
        })
    }
    fn revision(&self) -> u64 {
        self.row_revision
    }
}

/// As many lamps as one picture can have.
pub const LAMPS: usize = 32;
#[cfg(feature = "models")]
const PIECES: usize = usize::MAX;

/// The camera of one frame.
pub struct View {
    pub pose: Pose,
    pub near: f64,
    pub far: f64,
    /// Half extents of the image at distance 1.
    pub width: f64,
    pub height: f64,
    /// Its middle there. Not zero for a part of a larger picture.
    pub shift: [f64; 2],
    pub parallel: bool,
    pub shadow_anchor: V3,
    /// The surface replaces the camera's near plane for a reflection.
    pub mirror: Option<f64>,
}
impl View {
    pub fn new(camera: &crate::View, size: [u32; 2]) -> Self {
        let aspect = f64::from(size[0]) / f64::from(size[1]);
        let (width, height, parallel, shift) = camera.projection.shape(aspect);
        Self {
            pose: camera.camera,
            near: camera.near,
            far: camera.far,
            width,
            height,
            shift,
            parallel,
            shadow_anchor: camera.shadow_anchor,
            mirror: camera.environment.mirror.map(|m| camera.camera.origin[1] + m.lift),
        }
    }
    pub fn frustum(&self, near: f64, far: f64) -> Frustum {
        Frustum::new(&self.pose, self.width, self.height, self.shift, near, far, self.parallel)
    }
}

pub(super) struct Loaded {
    pub positions: Vec<[f32; 3]>,
    pub rest: Vec<Attributes>,
    /// Which vertices of the surface these are.
    pub kept: Vec<u32>,
    /// The full surface, then its simpler versions.
    indices: Vec<(f64, Vec<u32>)>,
    /// The same with one vertex per position.
    shapes: Vec<Vec<u32>>,
}
/// `sorted` surfaces blend, so their triangles stay in order.
fn load(surface: &crate::Surface, sorted: bool) -> Result<Loaded> {
    load_apart(surface, sorted, &[])
}
/// Vertices with different numbers in `apart` are never taken as one.
pub(super) fn load_apart(surface: &crate::Surface, sorted: bool, apart: &[u32]) -> Result<Loaded> {
    if surface.primitive != crate::Primitive::Triangles {
        return Err(Fault::new("Expected triangles"));
    }
    let n = surface.positions.len();
    let mut positions: Vec<_> = surface.positions.iter().map(|v| v.to_array()).collect();
    let normals = &surface.normals;
    let tangents = &surface.tangents;
    let colors = &surface.colors;
    let uv = &surface.uv;
    let uv2 = &surface.uv2;
    let mut rest: Vec<_> = (0..n)
        .map(|i| {
            let [x, y, z, side] = tangents.get(i).map_or([1.0, 0.0, 0.0, 1.0], |v| v.to_array());
            Attributes {
                normal: packing::normal(normals.get(i).copied().unwrap_or(Vec3::BACK)),
                tangent: packing::tangent(Vec3::new(x, y, z), side),
                color: colors.get(i).map_or([255; 4], |&c| packing::color(c)),
                uv: uv.get(i).map(|v| v.to_array()).unwrap_or_default(),
                uv2: uv2.get(i).map(|v| v.to_array()).unwrap_or_default(),
            }
        })
        .collect();
    let base = if surface.indices.is_empty() { (0..n as u32).collect() } else { surface.indices.clone() };
    let mut indices = vec![(0., base)];
    indices.extend(surface.lods.iter().map(|l| (1. / f64::from(l.pixels), l.indices.clone())));
    for (_, list) in &mut indices {
        // OpenGL takes flat values from a triangle's last vertex, WebGPU from its first.
        list.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.rotate_right(1));
    }
    let place = |i: usize| positions[i].map(f32::to_bits);
    let same = weld::same(n, |i| (place(i), bytemuck::cast::<_, [u32; 7]>(rest[i]), apart.get(i)));
    for (_, list) in &mut indices {
        list.iter_mut().for_each(|i| *i = same[*i as usize]);
        if !sorted {
            *list = weld::order(list, n);
        }
    }
    let kept = weld::renumber(n, indices.iter_mut().map(|(_, list)| list));
    positions = kept.iter().map(|i| positions[*i as usize]).collect();
    rest = kept.iter().map(|i| rest[*i as usize]).collect();
    let same = weld::same(kept.len(), |i| (positions[i].map(f32::to_bits), apart.get(kept[i] as usize)));
    let shape = |list: &Vec<u32>| {
        let list: Vec<_> = list.iter().map(|i| same[*i as usize]).collect();
        weld::order(&list, kept.len())
    };
    let shapes = indices.iter().map(|(_, list)| shape(list)).collect();
    Ok(Loaded { positions, rest, kept, indices, shapes })
}

pub fn linear(c: [f32; 4], energy: f32) -> [f32; 3] {
    std::array::from_fn(|i| {
        let v = c[i];
        let l = if v < 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        l * energy
    })
}

fn lamp(&super::batch::Lamp { pose, layers: mask, light: l, .. }: &super::batch::Lamp) -> Lamp {
    let pose = pose.orthonormal();
    let spot = l.spot.is_some();
    let (range, attenuation) = (l.range, l.attenuation);
    let angle = f64::from(l.spot.map_or(0., |s| s.angle)).to_radians();
    let side = if spot { agentengine_core::real::tan(angle) * range } else { range };
    let reach = if spot {
        [-side, -side, -range, 2.0 * side, 2.0 * side, range]
    } else {
        [-side, -side, -side, 2.0 * side, 2.0 * side, 2.0 * side]
    };
    Lamp {
        bounds: Bounds::new(&pose, &reach, 0.0),
        pose,
        mask,
        spot,
        range,
        cone: spot.then(|| (agentengine_core::real::sin(angle), agentengine_core::real::cos(angle))),
        data: Light {
            inv_radius: 1.0 / range as f32,
            color: linear(l.color.to_array(), l.energy * std::f32::consts::PI),
            attenuation,
            specular: l.specular * 2.0,
            cone: if spot { agentengine_core::real::cos(angle) as f32 } else { -2.0 },
            cone_attenuation: l.spot.map_or(0., |s| 1. / s.attenuation),
            casts_shadow: if l.spot.is_some_and(|s| s.shadow) { 1. } else { 0. },
            layers: mask,
            ..Default::default()
        },
    }
}

/// The same in scene axes, for rays.
pub(super) fn lamp_at(source: &super::batch::Lamp) -> Light {
    let Lamp { pose, data, .. } = lamp(source);
    Light { position: pose.origin.map(|v| v as f32), direction: pose.axes[2].map(|v| -v as f32), ..data }
}

impl Loaded {
    /// Keep the index ranges identical for a mapped buffer and a sequence of smaller copies.
    fn ranges(&mut self) -> (Triangles, Vec<Lod>, Vec<u32>) {
        let count: usize = self.indices.iter().map(|(_, list)| list.len()).sum();
        let mut indices = Vec::<u32>::with_capacity(count * 2);
        let mut add = |list: Vec<u32>| {
            let start = indices.len() as u32;
            indices.extend(list);
            start..indices.len() as u32
        };
        let lists = self.indices.drain(..).zip(self.shapes.drain(..));
        let mut ranges = lists.map(|((edge_length, look), shape)| Lod {
            edge_length,
            triangles: Triangles { look: add(look), shape: add(shape) },
        });
        let full = ranges.next().map_or_else(Default::default, |l| l.triangles);
        (full, ranges.collect(), indices)
    }
}

fn upload_part(device: &Device, part: Loaded) -> Result<Arc<Part>> {
    upload_for(device, part, BufferUsages::VERTEX | BufferUsages::INDEX).map(Arc::new)
}
pub(super) fn upload_for(device: &Device, mut part: Loaded, usage: BufferUsages) -> Result<Part> {
    let (full, lods, indices) = part.ranges();
    // All three slices have the same lifetime and four-byte alignment.
    // Write directly to the final mapping, including on a mesh worker.
    let positions = bytemuck::cast_slice(&part.positions);
    let attributes = bytemuck::cast_slice(&part.rest);
    let indices = bytemuck::cast_slice(&indices);
    let a = positions.len();
    let b = a + attributes.len();
    let size = (b + indices.len()) as u64;
    if size > device.limits().max_buffer_size {
        return Err(Fault::new("Mesh exceeds device buffer limit"));
    }
    let geometry =
        device.create_buffer(&BufferDescriptor { label: Some("mesh"), size, usage, mapped_at_creation: true });
    {
        let mut data = geometry.get_mapped_range_mut(..).map_err(|e| Fault::new(e.to_string()))?;
        data.slice(..a).copy_from_slice(positions);
        data.slice(a..b).copy_from_slice(attributes);
        data.slice(b..).copy_from_slice(indices);
    }
    geometry.unmap();
    let (attributes, indices) = (a as u64, b as u64);
    Ok(Part {
        base_vertex: 0,
        triangles: full,
        lods,
        #[cfg(feature = "models")]
        sections: Vec::new(),
        #[cfg(feature = "models")]
        output: None,
        geometry,
        attributes,
        indices,
        figure: None,
    })
}

fn masks(e: &crate::Environment) -> [u32; 2] {
    [e.sun, e.fill].map(|l| l.map_or(u32::MAX, |d| d.layers))
}
impl World {
    /// A picture has one command buffer per assembly and one more for
    /// all stationary pieces. Keep the ordinary direct path out of both.
    pub fn banks(&self) -> impl Iterator<Item = (&Buffer, u32, &[Range<u32>])> {
        let banks = self.compact.iter().map(|c| (&c.indirect, c.commands, c.issued.as_slice()));
        #[cfg(feature = "models")]
        let banks = banks.chain(self.pieces.iter().map(|p| (&p.indirect, p.commands, p.issued.as_slice())));
        banks
    }

    pub fn bank(&self, index: usize) -> (&Buffer, u32) {
        #[cfg(feature = "models")]
        if index == PIECES {
            let p = self.pieces.as_ref().expect("stationary commands");
            return (&p.indirect, p.commands);
        }
        let c = &self.compact[index];
        (&c.indirect, c.commands)
    }

    pub fn issued(&mut self, call: &Call) {
        #[cfg(feature = "models")]
        if call.bank == PIECES {
            self.pieces.as_mut().expect("stationary commands").issued.push(call.commands.clone());
            return;
        }
        self.compact[call.bank].issued.push(call.commands.clone());
    }

    #[cfg(feature = "models")]
    pub fn draw_combined(&self, pass: &mut RenderPass, call: &Call) -> bool {
        if call.bank != PIECES || self.combined.is_empty() {
            return false;
        }
        let stride = self.pieces.as_ref().expect("piece commands").commands;
        let first = call.commands.start % stride;
        let Ok(i) = self.combined.binary_search_by_key(&first, |(k, _)| *k) else { return false };
        let joined = &self.combined[i].1;
        pass.set_index_buffer(joined.indices.slice(..), IndexFormat::Uint32);
        pass.draw_indexed_indirect(&joined.indirect, u64::from(call.commands.start / stride) * 20);
        let part = &self.parts[call.page];
        pass.set_index_buffer(part.geometry.slice(part.indices..), IndexFormat::Uint32);
        true
    }

    pub fn new(
        gpu: &Gpu,
        scene: &Batch,
        materials: &Materials,
        pages: &mut Pages,
        previous: Option<&World>,
        layouts: &super::Layouts,
    ) -> Result<Self> {
        let ranks = Ranks::new(scene, materials);
        let mut first_part = Vec::new();
        let mut jobs = Vec::new();
        for mesh in &scene.meshes {
            first_part.push(jobs.len());
            jobs.extend(mesh.surfaces().iter().enumerate().map(|(i, s)| (s, (mesh.key(), i, false), mesh)));
        }
        let surface = |source: &super::batch::Object, s: usize| {
            let last = scene.meshes[source.mesh].surfaces().len().saturating_sub(1);
            first_part[source.mesh] + s.min(last)
        };
        for source in &scene.instances {
            for (s, material) in source.materials.iter().enumerate() {
                let bound = material.and_then(|m| materials.bound[m].as_ref());
                if bound.is_some_and(|b| materials.kinds[b.kind].state.pass == Pass::Transparent) {
                    jobs[surface(source, s)].1.2 = true;
                }
            }
        }
        // Immutable surfaces are shared across changes of topology and
        // cameras. A weak cache never pins tiles after their last view.
        pages.surfaces.retain(|_, p| p.strong_count() != 0);
        let resident = |key: &(usize, usize, bool)| {
            let find = |key| pages.surfaces.get(&key).and_then(Weak::upgrade);
            find(*key).or_else(|| find((key.0, key.1, true)))
        };
        let mut parts: Vec<Option<Arc<Part>>> = jobs.iter().map(|(_, key, _)| resident(key)).collect();
        // Only new surfaces are worth the way to the workers and back.
        let fresh: Vec<_> = (0..jobs.len()).filter(|&i| parts[i].is_none()).collect();
        pages.skins.prepare(gpu, &scene.meshes)?;
        let made = jobs::map(&fresh, |&i| {
            let (surface, key, mesh) = &jobs[i];
            if mesh.bent().is_some() {
                return pages.skins.add(gpu, mesh, key.1, key.2).map(Arc::new);
            }
            #[cfg(feature = "models")]
            if let Some(source) = mesh.pages() {
                return pages::immediate(&gpu.device, source);
            }
            upload_part(&gpu.device, load(surface, key.2)?)
        });
        for (i, part) in fresh.into_iter().zip(made) {
            let part = part?;
            pages.surfaces.insert(jobs[i].1, Arc::downgrade(&part));
            parts[i] = Some(part);
        }
        let parts: Vec<_> = parts.into_iter().flatten().collect();

        let calls = scene.instances.iter().map(|source| source.materials.len()).sum();
        let mut nodes = Vec::with_capacity(scene.instances.len());
        let mut items = Vec::with_capacity(calls);
        let visible: crate::NodeSet = previous
            .into_iter()
            .flat_map(|w| &w.nodes)
            .filter(|n| n.in_range && n.margins != [0.; 2])
            .map(|n| n.id)
            .collect();
        let moving: crate::NodeSet =
            previous.into_iter().flat_map(|w| &w.nodes).filter(|n| n.copies && n.moved).map(|n| n.id).collect();
        let mut depth = compact::Depth::default();
        let mut builders: Vec<(crate::NodeId, compact::Builder)> = vec![];
        #[cfg(feature = "models")]
        let mut pieces = segments::Builder::new(&mut depth);
        let tracks = scene.atlas();
        let views = 3 + usize::from(scene.spot().is_some() || tracks);
        let limits = gpu.device.limits();
        let max = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let old = previous.filter(|w| w.blocks.is_some());
        let mut blocks = scene.lists.as_ref().map(|lists| blocks::Blocks::new(lists, old, views, max)).transpose()?;
        // Direct draws occupy a prefix. The compacted assembly instances
        // follow them, with no corresponding CPU or GPU source rows here.
        let mut output = blocks.as_ref().map_or_else(
            || {
                scene
                    .instances
                    .iter()
                    .filter(|s| !s.assembly)
                    .map(|s| {
                        s.multimesh.as_ref().map_or(1, |m| m.len())
                            * s.materials.iter().filter(|m| s.pass == 0 || m.is_some()).count()
                    })
                    .sum::<usize>()
            },
            |b| b.output,
        );
        let mut cursor = blocks::Cursor::default();
        let mut resident = cells::copies::Runs::default();
        let mut local = Vec::with_capacity(if blocks.is_some() { 0 } else { output });
        let mut draws = Vec::with_capacity(calls);
        if let Some(b) = &blocks {
            resident.extent = Some(b.direct);
            resident.previous = old.and_then(|w| w.motion.as_ref()).map(|m| &m.source);
        }
        let mut mesh = 0;
        for source in &scene.instances {
            // The passes of one mesh follow each other.
            mesh += usize::from(source.pass == 0);
            let link = scene.lists.as_ref().map(|l| l.links[nodes.len()]);
            if let (Some(lists), Some(blocks)) = (&scene.lists, &blocks) {
                cursor.enter(nodes.len(), lists, blocks);
            }
            let prior = old.zip(link.and_then(|l| l.old)).map(|(w, i)| (w, &w.nodes[i]));
            let pose = source.pose;
            // All surfaces of an assembly are contiguous in the scene walk.
            let bank = if source.assembly {
                if builders.last().is_none_or(|(id, _)| *id != source.id) {
                    builders.push((source.id, compact::Builder::new(&mut depth)));
                }
                let mesh = &scene.meshes[source.mesh];
                let start = first_part[source.mesh];
                scene.assemblies.retain_geometry(source.id, mesh, &parts[start..start + mesh.surfaces().len()]);
                builders.len() - 1
            } else {
                cursor.bank()
            };
            let single =
                [Instance { model: Pose::default().rows(), color: WHITE, custom: [0; 2], ..Default::default() }];
            let streamed = scene.cells.as_ref().and_then(|f| f.rows.get(&source.id));
            let moved = !source.assembly
                && (streamed.is_some()
                    || source.live_copies
                    || source.multimesh.is_none()
                    || moving.contains(&source.id));
            let coverage = scene.cells.as_ref().and_then(|f| f.coverage.get(&source.id)).copied().unwrap_or_default();
            let first_item = items.len();
            // Reuse the cell's surface lists as well as the rows on the
            // card. Only the view-local mesh and material table indices and
            // scene order may have changed. Pages and assemblies also need
            // fresh commands, and figures may have a new first vertex.
            if let Some((world, node)) = prior
                && !source.assembly
                && !tracks
                && !world.tracks
                && node.pose == pose
                && node.bounds_override == source.bounds_override
                && node.moved == moved
                && node.range == source.range
                && node.margins == source.margins
                && node.lod_bias == source.lod_bias
                && !scene.meshes[source.mesh].is_paged()
                && scene.meshes[source.mesh].bent().is_none()
                && cursor.retain(&world.items[node.items.clone()])
            {
                for item in &world.items[node.items.clone()] {
                    let Reverse(s) = item.order.1;
                    let look =
                        source.materials[s].and_then(|m| materials.bound[m].as_ref()).map(|b| (b.kind, b.group, b.row));
                    items.push(Item {
                        node: nodes.len(),
                        part: surface(source, s),
                        bank,
                        look,
                        ranks: ranks.of(source, s, surface(source, s) - first_part[source.mesh], materials),
                        order: (link.unwrap().order, item.order.1, item.order.2),
                        ..item.clone()
                    });
                }
                nodes.push(Node { items: first_item..items.len(), coverage, changed: 0, ..node.clone() });
                continue;
            }
            let count =
                source.slots.as_ref().map_or_else(|| source.multimesh.as_ref().map_or(1, |m| m.len()), |v| v.len());
            let mut fresh = None;
            let copies: &[Instance] = match &source.multimesh {
                _ if source.assembly || streamed.is_some() => &[],
                None => &single,
                Some(m) => {
                    let pose = if moved { Pose::default() } else { pose };
                    let mut rows = source.rows.get_or_init(|| Arc::new(Rows::new(pose, m)));
                    // The node has moved since.
                    if rows.pose != pose {
                        rows = fresh.insert(Arc::new(Rows::new(pose, m)));
                    }
                    &rows.data
                }
            };
            for (s, material) in source.materials.iter().enumerate() {
                if source.pass > 0 && material.is_none() {
                    continue;
                }
                let (draw, first_instance) = if let Some(b) = &blocks {
                    cursor.take(source.assembly, count, views, b.base)
                } else {
                    (draws.len() as u32, if source.assembly { output } else { local.len() } as u32)
                };
                let bound = material.and_then(|m| materials.bound[m].as_ref());
                // The input row encodes both indices. A reused node keeps
                // its local data only while *both* addresses still agree.
                let retained = prior.is_some_and(|(world, node)| {
                    let item = &world.items[node.items.start + (items.len() - first_item)];
                    item.draw == draw
                        && item.first_instance == first_instance
                        && node.moved == moved
                        && (moved || node.pose == pose)
                });
                if !retained {
                    if let Some((_, slot)) = streamed {
                        resident.push(draw, first_instance, &slot.buffer);
                    } else {
                        local.extend(copies.iter().enumerate().map(|(i, item)| Instance {
                            draw,
                            pad: [first_instance + i as u32, 0, 0],
                            ..*item
                        }));
                    }
                }
                let part = &parts[surface(source, s)];
                #[cfg(feature = "models")]
                let selection = if !part.sections.is_empty() {
                    let copies = source.multimesh.as_ref().is_some_and(|items| {
                        items.len() != 1 || items[0].transform != agentengine_core::Transform3D::IDENTITY
                    });
                    if copies
                        || source.assembly
                        || bound.is_some_and(|b| materials.kinds[b.kind].state.pass == Pass::Transparent)
                    {
                        return Err(Fault::new("Geometry pages require a stationary opaque mesh").fix(
                            "Use a single solid node or load the ordinary model for copies and transparent materials",
                        ));
                    }
                    let mut range = 0..0;
                    for section in &part.sections {
                        let commands = pieces.add(
                            &section.pieces,
                            section.start,
                            section.base,
                            draw,
                            source.extra_cull_margin as f32,
                            source.lod_bias as f32,
                        )?;
                        if range.is_empty() {
                            range.start = commands.start;
                        }
                        range.end = commands.end;
                    }
                    Some((PIECES, range))
                } else {
                    None
                };
                #[cfg(not(feature = "models"))]
                let selection = None;
                let (bank, commands) = if let Some(selected) = selection {
                    selected
                } else if let Some(slots) = &source.slots {
                    if blocks.is_none() {
                        output += views * slots.len();
                    }
                    (
                        bank,
                        builders[bank].1.add(
                            part,
                            slots,
                            first_instance,
                            bound.is_some_and(|b| materials.shadow[b.kind].is_some()),
                            draw,
                            source.extra_cull_margin as f32,
                            source.lod_bias as f32,
                        )?,
                    )
                } else {
                    (bank, 0..0)
                };
                let instances = count as u32;
                items.push(Item {
                    bank,
                    commands,
                    node: nodes.len(),
                    part: surface(source, s),
                    draw,
                    first_instance,
                    baked: !moved && source.multimesh.is_some() && pose != Pose::default(),
                    instances,
                    rows_end: first_instance + instances * if source.assembly { views as u32 } else { 1 },
                    look: bound.map(|b| (b.kind, b.group, b.row)),
                    ranks: ranks.of(source, s, surface(source, s) - first_part[source.mesh], materials),
                    polish: material.is_some_and(|m| scene.materials[m].polish),
                    priority: source.priority.saturating_add(material.map_or(0, |m| scene.materials[m].priority)),
                    order: (link.map_or((mesh, 0), |l| l.order), Reverse(s), Reverse(source.pass)),
                });
                if blocks.is_none() {
                    draws.push(Draw { model: pose.rows(), first_instance, ..Default::default() });
                }
            }

            // For a retained cell the camera-relative bounds, scale and visibility
            // history are already known. Lighting that tracks individual casters
            // must still consider material edits and changes to the lamp atlas.
            if !tracks
                && let Some(old) = previous.filter(|w| !w.tracks)
                && let Some(index) = link.and_then(|l| l.old)
                && let Some(node) = old.nodes.get(index)
                && node.id == source.id
                && node.pose == pose
                && node.bounds_override == source.bounds_override
                && node.moved == moved
                && node.range == source.range
                && node.margins == source.margins
                && node.lod_bias == source.lod_bias
            {
                nodes.push(Node { items: first_item..items.len(), coverage, changed: 0, ..node.clone() });
                continue;
            }
            let looks = || items[first_item..].iter().map(|i: &Item| i.look.map(|l| &materials.kinds[l.0]));
            nodes.push(Node {
                solid: source.pass == 0
                    && source.cast_shadow != Shadow::Off
                    && looks().any(|k| k.is_none_or(|k| k.state.pass != Pass::Transparent)),
                waves: looks().flatten().any(|k| k.waves),
                animated: source.assembly
                    || scene.meshes[source.mesh].bent().is_some()
                    || looks().flatten().any(|k| k.sways),
                changed: 0,
                cast: false,
                key: if tracks { lamps::key(source, &scene.meshes[source.mesh], scene, materials) } else { 0 },
                items: first_item..items.len(),
                id: source.id,
                coverage,
                in_range: visible.contains(&source.id),
                margins: source.margins,
                followup: source.pass != 0,
                plain_normals: source.plain_normals,
                moved,
                copies: source.multimesh.is_some(),
                bounds_override: source.bounds_override,
                bounds: Bounds::new(&pose, &source.aabb, source.extra_cull_margin),
                scale: pose.largest_scale() * source.lod_bias,
                lod_bias: source.lod_bias,
                pose,
                layers: source.layers,
                lamp_mask: source.lamp_mask,
                cast_shadow: source.cast_shadow,
                sorting_offset: source.sorting_offset,
                range: source.range,
            });
        }
        let buffer = |label, contents: &[u8], usage| agentengine_gpu::initialized(gpu, label, contents, usage);
        let bends = |(i, o): (usize, &super::batch::Object)| Some((i, scene.meshes[o.mesh].bent()?.now().revision));
        let figures = scene.instances.iter().enumerate().filter_map(bends).collect();
        let bytes = output.max(1) as u64 * size_of::<Instance>() as u64;
        if bytes > max {
            return Err(Fault::new("Scene instances exceed device capacity")
                .fix("Show fewer copies or material passes in this view"));
        }
        let out = previous
            .map(|w| &w.instances)
            .filter(|b| b.size() >= bytes && b.size() / 4 <= bytes)
            .cloned()
            .unwrap_or_else(|| {
                gpu.device.create_buffer(&BufferDescriptor {
                    label: Some("instances"),
                    size: bytes.next_power_of_two().min(max),
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                })
            });
        let instances = out;
        let table = if let Some(b) = &mut blocks {
            b.written = local.len() + resident.count;
            let bytes = b.draws.max(1) as u64 * size_of::<Draw>() as u64;
            let previous = old.filter(|w| w.table.size() >= bytes && w.table.size() / 4 <= bytes);
            if let Some(w) = previous {
                draws.extend_from_slice(&w.draws[..w.draws.len().min(b.draws)]);
            }
            // The sentinel forces the first upload of new slots, including
            // transforms and masks whose other fields happen to be all zero.
            draws.resize(b.draws, Draw { first_instance: u32::MAX, ..Draw::default() });
            previous.map(|w| w.table.clone()).unwrap_or_else(|| {
                gpu.device.create_buffer(&BufferDescriptor {
                    label: Some("draws"),
                    size: bytes.next_power_of_two().min(max),
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
        } else {
            buffer("draws", bytemuck::cast_slice(&draws), BufferUsages::STORAGE | BufferUsages::COPY_DST)?
        };
        let motion = compact::Motion::new(
            gpu,
            &mut pages.compute,
            (&local, &resident, pages.place_copies.as_ref()),
            &instances,
            &table,
            layouts,
        )?;
        let clear = pages.compute.as_ref().expect("loaded").get("clear lamp")?;
        let agentengine_gpu::Pipeline::Render(clear) = clear else { unreachable!() };
        #[cfg(feature = "models")]
        let pieces = pieces.finish(gpu, pages.select_pieces.as_ref(), &table)?;
        #[cfg(feature = "models")]
        let combined = {
            let mut runs = Vec::new();
            if let (Some(selection), Some(programs)) = (&pieces, &pages.combine) {
                let mut used = std::collections::HashSet::new();
                for item in items.iter().filter(|item| item.bank == PIECES) {
                    let part = &parts[item.part];
                    let Some(output) = &part.output else { continue };
                    // Another occurrence in this view can select different levels.
                    // Its original commands remain available without a second allocation.
                    if !used.insert(Arc::as_ptr(part)) {
                        continue;
                    }
                    let input = coalesce::Input {
                        commands: &selection.indirect,
                        stride: selection.commands,
                        range: item.commands.clone(),
                        geometry: &part.geometry,
                        index_word: (part.indices / 4) as u32,
                        capacity: part.sections.iter().flat_map(|s| &s.pieces).map(|p| p.levels[0].indices).sum(),
                    };
                    runs.push((item.commands.start, coalesce::Joined::using(gpu, programs, input, Some(output))?));
                }
            }
            runs
        };
        Ok(Self {
            clear: clear.clone(),
            row_index: OnceLock::new(),
            row_revision: REVISION.fetch_add(1, Ordering::Relaxed),
            picture: 0,
            moving: OnceLock::new(),
            motion,
            blocks,
            #[cfg(feature = "models")]
            pieces,
            #[cfg(feature = "models")]
            combined,
            compact: builders
                .into_iter()
                .map(|(id, builder)| {
                    builder.finish(
                        gpu,
                        id,
                        scene.assemblies.buffers(id),
                        previous.and_then(|w| w.compact.iter().find(|old| old.id == id)),
                        &instances,
                        &table,
                        &pages.compute,
                        layouts,
                    )
                })
                .collect::<Result<_>>()?,
            table,
            instances,
            items,
            nodes,
            parts,
            masks: masks(&scene.environment),
            lamps: scene.lamps.iter().map(lamp).collect(),
            lit: (0..scene.lamps.len().min(LAMPS)).collect(),
            draws,
            figures,
            strength: vec![],
            grid: false,
            tracks,
            disturbed: vec![],
            time: None,
            again: Vec::new(),
        })
    }

    /// Figures move within their node, so their bounds are new in each picture, and so are the shadow maps
    /// that show them.
    pub fn follow(&mut self, gpu: &Gpu, batch: &Batch) {
        let mut moved = false;
        for (i, known) in &mut self.figures {
            let (n, src) = (&mut self.nodes[*i], &batch.instances[*i]);
            let mesh = &batch.meshes[src.mesh];
            let Some(revision) = mesh.bent().map(|bent| bent.now().revision) else { continue };
            // An assembly culls its parts by itself, and other nodes can have a box that somebody chose.
            let fixed = src.assembly || src.bounds_override.is_some();
            let bounds =
                if fixed { n.bounds } else { Bounds::new(&n.pose, &src.bounds_of(mesh), src.extra_cull_margin) };
            let apart = (bounds.min, bounds.max) != (n.bounds.min, n.bounds.max);
            let before = std::mem::replace(&mut n.bounds, bounds);
            if n.cast && (apart || *known != revision) {
                self.disturbed.extend(before.and(bounds));
            }
            *known = revision;
            moved |= apart;
        }
        if moved && !self.lamps.is_empty() {
            self.upload(gpu);
        }
    }

    /// Bend the figures that one of the passes shows. `lamps` has the calls of each shadow map.
    pub fn bend(&self, gpu: &Gpu, graph: &mut agentengine_gpu::Graph, plan: &Plan, lamps: &[Vec<Call>]) -> Result<()> {
        let shadows = plan.shadow.iter().chain(lamps).flatten();
        let calls = plan.opaque.iter().chain(&plan.transparent).chain(shadows);
        let places = calls.filter_map(|call| self.parts[call.page].figure.as_ref());
        super::skin::bend(gpu, graph, places.collect())
    }

    pub fn bind(&self, pass: &mut RenderPass, page: usize) {
        let part = &self.parts[page];
        pass.set_vertex_buffer(0, part.geometry.slice(..part.attributes));
        pass.set_vertex_buffer(1, part.geometry.slice(part.attributes..part.indices));
        pass.set_index_buffer(part.geometry.slice(part.indices..), IndexFormat::Uint32);
    }
    /// The third buffer, only for motion: where the vertices of a figure were in the previous picture, or where they are.
    pub fn bind_earlier(&self, pass: &mut RenderPass, page: usize) {
        let part = &self.parts[page];
        let bent = part.figure.as_ref().and_then(|figure| figure.previous());
        pass.set_vertex_buffer(2, bent.map_or(part.geometry.slice(..part.attributes), |b| b.slice(..)));
    }
    pub(super) fn take_written_rows(&mut self) -> usize {
        self.blocks.as_mut().map_or(0, |b| std::mem::take(&mut b.written))
    }
    pub(super) fn finish_rows(&mut self) {
        self.picture += 1;
        self.moving.take();
    }
    pub fn move_nodes(&mut self, gpu: &Gpu, batch: &Batch) {
        self.moving.take();
        for (n, src) in self.nodes.iter_mut().zip(&batch.instances) {
            if n.range != src.range || n.margins != src.margins {
                n.in_range &= n.margins != [0.; 2];
                (n.range, n.margins) = (src.range, src.margins);
            }
            let moves = n.pose != src.pose || !src.changed.is_empty();
            if moves {
                n.changed = self.picture;
            }
            if moves || n.lod_bias != src.lod_bias || n.bounds_override != src.bounds_override {
                n.bounds_override = src.bounds_override;
                (n.pose, n.lod_bias) = (src.pose, src.lod_bias);
                // Changing the active prefix alone did not move the node.
                // Keep baking a stationary group on a later rebuild.
                if moves && !n.moved {
                    n.moved = !src.multimesh.as_ref().is_some_and(|m| {
                        self.items[n.items.clone()].first().is_some_and(|item| item.instances != m.len() as u32)
                    });
                }
                let before = std::mem::replace(&mut n.bounds, Bounds::new(&n.pose, &src.aabb, src.extra_cull_margin));
                if n.cast {
                    self.disturbed.extend(before.and(n.bounds));
                }
                n.scale = n.pose.largest_scale() * src.lod_bias;
            }
        }
        if let Some(motion) = &self.motion {
            let mut rows = Vec::new();
            let mut start = 0;
            let flush = |start: u32, rows: &mut Vec<Instance>| {
                if !rows.is_empty() {
                    gpu.queue.write_buffer(
                        &motion.source,
                        u64::from(start) * size_of::<Instance>() as u64,
                        bytemuck::cast_slice(rows),
                    );
                    rows.clear();
                }
            };
            for item in &mut self.items {
                let src = &batch.instances[item.node];
                let Some(m) = src.multimesh.as_ref() else { continue };
                if item.instances != m.len() as u32 {
                    item.instances = m.len() as u32;
                    item.rows_end = item.first_instance + item.instances;
                    self.row_index.take();
                    self.row_revision = REVISION.fetch_add(1, Ordering::Relaxed);
                } else if !self.nodes[item.node].moved {
                    continue;
                }
                // First motion replaces baked transforms. Later edits touch
                // only their rows. Adjacent nodes share one queue write.
                let all = 0..m.len();
                let runs = if std::mem::take(&mut item.baked) { std::slice::from_ref(&all) } else { &src.changed[..] };
                for run in runs.iter().filter(|r| !r.is_empty()) {
                    if let Some(blocks) = &mut self.blocks {
                        blocks.written += run.len();
                    }
                    let at = item.first_instance + run.start as u32;
                    if start + rows.len() as u32 != at {
                        flush(start, &mut rows);
                        start = at;
                    }
                    rows.extend(copies(Pose::default(), &m[run.clone()]).enumerate().map(|(i, row)| Instance {
                        draw: item.draw,
                        pad: [at + i as u32, 0, 0],
                        ..row
                    }));
                }
            }
            flush(start, &mut rows);
        }
        self.upload(gpu);
    }

    pub fn move_lamps(&mut self, batch: &Batch) {
        if self.lamps.len() != batch.lamps.len() {
            self.lit.clear();
            self.lit.extend(0..batch.lamps.len().min(LAMPS));
            self.strength.clear();
        }
        self.lamps.clear();
        self.lamps.extend(batch.lamps.iter().map(lamp));
    }
    pub fn motion(&self, graph: &mut agentengine_gpu::Graph) {
        if let Some(motion) = &self.motion {
            motion.record(graph)
        }
    }

    /// The lamps as this view sees them.
    pub fn lights(&self, view: &Pose) -> Vec<Light> {
        let v3 = |v: V3| v.map(|x| x as f32);
        self.lit()
            .map(|(i, strength)| (&self.lamps[i], strength))
            .map(|(l, strength)| Light {
                position: v3(view.apply(l.pose.origin)),
                direction: v3(view.turn(scale(l.pose.axes[2], -1.0))),
                color: if self.strength.is_empty() { l.data.color } else { l.data.color.map(|c| c * strength) },
                // The lamps with a map in the atlas have it from `lamp_maps`.
                casts_shadow: if self.tracks { 0. } else { l.data.casts_shadow },
                ..l.data
            })
            .collect()
    }

    /// Choose the lamps of this picture. Of more than it can have, those stay that reach
    /// into it, spotlights first and then the nearest.
    pub fn choose(&mut self, gpu: &Gpu, view: &View) {
        if std::mem::take(&mut self.grid) {
            // Back from a picture that had more of them.
            self.strength.clear();
            self.lit = (0..self.lamps.len().min(LAMPS)).collect();
            self.upload(gpu);
        }
        if self.lamps.len() <= LAMPS {
            return;
        }
        let planes = view.frustum(view.near, view.far).planes;
        let far = |i: usize| length(sub(self.lamps[i].pose.origin, view.pose.origin));
        let mut next: Vec<usize> = (0..self.lamps.len()).filter(|&i| self.lamps[i].bounds.inside(&planes)).collect();
        if next.len() > LAMPS {
            next.sort_by(|&a, &b| self.lamps[b].spot.cmp(&self.lamps[a].spot).then_with(|| far(a).total_cmp(&far(b))));
            next.truncate(LAMPS);
            next.sort_unstable();
        }
        if self.lit != next {
            self.lit = next;
            self.upload(gpu);
        }
    }

    pub fn directional(&mut self, gpu: &Gpu, env: &crate::Environment) {
        let next = masks(env);
        if self.masks != next && !self.draws.is_empty() {
            self.masks = next;
            self.upload(gpu);
        }
    }
    /// Bring the table of objects up to date, with the lamps that reach each of them. Only rows that have changed go to
    /// the graphics card, because mostly few things of many move.
    pub fn upload(&mut self, gpu: &Gpu) {
        /// So many equal rows between two others cost about as much as another write.
        const GAP: usize = 512;
        let write = |rows: Range<usize>, draws: &[Draw]| {
            if !rows.is_empty() {
                let start = rows.start * size_of::<Draw>();
                gpu.queue.write_buffer(&self.table, start as u64, bytemuck::cast_slice(&draws[rows]));
            }
        };
        let mut changed = 0..0;
        for (index, item) in self.items.iter().enumerate() {
            let i = item.draw as usize;
            let next = self.draw(index);
            if bytemuck::bytes_of(&next) == bytemuck::bytes_of(&self.draws[i]) {
                continue;
            }
            if changed.is_empty() || i < changed.end || i > changed.end + GAP {
                write(changed, &self.draws);
                changed = i..i;
            }
            self.draws[i] = next;
            changed.end = i + 1;
        }
        write(changed, &self.draws);
    }
    /// The camera can move within the overlap without a change to a single
    /// transform. Only the draw records need updating.
    pub(super) fn cover(&mut self, gpu: &Gpu, next: &cells::Frame) {
        for node in &mut self.nodes {
            node.coverage = next.coverage.get(&node.id).copied().unwrap_or_default();
        }
        self.upload(gpu);
    }

    fn draw(&self, item: usize) -> Draw {
        let node = &self.nodes[self.items[item].node];
        let mut left = [8, 8];
        let mut lights = 0;
        // With a grid only shaders with an older loop of their own look at these bits.
        for (i, lamp) in self.lit.iter().take(LAMPS).map(|&i| &self.lamps[i]).enumerate() {
            let left = &mut left[usize::from(lamp.spot)];
            if *left > 0 && lamp.mask & node.lamp_mask != 0 && lamp.bounds.touches(&node.bounds) {
                *left -= 1;
                lights |= 1 << i;
            }
        }
        Draw {
            model: node.pose.rows(),
            lights,
            first_instance: self.items[item].first_instance,
            mode: u32::from(node.moved)
                | (u32::from(node.layers & self.masks[0] == 0) << 1)
                | (u32::from(node.layers & self.masks[1] == 0) << 2)
                | (u32::from(node.plain_normals) << 3)
                | (u32::from(node.coverage) << 16),
            layers: node.lamp_mask,
        }
    }

    /// The lamps that reach a box, up to 8 of each kind as in `upload`. With a grid the shaders have a better list.
    pub fn reaching(&self, bounds: &Bounds) -> u32 {
        let mut left = [8, 8];
        self.lit.iter().take(LAMPS).map(|&i| &self.lamps[i]).enumerate().fold(0, |mask, (i, lamp)| {
            let left = &mut left[usize::from(lamp.spot)];
            let reaches = *left > 0 && lamp.bounds.touches(bounds);
            *left -= i32::from(reaches);
            mask | u32::from(reaches) << i
        })
    }

    /// Decide what to draw, after `range`. `casters` bounds the space of each shadow map.
    pub fn plan(&self, materials: &Materials, view: &View, casters: &[Vec<Plane>; 3], width: u32) -> Plan {
        self.plan_for(materials, view, casters, width, None, [0.; 2])
    }

    /// The batch supplies the room graph and the individual copy transforms. `errors` says how far a mesh may be off in
    /// the two maps of the sun, in metres. With 0 they show the detail that the camera chose.
    pub fn plan_for(
        &self,
        materials: &Materials,
        view: &View,
        casters: &[Vec<Plane>; 3],
        width: u32,
        batch: Option<&Batch>,
        errors: [f64; 2],
    ) -> Plan {
        let mut frustum = view.frustum(view.near, view.far);
        let copies = batch.filter(|b| b.environment.cull_instances);
        let rooms = batch.and_then(|b| {
            let layout = b.rooms.as_ref()?;
            if b.origin != [0.; 3] || view.parallel || view.mirror.is_some() {
                return None;
            }
            let mut missing = vec![false; layout.boxes.len()];
            if let Some(frame) = &b.cells {
                for (index, wall) in &layout.walls {
                    if frame.hidden.contains(wall) || frame.waiting.contains(wall) || frame.fading.contains(wall) {
                        *missing.get_mut(*index)? = true;
                    }
                }
            }
            Some((layout, rooms::Sight::with_missing(view, &layout.boxes, &layout.openings, &missing)))
        });
        if let Some(level) = view.mirror {
            // Reject submerged boxes before building the draw lists. The oblique projection
            // clips the rest, including triangles that straddle the surface.
            frustum.planes[0] = Plane { normal: [0., -1., 0.], d: -level };
        }
        let eye = view.pose.origin;
        let mut plan = Plan::default();
        let mut transparent: Vec<(i32, f64, &Item, Call)> = Vec::new();
        // Which passes see a node: the camera, then the two shadow maps.
        let mut seen: Vec<[bool; 4]> = self
            .nodes
            .iter()
            .map(|n| {
                if n.range != [0., f64::INFINITY] && !n.in_range {
                    return [false; 4];
                }
                let casts = !n.followup && n.cast_shadow != Shadow::Off;
                let sun = casts && self.masks[0] & n.layers != 0;
                [
                    n.cast_shadow != Shadow::Only
                        && n.bounds.inside(&frustum.planes)
                        && rooms.as_ref().is_none_or(|(layout, sight)| {
                            layout.members.get(&n.id).is_none_or(|&room| sight.allows(room, &n.bounds))
                        }),
                    sun && !casters[0].is_empty() && n.bounds.inside(&casters[0]),
                    sun && !casters[1].is_empty() && n.bounds.inside(&casters[1]),
                    casts && !casters[2].is_empty() && n.bounds.inside(&casters[2]),
                ]
            })
            .collect();
        if let Some(batch) = batch.filter(|b| b.origin == [0.; 3])
            && let Some(depth) = covers::raster(view, width, batch, &self.nodes, &seen)
        {
            for (node, passes) in self.nodes.iter().zip(&mut seen) {
                if passes[0] && depth.hides(&node.bounds) {
                    passes[0] = false;
                }
            }
            plan.depth = Some(depth);
        }
        for item in &self.items {
            let seen = seen[item.node];
            if seen == [false; 4] {
                continue;
            }
            let node = &self.nodes[item.node];
            let draw = &self.draws[item.draw as usize];
            let part = &self.parts[item.part];
            let mut triangles = &part.triangles;
            if !part.lods.is_empty() {
                // The coarsest version whose error stays below one pixel.
                let size =
                    (if view.parallel { 1. } else { node.bounds.distance(eye) }) * 2.0 * view.width / f64::from(width);
                for lod in &part.lods {
                    if lod.edge_length * node.scale > size {
                        break;
                    }
                    triangles = &lod.triangles;
                }
            }
            let (kind, group, row) = item.look.unwrap_or((usize::MAX, usize::MAX, None));
            let state = materials.kinds.get(kind).map(|k| &k.state);
            let call = Call {
                sort: (item.priority, 0.),
                page: item.part,
                bank: item.bank,
                commands: item.commands.clone(),
                kind,
                group,
                row,
                ranks: item.ranks,
                place: item.order.0,
                plain: draw.mode & 6 == 0 && if self.grid { seen[0] && !self.reached(node) } else { draw.lights == 0 },
                polish: item.polish,
                indices: triangles.look.clone(),
                base_vertex: part.base_vertex,
                instances: item.first_instance..item.first_instance + item.instances,
                shadow_cull: shadow_cull(node, state),
                own: materials.shadow.get(kind).is_some_and(Option::is_some),
            };
            let clear = state.is_some_and(|s| s.pass == Pass::Transparent);
            let instances = copies
                .filter(|_| !clear && !node.waves && item.commands.is_empty())
                .and_then(|batch| separated(batch, item, &call));
            for (split, (list, seen)) in plan.shadow.iter_mut().zip(&seen[1..]).enumerate() {
                if *seen && !clear {
                    let mut call = call.clone();
                    if !call.commands.is_empty() {
                        let offset = self.bank(call.bank).1 * (split as u32 + 1);
                        call.commands = call.commands.start + offset..call.commands.end + offset;
                    }
                    if !call.own {
                        call.indices = triangles.shape.clone();
                    }
                    // Holes, moving vertices and what the card selects keep their own detail.
                    let coarser = split < 2 && errors[split] > 0. && !call.own && call.commands.is_empty();
                    if let Some(scene) = batch.filter(|_| coarser && !part.lods.is_empty()) {
                        let limit = errors[split] / (sun::stretch(&node.pose) * node.lod_bias);
                        let source = &scene.instances[item.node];
                        sun::levels(list, call, part, source, limit, instances.as_deref(), &casters[split]);
                    } else {
                        visible(list, call, instances.as_deref(), &casters[split]);
                    }
                } else if *seen && split < 2 {
                    plan.clear += self::triangles(std::slice::from_ref(&call));
                }
            }
            if seen[0] && state.is_some() {
                if clear {
                    let middle = sub(node.bounds.center(), eye);
                    let distance = if view.parallel {
                        // The depth of the nearest corner.
                        let back = view.pose.axes[2];
                        let half = scale(sub(node.bounds.max, node.bounds.min), 0.5);
                        -(0..3).map(|i| back[i] * middle[i] + (back[i] * half[i]).abs()).sum::<f64>()
                    } else {
                        length(middle)
                    } - node.sorting_offset;
                    let call = Call { sort: (item.priority, distance), ..call };
                    transparent.push((item.priority, distance, item, call));
                } else {
                    // A shader with an early part would need the picture of that.
                    let again = self.again.iter().find(|(id, _)| *id == node.id && !state.is_some_and(|s| s.early));
                    if let Some((_, priority)) = again {
                        transparent.push((*priority, 0., item, Call { sort: (*priority, 0.), ..call.clone() }));
                    }
                    visible(&mut plan.opaque, call, instances.as_deref(), &frustum.planes);
                }
            }
        }
        // With fine culling, draw ordinary solids before surfaces that can cut
        // holes or move their vertices. The solid depth then hides some of the
        // costly leaves. Keep the material order within each group.
        let fine = copies.is_some();
        plan.opaque.sort_by_key(|c| (fine && c.own, c.ranks[0], c.plain, c.ranks, c.indices.start, c.place));
        plan.shadow.iter_mut().for_each(|list| sort_shadow(list));
        transparent.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.order.cmp(&b.2.order)));
        plan.transparent = transparent.into_iter().map(|t| t.3).collect();
        plan
    }
}

/// Index into `Materials::plain_shadow`.
fn shadow_cull(node: &Node, state: Option<&crate::ShaderState>) -> usize {
    if node.cast_shadow == Shadow::DoubleSided {
        return 2;
    }
    match state.map(|s| s.cull) {
        Some(crate::Cull::None) => 2,
        Some(crate::Cull::Front) => 1,
        _ => 0,
    }
}
fn sort_shadow(list: &mut [Call]) {
    list.sort_by_key(|c| {
        let [kind, set, material, surface] = c.ranks;
        (c.own, c.shadow_cull, if c.own { (kind, set, material) } else { (0, 0, 0) }, surface, c.indices.start, c.place)
    });
}

/// The instances of a MultiMesh in the world.
fn copies(pose: Pose, data: &[crate::Instance]) -> impl Iterator<Item = Instance> {
    let halves = |v: &[f32]| {
        let h = |i: usize| u32::from(packing::half(v[i]));
        [h(0) | h(1) << 16, h(2) | h(3) << 16]
    };
    let local = pose == Pose::default();
    data.iter().map(move |d| Instance {
        model: if local { Pose::from(d.transform) } else { pose.mul(&Pose::from(d.transform)) }.rows(),
        color: halves(&d.color.to_array()),
        custom: halves(&d.custom),
        ..Default::default()
    })
}

/// Splitting a draw costs more than drawing small things together. Leave grass, custom
/// bounds, animated figures and very large sets (where an assembly is cheaper) together.
fn separated(batch: &Batch, item: &Item, call: &Call) -> Option<Vec<Bounds>> {
    if !(2..=4096).contains(&item.instances)
        || call.indices.len() < 3 * 256
        || call.indices.len() * call.instances.len() < 3 * 4096
    {
        return None;
    }
    let source = &batch.instances[item.node];
    let mesh = &batch.meshes[source.mesh];
    if source.bounds_override.is_some() || mesh.bent().is_some() || source.assembly {
        return None;
    }
    let local = super::batch::mesh_bounds(mesh);
    let items = source.multimesh.as_ref()?;
    let bounds = items.iter().map(|copy| {
        let transform = source.pose.mul(&Pose::from(copy.transform));
        Bounds::new(&transform, &local, source.extra_cull_margin)
    });
    Some(bounds.collect())
}

/// Keep instance indices unchanged. Consecutive visible copies still share one command.
fn visible(list: &mut Vec<Call>, call: Call, copies: Option<&[Bounds]>, planes: &[Plane]) {
    let Some(copies) = copies else { return append(list, call) };
    for (i, bounds) in call.instances.clone().zip(copies) {
        if bounds.inside(planes) {
            append(list, Call { instances: i..i + 1, ..call.clone() });
        }
    }
}

/// The draw lives on each instance. Adjacent copies of the same geometry and
/// material can share one instanced command.
fn append(list: &mut Vec<Call>, call: Call) {
    if let Some(last) = list.last_mut()
        && last.bank == call.bank
        && last.page == call.page
        && last.kind == call.kind
        && last.shadow_cull == call.shadow_cull
        && last.group == call.group
        && last.row == call.row
        && last.plain == call.plain
        && last.polish == call.polish
        && last.commands.is_empty()
        && call.commands.is_empty()
        && last.indices == call.indices
        && last.instances.end == call.instances.start
    {
        last.instances.end = call.instances.end;
    } else {
        list.push(call)
    }
}
