//! Polished material requests, a single ray where the screen left light open, then the material's
//! ordinary shading with one combined reflection. The scene group is never kept from an older view.
use super::{Cache, Gpu, Graph, Materials, Renderer, ScenePass, View};
use crate::{
    Environment,
    renderer::{
        Frame, Plan, at, depth,
        device::Resources,
        linear,
        materials::{self, Extra, HALF, Programs, TargetKey},
        polish::{self, Pipelines},
        target,
    },
};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Pipeline, texture, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::{path::Path, sync::Arc};

/// Extra work of a view with ray reflections. The screen redraw is counted by `PolishReport`.
/// `ray mirror surface` and `ray mirror` are the two additional GPU passes.
#[derive(Clone, Debug, Default)]
pub struct RayMirrorReport {
    pub size: [u32; 2],
    pub samples: u32,
    /// Additional material draws needed to find the actual reflecting surfaces.
    pub draws: usize,
    /// Additional triangles in direct draws.
    pub triangles: u64,
    /// Size of the per-view textures, including the multisampled attachment.
    pub bytes: u64,
    pub screen: bool,
    pub inspection: bool,
    /// A failure local to the mirror. A missing ray scene is reported by `Renderer::ray_report`.
    pub fault: Option<Fault>,
}

// SURFACE_PASS below 64 is reserved for inspection, packed probes and packed room mirrors.
pub(in crate::renderer) const REQUEST: u8 = 64;
pub(in crate::renderer) const REQUEST_ONLY: u8 = 65;
const RESOLVE: u8 = 66;
const RESOLVE_ONLY: u8 = 67;

fn requested(env: &Environment) -> bool {
    env.mirror.is_none() && env.rays.is_some_and(|r| r.mirrors)
}

pub(in crate::renderer) fn enabled(gpu: &Gpu, env: &Environment) -> bool {
    requested(env) && gpu.can_trace().is_ok()
}

pub(in crate::renderer) fn variants(first: Extra, screen: Option<bool>) -> [Extra; 2] {
    let kind = if screen.is_some() { [REQUEST, RESOLVE] } else { [REQUEST_ONLY, RESOLVE_ONLY] };
    let second = polish::extra(first, screen.unwrap_or(false));
    kind.map(|ray_mirror| Extra { ray_mirror, ..second })
}

/// Prepare the ordinary screen key independently, even if the ray variants fail.
pub(in crate::renderer) fn redraws(gpu: &Gpu, env: &Environment, first: Extra) -> impl Iterator<Item = Extra> {
    drawings(first, polish::quality(env), enabled(gpu, env))
}

fn drawings(first: Extra, screen: Option<bool>, trace: bool) -> impl Iterator<Item = Extra> {
    let mirrors = trace.then(|| variants(first, screen));
    screen.into_iter().map(move |fine| polish::extra(first, fine)).chain(mirrors.into_iter().flatten())
}

impl Programs {
    /// The ray-only path also redraws at exact depth. A regular device must keep its old key,
    /// as must a running view for which only the ordinary first drawing was loaded.
    pub(in crate::renderer) fn draw_target(&self, gpu: &Gpu, quality: &crate::Quality, env: &Environment) -> TargetKey {
        let key = materials::target(quality, env);
        if !key.2.invariant && enabled(gpu, env) {
            let marked = (key.0, key.1, Extra { invariant: true, ..key.2 });
            if !self.sealed || self.loaded.contains_key(&marked) {
                return marked;
            }
        }
        key
    }
}

fn unavailable(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix(
        "Load a view with rays.mirrors and the same polished materials before finish_loading, or disable rays.mirrors",
    )
}

pub(in crate::renderer) fn failure(mut reason: Fault) -> Fault {
    if reason.fix.is_empty() {
        reason = reason.fix("Check the ray mirror shaders or disable rays.mirrors to keep ordinary reflections");
    }
    reason
}

impl Cache {
    pub(in crate::renderer) fn prepare_mirrors(&mut self, gpu: &Gpu, shaders: &Path, sealed: bool) {
        if !sealed && self.mirrors.is_none() {
            self.prepare(gpu, shaders, sealed);
            if let Some(scene) = self.layout() {
                self.mirrors = Some(Tools::new(gpu, shaders, scene).map(Arc::new));
            }
        }
    }
}

