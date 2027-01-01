//! Shaders with their fixed pipeline state, and the parameters of all materials
//! packed into storage buffers by shader.
pub(super) mod rows;

use super::batch::Batch;
use crate::{Blend, Cull, Depth, Format, Function, Pixels, Range, ShaderState, Texture as Image, TextureKind, Uniform};
use agentengine_core::{Fault, Result, jobs};
use agentengine_gpu::{Entry, Gpu, Pipeline, Pipelines, Stage, wgpu::*};
use bytemuck::{Pod, Zeroable};

use naga::valid::ModuleInfo;
use std::{
    collections::HashMap,
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use util::DeviceExt;

/// The screen holds encoded sRGB with ten bits, and blending happens there.
pub(super) const SCREEN: TextureFormat = TextureFormat::Rgb10a2Unorm;
pub const DEPTH: TextureFormat = TextureFormat::Depth32Float;
pub const SHADOW: TextureFormat = TextureFormat::Depth16Unorm;
/// Color and coverage of what is drawn at half size.
pub const HALF: TextureFormat = TextureFormat::Rgba16Float;
pub const OUTPUT: TextureFormat = TextureFormat::Rgba8Unorm;
/// What a scene in [`Range::Scene`] is drawn in, and the same with a background that one can see through.
pub const LIGHT: TextureFormat = TextureFormat::Rg11b10Ufloat;
pub const CLEAR_LIGHT: TextureFormat = TextureFormat::Rgba16Float;
pub fn screen(env: &crate::Environment) -> TextureFormat {
    match (env.range, env.background.to_array()[3] < 1.0) {
        (Range::Display, false) => SCREEN,
        (Range::Display, true) => OUTPUT,
        (Range::Scene { .. }, false) => LIGHT,
        (Range::Scene { .. }, true) => CLEAR_LIGHT,
    }
}
/// Whether a target holds light instead of colors, see `include/range.wgsl`.
pub fn holds_light(format: TextureFormat) -> bool {
    matches!(format, LIGHT | CLEAR_LIGHT)
}
/// Whether its alpha tells where nothing is.
pub fn is_clear(format: TextureFormat) -> bool {
    matches!(format, OUTPUT | CLEAR_LIGHT)
}
pub(super) type TargetKey = (u32, TextureFormat, Extra);

/// Parts of the shaders that only some pictures have. The others get pipelines without them, because a number alone
/// would let Metal round old pictures differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Extra {
    /// See `include/seen.wgsl`.
    pub occlusion: bool,
    /// Holes that are cut out for every sample, see `fs_held` in `include/model.wgsl`.
    pub holes: bool,
    /// Fog and ambient light differ between the sides of the sky.
    pub sides: bool,
    /// See `include/air.wgsl`.
    pub air: bool,
    /// See `include/smoke.wgsl`.
    pub smoke: bool,
    pub rooms: bool,
    /// There can be none of them yet.
    pub rooms_come: bool,
    pub cover: bool,
    /// Only the second drawing of polished solids reads the scene.
    pub polish: bool,
    /// Search the solid picture at full resolution, only in that second drawing.
    pub polish_fine: bool,
    /// `RAYS` in `include/exit.wgsl`, for the drawings that ask for rays and use them.
    pub rays: u8,
    /// Both drawings need to agree on depth when motion or reflections redraw a surface.
    pub invariant: bool,
    /// The built-in world maps sample one step finer in the jittered view.
    pub temporal: bool,
    pub motion: bool,
    /// `PROBES` in `include/around.wgsl`.
    pub probes: u8,
}
/// What the pipelines of a picture depend on. Another one needs another [`ScenePass`](super::ScenePass).
pub fn target(quality: &super::Quality, env: &crate::Environment) -> TargetKey {
    let holes = quality.smoothing == super::Smoothing::Best && quality.samples == 4;
    let zero = |axes: &[agentengine_core::Vec3]| axes.iter().all(|axis| *axis == agentengine_core::Vec3::ZERO);
    let sides = !zero(&env.ambient_along) || env.fog.is_some_and(|fog| !zero(&fog.around));
    let occlusion = env.occlusion.is_some_and(|o| o.is_on());
    let probes = env.probes.as_ref().map_or(0, |probes| match probes.grids.len() {
        _ if env.coming.grids => 3,
        1 => 1,
        _ => 2,
    });
    let mirrors = env.mirrors.as_ref();
    let motion = env.temporal.is_some() || env.vectors.is_some();
    let extra = Extra {
        occlusion,
        holes,
        sides,
        air: env.air.is_some(),
        smoke: env.smoke(),
        rooms: env.reads_rooms(),
        rooms_come: env.coming.rooms,
        cover: env.has_cover(),
        polish: false,
        polish_fine: false,
        rays: 0,
        temporal: env.temporal.is_some(),
        motion,
        invariant: motion || mirrors.is_some_and(|m| m.screen),
        probes,
    };
    (quality.samples, screen(env), extra)
}

/// What a picture of a map needs beside its materials, whatever the smoothing is.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Needs {
    key: TargetKey,
    polish: Option<bool>,
    /// The parts that come on top: focus, autofocus, exposure, motion, bloom, shadows of mist, blockers, and rays for
    /// probes and mirrors.
    more: [bool; 9],
}
impl Needs {
    pub fn of(env: &crate::Environment) -> Self {
        let quality = super::Quality { samples: 1, smoothing: super::Smoothing::Samples, ..Default::default() };
        let more = [
            env.focus.is_some(),
            env.focus.is_some() && env.autofocus,
            env.auto_exposure,
            env.motion.as_ref().is_some_and(|m| m.fraction > 0.),
            env.spread().is_some(),
            env.cloud_shadows,
            env.probes.is_some() && env.blockers.is_some(),
            env.probes.is_some() && env.rays.is_some_and(|rays| rays.probes),
            super::rays::mirrors::wanted(env),
        ];
        Self { key: target(&quality, env), polish: super::polish::quality(env), more }
    }
    pub fn covers(&self, other: &Self) -> bool {
        self.key == other.key
            && (other.polish.is_none() || self.polish == other.polish)
            && self.more.iter().zip(other.more).all(|(has, wants)| *has || !wants)
    }
}

/// What the pipelines of two pictures do not have in common.
fn apart((samples, format, extra): TargetKey, other: TargetKey) -> Vec<&'static str> {
    [
        (samples != other.0, "sample count"),
        (holds_light(format) != holds_light(other.1), "range"),
        (is_clear(format) != is_clear(other.1), "background alpha"),
        (extra.holes != other.2.holes, "smoothing"),
        (extra.occlusion != other.2.occlusion, "occlusion"),
        (extra.air != other.2.air, "air"),
        (extra.smoke != other.2.smoke, "guest shadows or cloud shadows"),
        (extra.rooms != other.2.rooms || extra.rooms_come != other.2.rooms_come, "room mirrors"),
        (extra.cover != other.2.cover, "cloud cover"),
        (extra.polish != other.2.polish, "polish"),
        (extra.polish_fine != other.2.polish_fine, "fine screen reflections"),
        (extra.rays != other.2.rays, "ray reflections"),
        (extra.temporal != other.2.temporal, "temporal texture bias"),
        (extra.motion != other.2.motion, "pixel motion"),
        (extra.invariant != other.2.invariant, "screen reflections or temporal upscaling"),
        (extra.sides != other.2.sides, "light that is not the same on all sides (ambient_along, Fog::around)"),
        (extra.probes != other.2.probes, "count of probe grids (none, one, several or one that can change)"),
    ]
    .into_iter()
    .filter_map(|(differs, name)| differs.then_some(name))
    .collect()
}

/// A vertex without its position, which has a buffer of its own for the shadow pass.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct Attributes {
    pub normal: [u16; 2],
    pub tangent: [u16; 2],
    pub color: [u8; 4],
    pub uv: [f32; 2],
    pub uv2: [f32; 2],
}

#[derive(Clone)]
struct Slot {
    binding: u32,
    name: String,
    view: TextureViewDimension,
}

/// The constants that the renderer gives to pipelines. In a material a field with such a name is something else.
const OWN: [&str; 19] = [
    "AFTER_CURVE",
    "AIR",
    "AT_CUBEMAP_PASS",
    "CELL_FADE",
    "COVER",
    "EARLY",
    "EVERY_LIGHT",
    "OCCLUDED",
    "POLISH",
    "POLISH_FINE",
    "PRESERVE_ALPHA",
    "PROBES",
    "RAYS",
    "ROOMS",
    "ROOMS_COME",
    "SCENE_LIGHT",
    "SKY_SIDES",
    "SMOKE",
    "SURFACE_PASS",
];
/// One shader of the game.
#[derive(Clone)]
pub struct Kind {
    cell_fade: bool,
    pub name: String,
    /// Differs from the name for further variants of the same shader.
    pub(super) label: String,
    /// The shader's `override` constants with the name of a parameter, and
    /// the value that all members have in common.
    pub(super) constants: Vec<(String, f64)>,
    pub state: ShaderState,
    pub module: std::sync::Arc<naga::Module>,
    /// Each time that a shader is read it gets another one. wgpu gives an equal `layout` to all with equal bindings, also
    /// to the next text of the same file.
    pub(super) number: u64,
    /// The struct behind `materials`, if the shader has parameters.
    params: Option<(naga::Handle<naga::Type>, u32)>,
    slots: Vec<Slot>,
    binding: u32,
    pub(super) layout: BindGroupLayout,
    entries: Vec<BindGroupLayoutEntry>,
    base: bool,
    /// From a registry of the program at its start. Only such a shader may be part of a bundle,
    /// which trusts its rows. One that was read from a file later is checked by wgpu.
    declared: bool,
    /// Its shadow changes with `frame.time`.
    pub waves: bool,
    /// The position in the camera can change with `frame.time` even without a shadow.
    pub sways: bool,
    /// Its text with all that it includes, and a number for that as soon as somebody asks.
    text: std::sync::Arc<String>,
    hash: std::sync::OnceLock<u64>,
}

/// Where the text of a shader is. That of a surface function has the name of the function alone.
fn file_of(shaders: &Path, name: &str) -> PathBuf {
    shaders.join(Function::named(name).unwrap_or(name)).with_extension("wgsl")
}

