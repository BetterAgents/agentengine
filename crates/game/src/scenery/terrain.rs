//! The ground of a terrain in the scene of the renderer: pieces of one flat grid that the shader gives their heights.
mod packed;
use super::{Now, Sight, patterns};
use crate::library::Library;
use crate::probes::{self, LAYER};
use crate::stage::{Item, Shell};
use agentengine_core::{Aabb, Color, Transform3D, Vec2, Vec3, Vec4, jobs};
use agentengine_land::{Bank, Field, Grain, Ground, PIECE, TerrainLook};
use agentengine_render::{
    self as render, Format, Instance, Lod, MultiMesh, Node, NodeId, Pixels, Scene, Surface, Texture, TextureKind,
    params,
};
use agentengine_world::Entity;
use packed::{Channel, Packed};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

/// A cell is never smaller than this many pixels, see `ground_level` in `land.wgsl`.
const GROUND_PIXELS: f64 = 6.;

params! {
    struct Earth("terrain") {
        size: Vec2 = Vec2::ONE,
        cells: Vec2 = Vec2::ONE,
        eye: Vec3 = Vec3::ZERO,
        foot: f32 = 0.,
        detail: Vec2 = Vec2::ZERO,
        steep: Vec2 = Vec2::ZERO,
        zones: Vec2 = Vec2::ZERO,
        grain: f32 = 0.,
        faceted: bool = false,
        colors: [Color; 5] = [Color::WHITE; 5],
        seconds: [Vec4; 5] = [Vec4::ONE; 5],
        pictured: u32 = 0,
        heights: Texture = white,
        normals: Texture = white,
        paint: Texture = white,
        ground_texture: Texture = white,
        path_texture: Texture = white,
        shore_texture: Texture = white,
        cliff_texture: Texture = white,
        peak_texture: Texture = white,
        ground_bumps: Texture = white,
        path_bumps: Texture = white,
        shore_bumps: Texture = white,
        cliff_bumps: Texture = white,
        peak_bumps: Texture = white,
    }
}

/// The same textures and grid placement. Only a surface that asks for a bank gets
/// the extra parameters, world projection and relief blending.
#[derive(Default, Clone)]
struct Banked {
    earth: Earth,
    water: Vec4,
    area: Vec4,
    relief: [Vec4; 5],
}
impl render::Params for Banked {
    const SHADER: &'static str = "bank";
    fn fields(&self) -> Vec<(&'static str, render::Uniform)> {
        let mut fields = self.earth.fields();
        fields.extend([("water", self.water.into()), ("area", self.area.into()), ("relief", self.relief.into())]);
        fields
    }
}

/// What the shaders know about the land, for the ground and for what grows on it.
pub struct Maps {
    pub heights: Texture,
    /// Normal and sky visibility at cell centres, or at the shared corners of a tile.
    pub normals: Texture,
    /// Ordinary land uses cell centres. A bank uses corners. Only make what is drawn.
    paint: OnceLock<Texture>,
    corners: OnceLock<Texture>,
    grid: Arc<render::Mesh>,
    shell: Surface,
}

/// A tile gets its height and colour from its own textures. The geometry
/// depends only on the spacing used to choose the detail levels.
#[derive(Default)]
pub(crate) struct Grids(Mutex<HashMap<u32, Weak<render::Mesh>>>);

impl Grids {
    pub(crate) fn prepare(&self, field: &Field) -> Maps {
        let maps = Maps::with_grid(field, |cell| {
            let mut grids = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let key = cell.to_bits();
            if let Some(found) = grids.get(&key).and_then(Weak::upgrade) {
                return found;
            }
            grids.retain(|_, mesh| mesh.strong_count() > 0);
            let mesh = Arc::new(grid(cell.into()));
            grids.insert(key, Arc::downgrade(&mesh));
            mesh
        });
        // Tiled surfaces always use corners. Ordinary land uses centres
        // unless a live water bank requests the second representation.
        maps.mask(field, field.tile_center().is_some());
        maps
    }
}

fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = (bits >> 16) as u16 & 0x8000;
    if bits & 0x7f80_0000 <= 0x3800_0000 { 0 } else { sign | (((bits & 0x7fff_ffff) - 0x3800_0000) >> 13) as u16 }
}

fn texture(size: [usize; 2], format: Format, bytes: Vec<u8>, levels: u32) -> Texture {
    let size = [size[0] as u32, size[1] as u32, 1];
    Texture::mipmapped(Pixels { size, kind: TextureKind::D2, format, bytes }, levels).unwrap_or(Texture::White)
}

/// Half as many in both directions while both sides can be halved.
fn halved<const N: usize>(all: &mut Vec<[f32; N]>, [mut wide, mut high]: [usize; 2]) -> u32 {
    let (mut from, mut levels) = (0, 1);
    while wide.is_multiple_of(2) && high.is_multiple_of(2) {
        for y in 0..high / 2 {
            for x in 0..wide / 2 {
                let at = |a: usize, b: usize| all[from + (y * 2 + b) * wide + x * 2 + a];
                let four = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                all.push(std::array::from_fn(|part| four.iter().map(|one| one[part]).sum::<f32>() / 4.));
            }
        }
        from += wide * high;
        (wide, high) = (wide / 2, high / 2);
        levels += 1;
    }
    levels
}

/// The mean of the heights around each, within some cells to all sides.
fn blurred(heights: &[f32], [wide, high]: [usize; 2], reach: usize) -> Vec<f32> {
    let lines: Vec<&[f32]> = heights.chunks_exact(wide).collect();
    let share = 1. / (reach * 2 + 1) as f32;
    let across = jobs::map(&lines, |line| {
        let get = |i: isize| line[i.clamp(0, wide as isize - 1) as usize];
        let reach = reach as isize;
        let mut sum: f32 = (-reach..=reach).map(get).sum();
        let mut out = Vec::with_capacity(wide);
        for i in 0..wide as isize {
            out.push(sum * share);
            sum += get(i + reach + 1) - get(i - reach);
        }
        out
    });
    let get = |j: isize| &across[j.clamp(0, high as isize - 1) as usize];
    let mut sum = vec![0f32; wide];
    for j in -(reach as isize)..=reach as isize {
        sum.iter_mut().zip(get(j)).for_each(|(sum, v)| *sum += v);
    }
    let mut out = Vec::with_capacity(heights.len());
    for j in 0..high as isize {
        out.extend(sum.iter().map(|sum| sum * share));
        let (next, last) = (get(j + reach as isize + 1), get(j - reach as isize));
        sum.iter_mut().zip(next.iter().zip(last)).for_each(|(sum, (next, last))| *sum += next - last);
    }
    out
}

/// One piece with all its levels, and sides that go down from its edge.
fn grid(cell: f64) -> render::Mesh {
    let n = PIECE;
    let mut positions = Vec::new();
    for z in 0..=n {
        for x in 0..=n {
            positions.push(Vec3::new(x as f32, 0., z as f32));
        }
    }
    // Around the edge, seen from outside from left to right.
    let around: Vec<[u32; 2]> = (0..n)
        .map(|i| [i, n])
        .chain((0..n).map(|i| [n, n - i]))
        .chain((0..n).map(|i| [n - i, 0]))
        .chain((0..n).map(|i| [0, i]))
        .collect();
    let first = positions.len() as u32;
    positions.extend(around.iter().map(|[x, z]| Vec3::new(*x as f32, 1., *z as f32)));
    let level = |k: u32| {
        let step = 1 << k;
        let at = |x: u32, z: u32| z * (n + 1) + x;
        let mut all = Vec::new();
        for z in (0..n).step_by(step) {
            for x in (0..n).step_by(step) {
                let (e, s) = (x + step as u32, z + step as u32);
                let [a, b, c, d] = [at(x, z), at(e, z), at(x, s), at(e, s)];
                all.extend([a, b, c, b, d, c]);
            }
        }
        for i in (0..around.len()).step_by(step) {
            let next = (i + step) % around.len();
            let [a, b] = [around[i], around[next]].map(|[x, z]| at(x, z));
            let [c, d] = [i, next].map(|i| first + i as u32);
            all.extend([a, b, c, b, d, c]);
        }
        all
    };
    let lods = (1..=n.ilog2())
        .map(|k| Lod { pixels: (GROUND_PIXELS / (cell * f64::from(1 << k))) as f32, indices: level(k) })
        .collect();
    let surface = Surface { positions, indices: level(0), lods, ..Surface::default() };
    render::Mesh::single(surface).expect("a grid is a mesh")
}

