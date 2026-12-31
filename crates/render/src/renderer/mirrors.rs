//! A room is captured once, even if many views use it. The masks depend on the
//! places of the lamps. Each view lights its own cube from these immutable inputs.
mod cache;
mod capture;
mod light;
mod tools;

use super::{
    Batch, Gpu, Graph, Materials, ProbeStore, Quality, Renderer, Result, ScenePass, at, device::Resources,
    world::cells::Cells,
};
use crate::{
    Mirrors, RoomMirror, Scene, View,
    pose::{Bounds, sub},
};
use agentengine_core::Fault;
use agentengine_gpu::{Submission, initialized, wgpu::*};
use bytemuck::{Pod, Zeroable};
pub(super) use cache::Cache;
use cache::{Bake, From, tools};
use light::Job;
use std::{borrow::Cow, sync::OnceLock};
pub(super) use tools::Tools;

const SIDE: u32 = 128;
const LEVELS: u32 = 6;
const TEXELS: usize = (SIDE * SIDE * 6) as usize;
/// Three words for the surface and one mask, then linear RGBA16F at each level.
const BYTES: usize = {
    let mut bytes = TEXELS * 16;
    let mut level = 0;
    while level < LEVELS {
        bytes += (TEXELS >> (2 * level)) * 8;
        level += 1;
    }
    bytes
};
const _: () = assert!(BYTES <= 2_800_000);

/// Room mirrors used by the last recorded view. All counts are of this picture.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MirrorReport {
    /// Boxes that reach the view.
    pub rooms: usize,
    /// Texels along a face of the sharpest level.
    pub side: u32,
    /// Bytes of surfaces, visibility and lit levels, excluding temporary maps and device alignment.
    pub bytes: usize,
    /// Light sources across the rooms, including lamps currently turned off.
    pub sources: usize,
    /// Room eyes drawn for the first time.
    pub captured: usize,
    /// Captures read from the store instead.
    pub loaded: usize,
    /// Rooms with new light masks.
    pub masked: usize,
    /// Rooms lit again in this picture.
    pub lit: usize,
}

impl Renderer {
    /// The room mirrors of the last picture, or none for a view without them.
    pub fn mirrors(&self) -> Option<MirrorReport> {
        self.last().ok()?.mirrors.as_ref().map(|picture| picture.report)
    }
    /// Why rooms were left out since the last call, with [`Mirrors::tolerant`].
    pub fn take_mirror_faults(&mut self) -> Vec<Fault> {
        self.rooms.as_mut().map(|rooms| rooms.take_faults()).unwrap_or_default()
    }
}

fn layers(view: &View) -> u32 {
    let env = &view.environment;
    env.mirror_layers.or_else(|| env.probes.as_ref().map(|p| p.layers)).unwrap_or(view.layers)
}

pub(super) fn with_walls(view: &View) -> Cow<'_, View> {
    if view.environment.mirrors.as_ref().is_some_and(|m| !m.rooms.is_empty()) && layers(view) & !view.layers != 0 {
        Cow::Owned(View { layers: view.layers | layers(view), ..view.clone() })
    } else {
        Cow::Borrowed(view)
    }
}

fn materials(gpu: &Gpu, batch: &Batch, quality: Quality, cache: &mut Resources) -> Result<Materials> {
    Materials::new(gpu, batch, &cache.shaders, &cache.layouts, &quality, &mut cache.programs, &mut cache.textures, None)
}