impl Kind {
    pub(super) fn new(
        gpu: &Gpu,
        folder: &Path,
        name: &str,
        registered: Option<&crate::Shader>,
        functions: &[Function],
    ) -> Result<Self> {
        let path = file_of(folder, name);
        let fault = |cause: &str| Fault::new(cause).at(path.display().to_string(), 0);
        let registered = registered.filter(|s| s.path.as_ref() == Some(&path));
        let (text, state, module, info) = if let Some(shader) = registered {
            (shader.source.clone().into(), shader.state.clone(), shader.module.clone(), shader.info.clone())
        } else {
            let loaded = match Function::named(name) {
                Some(own) => {
                    let own = functions.iter().find(|f| f.name() == own && !f.is_screen());
                    own.ok_or_else(|| unloaded(name))?.whole(folder)?
                }
                None => agentengine_gpu::reflect(&path)?,
            };
            let state = ShaderState::parse(&loaded.source).map_err(|e| {
                let line = e.line;
                e.at(path.display().to_string(), line)
            })?;
            state.validate(&loaded.module).map_err(|e| {
                let line = e.line;
                e.at(path.display().to_string(), line)
            })?;
            (loaded.source.into(), state, std::sync::Arc::new(loaded.module), std::sync::Arc::new(loaded.info))
        };
        if state.depth == Depth::Prepass {
            return Err(fault("depth=prepass needs an alpha-tested depth stage, unsupported by this renderer"));
        }
        let mut params = None;
        let mut binding = 0;
        let mut slots = Vec::new();
        let mut entries = Vec::new();
        // The sampler in WGSL determines filterability, even when the first
        // material binds only a white placeholder instead of a float map.
        for (handle, global) in module.global_variables.iter() {
            let Some(at) = global.binding.as_ref().filter(|b| b.group == 1) else {
                continue;
            };
            let ty = match module.types[global.ty].inner {
                naga::TypeInner::Array { base, stride, .. } => {
                    binding = at.binding;
                    params = Some((base, stride));
                    BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(stride.into()),
                    }
                }
                naga::TypeInner::Image { dim, arrayed, .. } => {
                    let view = match (dim, arrayed) {
                        (naga::ImageDimension::D3, _) => TextureViewDimension::D3,
                        (naga::ImageDimension::Cube, _) => TextureViewDimension::Cube,
                        (_, true) => TextureViewDimension::D2Array,
                        _ => TextureViewDimension::D2,
                    };
                    let name = global.name.clone().unwrap_or_default();
                    let filterable = (0..module.entry_points.len()).any(|i| {
                        info.get_entry_point(i).sampling_set.iter().any(|pair| {
                            pair.image == handle
                                && module.global_variables[pair.sampler]
                                    .binding
                                    .as_ref()
                                    .is_none_or(|b| b.group != 0 || !matches!(b.binding, 4 | 5))
                        })
                    });
                    slots.push(Slot { binding: at.binding, name, view });
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable },
                        view_dimension: view,
                        multisampled: false,
                    }
                }
                _ => return Err(fault("Unknown kind of binding in group 1")),
            };
            entries.push(BindGroupLayoutEntry {
                binding: at.binding,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty,
                count: None,
            });
        }
        check_textures(&gpu.device, name, slots.len(), 0)?;
        entries.sort_by_key(|e| e.binding);
        static READ: AtomicU64 = AtomicU64::new(0);
        let layout =
            gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(name), entries: &entries });
        Ok(Self {
            text,
            hash: Default::default(),
            waves: state.own_shadow && super::lamps::reads_time(&module),
            sways: super::lamps::sways(&module),
            name: name.into(),
            label: name.into(),
            constants: Vec::new(),
            cell_fade: false,
            state,
            module,
            number: READ.fetch_add(1, Ordering::Relaxed),
            params,
            slots,
            binding,
            layout,
            entries,
            base: true,
            declared: registered.is_some(),
        })
    }

    /// The values one material gives to the constants of the shader.
    fn constants(&self, material: &Fields) -> Vec<(String, f64)> {
        let overrides = self.module.overrides.iter();
        overrides
            .filter_map(|(_, o)| {
                let name = o.name.as_ref().filter(|name| !OWN.contains(&name.as_str()))?;
                let (_, values) = parameter(material, &name.to_lowercase())?;
                Some((name.clone(), *values.first()?))
            })
            .collect()
    }

    fn select(&self, fields: &Fields, variants: bool) -> Result<usize> {
        let variant =
            self.state.variants.iter().position(|v| v.fits(|name, i| parameter(fields, name)?.1.get(i).copied()));
        let mut selected = if variants { variant.map_or(0, |v| v + 1) } else { 0 };
        for (i, (name, params)) in self.state.defines.iter().enumerate() {
            let count = params.iter().filter(|p| fields.contains_key(*p)).count();
            if count != 0 {
                if count != params.len() || selected > self.state.variants.len() {
                    return Err(Fault::new(format!("Incomplete or conflicting {name}")));
                }
                selected = self.state.variants.len() + 1 + i;
            }
        }
        Ok(selected)
    }
    /// Whether one of the numbers that ask for the smaller levels is above zero.
    fn levels(&self, fields: &Fields) -> bool {
        let shines = |name: &String| parameter(fields, name).is_some_and(|(_, v)| v.first().is_some_and(|v| *v > 0.));
        self.state.levels.is_empty() || self.state.levels.iter().any(shines)
    }
    fn image<'a>(&self, fields: &'a Fields, name: &str) -> &'a Image {
        match fields.get(name) {
            Some(Uniform::Texture(t)) => t,
            _ if self.state.black.iter().any(|n| n == name) => &Image::Black,
            _ => &Image::White,
        }
    }
    fn group(&self, device: &Device, buffer: &Buffer, textures: &Textures, set: &[usize]) -> BindGroup {
        let mut entries = Vec::new();
        if let Some((_, stride)) = self.params {
            let row = BufferBinding { buffer, offset: 0, size: NonZeroU64::new(stride.into()) };
            entries.push(BindGroupEntry { binding: self.binding, resource: BindingResource::Buffer(row) });
        }
        for (slot, &i) in self.slots.iter().zip(set) {
            entries.push(BindGroupEntry {
                binding: slot.binding,
                resource: BindingResource::TextureView(&textures.views[i]),
            });
        }
        device.create_bind_group(&BindGroupDescriptor {
            label: Some(&self.name),
            layout: &self.layout,
            entries: &entries,
        })
    }
    /// Append one material to the buffer of its shader.
    fn pack(&self, fields: &Fields, index: usize, out: &mut Vec<u8>) -> Result<()> {
        let Some((ty, stride)) = self.params else {
            return Ok(());
        };
        let naga::TypeInner::Struct { members, .. } = &self.module.types[ty].inner else {
            return Err(Fault::new("Material must be a struct").at(self.name.clone(), 0));
        };
        let start = out.len();
        out.resize(start + stride as usize, 0);
        for member in members {
            let name = member.name.as_deref().unwrap_or_default();
            if self.state.optional(name) && !fields.contains_key(name) {
                continue;
            }
            let (width, values) = parameter(fields, name).ok_or_else(|| {
                Fault::new(format!("Material {index} has no parameter {name}"))
                    .at(format!("{}.wgsl", self.name), 0)
                    .fix("Compare the uniforms of the shader with the dump")
            })?;
            self.write(member.ty, &values, width, &mut out[start + member.offset as usize..]);
        }
        Ok(())
    }

    fn write(&self, ty: naga::Handle<naga::Type>, values: &[f64], width: usize, out: &mut [u8]) {
        let put = |scalar: naga::Scalar, i: usize, at: usize, out: &mut [u8]| {
            let v = values.get(i).copied().unwrap_or(0.0);
            let bytes = match scalar.kind {
                naga::ScalarKind::Float => (v as f32).to_le_bytes(),
                naga::ScalarKind::Sint => (v as i32).to_le_bytes(),
                _ => (v as u32).to_le_bytes(),
            };
            out[at..at + 4].copy_from_slice(&bytes);
        };
        match self.module.types[ty].inner {
            naga::TypeInner::Scalar(s) => put(s, 0, 0, out),
            naga::TypeInner::Vector { size, scalar } => (0..size as usize).for_each(|i| put(scalar, i, i * 4, out)),
            naga::TypeInner::Matrix { columns, rows, scalar } => {
                let (rows, stride) = (rows as usize, if rows as usize == 2 { 8 } else { 16 });
                for c in 0..columns as usize {
                    (0..rows).for_each(|r| put(scalar, c * rows + r, c * stride + r * 4, out));
                }
            }
            naga::TypeInner::Array { base, size: naga::ArraySize::Constant(n), stride } => {
                let own = match self.module.types[base].inner {
                    naga::TypeInner::Vector { size, .. } => size as usize,
                    _ => 1,
                };
                let width = if width == 0 { own } else { width };
                for (i, item) in values.chunks(width).take(n.get() as usize).enumerate() {
                    self.write(base, item, 0, &mut out[i * stride as usize..]);
                }
            }
            _ => {}
        }
    }
}

type Fields = HashMap<String, Uniform>;
fn parameter(fields: &Fields, name: &str) -> Option<(usize, Vec<f64>)> {
    let field = fields.get(name).or_else(|| fields.get(name.trim_end_matches('_')))?;
    fn collect(v: &Uniform, out: &mut Vec<f64>) -> usize {
        match v {
            Uniform::Float(x) => out.push((*x).into()),
            Uniform::Signed(x) => out.push((*x).into()),
            Uniform::Unsigned(x) => out.push((*x).into()),
            Uniform::Vec2(x) => out.extend(x.map(f64::from)),
            Uniform::Vec3(x) => out.extend(x.map(f64::from)),
            Uniform::Vec4(x) => out.extend(x.map(f64::from)),
            Uniform::Mat3(x) => out.extend(x.iter().flatten().copied().map(f64::from)),
            Uniform::Mat4(x) => out.extend(x.iter().flatten().copied().map(f64::from)),
            Uniform::Array(a) => {
                for x in a {
                    collect(x, out);
                }
            }
            Uniform::Numbers(a, width) => {
                out.extend(a);
                return *width;
            }
            Uniform::Texture(_) => {}
        }
        0
    }
    let mut out = vec![];
    let width = collect(field, &mut out);
    Some((width, out))
}
/// The rows packed together, some of which may leave the view before the others.
struct Table {
    buffer: Buffer,
    rows: usize,
}

/// What the scene needs to draw with one material.
#[derive(Clone)]
pub struct Bound {
    pub kind: usize,
    /// Where its parameters start in the buffer of its shader, if that has any.
    pub row: Option<u32>,
    pub(super) base: usize,
    table: Arc<Table>,
    textures: Vec<Image>,
    /// Equal for materials that can share one draw call state.
    pub group: usize,
    /// Whether a lens with the values of this row reads the smaller levels, see `ShaderState::levels`.
    pub levels: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Previous<'a> {
    /// Share rows whose revisions are still current.
    Shared(&'a super::ScenePass, &'a [u64]),
    /// The front of the list is the last complete picture's surfaces.
    /// Keep their bindings even when their replacements are being edited.
    Visible(&'a Materials, usize),
}

#[derive(Clone)]
pub struct Materials {
    /// Every list has the same ones, and they are large.
    pub kinds: Arc<Vec<Kind>>,
    /// Per material of the dump.
    pub bound: Vec<Option<Bound>>,
    pub groups: Vec<BindGroup>,
    pub color: Vec<Option<RenderPipeline>>,
    pub motion: Vec<Option<RenderPipeline>>,
    pub motion_tools: Option<Arc<super::motion::Tools>>,
    /// For objects that only the sun and the fill light reach.
    pub plain: Vec<Option<RenderPipeline>>,
    pub shadow: Vec<Option<RenderPipeline>>,
    pub two_sided: Vec<Option<RenderPipeline>>,
    pub half: Vec<Option<RenderPipeline>>,
    /// A second step of such a shader at half size, `fs_between`.
    pub between: Vec<Option<RenderPipeline>>,
    /// `fs_over` once more, for a picture without samples and depth.
    pub paint: Vec<Option<RenderPipeline>>,
    /// For a shader at half size that has its own way back to the full one, `fs_over`.
    pub over: Vec<Option<RenderPipeline>>,
    /// For shaders with early parts: their smaller pass and the surface that uses it.
    pub early: Vec<Option<[RenderPipeline; 2]>>,
    pub plain_shadow: [RenderPipeline; 3],
    /// The same for the depth that occlusion is measured in, seen by the camera: of shaders that move or cut their
    /// surface, and of all others by the side that is left out.
    pub depth: Vec<Option<RenderPipeline>>,
    pub plain_depth: Option<[RenderPipeline; 3]>,
    pub upsample: RenderPipeline,
    /// Draws the sky into the reflection.
    pub cube: Vec<Option<RenderPipeline>>,
    pub blur: RenderPipeline,
    /// The first level and the others.
    pub halo: [RenderPipeline; 2],
    pub copy_depth: RenderPipeline,
    pub nearest: RenderPipeline,
    /// Every fourth pixel of that copy, once a shader asks for it.
    pub sparse_depth: Option<RenderPipeline>,
    pub unpack: ComputePipeline,
    pub halve: ComputePipeline,
    pub soften: ComputePipeline,
}

/// The bind group layouts of the shared groups.
#[derive(Clone)]
pub struct Layouts {
    pub frame: BindGroupLayout,
    pub light: BindGroupLayout,
    pub maps: [BindGroupLayout; 3],
    /// A picture and the depth of the solid scene.
    pub scene: BindGroupLayout,
    /// The scene with blurred levels and the answer of a mirror ray, or a clear texel.
    pub polish: BindGroupLayout,
    pub early: BindGroupLayout,
    pub blur: BindGroupLayout,
    pub nearest: BindGroupLayout,
    pub depth: [BindGroupLayout; 2],
    pub sparse: BindGroupLayout,
    /// Of the solid scene, of every fourth pixel and of all.
    pub depths: BindGroupLayout,
    pub unpack: BindGroupLayout,
    pub halve: BindGroupLayout,
    pub soften: BindGroupLayout,
    pub compact: [BindGroupLayout; 4],
    /// What the groups of the render pipelines consist of.
    entries: Vec<(BindGroupLayout, Vec<BindGroupLayoutEntry>)>,
}

pub fn buffer_entry(binding: u32, ty: BufferBindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::VERTEX_FRAGMENT,
        ty: BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}
fn texture_entry(
    binding: u32,
    sample_type: TextureSampleType,
    view_dimension: TextureViewDimension,
) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture { sample_type, view_dimension, multisampled: false },
        count: None,
    }
}

// One binding list per entry point in world/compact.wgsl.
pub(super) const COMPACT: [(&str, &[usize]); 4] = [
    ("classify", &[0, 1, 2, 3, 4, 8]),
    ("offsets", &[0, 2, 4, 5]),
    ("scatter", &[0, 1, 2, 4, 5, 6, 7, 8]),
    ("move_nodes", &[6, 7, 8]),
];
/// A layout counts every texture visible to the stage, even when a shader does not sample it.
fn check_textures(device: &Device, shader: &str, own: usize, shared: usize) -> Result<()> {
    let limit = device.limits().max_sampled_textures_per_shader_stage as usize;
    if own + shared > limit {
        return Err(Fault::new(format!(
            "Shader `{shader}` needs {own} material textures and {shared} for the scene. This card allows {limit} per stage"
        ))
        .fix(format!("Use at most {} material textures for this view", limit.saturating_sub(shared))));
    }
    Ok(())
}

pub(super) fn light_layout<'a>(
    light: &'a BindGroupLayout,
    maps: &'a [BindGroupLayout; 3],
    rooms: bool,
    cover: bool,
) -> &'a BindGroupLayout {
    match (rooms, cover) {
        (false, false) => light,
        (true, false) => &maps[0],
        (false, true) => &maps[1],
        (true, true) => &maps[2],
    }
}