/// Fewer corners, for whoever asks what is at a place in the picture.
fn shell(field: &Field) -> Surface {
    let wide = field.columns as usize + 1;
    let step = (field.columns.max(field.rows) as usize).div_ceil(160).next_power_of_two();
    let [along, down] = field.cell();
    let line = |n: u32| (0..=n as usize).step_by(step).collect::<Vec<_>>();
    let (columns, rows) = (line(field.columns), line(field.rows));
    let mut positions = Vec::with_capacity(columns.len() * rows.len());
    for j in &rows {
        for i in &columns {
            let x = *i as f64 * along - f64::from(field.size.x) / 2.;
            let z = *j as f64 * down - f64::from(field.size.y) / 2.;
            positions.push(Vec3::new(x as f32, field.heights[j * wide + i], z as f32));
        }
    }
    let mut indices = Vec::new();
    for j in 1..rows.len() as u32 {
        for i in 1..columns.len() as u32 {
            let n = columns.len() as u32;
            let d = j * n + i;
            let [a, b, c] = [d - n - 1, d - n, d - 1];
            indices.extend([a, b, c, b, d, c]);
        }
    }
    Surface { positions, indices, ..Surface::default() }
}

impl Maps {
    pub fn new(field: &Field) -> Self {
        Self::with_grid(field, |cell| Arc::new(grid(cell.into())))
    }

    fn with_grid(field: &Field, shared: impl FnOnce(f32) -> Arc<render::Mesh>) -> Self {
        let (columns, rows) = (field.columns as usize, field.rows as usize);
        let wide = columns + 1;
        let [along, down] = field.cell().map(|v| v as f32);
        let heights = &field.heights;
        // What lies lower than all around it sees less of the sky.
        let mut open = vec![0f32; heights.len()];
        for reach in [3., 10., 32.] {
            let cells = ((reach / along) as usize).max(1);
            let metres = cells as f32 * along;
            let around = blurred(heights, [wide, rows + 1], cells);
            let shut = open.iter_mut().zip(around.iter().zip(heights));
            shut.for_each(|(open, (around, own))| *open += ((around - own) / metres).max(0.));
        }
        let tiled = field.tile_center().is_some();
        let lines: Vec<usize> = (0..rows + usize::from(tiled)).collect();
        let made = jobs::map(&lines, |j| {
            if tiled {
                return (0..=columns)
                    .map(|i| {
                        let n = field.corner_normal(i as u32, *j as u32);
                        // A blur cannot see across a missing neighbour. Taper it
                        // to the same open sky on both sides of the shared edge.
                        let edge = i.min(columns - i).min(*j).min(rows - j);
                        let shut = open[j * wide + i] * (edge as f32 / 8.).min(1.);
                        [n.x, n.y, n.z, (-1.1 * shut).exp().max(0.3)]
                    })
                    .collect::<Vec<_>>();
            }
            let four = |i: usize, from: &[f32]| {
                let a = j * wide + i;
                [from[a], from[a + 1], from[a + wide], from[a + wide + 1]]
            };
            let one = |i: usize| {
                let [a, b, c, d] = four(i, heights);
                let n = Vec3::new((a + c - b - d) / 2. / along, 1., (a + b - c - d) / 2. / down).normalized();
                let shut: f32 = four(i, &open).iter().sum::<f32>() / 4.;
                [n.x, n.y, n.z, (-1.1 * shut).exp().max(0.3)]
            };
            (0..columns).map(one).collect::<Vec<[f32; 4]>>()
        });
        let mut normals: Vec<[f32; 4]> = made.into_iter().flatten().collect();
        let (size, levels) =
            if tiled { ([wide, rows + 1], 1) } else { ([columns, rows], halved(&mut normals, [columns, rows])) };
        let bytes = normals.iter().flatten().flat_map(|v| half(*v).to_le_bytes()).collect();
        let normals = texture(size, Format::Rgba16Float, bytes, levels);
        let bytes = heights.iter().flat_map(|v| v.to_le_bytes()).collect();
        let heights = texture([wide, rows + 1], Format::R32Float, bytes, 1);
        Self {
            heights,
            normals,
            paint: OnceLock::new(),
            corners: OnceLock::new(),
            grid: shared(along.max(down)),
            shell: shell(field),
        }
    }