/// The smallest first. The fault is about those that were left out.
fn visible(view: &View, size: [u32; 2], mirrors: &Mirrors) -> Result<(Vec<RoomMirror>, Option<Fault>)> {
    let camera = super::View::new(view, size);
    let frustum = camera.frustum(camera.near, camera.far);
    let mut rooms = mirrors
        .rooms
        .iter()
        .copied()
        .filter(|room| {
            let [low, high] = room.bounds;
            let margin = f64::from(room.soft);
            Bounds { min: low.map(|v| v - margin), max: high.map(|v| v + margin) }.inside(&frustum.planes)
        })
        .collect::<Vec<_>>();
    let fault = (rooms.len() > Mirrors::IN_VIEW).then(|| Mirrors::too_many(&rooms, Mirrors::IN_VIEW));
    if let Some(fault) = fault.clone().filter(|_| !mirrors.tolerant) {
        return Err(fault);
    }
    rooms.sort_by(RoomMirror::order);
    rooms.truncate(Mirrors::IN_VIEW);
    Ok((rooms, fault))
}

#[derive(Clone, Copy, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
struct BoxInView {
    low: [f32; 3],
    soft: f32,
    high: [f32; 3],
    layer: u32,
    eye: [f32; 3],
    pad: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
struct Rooms {
    count: u32,
    strength: f32,
    pad: [u32; 2],
    boxes: [BoxInView; Mirrors::IN_VIEW],
}

#[derive(PartialEq)]
struct Stamp {
    name: cache::Key,
    lights: u64,
    probes: u64,
    local: bool,
    sky: f32,
}

struct Draw {
    light: BindGroup,
    blur: Vec<BindGroup>,
    layer: usize,
}

pub(super) struct Picture {
    rooms: Rooms,
    selected: Vec<RoomMirror>,
    wall_layers: u32,
    layers: Vec<Option<Stamp>>,
    pending: Vec<Draw>,
    submission: OnceLock<Submission>,
    light: ComputePipeline,
    blur: ComputePipeline,
    probes: BindGroup,
    report: MirrorReport,
}

fn buffer(binding: u32, buffer: &Buffer) -> BindGroupEntry<'_> {
    BindGroupEntry { binding, resource: buffer.as_entire_binding() }
}
fn sampler(binding: u32, sampler: &Sampler) -> BindGroupEntry<'_> {
    BindGroupEntry { binding, resource: BindingResource::Sampler(sampler) }
}

impl Picture {
    fn probes(pass: &ScenePass, light: &ComputePipeline) -> BindGroup {
        let around = pass.around();
        pass.device.create_bind_group(&BindGroupDescriptor {
            label: Some("light reaching the walls"),
            layout: &light.get_bind_group_layout(2),
            entries: &[
                buffer(8, &around.head),
                at(9, &around.depths),
                at(10, &around.lights),
                buffer(11, &around.homes),
                at(12, &around.parts),
            ],
        })
    }

    fn new(gpu: &Gpu, pass: &mut ScenePass, tools: &Tools, count: usize) -> Self {
        // A cube binding is still needed while all the boxes are out of view.
        let (side, levels) = if count == 0 { (1, 1) } else { (SIDE, LEVELS) };
        let size = Extent3d { width: side, height: side, depth_or_array_layers: (count.max(1) * 6) as u32 };
        let cube = gpu.device.create_texture(&TextureDescriptor {
            label: Some("lit rooms"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        pass.light_maps.room_mirrors = cube.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::CubeArray),
            ..Default::default()
        });
        pass.light_maps.rooms = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("room boxes"),
            size: size_of::<Rooms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        pass.relight();
        Self {
            rooms: Rooms::default(),
            selected: vec![],
            wall_layers: 0,
            layers: (0..count).map(|_| None).collect(),
            pending: vec![],
            submission: OnceLock::new(),
            light: tools.light.clone(),
            blur: tools.blur.clone(),
            probes: Self::probes(pass, &tools.light),
            report: MirrorReport::default(),
        }
    }

    fn begin(&mut self) {
        // Queue order suffices even while the GPU is still drawing. After an abandoned
        // or failed submission, only the layers that would have changed are in doubt.
        if !self.submission.take().is_some_and(|s| s.submitted()) {
            for draw in &self.pending {
                self.layers[draw.layer] = None;
            }
        }
        self.pending.clear();
    }