impl Layouts {
    pub(super) fn light(&self, extra: Extra) -> &BindGroupLayout {
        light_layout(&self.light, &self.maps, extra.rooms, extra.cover)
    }
    pub fn new(device: &Device) -> Self {
        let known = std::cell::RefCell::new(vec![]);
        let make = |label, entries: &[BindGroupLayoutEntry]| {
            let made = device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(label), entries });
            known.borrow_mut().push((made.clone(), entries.to_vec()));
            made
        };
        let storage = BufferBindingType::Storage { read_only: true };
        let mut frame = vec![
            buffer_entry(0, BufferBindingType::Uniform),
            buffer_entry(1, storage),
            buffer_entry(2, storage),
            buffer_entry(3, storage),
        ];
        frame.extend((4..14).map(|binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            // The two that never blend texels also read 32-bit height maps.
            ty: BindingType::Sampler(if binding < 6 {
                SamplerBindingType::NonFiltering
            } else {
                SamplerBindingType::Filtering
            }),
            count: None,
        }));
        // Which lamps reach a pixel, and where their shadows are.
        frame.extend(
            [14, 15].map(|b| BindGroupLayoutEntry { visibility: ShaderStages::FRAGMENT, ..buffer_entry(b, storage) }),
        );
        let smooth = TextureSampleType::Float { filterable: true };
        let light = |rooms, cover| make("light", &light_entries(smooth, rooms, cover));
        let sampler = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(SamplerBindingType::Filtering),
            count: None,
        };
        let compute = |entry| BindGroupLayoutEntry { visibility: ShaderStages::COMPUTE, ..entry };
        let target = BindGroupLayoutEntry {
            binding: 1,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: OUTPUT,
                view_dimension: TextureViewDimension::D2Array,
            },
            count: None,
        };
        // These groups live as long as their view textures. Every shader set
        // must consume the same layouts when it replaces the pipelines.
        let mut all = Self {
            entries: vec![],
            blur: make("blur", &[texture_entry(0, smooth, TextureViewDimension::D2), sampler(1)]),
            nearest: make(
                "nearest depth",
                &[texture_entry(0, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2)],
            ),
            depth: [0, 1].map(|binding| {
                make(
                    "copy depth",
                    &[BindGroupLayoutEntry {
                        binding,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Depth,
                            view_dimension: TextureViewDimension::D2,
                            multisampled: binding == 0,
                        },
                        count: None,
                    }],
                )
            }),
            sparse: make(
                "sparse depth",
                &[texture_entry(2, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2)],
            ),
            depths: make(
                "depths",
                &[0, 1].map(|binding| {
                    texture_entry(binding, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2)
                }),
            ),
            unpack: make("unpack", &[compute(texture_entry(0, smooth, TextureViewDimension::D2)), target]),
            halve: make("halve", &[target, compute(texture_entry(5, smooth, TextureViewDimension::D2Array))]),
            soften: make(
                "soften",
                &[
                    target,
                    compute(texture_entry(2, smooth, TextureViewDimension::Cube)),
                    compute(sampler(3)),
                    compute(buffer_entry(4, BufferBindingType::Uniform)),
                ],
            ),
            compact: COMPACT.map(|(name, bindings)| {
                let entries = bindings
                    .iter()
                    .map(|&b| {
                        compute(buffer_entry(
                            b as u32,
                            BufferBindingType::Storage { read_only: !matches!(b, 4 | 5 | 7) },
                        ))
                    })
                    .collect::<Vec<_>>();
                make(name, &entries)
            }),
            frame: make("frame", &frame),
            light: light(false, false),
            maps: [light(true, false), light(false, true), light(true, true)],
            early: make(
                "early colors",
                &[
                    texture_entry(0, smooth, TextureViewDimension::D2),
                    texture_entry(1, smooth, TextureViewDimension::D2),
                ],
            ),
            scene: make(
                "scene behind",
                &[
                    texture_entry(0, smooth, TextureViewDimension::D2),
                    texture_entry(1, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2),
                ],
            ),
            polish: make(
                "polished surfaces",
                &[
                    texture_entry(2, smooth, TextureViewDimension::D2),
                    texture_entry(3, smooth, TextureViewDimension::D2),
                    texture_entry(4, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2),
                    texture_entry(5, TextureSampleType::Float { filterable: false }, TextureViewDimension::D2),
                ],
            ),
        };
        all.entries = known.into_inner();
        all
    }
}

fn light_entries(smooth: TextureSampleType, rooms: bool, cover: bool) -> [BindGroupLayoutEntry; 16] {
    let storage = BufferBindingType::Storage { read_only: true };
    let of_pixel =
        |binding, ty| BindGroupLayoutEntry { visibility: ShaderStages::FRAGMENT, ..buffer_entry(binding, ty) };
    // Keep the white stand-ins bound. They need no texture slots in a stage that cannot see them.
    let optional = |mut entry: BindGroupLayoutEntry, visible: bool| {
        if !visible {
            entry.visibility = ShaderStages::empty();
        }
        entry
    };
    [
        texture_entry(0, TextureSampleType::Depth, TextureViewDimension::D2),
        BindGroupLayoutEntry {
            binding: 1,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(SamplerBindingType::Comparison),
            count: None,
        },
        texture_entry(2, smooth, TextureViewDimension::Cube),
        texture_entry(3, TextureSampleType::Depth, TextureViewDimension::D2),
        // How much of the light from everywhere arrives, or white.
        texture_entry(4, smooth, TextureViewDimension::D2),
        // The air up to each place, or nothing.
        texture_entry(5, smooth, TextureViewDimension::D3),
        // Smoke before the sun and before the lamps, or white.
        texture_entry(6, smooth, TextureViewDimension::D2),
        texture_entry(7, smooth, TextureViewDimension::D2),
        // The probes: how far they see, their light, where they are and who sees what. Or nothing.
        of_pixel(8, BufferBindingType::Uniform),
        texture_entry(9, smooth, TextureViewDimension::D2),
        texture_entry(10, smooth, TextureViewDimension::D3),
        of_pixel(11, storage),
        texture_entry(12, smooth, TextureViewDimension::D3),
        optional(texture_entry(13, smooth, TextureViewDimension::CubeArray), rooms),
        optional(of_pixel(14, BufferBindingType::Uniform), rooms),
        optional(texture_entry(15, smooth, TextureViewDimension::D2), cover),
    ]
}

pub(super) const POSITION: &[VertexAttribute] = &vertex_attr_array![0 => Float32x3];
pub(super) const REST: &[VertexAttribute] =
    &vertex_attr_array![1 => Unorm16x2, 2 => Unorm16x2, 3 => Unorm8x4, 4 => Float32x2, 5 => Float32x2];

const EARLIER: &[VertexAttribute] = &vertex_attr_array![super::motion::shader::EARLIER => Float32x3];

/// Tells a shader that its early parts are ready.
fn early(mut recipe: Recipe) -> Recipe {
    recipe.constants.push(("EARLY".into(), 1.0));
    recipe
}

/// Leaves the lamps out of a shader that has them.
fn plain(mut recipe: Recipe) -> Recipe {
    recipe.constants.push(("EVERY_LIGHT".into(), 0.0));
    recipe
}

/// A pipeline layout that remembers its groups.
#[derive(Clone)]
struct Fixed {
    raw: PipelineLayout,
    groups: std::sync::Arc<[Vec<BindGroupLayoutEntry>]>,
}

/// How one render pipeline differs from the others.
#[derive(Clone)]
struct Recipe {
    layout: Fixed,
    vertex: &'static str,
    /// Position only, all attributes, those and the earlier position, or none for a triangle over the whole screen.
    buffers: usize,
    pixel: &'static str,
    fragment: &'static [TextureFormat],
    /// Runs the fragment shader without a target, only to leave out pixels.
    clips: bool,
    blend: Option<BlendState>,
    writes: ColorWrites,
    cull: Option<Face>,
    depth: Option<DepthStencilState>,
    samples: u32,
    constants: Vec<(String, f64)>,
}
impl Recipe {
    fn pixels(&self) -> bool {
        self.clips || !self.fragment.is_empty()
    }
    fn stages<'a>(&'a self, module: &'a naga::Module, info: &'a ModuleInfo) -> impl Iterator<Item = Stage<'a>> {
        let vertex = (naga::ShaderStage::Vertex, self.vertex);
        let pixel = self.pixels().then_some((naga::ShaderStage::Fragment, self.pixel));
        [vertex].into_iter().chain(pixel).map(move |(stage, entry)| Stage {
            module,
            info,
            kind: stage,
            entry,
            constants: &self.constants,
            groups: &self.layout.groups,
        })
    }
    /// From `ready`, the entry points of its stages, or else from the module.
    fn build(
        &self,
        device: &Device,
        module: &ShaderModule,
        ready: Option<&[Entry]>,
        cache: Option<&PipelineCache>,
    ) -> Pipeline {
        let buffers = [
            Some(VertexBufferLayout { array_stride: 12, step_mode: VertexStepMode::Vertex, attributes: POSITION }),
            Some(VertexBufferLayout { array_stride: 28, step_mode: VertexStepMode::Vertex, attributes: REST }),
            Some(VertexBufferLayout { array_stride: 12, step_mode: VertexStepMode::Vertex, attributes: EARLIER }),
        ];
        let target = |format: &TextureFormat| {
            Some(ColorTargetState { format: *format, blend: self.blend, write_mask: self.writes })
        };
        let targets: Vec<_> = self.fragment.iter().map(target).collect();
        let named = self.constants.iter().map(|(name, v)| (name.as_str(), *v));
        let constants: Vec<_> = named.collect();
        let options = PipelineCompilationOptions {
            constants: if ready.is_some() { &[] } else { &constants },
            ..Default::default()
        };
        let stage = |i: usize, name| ready.map_or((module, name), |e| (&e[i].module, e[i].name.as_str()));
        let (vertex, pixel) = (stage(0, self.vertex), self.pixels().then(|| stage(1, self.pixel)));
        Pipeline::Render(device.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: Some(&self.layout.raw),
            vertex: VertexState {
                module: vertex.0,
                entry_point: Some(vertex.1),
                compilation_options: options.clone(),
                buffers: &buffers[..self.buffers],
            },
            primitive: PrimitiveState { front_face: FrontFace::Cw, cull_mode: self.cull, ..Default::default() },
            depth_stencil: self.depth.clone(),
            multisample: MultisampleState { count: self.samples, ..Default::default() },
            fragment: pixel.map(|(module, name)| FragmentState {
                module,
                entry_point: Some(name),
                compilation_options: options,
                targets: &targets,
            }),
            multiview_mask: None,
            cache,
        }))
    }
}