    fn mask(&self, field: &Field, bank: bool) -> Texture {
        let slot = if bank { &self.corners } else { &self.paint };
        slot.get_or_init(|| Self::paint(field, bank)).clone()
    }

    fn paint(field: &Field, bank: bool) -> Texture {
        let (columns, rows) = (field.columns as usize, field.rows as usize);
        let wide = columns + 1;
        let mut paint: Vec<[f32; 4]> = Vec::with_capacity(columns * rows * 4 / 3 + 1);
        for j in 0..rows {
            for i in 0..columns {
                let a = j * wide + i;
                let four = [a, a + 1, a + wide, a + wide + 1].map(|at| field.paint[at]);
                paint.push(std::array::from_fn(|k| four.iter().map(|one| f32::from(one[k])).sum::<f32>() / 4.));
            }
        }
        let levels = halved(&mut paint, [columns, rows]);
        // At level zero a bank samples the actual corners just like Field::spot. Halving the
        // odd dimensions directly would drop the eastern and southern edges. All coarser
        // levels average whole cells, so the last row and column still count.
        let mut bytes = Vec::with_capacity((paint.len() + if bank { columns + rows + 1 } else { 0 }) * 4);
        let mut size = [columns, rows];
        let from = if bank {
            size = [columns + 1, rows + 1];
            bytes.extend_from_slice(field.paint.as_flattened());
            columns * rows
        } else {
            0
        };
        bytes.extend(paint[from..].iter().flatten().map(|v| v.round() as u8));
        texture(size, Format::Rgba8, bytes, levels)
    }
}

pub struct Land {
    pub entity: Entity,
    pub hash: u64,
    look: TerrainLook,
    library: u32,
    material: render::Material,
    /// The same as it is seen from nowhere, for the probes.
    still: Option<render::Material>,
    maps: Arc<Maps>,
    pub nodes: Vec<NodeId>,
    place: Transform3D,
    owner: usize,
}

/// How far down the sides of a terrain go.
fn foot(field: &Field) -> f32 {
    field.low - (field.size.x.min(field.size.y) * 0.04).clamp(0.5, 20.)
}