pub(in crate::renderer) struct Tools {
    trace: [ComputePipeline; 2],
    picture: [BindGroupLayout; 2],
    light: BindGroupLayout,
}

impl Tools {
    fn new(gpu: &Gpu, shaders: &Path, scene: &BindGroupLayout) -> Result<Self> {
        gpu.can_trace()?;
        let layout = |label, bindings: &[(u32, BindingType)]| {
            let entries = bindings
                .iter()
                .map(|&(binding, ty)| BindGroupLayoutEntry {
                    binding,
                    ty,
                    visibility: ShaderStages::COMPUTE,
                    count: None,
                })
                .collect::<Vec<_>>();
            gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(label), entries: &entries })
        };
        let buffer = |ty| BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
        let uniform = buffer(BufferBindingType::Uniform);
        let map = |view_dimension| BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension,
            multisampled: false,
        };
        // Different entry points let a one-sample view avoid a dummy multisampled texture.
        let picture = [false, true].map(|multisampled| {
            let source = BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: false },
                view_dimension: TextureViewDimension::D2,
                multisampled,
            };
            let answer = BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: HALF,
                view_dimension: TextureViewDimension::D2,
            };
            layout("ray mirror", &[(0, uniform), (if multisampled { 3 } else { 1 }, source), (2, answer)])
        });
        let light = layout(
            "ray mirror probes",
            &[
                (0, BindingType::Sampler(SamplerBindingType::NonFiltering)),
                (1, BindingType::Sampler(SamplerBindingType::Filtering)),
                (8, uniform),
                (9, map(TextureViewDimension::D2)),
                (10, map(TextureViewDimension::D3)),
                (11, buffer(BufferBindingType::Storage { read_only: true })),
                (12, map(TextureViewDimension::D3)),
            ],
        );
        let mut list = agentengine_gpu::Pipelines::default();
        let names = ["ray_mirror", "ray_mirror_samples"];
        for (name, input) in names.into_iter().zip(&picture) {
            let pipeline = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: &[Some(scene), Some(input), Some(&light)],
                immediate_size: 0,
            });
            gpu.check()?;
            list.declare(name, shaders.join("ray_mirror.wgsl"), move |device, module, cache| {
                Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&pipeline),
                    module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache,
                }))
            })?;
        }
        list.load(gpu)?;
        let trace = |name| match list.get(name)? {
            Pipeline::Compute(trace) => Ok(trace.clone()),
            _ => Err(unavailable("The ray mirror needs a compute pipeline")),
        };
        Ok(Self { trace: [trace(names[0])?, trace(names[1])?], picture, light })
    }

    pub(in crate::renderer) fn count(&self) -> usize {
        self.trace.len()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Lamp {
    position: [f32; 3],
    inv_radius: f32,
    color: [f32; 3],
    attenuation: f32,
    direction: [f32; 3],
    specular: f32,
    cone: f32,
    cone_attenuation: f32,
    pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Camera {
    inv_view: [[f32; 4]; 4],
    clip: [[f32; 4]; 4],
    origin: [f32; 3],
    far: f32,
    ambient: [f32; 3],
    lamp_count: u32,
    sun: [f32; 3],
    sun_specular: f32,
    sun_color: [f32; 3],
    pad: f32,
    fill: [f32; 3],
    fill_specular: f32,
    fill_color: [f32; 3],
    inspect: u32,
    lamps: [Lamp; 8],
}

impl Camera {
    fn new(pass: &ScenePass, frame: &Frame, view: &View, inspect: bool) -> Self {
        let mut camera = Self {
            inv_view: frame.inv_view,
            clip: frame.clip,
            origin: frame.origin,
            far: view.far as f32,
            ambient: frame.ambient,
            inspect: u32::from(inspect),
            ..Default::default()
        };
        // Soft lighting puts the energy of the sun in the fill and uses a dark sun for the maps.
        let env = &pass.batch.environment;
        let mut fill = env.fill.filter(|l| l.energy > 0. && l.layers != 0);
        let sun = env.sun.filter(|l| l.layers != 0).and_then(|l| if l.energy > 0. { Some(l) } else { fill.take() });
        if let Some(sun) = sun {
            camera.sun = sun.pose.orthonormal().axes[2].map(|v| v as f32);
            camera.sun_color = linear(sun.color.to_array(), sun.energy);
            camera.sun_specular = sun.specular;
        }
        if let Some(fill) = fill {
            camera.fill = fill.pose.orthonormal().axes[2].map(|v| v as f32);
            camera.fill_color = linear(fill.color.to_array(), fill.energy);
            camera.fill_specular = fill.specular;
        }
        // The lamp grid only covers the frustum. Include nearby lamps behind the eye as well.
        let mut nearby = [(f64::INFINITY, None); 8];
        for lamp in &pass.batch.lamps {
            if lamp.light.range <= 0. || lamp.light.energy <= 0. || lamp.layers == 0 {
                continue;
            }
            let to = crate::pose::sub(lamp.pose.origin, view.pose.origin);
            let near = crate::pose::length(to) - lamp.light.range;
            let index = nearby.partition_point(|&(other, _)| other <= near);
            if index < nearby.len() {
                nearby[index..].rotate_right(1);
                nearby[index] = (near, Some(lamp));
            }
        }
        for (slot, lamp) in camera.lamps.iter_mut().zip(nearby.into_iter().filter_map(|(_, lamp)| lamp)) {
            let l = lamp.light;
            let mut data = Lamp {
                position: lamp.pose.origin.map(|v| v as f32),
                inv_radius: 1. / l.range as f32,
                color: linear(l.color.to_array(), l.energy),
                attenuation: l.attenuation,
                specular: l.specular * 2.,
                cone: -2.,
                ..Default::default()
            };
            if let Some(spot) = l.spot {
                data.direction = lamp.pose.orthonormal().axes[2].map(|v| -v as f32);
                data.cone = agentengine_core::real::cos(f64::from(spot.angle).to_radians()) as f32;
                data.cone_attenuation = 1. / spot.attenuation.max(0.0001);
            }
            *slot = data;
            camera.lamp_count += 1;
        }
        camera
    }
}

/// The solid pyramid, the request and the answer are three distinct textures. Even for a
/// one-sample view the compute pass never reads the image it is writing.
struct Targets {
    request: TextureView,
    answer: TextureView,
    camera: Buffer,
    trace: BindGroup,
    resolve: BindGroup,
}

impl Targets {
    fn new(pass: &ScenePass, gpu: &Gpu, resources: &Resources, tools: &Tools) -> Result<Self> {
        let samples = pass.quality.samples;
        let features = gpu.adapter.get_texture_format_features(HALF);
        let usages = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        if !features.allowed_usages.contains(usages) || !features.flags.sample_count_supported(samples) {
            return Err(Fault::new(format!("Ray reflections need RGBA16Float storage and {samples}x rendering"))
                .fix("Try one sample or leave rays.mirrors off to keep ordinary reflections"));
        }
        let image = |name, samples, usage| {
            let size = Extent3d { width: pass.width, height: pass.height, depth_or_array_layers: 1 };
            texture(&gpu.device, name, size, HALF, samples, usage).create_view(&Default::default())
        };
        let target = TextureUsages::RENDER_ATTACHMENT;
        let request = image("polished surface", samples, target | TextureUsages::TEXTURE_BINDING);
        let answer = image("ray reflection", 1, TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING);
        let camera = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("ray mirror view"),
            size: size_of::<Camera>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.check()?;
        let trace = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("ray mirror"),
            layout: &tools.picture[usize::from(samples > 1)],
            entries: &[
                BindGroupEntry { binding: 0, resource: camera.as_entire_binding() },
                at(if samples > 1 { 3 } else { 1 }, &request),
                at(2, &answer),
            ],
        });
        gpu.check()?;
        let resolve = pass.polish_group(gpu, resources, &answer)?;
        Ok(Self { request, answer, camera, trace, resolve })
    }

    fn bytes(&self) -> u64 {
        let samples = self.request.texture().sample_count();
        let size = self.request.texture().size();
        8 * u64::from(1 + samples) * u64::from(size.width) * u64::from(size.height)
    }
}