    fn prepare(&mut self, from: &From, bake: &Bake, job: &Job, layer: usize, stamp: Stamp) -> Result<()> {
        if self.layers[layer].as_ref() == Some(&stamp) {
            return Ok(());
        }
        let pass = from.pass;
        if self.pending.is_empty() {
            self.probes = Self::probes(pass, &self.light);
        }
        let slice = |level, dimension| {
            pass.light_maps.room_mirrors.texture().create_view(&TextureViewDescriptor {
                dimension: Some(dimension),
                base_mip_level: level,
                mip_level_count: Some(1),
                base_array_layer: (layer * 6) as u32,
                array_layer_count: Some(6),
                ..Default::default()
            })
        };
        let uniforms = initialized(from.gpu, "lighting a room", bytemuck::bytes_of(job), BufferUsages::UNIFORM)?;
        let light = pass.device.create_bind_group(&BindGroupDescriptor {
            label: Some("lighting a room"),
            layout: &self.light.get_bind_group_layout(0),
            entries: &[
                buffer(0, &uniforms),
                buffer(1, &bake.seen),
                buffer(2, &bake.mask),
                at(4, &slice(0, TextureViewDimension::D2Array)),
                sampler(5, &pass.samplers[2]),
                sampler(6, &pass.samplers[0]),
            ],
        });
        let blur = (1..LEVELS)
            .map(|level| {
                pass.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("rougher room reflection"),
                    layout: &self.blur.get_bind_group_layout(0),
                    entries: &[
                        at(4, &slice(level, TextureViewDimension::D2Array)),
                        sampler(5, &pass.samplers[2]),
                        at(7, &slice(level - 1, TextureViewDimension::Cube)),
                    ],
                })
            })
            .collect();
        self.layers[layer] = Some(stamp);
        self.pending.push(Draw { light, blur, layer });
        Ok(())
    }
}

impl ScenePass {
    pub(super) fn load_mirrors(&self, gpu: &Gpu, scene: &Scene, view: &View, cache: &mut Resources) -> Result<()> {
        if let Cow::Owned(all) = with_walls(view) {
            let batch = Batch::new(scene, &all, &Default::default(), Default::default(), None);
            materials(gpu, &batch, self.quality, cache)?;
        }
        Ok(())
    }