pub fn depth_state(format: TextureFormat, write: bool, test: bool) -> DepthStencilState {
    DepthStencilState {
        format,
        depth_write_enabled: Some(write),
        depth_compare: Some(if test { CompareFunction::GreaterEqual } else { CompareFunction::Always }),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

impl Materials {
    /// Change one parameter row in place, without flattening an assembly
    /// or invalidating its indirect commands. A new binding needs a rebuild.
    pub fn patch(&mut self, gpu: &Gpu, index: usize, material: &crate::Material, variants: bool) -> Result<bool> {
        let Some(bound) = &self.bound[index] else { return Ok(false) };
        let k = &self.kinds[bound.base];
        let fields: Fields = material.fields().into_iter().collect();
        if self.base(&k.name, &k.constants(&fields))? != bound.base
            || bound.base + k.select(&fields, variants)? != bound.kind
            || k.slots.iter().zip(&bound.textures).any(|(s, t)| !t.same(k.image(&fields, &s.name)))
        {
            return Ok(false);
        }
        let mut row = vec![];
        k.pack(&fields, index, &mut row)?;
        let levels = k.levels(&fields);
        if let Some(start) = bound.row {
            gpu.queue.write_buffer(&bound.table.buffer, u64::from(start), &row);
        }
        if let Some(bound) = &mut self.bound[index] {
            bound.levels = levels;
        }
        Ok(true)
    }
    pub fn new(
        gpu: &Gpu,
        scene: &Batch,
        shaders: &Path,
        layouts: &Layouts,
        quality: &super::Quality,
        cache: &mut Programs,
        textures: &mut Textures,
        previous: Option<Previous<'_>>,
    ) -> Result<Self> {
        let device = &gpu.device;
        let mut names = Vec::new();
        for m in &scene.materials {
            if !names.contains(&m.shader()) {
                names.push(m.shader());
            }
        }
        // Keep whole tables when possible. Streaming can also leave just
        // part of a table in use, with its rows in a different order.
        let mut reuse = HashMap::new();
        let mut kept = vec![None; scene.materials.len()];
        if let Some(Previous::Visible(old, surfaces)) = previous {
            for (i, row) in kept[..surfaces].iter_mut().enumerate() {
                let entry = old.bound[i].as_ref().expect("bound material");
                *row = Some((entry, &old.groups[entry.group]));
            }
        } else if let Some(Previous::Shared(pass, revisions)) = previous.filter(|_| cache.sealed) {
            for &name in &names {
                let mut old = pass.batch.materials.iter().enumerate().filter(|(_, m)| m.shader() == name);
                let mut rows = Vec::new();
                let same = scene.materials.iter().enumerate().filter(|(_, m)| m.shader() == name).all(|(i, m)| {
                    let Some((j, before)) = old.next() else { return false };
                    rows.push((i, j));
                    before.same(m) && revisions[j] == m.revision()
                });
                if same && old.next().is_none() {
                    reuse.insert(name, (&pass.materials, rows));
                } else if scene.cells.is_some() && pass.batch.cells.is_some() {
                    rows::keep(name, scene, pass, revisions, &mut kept);
                }
            }
        }
        let fields: Vec<Fields> = scene
            .materials
            .iter()
            .zip(&kept)
            .map(|(m, row)| {
                if row.is_some() || reuse.contains_key(m.shader()) {
                    Fields::default()
                } else {
                    m.fields().into_iter().collect()
                }
            })
            .collect();
        // First, because what a view has that was not loaded says more than its sky.
        let key = target(quality, &scene.environment);
        cache.open(key)?;
        cache.sources(gpu, shaders, &names, None)?;
        let requested: Vec<_> = scene
            .materials
            .iter()
            .zip(&fields)
            .map(|(m, f)| {
                let constants = if f.is_empty() { vec![] } else { cache.sources[m.shader()].constants(f) };
                (m.shader(), constants)
            })
            .collect();
        let variants = quality.variants;
        cache.ensure(gpu, shaders, layouts, key, &requested)?;
        let template = &cache.loaded[&key];
        let mut groups = vec![];
        let mut bound = vec![None; fields.len()];
        for name in names {
            if let Some((old, rows)) = reuse.remove(name) {
                // Groups are consecutive within a shader. A texture set may
                // span several groups, so their uses can be interleaved.
                let start = groups.len();
                let first = old.bound[rows[0].1].as_ref().expect("bound material").group;
                let mut last = first;
                for (i, j) in rows {
                    let mut entry = old.bound[j].clone().expect("bound material");
                    last = last.max(entry.group);
                    entry.group = start + (entry.group - first);
                    bound[i] = Some(entry);
                }
                groups.extend_from_slice(&old.groups[first..=last]);
                continue;
            }
            let kind = &cache.sources[name];
            let mut members = vec![];
            let mut packed = vec![];
            let mut partial = false;
            // Every draw binds its own row, and a binding starts at such a multiple.
            let align = device.limits().min_storage_buffer_offset_alignment as usize;
            for (i, m) in scene.materials.iter().enumerate().filter(|(_, m)| m.shader() == kind.name) {
                if let Some((entry, _)) = kept[i] {
                    partial = true;
                    let mut entry = entry.clone();
                    if let Some(Previous::Visible(old, _)) = previous {
                        // Each target has its own shader order. Keep the choice of
                        // variant without reading the incoming material's fields.
                        let base = template.base(name, &old.kinds[entry.base].constants)?;
                        entry.kind = base + (entry.kind - entry.base);
                        entry.base = base;
                    }
                    bound[i] = Some(entry);
                    continue;
                }
                if m.typed() {
                    crate::shaders::check(
                        &kind.module,
                        fields[i].iter().map(|(n, v)| (n.as_str(), v.clone())).collect(),
                        &kind.state,
                    )
                    .map_err(|e| e.at(format!("{}.wgsl", kind.name), 1))?;
                }
                let row = kind.params.map(|_| packed.len() as u32);
                kind.pack(&fields[i], i, &mut packed)?;
                packed.resize(packed.len().next_multiple_of(align), 0);
                members.push((i, row));
            }
            // The previous buffer may still belong to another view. Only
            // the new rows go in this buffer, across all variants.
            let start = groups.len();
            if !members.is_empty() {
                let buffer = agentengine_gpu::initialized(
                    gpu,
                    &kind.name,
                    &packed,
                    BufferUsages::STORAGE | BufferUsages::COPY_DST,
                )?;
                let table = Arc::new(Table { buffer, rows: members.len() });
                let mut known = HashMap::new();
                for (m, row) in members {
                    let first = template.base(name, &requested[m].1)?;
                    let selected = kind.select(&fields[m], variants)?;
                    let mut images = vec![];
                    let mut set = vec![];
                    for s in &kind.slots {
                        let tex = match kind.image(&fields[m], &s.name) {
                            Image::Page(_) if scene.kept => &Image::Black,
                            tex => tex,
                        };
                        images.push(tex.clone());
                        set.push(textures.bind(gpu, tex, s.view)?);
                    }
                    let group = *known.entry(set).or_insert_with_key(|set| {
                        groups.push(kind.group(device, &table.buffer, textures, set));
                        groups.len() - 1
                    });
                    bound[m] = Some(Bound {
                        base: first,
                        table: table.clone(),
                        textures: images,
                        kind: first + selected,
                        row,
                        group,
                        levels: kind.levels(&fields[m]),
                    });
                }
            }
            if partial {
                rows::order(name, scene, &kept, &mut bound, &mut groups, start);
            }
        }
        gpu.check()?;
        Ok(Self { bound, groups, ..template.clone() })
    }
    pub(super) fn base(&self, name: &str, constants: &[(String, f64)]) -> Result<usize> {
        let find = |values: &[(String, f64)]| {
            self.kinds.iter().position(|k| k.base && k.name == name && k.constants == values)
        };
        find(constants).or_else(|| find(&[])).ok_or_else(|| unloaded(name))
    }
    /// Declare the pipelines for `kinds`. Those that all targets have in common are in `shared`.
    fn draft(
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        (samples, format, extra): TargetKey,
        kinds: Vec<Kind>,
        shared: Option<&Materials>,
        list: &mut Pipelines,
    ) -> Result<Draft> {
        let prefix = format!("{samples} {format:?} {extra:?} ");
        let entries = |group: &BindGroupLayout| {
            let own = kinds.iter().map(|k| (&k.layout, &k.entries));
            let mut all = layouts.entries.iter().map(|(l, e)| (l, e)).chain(own);
            all.find(|(l, _)| *l == group).map(|(_, e)| e.clone()).expect("a layout of the renderer")
        };
        let layout = |groups: &[Option<&BindGroupLayout>]| Fixed {
            raw: gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: groups,
                immediate_size: 0,
            }),
            groups: groups.iter().map(|g| g.map(entries).unwrap_or_default()).collect(),
        };
        let motion_tools = if extra.motion && !extra.polish {
            match shared.and_then(|s| s.motion_tools.clone()) {
                Some(known) => Some(known),
                None => Some(Arc::new(super::motion::Tools::new(gpu, samples)?)),
            }
        } else {
            None
        };
        let mut recipes: Vec<(String, String, Recipe)> = vec![];
        let mut add = |name: String, file: &str, recipe: Recipe| -> Result<()> {
            recipes.push((format!("{prefix}{name}"), file.to_owned(), recipe));
            Ok(())
        };
        let shadow_state = || Some(depth_state(SHADOW, true, true));
        let screen = Recipe {
            layout: layout(&[]),
            vertex: "vs",
            buffers: 0,
            pixel: "fs",
            fragment: match format {
                OUTPUT => &[OUTPUT],
                LIGHT => &[LIGHT],
                CLEAR_LIGHT => &[CLEAR_LIGHT],
                _ => &[SCREEN],
            },
            clips: false,
            blend: None,
            writes: ColorWrites::ALL,
            cull: None,
            depth: None,
            samples: 1,
            constants: Vec::new(),
        };
        // As Godot: what is added counts its alpha twice, what is mixed once.
        let premade = |alpha: BlendFactor, dest: BlendFactor| {
            let part = |src_factor| BlendComponent { src_factor, dst_factor: dest, operation: BlendOperation::Add };
            Some(BlendState { color: part(BlendFactor::SrcAlpha), alpha: part(alpha) })
        };
        let light = holds_light(format);
        for kind in &kinds {
            let s = &kind.state;
            if light {
                super::range::check(kind)?;
            }
            let mut used = vec![Some(&layouts.frame), Some(&kind.layout), Some(layouts.light(extra))];
            let polish = extra.polish && s.pass == crate::Pass::Opaque;
            if polish {
                used.push(Some(&layouts.polish));
            } else if s.early {
                used.push(Some(&layouts.early));
            } else if s.reads_scene {
                used.push(Some(&layouts.scene));
            }
            let scene = if polish {
                3
            } else if s.early || s.reads_scene {
                2
            } else {
                0
            };
            let shared = 10 + usize::from(extra.rooms) + usize::from(extra.cover) + scene;
            check_textures(&gpu.device, &kind.name, kind.slots.len(), shared)?;
            let mut constants = kind.constants.clone();
            let mut tell = |wanted: bool, name: &str, value| {
                if wanted && kind.module.overrides.iter().any(|(_, o)| o.name.as_deref() == Some(name)) {
                    constants.push((name.to_owned(), value));
                }
            };
            tell(kind.cell_fade, "CELL_FADE", 1.);
            tell(light, "SCENE_LIGHT", 1.);
            tell(extra.sides, "SKY_SIDES", 1.);
            tell(extra.smoke, "SMOKE", 1.);
            tell(extra.rooms, "ROOMS", 1.);
            tell(extra.rooms_come, "ROOMS_COME", 1.);
            tell(extra.cover, "COVER", 1.);
            tell(polish, "POLISH", 1.);
            tell(extra.polish_fine, "POLISH_FINE", 1.);
            tell(extra.rays != 0, "RAYS", f64::from(extra.rays));
            tell(extra.probes > 0, "PROBES", f64::from(extra.probes));
            tell(extra.occlusion, "OCCLUDED", if s.pass == crate::Pass::Opaque { 1. } else { 2. });
            tell(extra.air, "AIR", if s.blend == Blend::Add { 2. } else { 1. });
            let has = |entry: &str| kind.module.entry_points.iter().any(|e| e.name == entry);
            // Without a hole there is nothing to look for.
            let holes = extra.holes && s.own_shadow && has("fs_held");
            let color = Recipe {
                layout: layout(&used),
                buffers: 2,
                pixel: if holes { "fs_held" } else { "fs" },
                blend: match s.blend {
                    Blend::None => None,
                    Blend::Add => premade(BlendFactor::SrcAlpha, BlendFactor::One),
                    Blend::Mix => premade(BlendFactor::One, BlendFactor::OneMinusSrcAlpha),
                },
                cull: match s.cull {
                    Cull::Front => Some(Face::Front),
                    Cull::Back => Some(Face::Back),
                    Cull::None => None,
                },
                depth: Some(depth_state(DEPTH, s.depth == Depth::Write, s.depth != Depth::None)),
                samples,
                constants,
                ..screen.clone()
            };
            let name = kind.name.as_str();
            if polish {
                let depth = DepthStencilState {
                    depth_compare: Some(CompareFunction::Equal),
                    ..depth_state(DEPTH, false, true)
                };
                let mut second = Recipe { depth: Some(depth), ..color };
                if extra.rays == 1 {
                    second.fragment = &[HALF];
                }
                if kind.module.overrides.iter().any(|(_, o)| o.name.as_deref() == Some("EVERY_LIGHT")) {
                    add(format!("{} plain", kind.label), name, plain(second.clone()))?;
                }
                add(kind.label.clone(), name, second)?;
                continue;
            }
            match s.pass {
                crate::Pass::Post => {
                    let used = [Some(&layouts.frame), Some(&kind.layout), None, Some(&layouts.early)];
                    let mut constants = kind.constants.clone();
                    if is_clear(format) {
                        constants.push(("PRESERVE_ALPHA".to_owned(), 1.));
                    }
                    if light {
                        constants.extend(["SCENE_LIGHT", "AFTER_CURVE"].map(|name| (name.to_owned(), 1.)));
                    }
                    let lens = Recipe { layout: layout(&used), fragment: &[OUTPUT], constants, ..screen.clone() };
                    if s.early {
                        let half = Recipe { pixel: "fs_half", fragment: &[HALF], ..lens.clone() };
                        add(format!("{} early", kind.label), name, half)?;
                        add(format!("{} late", kind.label), name, early(lens.clone()))?;
                    }
                    add(kind.label.clone(), name, lens)?;
                }
                crate::Pass::Sky => {
                    let used = layout(&[Some(&layouts.frame), Some(&kind.layout), Some(layouts.light(extra))]);
                    let sky = Recipe { layout: used, buffers: 0, ..color.clone() };
                    let mut constants = kind.constants.clone();
                    constants.push(("AT_CUBEMAP_PASS".into(), 1.0));
                    let cube = Recipe { fragment: &[OUTPUT], depth: None, samples: 1, constants, ..sky.clone() };
                    add(format!("{} cube", kind.label), name, cube)?;
                    let depth = Some(depth_state(DEPTH, false, true));
                    add(kind.label.clone(), name, Recipe { depth, cull: None, ..sky })?;
                }
                _ => {
                    if let Some(tools) = &motion_tools {
                        let mut groups = used[..3].to_vec();
                        groups.push(Some(&tools.surface[usize::from(s.reads_scene)]));
                        // These pairs always take the ordinary shader path, with no bundled stages.
                        let raw = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
                            label: Some("motion"),
                            bind_group_layouts: &groups,
                            immediate_size: 0,
                        });
                        let mut depth = depth_state(DEPTH, false, s.depth != Depth::None);
                        if s.depth == Depth::Write {
                            depth.depth_compare = Some(CompareFunction::Equal);
                        }
                        // What is painted over the picture moves with what it covers. It only adds its rejection.
                        let most = BlendComponent {
                            src_factor: BlendFactor::One,
                            dst_factor: BlendFactor::One,
                            operation: BlendOperation::Max,
                        };
                        let paints = s.paints();
                        // Glass that lets most through has an alpha of zero here. It keeps the motion behind it.
                        let over = BlendComponent {
                            src_factor: BlendFactor::One,
                            dst_factor: BlendFactor::OneMinusSrcAlpha,
                            operation: BlendOperation::Add,
                        };
                        let part = if paints { most } else { over };
                        let motion = Recipe {
                            layout: Fixed { raw, groups: Arc::default() },
                            buffers: 3,
                            pixel: "fs",
                            fragment: &[HALF],
                            blend: (paints || s.blend != Blend::None)
                                .then_some(BlendState { color: part, alpha: part }),
                            writes: if paints { ColorWrites::BLUE } else { ColorWrites::ALL },
                            depth: Some(depth),
                            ..color.clone()
                        };
                        add(format!("{} motion", kind.label), &format!("motion/{name}"), motion)?;
                    }
                    if s.own_shadow {
                        let used = layout(&[Some(&layouts.frame), Some(&kind.layout)]);
                        // Half a thing has half a shadow.
                        let cut = s.cuts || kind.constants.iter().any(|(name, _)| name == "CUT_AWAY");
                        let shadow = Recipe {
                            layout: used,
                            vertex: if cut { "vs_cut" } else { "vs_shadow" },
                            pixel: "fs_cut",
                            clips: cut,
                            fragment: &[],
                            blend: None,
                            depth: shadow_state(),
                            samples: 1,
                            ..color.clone()
                        };
                        if shadow.cull.is_some() {
                            add(format!("{} two-sided", kind.label), name, Recipe { cull: None, ..shadow.clone() })?;
                        }
                        if extra.occlusion && s.depth == Depth::Write {
                            let depth = Some(depth_state(DEPTH, true, true));
                            add(format!("{} depth", kind.label), name, Recipe { depth, ..shadow.clone() })?;
                        }
                        add(format!("{} shadow", kind.label), name, shadow)?;
                    }
                    if s.half {
                        let pixel = if has("fs_half") { "fs_half" } else { "fs" };
                        let mut half =
                            Recipe { pixel, fragment: &[HALF], blend: None, depth: None, samples: 1, ..color.clone() };
                        if has("fs_between") {
                            let between = Recipe { pixel: "fs_between", ..half.clone() };
                            add(format!("{} between", kind.label), name, between)?;
                        }
                        if s.reads_depth {
                            half.layout = layout(&[used[0], used[1], used[2], Some(&layouts.depths)]);
                        }
                        add(format!("{} half", kind.label), name, half)?;
                        if has("fs_over") {
                            let over = Recipe { pixel: "fs_over", ..color.clone() };
                            if s.covers && s.reads_depth {
                                let paint = Recipe { depth: None, samples: 1, ..over.clone() };
                                add(format!("{} paint", kind.label), name, paint)?;
                            }
                            add(format!("{} over", kind.label), name, over)?;
                        }
                    }
                    if s.early {
                        let half = Recipe {
                            layout: layout(&used[..3]),
                            pixel: "fs_half",
                            fragment: &[HALF, HALF],
                            samples: 1,
                            ..color.clone()
                        };
                        add(format!("{} early", kind.label), name, half)?;
                        add(format!("{} late", kind.label), name, early(color.clone()))?;
                    }
                    if kind.module.overrides.iter().any(|(_, o)| o.name.as_deref() == Some("EVERY_LIGHT")) {
                        add(format!("{} plain", kind.label), name, plain(color.clone()))?;
                    }
                    add(kind.label.clone(), name, color)?;
                }
            }
        }
        let plain = Recipe {
            layout: layout(&[Some(&layouts.frame)]),
            buffers: 1,
            fragment: &[],
            cull: Some(Face::Back),
            depth: shadow_state(),
            ..screen.clone()
        };
        if extra.occlusion && shared.is_none_or(|s| s.plain_depth.is_none()) {
            let plain = Recipe { depth: Some(depth_state(DEPTH, true, true)), ..plain.clone() };
            add("depth front".into(), "shadow", Recipe { cull: Some(Face::Front), ..plain.clone() })?;
            add("depth both".into(), "shadow", Recipe { cull: None, ..plain.clone() })?;
            add("depth".into(), "shadow", plain)?;
        }
        if shared.is_none() {
            add("shadow front".into(), "shadow", Recipe { cull: Some(Face::Front), ..plain.clone() })?;
            add("shadow both".into(), "shadow", Recipe { cull: None, ..plain.clone() })?;
            add("shadow".into(), "shadow", plain)?;
            let over = Recipe {
                layout: layout(&[Some(&layouts.scene)]),
                blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                depth: Some(depth_state(DEPTH, false, false)),
                samples,
                constants: if light { vec![("SCENE_LIGHT".into(), 1.)] } else { vec![] },
                ..screen.clone()
            };
            add("upsample".into(), "upsample", over)?;
        }
        let once = shared.is_none().then(|| {
            [
                ("blur", format, &layouts.blur),
                ("halo", HALF, &layouts.blur),
                ("halo next", HALF, &layouts.blur),
                ("copy_depth", TextureFormat::R32Float, &layouts.depth[usize::from(samples == 1)]),
                ("nearest", TextureFormat::R32Float, &layouts.nearest),
            ]
        });
        let sparse = kinds.iter().any(|kind| kind.state.half && kind.state.reads_depth)
            && shared.is_none_or(|s| s.sparse_depth.is_none());
        let sparse = sparse.then_some(("copy_depth sparse", TextureFormat::R32Float, &layouts.sparse));
        for (name, format, group) in once.into_iter().flatten().chain(sparse) {
            let fixed = layout(&[Some(group)]).raw;
            let path = shaders.join(name.split(' ').next().unwrap_or(name)).with_extension("wgsl");
            let constants: &[_] = if light && name == "halo" { &[("SCENE_LIGHT", 1.)] } else { &[] };
            let entry = match name {
                "copy_depth" if samples == 1 => "fs_single",
                "copy_depth sparse" => "fs_sparse",
                "halo next" => "fs_next",
                _ => "fs",
            };
            list.declare(&format!("{prefix}{name}"), path, move |d, module, cache| {
                Pipeline::Render(d.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(name),
                    layout: Some(&fixed),
                    vertex: VertexState {
                        module,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module,
                        entry_point: Some(entry),
                        compilation_options: PipelineCompilationOptions { constants, ..Default::default() },
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache,
                }))
            })?;
        }
        if shared.is_none() {
            for (name, group) in [("unpack", &layouts.unpack), ("halve", &layouts.halve), ("blur", &layouts.soften)] {
                let fixed = layout(&[Some(group)]).raw;
                list.declare(
                    &format!("{prefix}reflection {name}"),
                    shaders.join("reflection.wgsl"),
                    move |d, module, cache| {
                        Pipeline::Compute(d.create_compute_pipeline(&ComputePipelineDescriptor {
                            label: Some(name),
                            layout: Some(&fixed),
                            module,
                            entry_point: Some(name),
                            compilation_options: Default::default(),
                            cache,
                        }))
                    },
                )?;
            }
        }
        // Variants of a shader are kinds with the same file.
        let files: HashMap<_, _> = kinds.iter().map(|kind| (kind.name.as_str(), kind)).collect();
        let parts = jobs::map(&Vec::from_iter(files), |(file, kind)| {
            let own = recipes.iter().filter(|(_, of, _)| of == file).map(|(.., recipe)| recipe.constants.as_slice());
            // Build the regular and repeated passes from the same surface maps.
            // Both must agree on coverage before applying invariant positioning.
            let biased;
            let kind = if extra.temporal
                && matches!(kind.state.pass, crate::Pass::Opaque | crate::Pass::Transparent)
                && let Some((text, module)) = super::temporal::maps(&kind.name, &kind.text)?
            {
                biased = Kind { text: Arc::new(text), module: Arc::new(module), ..(*kind).clone() };
                &biased
            } else {
                *kind
            };
            let ordinary = Part::new(gpu, shaders, kind, &Vec::from_iter(own), extra.invariant)?;
            let mut made = vec![ordinary];
            if motion_tools.is_some() {
                let name = format!("motion/{file}");
                let own =
                    recipes.iter().filter(|(_, of, _)| *of == name).map(|(.., recipe)| recipe.constants.as_slice());
                let pipelines: Vec<_> = own.collect();
                if !pipelines.is_empty() {
                    let mut paired = (*kind).clone();
                    paired.module = Arc::new(
                        super::motion::shader::motion(
                            &kind.text,
                            kind.state.blend,
                            kind.state.reads_scene,
                            kind.state.paints(),
                        )
                        .map_err(|error| error.at(*file, 0))?,
                    );
                    let mut part = Part::new(gpu, shaders, &paired, &pipelines, true)?;
                    part.file = name;
                    made.push(part);
                }
            }
            Ok(made)
        });
        let parts = parts.into_iter().collect::<Result<Vec<_>>>()?.into_iter().flatten().collect();
        Ok(Draft { prefix, kinds, parts, recipes, motion_tools })
    }
}
/// A shader without what the pipelines of one target leave out.
struct Part {
    file: String,
    /// If it can be part of a bundle, see `Kind::declared`. Only a Mac makes those.
    bundle: Option<(naga::Module, ModuleInfo)>,
    shader: ShaderModule,
    #[cfg(test)]
    functions: Vec<String>,
}
impl Part {
    fn new(gpu: &Gpu, shaders: &Path, kind: &Kind, pipelines: &[&[(String, f64)]], invariant: bool) -> Result<Self> {
        let path = || file_of(shaders, &kind.name).display().to_string();
        let mut module = agentengine_gpu::settled(&kind.module, pipelines);
        if invariant {
            super::motion::repeat::positions(&mut module)?;
        }
        #[cfg(test)]
        let functions = module.functions.iter().filter_map(|(_, f)| f.name.clone()).collect();
        let (shader, bundle) = if !invariant && kind.declared && gpu.features.contains(Features::PASSTHROUGH_SHADERS) {
            let info = naga::valid::Validator::new(Default::default(), naga::valid::Capabilities::all())
                .validate(&module)
                .map_err(|e| Fault::new(e.emit_to_string("")).at(path(), 0))?;
            (gpu.module(&kind.name, module.clone()), Some((module, info)))
        } else {
            (gpu.module(&kind.name, module), None)
        };
        gpu.check().map_err(|e| e.at(path(), 0))?;
        Ok(Self {
            file: kind.name.clone(),
            bundle,
            shader,
            #[cfg(test)]
            functions,
        })
    }
}
/// The pipelines of one target before they are compiled.
struct Draft {
    motion_tools: Option<Arc<super::motion::Tools>>,
    prefix: String,
    kinds: Vec<Kind>,
    parts: Vec<Part>,
    recipes: Vec<(String, String, Recipe)>,
}
impl Draft {
    fn part(&self, file: &str) -> Option<&Part> {
        self.parts.iter().find(|part| part.file == file)
    }
    /// Without those of shaders that must not be part of a bundle.
    fn stages(&self) -> impl Iterator<Item = Stage<'_>> {
        let stages = self.recipes.iter().filter_map(|(_, file, recipe)| {
            let (module, info) = self.part(file)?.bundle.as_ref()?;
            Some(recipe.stages(module, info))
        });
        stages.flatten()
    }
    /// `ready` has the entries for the stages of all drafts, in order.
    fn declare(
        &self,
        shaders: &Path,
        list: &mut Pipelines,
        mut ready: Option<&mut impl Iterator<Item = Entry>>,
    ) -> Result<()> {
        for (name, file, recipe) in &self.recipes {
            let path = file_of(shaders, file);
            let recipe = recipe.clone();
            if let Some(part) = self.part(file) {
                let count = 1 + usize::from(recipe.pixels());
                let ready = ready.as_mut().filter(|_| part.bundle.is_some()).map(|all| all.take(count).collect());
                list.declare_bundled(name, path, &part.shader, ready, move |d, m, ready, c| {
                    recipe.build(d, m, ready, c)
                })?;
            } else {
                list.declare(name, path, move |d, m, c| recipe.build(d, m, None, c))?;
            }
        }
        Ok(())
    }
    fn finish(self, list: &Pipelines, shared: Option<&Materials>) -> Result<Materials> {
        let Self { prefix, kinds, .. } = self;
        let render = |name: &str| match list.get(&format!("{prefix}{name}")) {
            Ok(Pipeline::Render(p)) => Ok(p.clone()),
            Ok(_) => Err(Fault::new(format!("{name} is not a render pipeline"))),
            Err(e) => Err(e),
        };
        let compute = |name: &str| match list.get(&format!("{prefix}{name}")) {
            Ok(Pipeline::Compute(p)) => Ok(p.clone()),
            Ok(_) => Err(Fault::new(format!("{name} is not a compute pipeline"))),
            Err(e) => Err(e),
        };
        Ok(Materials {
            motion: if self.motion_tools.is_some() {
                kinds.iter().map(|k| render(&format!("{} motion", k.label)).ok()).collect()
            } else {
                vec![]
            },
            motion_tools: self.motion_tools,
            color: kinds.iter().map(|k| render(&k.label).ok()).collect(),
            plain: kinds.iter().map(|k| render(&format!("{} plain", k.label)).ok()).collect(),
            two_sided: kinds.iter().map(|k| render(&format!("{} two-sided", k.label)).ok()).collect(),
            shadow: kinds.iter().map(|k| render(&format!("{} shadow", k.label)).ok()).collect(),
            half: kinds.iter().map(|k| render(&format!("{} half", k.label)).ok()).collect(),
            over: kinds.iter().map(|k| render(&format!("{} over", k.label)).ok()).collect(),
            between: kinds.iter().map(|k| render(&format!("{} between", k.label)).ok()).collect(),
            paint: kinds.iter().map(|k| render(&format!("{} paint", k.label)).ok()).collect(),
            early: kinds
                .iter()
                .map(|k| {
                    let part = |part| render(&format!("{} {part}", k.label)).ok();
                    Some([part("early")?, part("late")?])
                })
                .collect(),
            plain_shadow: match shared {
                Some(s) => s.plain_shadow.clone(),
                None => [render("shadow")?, render("shadow front")?, render("shadow both")?],
            },
            depth: kinds.iter().map(|k| render(&format!("{} depth", k.label)).ok()).collect(),
            plain_depth: match shared.and_then(|s| s.plain_depth.clone()) {
                Some(known) => Some(known),
                None => ["depth", "depth front", "depth both"]
                    .map(|name| render(name).ok())
                    .into_iter()
                    .collect::<Option<Vec<_>>>()
                    .and_then(|all| all.try_into().ok()),
            },
            upsample: match shared {
                Some(s) => s.upsample.clone(),
                None => render("upsample")?,
            },
            cube: kinds.iter().map(|k| render(&format!("{} cube", k.label)).ok()).collect(),
            blur: match shared {
                Some(s) => s.blur.clone(),
                None => render("blur")?,
            },
            halo: match shared {
                Some(s) => s.halo.clone(),
                None => [render("halo")?, render("halo next")?],
            },
            copy_depth: match shared {
                Some(s) => s.copy_depth.clone(),
                None => render("copy_depth")?,
            },
            nearest: match shared {
                Some(s) => s.nearest.clone(),
                None => render("nearest")?,
            },
            sparse_depth: match shared.and_then(|s| s.sparse_depth.clone()) {
                Some(known) => Some(known),
                None => render("copy_depth sparse").ok(),
            },
            unpack: match shared {
                Some(s) => s.unpack.clone(),
                None => compute("reflection unpack")?,
            },
            halve: match shared {
                Some(s) => s.halve.clone(),
                None => compute("reflection halve")?,
            },
            soften: match shared {
                Some(s) => s.soften.clone(),
                None => compute("reflection blur")?,
            },
            kinds: Arc::new(kinds),
            bound: vec![],
            groups: vec![],
        })
    }
}