pub(in crate::renderer) struct Mirrors {
    tools: Arc<Tools>,
    targets: Arc<Targets>,
    source: Pipelines,
    pub(in crate::renderer) resolve: Pipelines,
    // The head buffer is unique to a Shown, including the empty set of probes.
    probes: Option<(Buffer, BindGroup)>,
    incomplete: Option<Fault>,
    selected: bool,
    inspecting: bool,
}

impl Mirrors {
    pub(in crate::renderer) fn prepare(
        pass: &ScenePass,
        gpu: &Gpu,
        cache: &mut Resources,
        materials: &Materials,
        bases: &[usize],
        key: TargetKey,
        screen: Option<bool>,
    ) -> Result<Box<Self>> {
        if !key.2.invariant {
            return Err(unavailable("The first drawing was loaded without invariant depth"));
        }
        cache.rays.prepare_mirrors(gpu, &cache.shaders, cache.programs.sealed);
        let tools =
            cache.rays.mirrors.as_ref().ok_or_else(|| unavailable("Ray reflections were not prepared"))?.clone()?;
        let [start, end] = variants(key.2, screen);
        let load = |cache: &mut Resources, part| {
            ScenePass::polish_pipelines(gpu, cache, materials, bases, (key.0, key.1, part))
        };
        let source = load(cache, start)?;
        let resolve = load(cache, end)?;
        // replace keeps the size, sample count and solid targets, even if the material list changed.
        let old = pass.polish.as_ref().and_then(|picture| picture.mirrors.as_ref()?.as_ref().ok());
        let targets = match old.filter(|old| Arc::ptr_eq(&old.tools, &tools)) {
            Some(old) => old.targets.clone(),
            None => Arc::new(Targets::new(pass, gpu, cache, &tools)?),
        };
        Ok(Box::new(Self {
            tools,
            targets,
            source,
            resolve,
            probes: None,
            incomplete: None,
            selected: false,
            inspecting: false,
        }))
    }