impl Grains {
    /// Layers of a grid or a model. Reuse the color and normal bindings, with the
    /// measured channels packed into the same textures only for an explicit bank.
    fn layers(&mut self, look: &TerrainLook, library: &Library) -> (Earth, [Vec4; 5]) {
        let layers = look.layers();
        let steep = look.steep.map(|angle| angle.to_radians().cos());
        let mut pictured = 0;
        let mut relief = [Vec4::ZERO; 5];
        let textures: [[Texture; 2]; 5] = std::array::from_fn(|i| {
            let layer = &layers[i];
            let mut color = None;
            let mut bumps = None;
            if look.bank.is_some() {
                color = self.packed.get(Channel::Height, layer.texture.as_deref(), layer.height.as_deref(), library);
                bumps = self.packed.get(Channel::Orm, layer.normal.as_deref(), layer.orm.as_deref(), library);
                let flag = |on: bool| if on { 1. } else { 0. };
                let strength = if layer.normal.is_some() {
                    layer.normal_strength
                } else if layer.texture.is_none() && bumps.is_none() {
                    layer.normal_strength * look.grain
                } else {
                    0.
                };
                relief[i] = Vec4::new(strength, layer.wet, flag(bumps.is_some()), flag(color.is_some()));
            }
            if layer.texture.is_some() {
                pictured |= 1 << i;
            }
            if color.is_none() && bumps.is_none() && layer.texture.is_none() && layer.normal.is_none() {
                return self.get(layer.grain);
            }
            let color = color.unwrap_or_else(|| match &layer.texture {
                Some(file) => library.texture(file),
                None => self.get(layer.grain)[0].clone(),
            });
            let bumps = bumps.unwrap_or_else(|| match (&layer.normal, &layer.texture) {
                (Some(file), _) => library.texture(file),
                (None, Some(_)) => patterns::level(),
                (None, None) => self.get(layer.grain)[1].clone(),
            });
            [color, bumps]
        });
        let [
            [ground_texture, ground_bumps],
            [path_texture, path_bumps],
            [shore_texture, shore_bumps],
            [cliff_texture, cliff_bumps],
            [peak_texture, peak_bumps],
        ] = textures;
        let earth = Earth {
            steep: Vec2::new(steep[0], steep[1].min(steep[0] - 1e-3)),
            zones: Vec2::new(look.peaks_from.unwrap_or(1e6), look.shore_to.unwrap_or(-1e6)),
            grain: look.grain,
            faceted: look.faceted,
            colors: layers.each_ref().map(|layer| layer.color.with_alpha(layer.roughness.into())),
            seconds: layers
                .each_ref()
                .map(|layer| Vec4::new(layer.second.r, layer.second.g, layer.second.b, 1. / layer.size.max(0.01))),
            pictured,
            ground_texture,
            path_texture,
            shore_texture,
            cliff_texture,
            peak_texture,
            ground_bumps,
            path_bumps,
            shore_bumps,
            cliff_bumps,
            peak_bumps,
            ..Earth::default()
        };
        (earth, relief)
    }

    pub(super) fn mesh(
        &mut self,
        look: &TerrainLook,
        library: &Library,
        known: Option<&render::Material>,
    ) -> render::Material {
        let look = crate::materials::of_terrain(look, library);
        let (mut earth, relief) = self.layers(&look, library);
        if let Some(tint) = &look.mesh_tint {
            // On a model these three grid bindings are free. Bit 5 follows the five layer flags.
            earth.pictured |= 1 << 5;
            earth.cells = tint.center;
            earth.size = tint.size;
            earth.paint = library.texture(&tint.texture);
        }
        let bank = banked(earth, relief, look.bank.unwrap_or_default(), true);
        if let Some(known) = known
            && known.set(bank.clone()).is_ok()
        {
            return known.clone();
        }
        render::Material::new(bank)
    }
}

fn banked(earth: Earth, relief: [Vec4; 5], bank: Bank, mesh: bool) -> Banked {
    let mode = if !mesh {
        0.
    } else if bank.vertex_paint {
        2.
    } else {
        1.
    };
    let water = Vec4::new(bank.level, bank.damp.max(0.001), bank.shore.max(0.001), mode);
    let area = crate::surface::water_area(bank.waterline());
    Banked { earth, water, area, relief }
}