mod uploads;
pub(super) use uploads::Textures;

fn needs_decode(gpu: &Gpu, format: Format) -> bool {
    match format {
        Format::Astc4 | Format::Astc6 => !gpu.supports_astc(),
        Format::Bc3 | Format::Bc5 | Format::Bc7 => !gpu.supports_bc(),
        _ => false,
    }
}
fn format_of(format: Format) -> TextureFormat {
    match format {
        Format::R8 => TextureFormat::R8Unorm,
        Format::Rg8 => TextureFormat::Rg8Unorm,
        Format::Rgba8 => TextureFormat::Rgba8Unorm,
        Format::Srgb8 => TextureFormat::Rgba8UnormSrgb,
        Format::R32Float => TextureFormat::R32Float,
        Format::Rg32Float => TextureFormat::Rg32Float,
        Format::Rgba16Float => TextureFormat::Rgba16Float,
        Format::Rgba32Float => TextureFormat::Rgba32Float,
        Format::Bc3 => TextureFormat::Bc3RgbaUnorm,
        Format::Bc5 => TextureFormat::Bc5RgUnorm,
        Format::Bc7 => TextureFormat::Bc7RgbaUnorm,
        Format::Astc4 => TextureFormat::Astc { block: AstcBlock::B4x4, channel: AstcChannel::Unorm },
        Format::Astc6 => TextureFormat::Astc { block: AstcBlock::B6x6, channel: AstcChannel::Unorm },
    }
}
/// The texels as RGBA8, for a graphics card that cannot read blocks.
#[cfg(not(feature = "models"))]
fn unblocked(p: &Pixels, _: u32) -> Result<Vec<u8>> {
    Err(Fault::new(format!("This graphics card cannot read {:?} blocks", p.format))
        .fix("Export uncompressed pictures for this system or turn on the feature `models`"))
}
#[cfg(feature = "models")]
fn unblocked(p: &Pixels, levels: u32) -> Result<Vec<u8>> {
    Ok(p.rgba8(levels)?.into_owned())
}
fn upload(gpu: &Gpu, t: &Image, view: TextureViewDimension) -> Result<TextureView> {
    let layers = if matches!(view, TextureViewDimension::Cube | TextureViewDimension::CubeArray) { 6 } else { 1 };
    let value = if matches!(t, Image::Black) { 0 } else { 255 };
    let fallback = [value, value, value, 255].repeat(layers);
    let mut levels = 1;
    let plain;
    let (size, format, bytes) = match t {
        Image::White | Image::Black => ([1, 1, layers as u32], TextureFormat::Rgba8Unorm, fallback.as_slice()),
        Image::Target(size) | Image::Page(size) => {
            if view != TextureViewDimension::D2
                || size.iter().any(|&n| n == 0 || n > gpu.device.limits().max_texture_dimension_2d)
            {
                return Err(Fault::new("Invalid view texture"));
            }
            let t = agentengine_gpu::texture(
                &gpu.device,
                "view",
                Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                OUTPUT,
                1,
                TextureUsages::TEXTURE_BINDING
                    | TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::COPY_DST
                    | TextureUsages::COPY_SRC,
            );
            gpu.check()?;
            return Ok(t.create_view(&Default::default()));
        }
        Image::Image(p) | Image::Mipmapped(p, _) => {
            if let Image::Mipmapped(_, n) = t {
                levels = *n
            }
            let expected = match p.kind {
                TextureKind::D2 => TextureViewDimension::D2,
                TextureKind::D3 => TextureViewDimension::D3,
                TextureKind::Array => TextureViewDimension::D2Array,
                TextureKind::Cube => TextureViewDimension::Cube,
            };
            if expected != view {
                return Err(Fault::new("Incompatible texture dimension"));
            }
            if p.kind == TextureKind::D2 {
                Textures::bytes(gpu, t)?;
            } else {
                p.check(levels)?;
                let limits = gpu.device.limits();
                let [w, h, d] = p.size;
                let fits = if p.kind == TextureKind::D3 {
                    w.max(h).max(d) <= limits.max_texture_dimension_3d
                } else {
                    w.max(h) <= limits.max_texture_dimension_2d && d <= limits.max_texture_array_layers
                };
                if !fits {
                    return Err(Fault::new("Texture exceeds the graphics card limits")
                        .fix("Use a smaller image or fewer layers"));
                }
            }
            if needs_decode(gpu, p.format) {
                plain = unblocked(p, levels)?;
                (p.size, TextureFormat::Rgba8Unorm, plain.as_slice())
            } else {
                (p.size, format_of(p.format), p.bytes.as_slice())
            }
        }
    };
    let [width, height, depth_or_array_layers] = size;
    let dimension = if view == TextureViewDimension::D3 { TextureDimension::D3 } else { TextureDimension::D2 };
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &TextureDescriptor {
            label: Some("material texture"),
            size: Extent3d { width, height, depth_or_array_layers },
            mip_level_count: levels,
            sample_count: 1,
            dimension,
            format,
            usage: TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        util::TextureDataOrder::LayerMajor,
        bytes,
    );
    gpu.check()?;
    Ok(texture.create_view(&TextureViewDescriptor { dimension: Some(view), ..Default::default() }))
}