    fn light(&self, gpu: &Gpu, pass: &ScenePass) -> Result<Option<(Buffer, BindGroup)>> {
        let around = pass.around();
        if self.probes.as_ref().is_some_and(|(head, _)| head == &around.head) {
            return Ok(None);
        }
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("ray mirror probes"),
            layout: &self.tools.light,
            entries: &[
                BindGroupEntry { binding: 0, resource: BindingResource::Sampler(&pass.samplers[0]) },
                BindGroupEntry { binding: 1, resource: BindingResource::Sampler(&pass.samplers[2]) },
                BindGroupEntry { binding: 8, resource: around.head.as_entire_binding() },
                at(9, &around.depths),
                at(10, &around.lights),
                BindGroupEntry { binding: 11, resource: around.homes.as_entire_binding() },
                at(12, &around.parts),
            ],
        });
        gpu.check()?;
        Ok(Some((around.head.clone(), group)))
    }

    pub(in crate::renderer) fn active(&self) -> bool {
        self.selected
    }

    pub(in crate::renderer) fn group(&self) -> &BindGroup {
        &self.targets.resolve
    }
}

impl ScenePass {
    /// Select only after the ray scene, probe images and actual jittered projection of this view are known.
    pub(in crate::renderer) fn select_ray_mirrors(
        &mut self,
        gpu: &Gpu,
        graph: &Graph,
        plan: &Plan,
        view: &View,
        frame: &Frame,
    ) -> Result<()> {
        let Some(slot) = self.polish.as_mut().and_then(|p| p.mirrors.as_mut()) else { return Ok(()) };
        let Ok(mirrors) = slot else { return Ok(()) };
        mirrors.incomplete = None;
        mirrors.selected = false;
        mirrors.inspecting = false;
        let Some(scene) = self.rays() else { return Ok(()) };
        if self.skips("ray mirror")
            || self.skips("polish")
            || self.batch.environment.background_energy <= 0.
            || !requested(&self.batch.environment)
            || !plan.opaque.iter().any(|call| call.polish)
        {
            return Ok(());
        }
        // A partial directional mask could let light through a missing wall. Retry on
        // the next picture, when the current selection may once again be complete.
        if let Some(state) = &self.ray
            && (state.report.missing_casters != 0 || state.report.reduced != 0)
            && self.batch.environment.sun.is_some_and(|sun| sun.layers != 0)
        {
            if let Some(Ok(mirrors)) = self.polish.as_mut().and_then(|p| p.mirrors.as_mut()) {
                mirrors.incomplete = Some(
                    Fault::new(format!(
                        "Incomplete sunlight for ray reflections ({} missing casters, {} reduced cutouts)",
                        state.report.missing_casters, state.report.reduced
                    ))
                    .fix(
                        "Reduce nearby casters and cutout sizes or leave rays.mirrors off to use ordinary reflections",
                    ),
                );
            }
            return Ok(());
        }
        // An abandoned recording can have a perfectly valid bind group for an unbuilt TLAS.
        let same = scene.recording.ptr_eq(&graph.recording());
        let inspect = self.ray.as_ref().is_some_and(|s| s.inspect_mirrors);
        // Do not attribute an error in an earlier pass to this optional one.
        gpu.check()?;
        let Some(Ok(mirrors)) = self.polish.as_ref().and_then(|p| p.mirrors.as_ref()) else { return Ok(()) };
        let group = if same {
            mirrors.light(gpu, self).and_then(|group| {
                let camera = Camera::new(self, frame, view, inspect);
                gpu.queue.write_buffer(&mirrors.targets.camera, 0, bytemuck::bytes_of(&camera));
                gpu.check()?;
                Ok(group)
            })
        } else {
            Err(Fault::new("The mirror and its ray scene belong to different recordings")
                .fix("Record the ray scene and its reflections together in the same Graph"))
        };
        let Some(slot) = self.polish.as_mut().and_then(|p| p.mirrors.as_mut()) else { return Ok(()) };
        match group {
            Ok(group) => {
                if let Ok(mirrors) = slot {
                    if group.is_some() {
                        mirrors.probes = group;
                    }
                    mirrors.selected = true;
                    mirrors.inspecting = inspect;
                }
            }
            Err(reason) => *slot = Err(failure(reason)),
        }
        Ok(())
    }