impl Land {
    pub fn new(ground: &Ground, look: TerrainLook, maps: Arc<Maps>, grains: &mut Grains, now: &Now) -> Self {
        let (library, probed) = (now.library, probes::enabled(now.world, now.sky));
        let (layers, relief) = grains.layers(&look, library);
        let field = &ground.field;
        let earth = Earth {
            size: field.size,
            cells: Vec2::new(field.columns as f32, field.rows as f32),
            foot: foot(field),
            heights: maps.heights.clone(),
            normals: maps.normals.clone(),
            paint: maps.mask(field, look.bank.is_some() || field.tile_center().is_some()),
            // Bit 5 is mesh tint. Bit 6 selects shared corners and world-space patterns.
            pictured: layers.pictured | (u32::from(field.tile_center().is_some()) << 6),
            ..layers
        };
        let material = |params| match look.bank {
            Some(bank) => render::Material::new(banked(params, relief, bank, false)),
            None => render::Material::new(params),
        };
        // Every corner of the land counts, wherever the camera is.
        let finest = Vec2::new(0., (field.cell()[0].min(field.cell()[1]) / GROUND_PIXELS) as f32);
        let still = Earth { detail: finest, ..earth.clone() };
        let (material, still) = (material(earth), probed.then(|| material(still)));
        Self {
            entity: ground.entity,
            hash: ground.hash,
            look,
            library: library.version(),
            material,
            still,
            maps,
            nodes: Vec::new(),
            place: ground.place,
            owner: 0,
        }
    }
    pub fn fits(&self, ground: &Ground, look: &TerrainLook, now: &Now) -> bool {
        self.entity == ground.entity
            && self.still.is_some() == probes::enabled(now.world, now.sky)
            && self.hash == ground.hash
            && self.look == *look
            && self.library == now.library.version()
    }

    pub fn sync(&mut self, now: &Now, field: &Field, scene: &mut Scene, items: &mut Vec<Item>) {
        let place = now.place(self.entity);
        self.owner = items.len();
        let size = Vec3::new(field.size.x, field.high - field.low, field.size.y);
        let bounds = Aabb::new(Vec3::new(-size.x / 2., field.low, -size.z / 2.), size);
        items.push(Item::new(self.entity, place, bounds, false));
        if self.nodes.is_empty() {
            self.add(field, place, scene);
        } else if self.place != place {
            self.nodes.iter().for_each(|node| scene[*node].transform = place);
        }
        self.place = place;
    }
    fn add(&mut self, field: &Field, place: Transform3D, scene: &mut Scene) {
        let (columns, rows) = (field.columns / PIECE, field.rows / PIECE);
        let (wide, n) = (field.columns as usize + 1, PIECE as usize);
        let [along, down] = field.cell();
        for j in 0..rows {
            for i in 0..columns {
                let first = j as usize * n * wide + i as usize * n;
                let own = (0..=n).flat_map(|b| &field.heights[first + b * wide..=first + b * wide + n]);
                let (mut low, high) = own.fold((f32::MAX, f32::MIN), |(low, high), v| (low.min(*v), high.max(*v)));
                if i == 0 || j == 0 || i + 1 == columns || j + 1 == rows {
                    low = foot(field);
                }
                let at = |k: u32, cell: f64, size: f32| f64::from(k * PIECE) * cell - f64::from(size) / 2.;
                let from = Vec3::new(at(i, along, field.size.x) as f32, low, at(j, down, field.size.y) as f32);
                let size = Vec3::new((along * f64::from(PIECE)) as f32, high - low, (down * f64::from(PIECE)) as f32);
                let custom = [i as f32, j as f32, 0., 0.];
                let copy = Instance { transform: Transform3D::IDENTITY, color: Color::WHITE, custom };
                let still = self.still.iter().map(|still| (still, LAYER));
                for (material, layers) in [(&self.material, 1)].into_iter().chain(still) {
                    self.nodes.push(scene.add(Node {
                        transform: place,
                        bounds: Some(Aabb::new(from, size)),
                        layers,
                        ..Node::from(MultiMesh::new((*self.maps.grid).clone(), vec![copy])).material(material.clone())
                    }));
                }
            }
        }
    }