    pub(super) fn prepare_mirrors(
        &mut self,
        gpu: &Gpu,
        scene: &Scene,
        view: &View,
        cache: &mut Resources,
        rooms: &mut Option<Box<Cache>>,
        store: Option<&dyn ProbeStore>,
        cells: Option<&Cells>,
    ) -> Result<()> {
        let env = &view.environment;
        let Some(mirrors) = env.mirrors.as_ref().filter(|m| !m.rooms.is_empty()) else {
            // With `Coming::rooms` the view stays when its last room leaves.
            if self.mirrors.take().is_some() {
                let empty = super::steps::LightMaps::empty(gpu, &mut cache.textures, &self.white)?;
                (self.light_maps.room_mirrors, self.light_maps.rooms) = (empty.room_mirrors, empty.rooms);
                self.relight();
            }
            return Ok(());
        };
        let (mut selected, fault) = visible(view, self.quality.size, mirrors)?;
        let ready = if let Some(room) = selected.first() {
            let saved = rooms.get_or_insert_with(Default::default);
            fault.into_iter().for_each(|fault| saved.leave_out(fault));
            let from = From { gpu, scene, view, pass: self, store };
            saved.follow(&from, cache, cells, room)?.map(|still| (saved, still))
        } else {
            None
        };
        if let Some(old) = &mut self.mirrors {
            old.begin();
        }
        // Only submitted cubes for these same eyes and walls can stand in
        // while a new capture waits for its inputs.
        if ready.is_none()
            && !self.mirrors.as_ref().is_some_and(|old| {
                old.wall_layers == layers(view) && old.selected == selected && old.layers.iter().all(Option::is_some)
            })
        {
            selected.clear();
        }
        let mut report = MirrorReport { side: SIDE, ..Default::default() };
        let lamps = |still: super::probes::Still| {
            if layers(view) == view.layers {
                return still.lamps;
            }
            let lamps = self.batch.lamps.iter().map(|lamp| {
                let mut pose = lamp.pose;
                pose.origin = crate::pose::add(pose.origin, self.batch.origin);
                (pose, lamp.light, lamp.casts.map_or(0., |shadow| shadow.near))
            });
            lamps.collect()
        };
        let mut ready = ready.map(|(saved, still)| (saved, lamps(still)));
        if let Some((saved, lamps)) = ready.as_mut().filter(|_| mirrors.tolerant) {
            let from = From { gpu, scene, view, pass: self, store };
            let mut right = Vec::new();
            for room in selected {
                let job = Job::new(&room, env, lamps);
                match saved.get(&from, cache, &room, &job, job.keys().0, &mut report)?.err() {
                    Some(fault) => saved.leave_out(fault),
                    None => right.push(room),
                }
            }
            selected = right;
        }
        let count = selected.len();
        (report.rooms, report.bytes) = (count, BYTES * count);
        let mut numbers = Rooms { count: count as u32, strength: env.background_energy, ..Default::default() };
        let mut picture = match self.mirrors.take() {
            Some(old) if old.layers.len() == count => old,
            _ => Box::new(Picture::new(gpu, self, tools(cache)?, count)),
        };
        if let Some((saved, lamps)) = ready {
            let from = From { gpu, scene, view, pass: self, store };
            for (layer, room) in selected.iter().enumerate() {
                let job = Job::new(room, env, &lamps);
                let (mask_key, lights) = job.keys();
                let bake = saved.get(&from, cache, room, &job, mask_key, &mut report)??;
                let stamp = Stamp {
                    name: bake.name,
                    lights,
                    probes: self.around().edition,
                    local: env.local_probes,
                    sky: env.probe_sky,
                };
                picture.prepare(&from, bake, &job, layer, stamp)?;
                report.sources += job.count as usize;
            }
        } else {
            report.sources = picture.report.sources;
        }
        // Rebase retained boxes too. Strength belongs to this view, even while the walls wait.
        let here = |point| sub(point, self.batch.origin).map(|v| v as f32);
        for (layer, room) in selected.iter().enumerate() {
            let [low, high] = room.bounds.map(here);
            numbers.boxes[layer] =
                BoxInView { low, high, soft: room.soft, eye: here(room.eye), layer: layer as u32, pad: 0 };
        }
        picture.selected = selected;
        picture.wall_layers = layers(view);
        if numbers != picture.rooms {
            gpu.queue.write_buffer(&self.light_maps.rooms, 0, bytemuck::bytes_of(&numbers));
            picture.rooms = numbers;
        }
        report.lit = picture.pending.len();
        picture.report = report;
        self.mirrors = Some(picture);
        Ok(())
    }

    pub(super) fn step_mirrors(&self, graph: &mut Graph) {
        let Some(picture) = self.mirrors.as_ref().filter(|p| !p.pending.is_empty()) else { return };
        picture.submission.get_or_init(|| graph.submission());
        let mut step = graph.compute("room mirrors");
        step.set_pipeline(&picture.light);
        step.set_bind_group(2, &picture.probes, &[]);
        for draw in &picture.pending {
            step.set_bind_group(0, &draw.light, &[]);
            step.dispatch_workgroups(SIDE / 8, SIDE / 8, 6);
        }
        step.set_pipeline(&picture.blur);
        for draw in &picture.pending {
            for (i, group) in draw.blur.iter().enumerate() {
                let side = (SIDE >> (i + 1)).div_ceil(8);
                step.set_bind_group(0, group, &[]);
                step.dispatch_workgroups(side, side, 6);
            }
        }
    }
}