    pub(in crate::renderer) fn trace_mirrors(
        &self,
        graph: &mut Graph,
        plan: &Plan,
        picture: &polish::Picture,
        mirrors: &Mirrors,
    ) -> bool {
        // The TLAS build is already in this graph. No lookup by revision and no separate submission.
        let (Some(scene), Some((_, probes))) = (self.rays(), &mirrors.probes) else { return false };
        if !scene.recording.ptr_eq(&graph.recording()) {
            return false;
        }
        {
            let attachment = target(&mirrors.targets.request, LoadOp::Clear(Color::TRANSPARENT));
            let depth = depth(&self.depth, LoadOp::Load, StoreOp::Store);
            let mut pass = graph.render("ray mirror surface", &[Some(attachment)], Some(depth));
            self.draw_polish(&mut pass, plan, picture, &mirrors.source, &picture.group);
        }
        let mut pass = graph.compute("ray mirror");
        pass.set_pipeline(&mirrors.tools.trace[usize::from(self.quality.samples > 1)]);
        pass.set_bind_group(0, &scene.group, &[]);
        pass.set_bind_group(1, &mirrors.targets.trace, &[]);
        pass.set_bind_group(2, probes, &[]);
        pass.dispatch_workgroups(self.width.div_ceil(8), self.height.div_ceil(8), 1);
        true
    }

    pub(in crate::renderer) fn show_ray_mirrors(&self, graph: &mut Graph) {
        let Some(mirrors) = self.polished().and_then(polish::Picture::active_mirrors) else { return };
        if mirrors.inspecting && self.rays().is_some_and(|scene| scene.recording.ptr_eq(&graph.recording())) {
            self.copy.copy(&self.device, &mut graph.encoder, &mirrors.targets.answer, &self.output());
        }
    }
}

impl Renderer {
    /// Additional work of the last view, separate from the ray scene and the screen redraw.
    pub fn ray_mirror_report(&self) -> Option<RayMirrorReport> {
        let pass = self.last().ok()?;
        pass.rays()?;
        let picture = pass.polish.as_ref()?;
        let mirrors = picture.mirrors.as_ref()?;
        let mut report = RayMirrorReport {
            size: [pass.width, pass.height],
            samples: pass.quality.samples,
            screen: polish::quality(&pass.batch.environment).is_some(),
            ..Default::default()
        };
        match mirrors {
            Err(fault) => report.fault = Some(fault.clone()),
            Ok(mirrors) if mirrors.incomplete.is_some() => report.fault.clone_from(&mirrors.incomplete),
            Ok(mirrors) if mirrors.active() && pass.polished().is_some() => {
                report.bytes = mirrors.targets.bytes();
                report.draws = picture.report.draws;
                report.triangles = picture.report.triangles;
                report.inspection = mirrors.inspecting;
            }
            _ => return None,
        }
        Some(report)
    }
}