    pub fn look(&self, sight: &Sight) {
        let (eye, detail) = sight.within(self.place);
        let change = |own: &mut Earth| {
            let different = (own.eye, own.detail) != (eye, detail);
            (own.eye, own.detail) = (eye, detail);
            different
        };
        if self.look.bank.is_some() {
            if let Some(mut own) = self.material.get::<Banked>()
                && change(&mut own.earth)
            {
                let _ = self.material.set(own);
            }
        } else if let Some(mut own) = self.material.get::<Earth>()
            && change(&mut own)
        {
            let _ = self.material.set(own);
        }
    }
    pub fn shell(&self) -> Shell<'_> {
        let surface = &self.maps.shell;
        Shell { owner: self.owner, place: self.place, points: Cow::Borrowed(&surface.positions), surface, glass: false }
    }
}

/// The patterns that somebody has asked for.
#[derive(Default)]
pub struct Grains {
    patterns: HashMap<Grain, [Texture; 2]>,
    packed: Packed,
}
impl Grains {
    fn get(&mut self, grain: Grain) -> [Texture; 2] {
        self.patterns.entry(grain).or_insert_with(|| patterns::pattern(grain)).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_land::Terrain;

    #[test]
    fn prepared_grids_share_only_the_same_spacing_and_leave_with_the_last_tile() {
        let grids = Grids::default();
        let make = |cell| {
            let field = Field::new(&Terrain { size: Vec2::splat(32.), cell, ..Terrain::default() }, None).unwrap();
            grids.prepare(&field)
        };
        let a = make(1.);
        let b = make(1.);
        let other = make(0.5);
        assert!(a.paint.get().is_some());
        assert!(a.corners.get().is_none());
        assert!(a.grid.same(&b.grid));
        assert!(!a.grid.same(&other.grid));
        assert!(!a.heights.same(&b.heights));
        let weak = Arc::downgrade(&a.grid);
        drop((a, b));
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn tiled_normals_and_paint_pack_the_same_bytes_on_both_sides() {
        use agentengine_land::{Store, TerrainTile};
        use agentengine_world::{Transform, World};

        let mut world = World::new();
        let library = Library::new(std::path::PathBuf::new());
        for (name, x) in [("west", -16.), ("east", 16.)] {
            let id = world.spawn(name);
            world
                .with(id, Transform::at(Vec3::new(x, 0., 16.)))
                .with(id, Terrain { size: Vec2::splat(32.), seed: 23, ..Terrain::default() })
                .with(id, TerrainTile::default());
        }
        let made = Store::default().prepare(&world, &library).unwrap();
        let grids = Grids::default();
        let edge = |side: usize, column: usize| {
            let field = &made.grounds.0[side].field;
            let maps = grids.prepare(field);
            assert!(maps.corners.get().is_some());
            assert!(maps.paint.get().is_none());
            let take = |t: Texture, stride: usize| {
                let (Texture::Image(image) | Texture::Mipmapped(image, _)) = t else { unreachable!() };
                assert_eq!(image.size, [33, 33, 1]);
                (0..33)
                    .flat_map(|j| {
                        let from = (j * 33 + column) * stride;
                        image.bytes[from..from + stride].iter().copied()
                    })
                    .collect::<Vec<_>>()
            };
            (take(maps.normals.clone(), 8), take(maps.mask(field, true), 4))
        };
        assert_eq!(edge(0, 32), edge(1, 0));
    }

    #[test]
    fn opposite_edges_keep_the_same_influence_on_distant_tiles() {
        let mut field = Field::new(&Terrain { size: Vec2::splat(32.), ..Terrain::default() }, None).unwrap();
        for row in field.paint.chunks_exact_mut(33) {
            row[0][0] = 255;
            row[32][1] = 255;
        }
        let Texture::Mipmapped(image, levels) = Maps::paint(&field, true) else { unreachable!() };
        assert_eq!((image.size, levels), ([33, 33, 1], 6));
        let (base, rest) = image.bytes.split_at(33 * 33 * 4);
        assert_eq!(base, field.paint.as_flattened());
        assert_eq!((rest[0], rest[15 * 4 + 1]), (64, 64));
        assert_eq!(&rest[rest.len() - 4..], [4, 4, 0, 0]);
    }
}