#[derive(Default)]
pub(super) struct Programs {
    pub sealed: bool,
    pub cell_fade: bool,
    sources: HashMap<String, Kind>,
    /// All of the game. Each surface is anticipated.
    pub functions: Arc<[Function]>,
    /// General pipelines for things that can appear after a view has loaded.
    anticipated: Vec<String>,
    pub(super) loaded: HashMap<TargetKey, Materials>,
    /// Made with the first target that needs it.
    pub occlusion: Option<Arc<super::occlusion::Tools>>,
    /// See `air::variant`.
    pub air: [Option<Arc<super::air::Tools>>; 4],
    pub cloud_shadow: Option<RenderPipeline>,
    pub smooth: Option<Arc<super::smooth::Tools>>,
    pub enlarge: Option<Arc<super::enlarge::Tools>>,
    /// Of all screen functions, for every number of samples.
    pub screens: Option<Arc<super::screen::Screens>>,
    pub bloom: Option<Arc<super::bloom::Tools>>,
    pub mirrors: Option<Box<super::mirrors::Tools>>,
    pub focus: super::focus::Made,
}
type Constants = Vec<(String, f64)>;
type ShaderRecipe = (String, Constants);
/// Capture only the world pipeline recipes before page-specific shaders are added.
#[derive(Clone, Default)]
pub(super) struct Recipes(Vec<(TextureFormat, Extra, Vec<ShaderRecipe>)>);

fn unloaded(shader: &str) -> Fault {
    Fault::new(format!("Unloaded shader {shader} in play"))
        .fix("Give the registry that holds it to Renderer::preload before finish_loading.")
}