#[test]
fn uniforms_match_the_mirror_shader() {
    assert_eq!(size_of::<Lamp>(), 64);
    assert_eq!(std::mem::offset_of!(Camera, lamps), 224);
    assert_eq!(size_of::<Camera>(), 224 + 8 * 64);
}

#[test]
fn redraw_keys_keep_the_solid_and_screen_pipelines_distinct() {
    use crate::{Mirrors, MotionVectors, Quality, Rays, RoomMirror};
    use std::collections::{HashMap, HashSet};

    let mut ordinary = HashSet::new();
    let mut optional = HashMap::new();
    for samples in [1, 4] {
        let quality = Quality { samples, ..Default::default() };
        for rooms in [false, true] {
            for screen in [None, Some(false), Some(true)] {
                for motion in [false, true] {
                    let mut env = Environment {
                        mirrors: Some(Mirrors {
                            rooms: vec![RoomMirror::default(); usize::from(rooms)],
                            screen: screen.is_some(),
                            fine: screen == Some(true),
                        }),
                        vectors: motion.then(|| Arc::new(MotionVectors::default())),
                        ..Default::default()
                    };
                    let old = materials::target(&quality, &env);
                    ordinary.insert(old);
                    env.rays = Some(Rays { mirrors: true, ..Default::default() });
                    assert_eq!(materials::target(&quality, &env), old);
                    assert_eq!(polish::quality(&env), screen);
                    let (n, format, first) = old;
                    assert_eq!((n, first.rooms, first.motion), (samples, rooms, motion));
                    assert_eq!(first.invariant, motion || screen.is_some());
                    let expected = screen.map(|fine| polish::extra(first, fine));
                    assert!(drawings(first, screen, false).eq(expected));
                    if let Some(extra) = expected {
                        ordinary.insert((n, format, extra));
                    }
                    let invariant = Extra { invariant: true, ..first };
                    let mut active = drawings(invariant, screen, true);
                    if screen.is_some() {
                        assert_eq!(active.next(), expected);
                    }
                    let modes = if screen.is_some() { [64, 66] } else { [65, 67] };
                    for (step, mode) in modes.into_iter().enumerate() {
                        let extra = active.next().unwrap();
                        assert_eq!(extra.ray_mirror, mode);
                        assert!(extra.polish && extra.invariant && !extra.motion);
                        assert_eq!((extra.rooms, extra.polish_fine), (rooms, screen == Some(true)));
                        // Only the first draw writes motion. Its two redraws must be reusable either way.
                        let semantic = (n, rooms, screen, step);
                        let previous = optional.insert((n, format, extra), semantic);
                        assert_eq!(previous, motion.then_some(semantic));
                    }
                    assert_eq!(active.next(), None);
                }
            }
        }
    }
    assert_eq!(optional.len(), 2 * 2 * 3 * 2);
    assert!(optional.keys().all(|key| !ordinary.contains(key)));
}

#[test]
fn room_and_probe_words_never_take_the_request_or_answer_path() -> Result<()> {
    use agentengine_gpu::wgpu::naga::valid::{Capabilities, Validator};

    let shader = agentengine_gpu::reflect("standard.wgsl")?.module;
    for mode in [0, 1, 3, 5, 7, 13, 15, 16, 18, 32, 34, 64, 65, 66, 67] {
        for polish in [false, true] {
            if mode != 0 && polish != (mode >= 64) {
                continue;
            }
            let values = [("SURFACE_PASS", f64::from(mode)), ("POLISH", f64::from(polish)), ("ROOMS", 1.)];
            let left = agentengine_gpu::settled(&shader, &[&values]);
            Validator::new(Default::default(), Capabilities::all()).validate(&left).unwrap();
            let has = |name| left.functions.iter().any(|(_, f)| f.name.as_deref() == Some(name));
            assert_eq!(has("surface_value"), (1..16).contains(&mode), "{mode}");
            assert_eq!(has("surface_packed"), (16..64).contains(&mode), "{mode}");
            assert_eq!(has("mirror_request"), matches!(mode, 64 | 65), "{mode}");
            assert_eq!(has("arrive_mirror"), matches!(mode, 66 | 67), "{mode}");
            let bound = left.global_variables.iter().any(|(_, v)| v.name.as_deref() == Some("ray_mirror"));
            assert_eq!(bound, matches!(mode, 66 | 67), "{mode}");
        }
    }
    Ok(())
}