impl Programs {
    pub fn recipes(&self, samples: u32) -> Recipes {
        Recipes(
            self.loaded
                .iter()
                .filter(|((n, ..), _)| *n == samples)
                .map(|((_, format, extra), material)| {
                    (
                        *format,
                        *extra,
                        material
                            .kinds
                            .iter()
                            .filter(|k| k.base)
                            .map(|k| (k.name.clone(), k.constants.clone()))
                            .collect(),
                    )
                })
                .collect(),
        )
    }
    /// Share the reflected shader modules and existing page pipelines with a worker.
    pub fn for_samples(&self, samples: u32) -> Self {
        Self {
            sealed: false,
            cell_fade: self.cell_fade,
            occlusion: self.occlusion.clone(),
            air: self.air.clone(),
            cloud_shadow: self.cloud_shadow.clone(),
            smooth: self.smooth.clone(),
            enlarge: self.enlarge.clone(),
            screens: self.screens.clone(),
            bloom: self.bloom.clone(),
            mirrors: self.mirrors.clone(),
            focus: self.focus.for_samples(samples),
            sources: self.sources.clone(),
            functions: self.functions.clone(),
            anticipated: self.anticipated.clone(),
            loaded: self
                .loaded
                .iter()
                .filter(|((count, ..), _)| *count == samples)
                .map(|(key, m)| (*key, m.clone()))
                .collect(),
        }
    }
    pub fn build(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        samples: u32,
        recipes: Recipes,
    ) -> Result<()> {
        for (format, extra, kinds) in recipes.0 {
            let requested = kinds.iter().map(|(name, values)| (name.as_str(), values.clone())).collect::<Vec<_>>();
            let key = (samples, format, extra);
            self.ensure(gpu, shaders, layouts, key, &requested)?;
            if extra.polish {
                continue;
            }
            self.build_shutter(gpu, shaders, key)?;
            if self.focus.has_format(format) {
                self.focus(gpu, shaders, layouts, key, None)?;
            }
        }
        Ok(())
    }
    pub fn install(&mut self, compiled: Self) {
        self.loaded.extend(compiled.loaded);
        self.occlusion = self.occlusion.take().or(compiled.occlusion);
        for (own, new) in self.air.iter_mut().zip(compiled.air) {
            *own = own.take().or(new);
        }
        self.cloud_shadow = self.cloud_shadow.take().or(compiled.cloud_shadow);
        self.smooth = self.smooth.take().or(compiled.smooth);
        self.enlarge = self.enlarge.take().or(compiled.enlarge);
        self.screens = self.screens.take().or(compiled.screens);
        self.bloom = self.bloom.take().or(compiled.bloom);
        self.mirrors = self.mirrors.take().or(compiled.mirrors);
        self.focus.install(compiled.focus);
    }
    /// Whether a view in the range of the scene has its pipelines.
    pub fn hold_light(&self, samples: u32) -> bool {
        self.loaded.keys().any(|(count, format, _)| *count == samples && holds_light(*format))
    }
    pub fn count(&self) -> usize {
        let one = usize::from;
        let tools = 4 * one(self.occlusion.is_some())
            + 2 * self.air.iter().flatten().count()
            + one(self.cloud_shadow.is_some())
            + 4 * one(self.smooth.is_some())
            + one(self.enlarge.is_some())
            + self.screens.as_ref().map_or(0, |screens| screens.count())
            + 3 * one(self.bloom.is_some())
            + self.mirrors.as_ref().map_or(0, |tools| tools.count())
            + self.focus.count();
        let targets = self.loaded.iter().map(|((.., extra), m)| {
            usize::from(!extra.polish)
                * (9 + 3 * usize::from(m.plain_depth.is_some()) + usize::from(m.sparse_depth.is_some()))
                + m.depth.iter().flatten().count()
                + m.two_sided.iter().flatten().count()
                + m.color.iter().flatten().count()
                + m.motion.iter().flatten().count()
                + super::motion::Tools::COUNT * one(m.motion_tools.is_some())
                + m.plain.iter().flatten().count()
                + m.shadow.iter().flatten().count()
                + m.cube.iter().flatten().count()
                + m.half.iter().chain(&m.between).chain(&m.over).chain(&m.paint).flatten().count()
                + 2 * m.early.iter().flatten().count()
        });
        tools + targets.sum::<usize>()
    }
    /// A number for the text of a shader.
    pub fn hash(&mut self, gpu: &Gpu, shaders: &Path, shader: &str) -> Result<u64> {
        self.sources(gpu, shaders, &[shader], None)?;
        let kind = &self.sources[shader];
        Ok(*kind.hash.get_or_init(|| super::probes::hash(kind.text.as_bytes())))
    }
    pub fn anticipate(&mut self, gpu: &Gpu, shaders: &Path, name: &str) -> Result<()> {
        if !self.anticipated.iter().any(|n| n == name) {
            if self.sealed {
                return Err(unloaded(name));
            }
            self.sources(gpu, shaders, &[name], None)?;
            self.anticipated.push(name.to_owned());
        }
        Ok(())
    }
    pub fn set_functions(&mut self, all: Vec<Function>) -> Result<()> {
        Function::check_all(&all)?;
        self.functions = all.into();
        Ok(())
    }
    /// Those that came since the last target was made. Nobody has to know which ones a scene uses.
    fn anticipate_functions(&mut self, gpu: &Gpu, shaders: &Path) -> Result<()> {
        if !self.sealed {
            self.screens(gpu, shaders)?;
            for function in self.functions.clone().iter().filter(|function| !function.is_screen()) {
                self.anticipate(gpu, shaders, &Function::shader(function.name()))?;
            }
        }
        Ok(())
    }
    fn sources(&mut self, gpu: &Gpu, shaders: &Path, names: &[&str], registry: Option<&crate::Shaders>) -> Result<()> {
        let missing: Vec<_> = names.iter().copied().filter(|name| !self.sources.contains_key(*name)).collect();
        if self.sealed && !missing.is_empty() {
            return Err(unloaded(missing[0]));
        }
        let missing: std::collections::BTreeSet<_> = missing.into_iter().collect();
        for k in jobs::map(&Vec::from_iter(missing), |name| {
            Kind::new(gpu, shaders, name, registry.and_then(|r| r.get(name)), &self.functions)
        }) {
            let kind = k?;
            self.sources.insert(kind.name.clone(), kind);
        }
        Ok(())
    }
    pub fn preload(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        skins: &mut super::skin::Skins,
        sets: &[(super::Quality, &crate::Preload)],
    ) -> Result<Recipes> {
        self.anticipate_functions(gpu, shaders)?;
        let mut targets: Vec<(TargetKey, Vec<ShaderRecipe>)> = vec![];
        let mut first = None;
        for (quality, set) in sets {
            let registry: Vec<_> = set.shaders.iter().map(|(name, _)| name).collect();
            self.sources(gpu, shaders, &registry, Some(set.shaders))?;
            let (_, format, extra) = target(quality, &Default::default());
            let mut own = Vec::new();
            // A view may have two drawings. Decide here whether it needs a target even
            // without materials, since the air alone can make a picture.
            let mut add = |format, extra: Extra, recipes: Vec<ShaderRecipe>, cloud_shadows| {
                if !recipes.is_empty() || cloud_shadows || extra.motion {
                    let key = (quality.samples, format, extra);
                    match targets.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, all)) => all.extend_from_slice(&recipes),
                        None => targets.push((key, recipes.clone())),
                    }
                }
                own.push((format, extra, recipes));
            };
            add(format, extra, registry.iter().map(|name| (name.to_string(), vec![])).collect(), false);
            for (scene, view) in &set.scenes {
                self.prepare_clouds(gpu, shaders, view.environment.cloud_shadows)?;
                let camera_layers = view.layers;
                let view = &super::mirrors::with_walls(view);
                let mut assemblies = super::world::assembly::Assemblies::default();
                assemblies.sync(gpu, scene, view.layers, &mut 0)?;
                let scene = Batch::new(scene, view, &Default::default(), assemblies, None);
                skins.prepare(gpu, &scene.meshes)?;
                let names: Vec<_> = scene.materials.iter().map(|m| m.shader()).collect();
                self.sources(gpu, shaders, &names, Some(set.shaders))?;
                let constants =
                    |m: &crate::Material| self.sources[m.shader()].constants(&m.fields().into_iter().collect());
                let recipes = scene.materials.iter().map(|m| (m.shader().to_owned(), constants(m))).collect();
                let (_, format, extra) = target(quality, &view.environment);
                add(format, extra, recipes, view.environment.cloud_shadows);
                for second in super::polish::redraws(gpu, &view.environment, extra) {
                    let marked = super::polish::marked(&scene, camera_layers)
                        .filter(|m| super::polish::eligible(&self.sources[m.shader()]));
                    let shaders = marked.map(|m| (m.shader().to_owned(), constants(m))).collect::<Vec<_>>();
                    if !shaders.is_empty() {
                        add(format, second, shaders, false);
                    }
                }
            }
            first.get_or_insert(Recipes(own));
        }
        let mut open = true;
        for (key, _) in &targets {
            open = self.open(*key)?;
        }
        if !open {
            return Ok(first.unwrap_or_default());
        }
        let missing = targets.iter().map(|(key, recipes)| {
            let requested: Vec<_> = recipes.iter().map(|(name, values)| (name.as_str(), values.clone())).collect();
            (*key, self.missing(*key, &requested))
        });
        // Compile the second draws after their solids so they share the same copy and blur pipelines.
        let (second, missing): (Vec<_>, Vec<_>) = missing.partition(|((.., extra), _)| extra.polish);
        if sets.iter().any(|(quality, _)| quality.smoothing != super::Smoothing::Samples) {
            self.smoothing(gpu, shaders)?;
        }
        if sets.iter().flat_map(|(_, set)| &set.scenes).any(|(_, view)| view.environment.spread().is_some()) {
            self.bloom(gpu, shaders, &layouts.blur)?;
        }
        self.compile(gpu, shaders, layouts, missing)?;
        if !second.is_empty() {
            self.compile(gpu, shaders, layouts, second)?;
        }
        for (quality, set) in sets {
            for (_, view) in &set.scenes {
                let key = target(quality, &view.environment);
                self.shutter(gpu, shaders, key, &view.environment)?;
                if view.environment.focus.is_some() {
                    self.focus(gpu, shaders, layouts, key, None)?;
                }
            }
        }
        Ok(first.unwrap_or_default())
    }
    pub fn reload(&self, gpu: &Gpu, shaders: &Path, layouts: &Layouts) -> Result<Self> {
        let mut out = Self { cell_fade: self.cell_fade, functions: self.functions.clone(), ..Self::default() };
        out.prepare_clouds(gpu, shaders, self.cloud_shadow.is_some())?;
        // A function can be gone since.
        let is_there = |name: &str| {
            Function::named(name).is_none_or(|own| self.functions.iter().any(|f| f.name() == own && !f.is_screen()))
        };
        for name in self.anticipated.iter().filter(|name| is_there(name)) {
            out.anticipate(gpu, shaders, name)?;
        }
        if self.smooth.is_some() {
            out.smoothing(gpu, shaders)?;
        }
        if self.enlarge.is_some() {
            out.enlargement(gpu, shaders)?;
        }
        out.screens(gpu, shaders)?;
        if self.bloom.is_some() {
            out.bloom(gpu, shaders, &layouts.blur)?;
        }
        for (&key, loaded) in &self.loaded {
            let keys = loaded
                .kinds
                .iter()
                .filter(|k| k.base && is_there(&k.name))
                .map(|k| (k.name.as_str(), k.constants.clone()))
                .collect::<Vec<_>>();
            out.sources(gpu, shaders, &keys.iter().map(|k| k.0).collect::<Vec<_>>(), None)?;
            out.ensure(gpu, shaders, layouts, key, &keys)?;
            if key.2.polish {
                continue;
            }
            self.reload_shutter(gpu, shaders, key, &mut out)?;
            if self.focus.has(key) {
                out.focus(gpu, shaders, layouts, key, None)?;
            }
        }
        Ok(out)
    }
    /// The player can change smoothing and a cell may be the first source of a
    /// reflection. Prepare those targets from the current view's complete registry
    /// without allocating a second set of view textures or model buffers. The light
    /// can be another one than that of the view.
    pub(super) fn cell_targets(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        (quality, seen, env): (&super::Quality, &crate::Environment, &crate::Environment),
        multisample: u32,
        mirror: bool,
    ) -> Result<()> {
        let main = target(quality, seen);
        let loaded = self.loaded.get(&main).ok_or_else(|| {
            Fault::new("The map has no loaded view").fix("Load the view before declaring its other targets")
        })?;
        let names: Vec<_> =
            loaded.kinds.iter().filter(|k| k.base && k.constants.is_empty()).map(|k| k.name.clone()).collect();
        let requested = names.iter().map(|n| (n.as_str(), vec![])).collect::<Vec<_>>();
        self.anticipate_functions(gpu, shaders)?;
        self.smoothing(gpu, shaders)?;
        self.prepare_clouds(gpu, shaders, env.cloud_shadows)?;
        if env.spread().is_some() {
            self.bloom(gpu, shaders, &layouts.blur)?;
        }
        let (_, format, extra) = target(quality, env);
        let polished = super::polish::redraws(gpu, env, extra).into_iter().filter_map(|second| {
            // Another cell can be the first one with a polished material. As for ordinary
            // solids, the index names shader families before their parameters are known.
            let drawn = super::polish::quality(seen).map(|fine| (main.0, main.1, super::polish::extra(main.2, fine)));
            let marked = drawn
                .and_then(|key| self.loaded.get(&key))
                .into_iter()
                .flat_map(|m| &*m.kinds)
                .filter(|k| k.base)
                .map(|k| (k.name.clone(), k.constants.clone()));
            let later = self
                .anticipated
                .iter()
                .filter(|name| super::polish::eligible(&self.sources[*name]))
                .map(|name| (name.clone(), Vec::new()));
            let shaders = marked.chain(later).collect::<Vec<_>>();
            (!shaders.is_empty()).then_some((second, shaders))
        });
        let mut polished: Vec<_> = polished.collect();
        // A temporal view has one sample only. Its own light has been loaded with it, but not that of
        // a later cell, nor the second drawing of materials that only a later cell has.
        // The motion overlay may also be requested without reconstruction.
        if extra.temporal {
            let key = (1, format, extra);
            self.ensure(gpu, shaders, layouts, key, &requested)?;
            self.shutter(gpu, shaders, key, env)?;
            if env.focus.is_some() {
                self.focus(gpu, shaders, layouts, key, None)?;
            }
            for (second, used) in &mut polished {
                let requests = used.iter().map(|(name, values)| (name.as_str(), values.clone())).collect::<Vec<_>>();
                self.ensure(gpu, shaders, layouts, (1, format, *second), &requests)?;
                second.temporal = false;
            }
        }
        let extra = Extra { temporal: false, ..extra };
        // A motion diagnostic can be followed immediately by an ordinary
        // picture of the same map. Prepare both keys before sealing it.
        let ordinary = extra.motion.then(|| Extra {
            motion: false,
            invariant: env.mirrors.as_ref().is_some_and(|m| m.screen),
            ..extra
        });
        for (samples, holes) in [(1, false), (multisample, false), (multisample, multisample == 4)] {
            for target in std::iter::once(extra).chain(ordinary) {
                let key = (samples, format, Extra { holes, ..target });
                self.ensure(gpu, shaders, layouts, key, &requested)?;
                self.shutter(gpu, shaders, key, env)?;
                if env.focus.is_some() {
                    self.focus(gpu, shaders, layouts, key, None)?;
                }
            }
            for (second, used) in &polished {
                let requests = used.iter().map(|(name, values)| (name.as_str(), values.clone())).collect::<Vec<_>>();
                self.ensure(gpu, shaders, layouts, (samples, format, Extra { holes, ..*second }), &requests)?;
            }
        }
        if mirror {
            let key = (1, OUTPUT, Extra { sides: extra.sides, cover: extra.cover, ..Default::default() });
            self.ensure(gpu, shaders, layouts, key, &requested)?;
        }
        Ok(())
    }

    pub(super) fn ensure(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        key: TargetKey,
        requested: &[(&str, Vec<(String, f64)>)],
    ) -> Result<()> {
        if !self.open(key)? {
            return Ok(());
        }
        self.anticipate_functions(gpu, shaders)?;
        let missing = self.missing(key, requested);
        self.compile(gpu, shaders, layouts, vec![(key, missing)])
    }
    /// Whether pipelines can still be made. In play a target must be there already.
    fn open(&self, key: TargetKey) -> Result<bool> {
        if self.sealed && !self.loaded.contains_key(&key) {
            let parts = |loaded: &TargetKey| apart(key, *loaded);
            let nearest = self.loaded.keys().map(parts).map(|parts| (parts.len(), parts)).min();
            let what = nearest.map_or_else(|| "sample count".into(), |(_, parts)| parts.join(", "));
            return Err(Fault::new(format!("Unloaded {what} in play")).fix(
                "Give a View and a Quality like these, also with or without a tone, to Renderer::preload_with before \
                 finish_loading, together with a scene that has the materials. Each combination needs its own: air alone and \
                 occlusion alone do not load both, and one grid of probes does not load two.",
            ));
        }
        Ok(!self.sealed)
    }
    fn missing(&self, key: TargetKey, requested: &[(&str, Vec<(String, f64)>)]) -> Vec<Kind> {
        let current = self.loaded.get(&key);
        let mut missing: Vec<Kind> = vec![];
        let general = self.anticipated.iter().filter(|_| !key.2.polish).map(|name| (name.as_str(), &[][..]));
        for (name, values) in requested.iter().map(|(n, v)| (*n, v.as_slice())).chain(general) {
            // A general pipeline is available when travel or quality settings change.
            for constants in [values, &[]] {
                let known = |k: &Kind| k.base && k.name == name && k.constants == constants;
                if current.is_some_and(|m| m.kinds.iter().any(known)) || missing.iter().any(known) {
                    continue;
                }
                let mut kind = self.sources[name].clone();
                kind.cell_fade = self.cell_fade;
                kind.constants = constants.to_vec();
                kind.label = format!("{} {:?}", name, constants);
                missing.push(kind.clone());
                for v in kind.state.variants.iter().map(|v| &v.name).chain(kind.state.defines.keys()) {
                    let mut constants = kind.constants.clone();
                    constants.push((v.clone(), 1.));
                    missing.push(Kind { label: format!("{} {v}", kind.label), constants, base: false, ..kind.clone() });
                }
            }
        }
        missing
    }
    /// All at once: the libraries share what the targets have in common, and no target waits
    /// for the slowest pipeline of another one.
    fn compile(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        missing: Vec<(TargetKey, Vec<Kind>)>,
    ) -> Result<()> {
        if self.occlusion.is_none() && missing.iter().any(|((.., extra), _)| extra.occlusion) {
            self.occlusion = Some(Arc::new(super::occlusion::Tools::new(gpu, shaders)?));
        }
        for ((.., extra), _) in &missing {
            let tools = &mut self.air[super::air::variant(extra.smoke, extra.cover)];
            if extra.air && tools.is_none() {
                *tools = Some(Arc::new(super::air::Tools::new(gpu, shaders, extra.smoke, extra.cover)?));
            }
        }
        for ((.., extra), kinds) in &missing {
            if extra.rooms {
                super::mirrors::Tools::load(&mut self.mirrors, gpu, shaders, layouts, kinds)?;
            }
        }
        let mut list = Pipelines::default();
        let mut drafts = vec![];
        for (key, kinds) in missing {
            if !kinds.is_empty() || !self.loaded.contains_key(&key) {
                let shared = self.relative(key);
                drafts.push((key, Materials::draft(gpu, shaders, layouts, key, kinds, shared, &mut list)?));
            }
        }
        let stages: Vec<_> = drafts.iter().flat_map(|(_, d)| d.stages()).collect();
        // SAFETY: `Draft::stages` gives only shaders that a registry of the program declared, each
        // with what the validator said about it and the groups of its layout. Their rows are
        // written by the renderer: each draw binds its own material, and `compact.wgsl` and the
        // uploads write every instance, joint and lamp that a draw or a mask names. Whoever edits
        // a shader keeps its indices inside these buffers (gpu/README.md).
        #[allow(unsafe_code)]
        let mut ready = (!stages.is_empty()).then(|| unsafe { gpu.bundle(&stages) }).flatten().map(Vec::into_iter);
        for (_, draft) in &drafts {
            draft.declare(shaders, &mut list, ready.as_mut())?;
        }
        list.load(gpu)?;
        for (key, draft) in drafts {
            let next = draft.finish(&list, self.relative(key))?;
            self.add(key, next);
        }
        Ok(())
    }
    /// Those of the same target, or else of one that differs in its extras alone. Most of them have no part in these.
    fn relative(&self, key: TargetKey) -> Option<&Materials> {
        let near = || self.loaded.iter().filter(|((samples, format, _), _)| (*samples, *format) == (key.0, key.1));
        self.loaded.get(&key).or_else(|| near().max_by_key(|(_, m)| m.plain_depth.is_some()).map(|(_, m)| m))
    }
    fn add(&mut self, key: TargetKey, next: Materials) {
        if let Some(old) = self.loaded.get_mut(&key) {
            Arc::make_mut(&mut old.kinds).extend(next.kinds.iter().cloned());
            old.color.extend(next.color);
            old.motion.extend(next.motion);
            old.plain.extend(next.plain);
            old.shadow.extend(next.shadow);
            old.depth.extend(next.depth);
            old.two_sided.extend(next.two_sided);
            old.cube.extend(next.cube);
            old.sparse_depth = old.sparse_depth.take().or(next.sparse_depth);
            old.half.extend(next.half);
            old.between.extend(next.between);
            old.paint.extend(next.paint);
            old.over.extend(next.over);
            old.early.extend(next.early);
        } else {
            self.loaded.insert(key, next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    crate::params! {struct Standard("standard"){
        albedo:agentengine_core::Color=agentengine_core::Color::WHITE,emission:agentengine_core::Color=agentengine_core::Color::BLACK,
        emission_energy:f32=0.,metallic:f32=0.,metallic_specular:f32=0.,roughness:f32=1.,normal_scale:f32=1.,
        vertex_color:bool=false,normal_enabled:bool=false,albedo_texture:crate::Texture=white,
        normal_texture:crate::Texture=white,
    }}
    #[test]
    fn tools_are_made_with_the_first_target_that_needs_them() -> Result<()> {
        let gpu = Gpu::headless()?;
        let folder = std::path::PathBuf::new();
        let (layouts, mut programs) = (Layouts::new(&gpu.device), Programs::default());
        for (i, (air, smoke, made)) in [(false, false, 0), (true, false, 2), (true, true, 2)].into_iter().enumerate() {
            let before = programs.count();
            programs.ensure(&gpu, &folder, &layouts, (1, SCREEN, Extra { air, smoke, ..Extra::default() }), &[])?;
            let tools = programs.air.each_ref().map(Option::is_some);
            assert_eq!((tools, programs.loaded.len()), ([air, smoke, false, false], 1 + i));
            assert_eq!(programs.count() - before, 9 + made);
        }
        assert!(programs.occlusion.is_none() && programs.smooth.is_none() && programs.bloom.is_none());
        Ok(())
    }
    #[test]
    fn a_field_of_a_material_sets_no_constant_of_the_engine() -> Result<()> {
        let mut programs = Programs::default();
        programs.sources(&Gpu::headless()?, Path::new(""), &["standard", "gradient_sky"], None)?;
        for (shader, kind) in &programs.sources {
            let names = kind.module.overrides.iter().filter_map(|(_, constant)| constant.name.clone());
            let wind = |name: String| (name.to_lowercase(), Uniform::Vec3([5., 0., 2.]));
            assert_eq!(kind.constants(&names.map(wind).collect()), [], "{shader}: OWN has to have these");
        }
        Ok(())
    }
    /// Adds what `block` does in this order: whether it ends pixels or compares them with their neighbours.
    fn ends_and_slopes(module: &naga::Module, of: &naga::Function, block: &naga::Block, out: &mut Vec<bool>) {
        use naga::{Expression as E, SampleLevel, Statement as S};
        for statement in block {
            match statement {
                S::Kill => out.push(true),
                S::Emit(range) => out.extend(range.clone().filter_map(|e| {
                    let slope = matches!(
                        of.expressions[e],
                        E::Derivative { .. } | E::ImageSample { level: SampleLevel::Auto | SampleLevel::Bias(_), .. }
                    );
                    slope.then_some(false)
                })),
                S::Call { function, .. } => {
                    let called = &module.functions[*function];
                    // Its sieve is only for cells that come and go, and both drawings have it.
                    if called.name.as_deref() != Some("load_fragment") {
                        ends_and_slopes(module, called, &called.body, out);
                    }
                }
                S::Block(inner) => ends_and_slopes(module, of, inner, out),
                S::If { accept: first, reject: next, .. } | S::Loop { body: first, continuing: next, .. } => {
                    // A branch that returns is another way out. Nothing after it follows what it did.
                    for part in [first, next].into_iter().filter(|b| !matches!(b.last(), Some(S::Return { .. }))) {
                        ends_and_slopes(module, of, part, out);
                    }
                }
                S::Switch { cases, .. } => cases.iter().for_each(|c| ends_and_slopes(module, of, &c.body, out)),
                _ => {}
            }
        }
    }
    #[test]
    fn a_missed_reflection_ends_after_the_last_derivative() -> Result<()> {
        // Vulkan stops a pixel at once, and what its neighbours compare with it afterwards has no value.
        let mut programs = Programs::default();
        let names = ["standard", "soft", "rich", "terrain"];
        programs.sources(&Gpu::headless()?, Path::new(""), &names, None)?;
        for name in names {
            let kind = &programs.sources[name];
            let constants = ["POLISH", "OCCLUDED", "SMOKE"].map(|name| (name.to_owned(), 1.));
            let module = agentengine_gpu::settled(&kind.module, &[&constants]);
            let fs = &module.entry_points.iter().find(|e| e.name == "fs").expect("a pixel shader").function;
            let mut found = vec![];
            ends_and_slopes(&module, fs, &fs.body, &mut found);
            let first = found.iter().position(|ends| *ends).expect("a miss ends the pixel");
            let slopes = |part: &[bool]| part.iter().filter(|ends| !**ends).count();
            assert!(slopes(&found[..first]) > 2, "{name}: {found:?}");
            assert_eq!(slopes(&found[first..]), 0, "{name}: {found:?}");
        }
        Ok(())
    }
    fn check_standard(programs: &Programs, made: &Draft) {
        let whole = &programs.sources["standard"].module;
        let left = &made.part("standard").expect("it draws with that").functions;
        let off = [
            "air_and_fog",
            "scene_alpha",
            "smoke_through",
            "cover_through",
            "water_trace",
            "screen_crossing",
            "polished_hit",
            "mirror_request",
            "with_ray",
        ];
        for off in off {
            assert!(whole.functions.iter().any(|(_, f)| f.name.as_deref() == Some(off)), "{off}");
            assert!(left.iter().all(|name| name != off), "{off}");
        }
    }
    #[test]
    fn a_shader_from_a_file_needs_no_copy_for_a_bundle() -> Result<()> {
        let gpu = Gpu::headless()?;
        let folder = Path::new("");
        let layouts = Layouts::new(&gpu.device);
        let mut programs = Programs::default();
        programs.sources(&gpu, folder, &["standard"], None)?;
        let key = (1, SCREEN, Extra::default());
        let kinds = programs.missing(key, &[("standard", vec![])]);
        let mut list = Pipelines::default();
        let made = Materials::draft(&gpu, folder, &layouts, key, kinds, None, &mut list)?;
        check_standard(&programs, &made);
        assert!(made.parts.iter().all(|part| part.bundle.is_none()));
        let mut entries = std::iter::from_fn(|| panic!("a file shader must not take a bundle entry"));
        made.declare(folder, &mut list, Some(&mut entries))?;
        list.load(&gpu)?;
        assert!(made.finish(&list, None)?.color[0].is_some());
        Ok(())
    }
    #[test]
    fn a_draft_with_a_broken_bundle_still_gives_its_pipelines() -> Result<()> {
        let mut gpu = Gpu::headless()?;
        let folder = std::path::PathBuf::new();
        let layouts = Layouts::new(&gpu.device);
        let mut registry = crate::Shaders::default();
        registry.load::<Standard>(&folder)?;
        let mut programs = Programs::default();
        programs.sources(&gpu, &folder, &["standard"], Some(&registry))?;
        let key = (1, SCREEN, Extra::default());
        let draft = |gpu: &Gpu, programs: &Programs, list: &mut Pipelines| {
            Materials::draft(gpu, &folder, &layouts, key, programs.missing(key, &[("standard", vec![])]), None, list)
        };
        let mut list = Pipelines::default();
        let made = draft(&gpu, &programs, &mut list)?;
        check_standard(&programs, &made);
        let stages: Vec<_> = made.stages().collect();
        // Windows has no bundles.
        // SAFETY: nothing draws with it.
        #[allow(unsafe_code)]
        let bundle = unsafe { gpu.bundle(&stages) };
        let expected = gpu.features.contains(wgpu::Features::PASSTHROUGH_SHADERS) && cfg!(target_os = "macos");
        assert_eq!(!stages.is_empty(), expected);
        assert_eq!(bundle.is_some(), expected, "the shaders of the program fit into a bundle");
        if let Some(ready) = bundle {
            let mut gone = ready.into_iter().map(|e| Entry { name: format!("{}_gone", e.name), ..e });
            made.declare(&folder, &mut list, Some(&mut gone))?;
            assert!(gone.next().is_none());
            let before = gpu.pipelines_made();
            list.load(&gpu)?;
            assert!(gpu.pipelines_made() > before + made.recipes.len(), "a second attempt counts too");
            programs.add(key, made.finish(&list, None)?);
            assert!(programs.count() > 9);
        } else {
            programs.ensure(&gpu, &folder, &layouts, key, &[("standard", vec![])])?;
        }
        // The same shader from a file is left to wgpu, also for another sample count.
        let again = programs.reload(&gpu, &folder, &layouts)?.for_samples(4);
        assert!(draft(&gpu, &again, &mut Pipelines::default())?.stages().next().is_none());
        // Where nobody can make a bundle nothing is checked for one.
        let next = programs.for_samples(4);
        assert_eq!(draft(&gpu, &next, &mut Pipelines::default())?.stages().next().is_some(), expected);
        gpu.features.remove(wgpu::Features::PASSTHROUGH_SHADERS);
        assert!(draft(&gpu, &next, &mut Pipelines::default())?.stages().next().is_none());
        Ok(())
    }
}
