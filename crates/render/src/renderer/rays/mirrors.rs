//! Reflections of what the screen does not show. A drawing writes where the polished surfaces are and which way they
//! face, a compute pass sends one ray from each of these pixels, and the second drawing of `polish.rs` mixes that into
//! the share that its search leaves open.
use super::{Cache, Gpu, Graph, Renderer, ScenePass, View};
use crate::{
    Environment,
    renderer::{
        Frame, Plan, at, depth,
        materials::HALF,
        polish::{self, Pipelines},
        target,
        world::{Light, lamp_at},
    },
};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Pipeline, texture, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::{path::Path, sync::Arc};

/// The work for ray reflections in one view. GPU times are in `ray mirror surface` and `ray mirror`.
#[derive(Clone, Debug, Default)]
pub struct RayMirrorReport {
    /// Material draws that only ask for rays, beside those of [`PolishReport`](crate::PolishReport).
    pub draws: usize,
    /// Size of the textures of this view.
    pub bytes: u64,
    /// Why some or all surfaces show only what the screen has. [`Renderer::ray_report`] explains a missing ray scene.
    pub fault: Option<Fault>,
}

/// They fill what the search of the screen leaves open, so without that there are none.
pub(in crate::renderer) fn wanted(env: &Environment) -> bool {
    env.rays.is_some_and(|r| r.mirrors) && polish::quality(env).is_some()
}

/// Whether loading a view prepares the ray scene also without a polished surface. For mirrors that surface does it.
pub(in crate::renderer) fn scene_first(env: &Environment) -> bool {
    env.rays.is_some_and(|r| r.probes || !wanted(env))
}

impl Cache {
    pub(in crate::renderer) fn prepare_mirrors(&mut self, gpu: &Gpu, shaders: &Path, sealed: bool) {
        self.prepare(gpu, shaders, sealed);
        if !sealed
            && self.mirrors.is_none()
            && let Some(scene) = self.layout()
        {
            self.mirrors = Some(Tools::new(gpu, shaders, scene).map(Arc::new));
        }
    }
}

const NAMES: [&str; 2] = ["ray_mirror", "ray_mirror_samples"];

pub(in crate::renderer) struct Tools {
    /// For one sample and for more.
    trace: [ComputePipeline; NAMES.len()],
    picture: [BindGroupLayout; NAMES.len()],
    light: BindGroupLayout,
}

impl Tools {
    fn new(gpu: &Gpu, shaders: &Path, scene: &BindGroupLayout) -> Result<Self> {
        let layout = |label, bindings: &[(u32, BindingType)]| {
            let visibility = ShaderStages::COMPUTE;
            let entry = |&(binding, ty)| BindGroupLayoutEntry { binding, ty, visibility, count: None };
            let entries: Vec<_> = bindings.iter().map(entry).collect();
            gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(label), entries: &entries })
        };
        let buffer = |ty| BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
        let uniform = buffer(BufferBindingType::Uniform);
        let map = |view_dimension| BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension,
            multisampled: false,
        };
        let picture = [(1, false), (3, true)].map(|(binding, multisampled)| {
            let asked = BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: false },
                view_dimension: TextureViewDimension::D2,
                multisampled,
            };
            let answer = BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: HALF,
                view_dimension: TextureViewDimension::D2,
            };
            layout("ray mirror", &[(0, uniform), (binding, asked), (2, answer)])
        });
        let light = layout(
            "ray mirror surroundings",
            &[
                (0, BindingType::Sampler(SamplerBindingType::NonFiltering)),
                (1, BindingType::Sampler(SamplerBindingType::Filtering)),
                (2, BindingType::Sampler(SamplerBindingType::Filtering)),
                (3, map(TextureViewDimension::Cube)),
                (8, uniform),
                (9, map(TextureViewDimension::D2)),
                (10, map(TextureViewDimension::D3)),
                (11, buffer(BufferBindingType::Storage { read_only: true })),
                (12, map(TextureViewDimension::D3)),
            ],
        );
        let mut list = agentengine_gpu::Pipelines::default();
        for (name, picture) in NAMES.into_iter().zip(&picture) {
            let pipeline = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: &[Some(scene), Some(picture), Some(&light)],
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
        let trace = |name| -> Result<_> {
            let Pipeline::Compute(trace) = list.get(name)? else { unreachable!() };
            Ok(trace.clone())
        };
        Ok(Self { trace: [trace(NAMES[0])?, trace(NAMES[1])?], picture, light })
    }

    pub(in crate::renderer) fn count(&self) -> usize {
        self.trace.len()
    }
}

/// `MirrorView` in `ray_mirror.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Camera {
    inv_view: [[f32; 4]; 4],
    clip: [[f32; 4]; 4],
    ambient_along: [[f32; 4]; 3],
    origin: [f32; 3],
    far: f32,
    ambient: [f32; 3],
    lamp_count: u32,
    sun: [f32; 3],
    sun_specular: f32,
    sun_color: [f32; 3],
    fog_density: f32,
    fill: [f32; 3],
    fill_specular: f32,
    fill_color: [f32; 3],
    fog_begin: f32,
    fog_color: [f32; 3],
    fog_end: f32,
    fog_curve: f32,
    reflection: f32,
    pad: [f32; 2],
    lamps: [Light; 8],
}

impl Camera {
    fn new(pass: &ScenePass, frame: &Frame, view: &View) -> Self {
        let turn = |v: [f32; 3]| view.pose.turn(v.map(f64::from)).map(|v| v as f32);
        let mut camera = Self {
            inv_view: frame.inv_view,
            clip: frame.clip,
            ambient_along: frame.ambient_along,
            origin: frame.origin,
            far: view.far as f32,
            ambient: frame.ambient,
            sun: turn(frame.sun),
            sun_specular: frame.sun_specular,
            sun_color: frame.sun_color,
            fill: turn(frame.fill),
            fill_specular: frame.fill_specular,
            fill_color: frame.fill_color,
            fog_density: frame.fog * frame.fog_density,
            fog_begin: frame.fog_begin,
            fog_color: frame.fog_color,
            fog_end: frame.fog_end,
            fog_curve: frame.fog_curve,
            reflection: frame.reflection,
            ..Default::default()
        };
        // The lists of the frame only have lamps that reach what the camera sees. A mirror also needs those behind it.
        let far = |l: &&crate::renderer::batch::Lamp| {
            crate::pose::length(crate::pose::sub(l.pose.origin, view.pose.origin)) - l.light.range
        };
        let shines = |l: &&crate::renderer::batch::Lamp| l.light.range > 0. && l.light.energy > 0. && l.layers != 0;
        let mut lamps: Vec<_> = pass.batch.lamps.iter().filter(shines).collect();
        lamps.sort_by(|a, b| far(a).total_cmp(&far(b)));
        for (slot, lamp) in camera.lamps.iter_mut().zip(lamps) {
            *slot = lamp_at(lamp);
            camera.lamp_count += 1;
        }
        camera
    }
}

#[derive(Clone)]
struct Targets {
    asked: TextureView,
    answer: TextureView,
    camera: Buffer,
    trace: BindGroup,
    /// For the second drawing: the solid picture and the answer.
    polish: BindGroup,
}

impl Targets {
    fn new(
        pass: &ScenePass,
        gpu: &Gpu,
        tools: &Tools,
        layout: &BindGroupLayout,
        nearest: &TextureView,
    ) -> Result<Self> {
        let samples = pass.quality.samples;
        let image = |name, samples, usage| {
            let size = Extent3d { width: pass.width, height: pass.height, depth_or_array_layers: 1 };
            let usage = usage | TextureUsages::TEXTURE_BINDING;
            texture(&gpu.device, name, size, HALF, samples, usage).create_view(&Default::default())
        };
        let asked = image("polished surface", samples, TextureUsages::RENDER_ATTACHMENT);
        let answer = image("ray reflection", 1, TextureUsages::STORAGE_BINDING);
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
                at(if samples > 1 { 3 } else { 1 }, &asked),
                at(2, &answer),
            ],
        });
        let polish = pass.polish_group(gpu, layout, &answer, nearest)?;
        Ok(Self { asked, answer, camera, trace, polish })
    }

    fn bytes(&self) -> u64 {
        [&self.asked, &self.answer]
            .map(|view| {
                let (size, samples) = (view.texture().size(), view.texture().sample_count());
                8 * u64::from(size.width) * u64::from(size.height) * u64::from(samples)
            })
            .iter()
            .sum()
    }
}

/// Kept beside the drawing that only searches the screen, which stays ready for a picture without a ray scene.
pub(in crate::renderer) struct Mirrors {
    tools: Arc<Tools>,
    asking: Pipelines,
    pub(in crate::renderer) using: Pipelines,
    layout: BindGroupLayout,
    targets: Option<Targets>,
    /// The probes and the sky, only in a picture that sends rays.
    light: Option<BindGroup>,
    fault: Option<Fault>,
}

impl Mirrors {
    pub(in crate::renderer) fn new(
        cache: &Cache,
        layout: &BindGroupLayout,
        (asking, fault): (Pipelines, Option<Fault>),
        using: Pipelines,
        old: Option<&Self>,
    ) -> Result<Self> {
        let tools = cache.mirrors.clone().ok_or_else(|| {
            Fault::new("Ray reflections were not prepared before drawing")
                .fix("Load a view with rays.mirrors and a polished surface before finish_loading")
        })??;
        // Another list of materials has the same size and samples.
        let targets = old.and_then(|old| old.targets.clone());
        Ok(Self { tools, asking, using, layout: layout.clone(), targets, light: None, fault })
    }

    pub(in crate::renderer) fn group(&self) -> Option<&BindGroup> {
        self.light.as_ref().and(self.targets.as_ref()).map(|t| &t.polish)
    }

    fn select(&mut self, pass: &ScenePass, gpu: &Gpu, view: &View, frame: &Frame, nearest: &TextureView) -> Result<()> {
        gpu.check()?;
        if self.targets.is_none() {
            self.targets = Some(Targets::new(pass, gpu, &self.tools, &self.layout, nearest)?);
        }
        let around = pass.around();
        let light = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("ray mirror surroundings"),
            layout: &self.tools.light,
            entries: &[
                BindGroupEntry { binding: 0, resource: BindingResource::Sampler(&pass.samplers[0]) },
                BindGroupEntry { binding: 1, resource: BindingResource::Sampler(&pass.samplers[2]) },
                BindGroupEntry { binding: 2, resource: BindingResource::Sampler(&pass.samplers[6]) },
                at(3, &pass.cube),
                BindGroupEntry { binding: 8, resource: around.head.as_entire_binding() },
                at(9, &around.depths),
                at(10, &around.lights),
                BindGroupEntry { binding: 11, resource: around.homes.as_entire_binding() },
                at(12, &around.parts),
            ],
        });
        gpu.check()?;
        if let Some(targets) = &self.targets {
            gpu.queue.write_buffer(&targets.camera, 0, bytemuck::bytes_of(&Camera::new(pass, frame, view)));
        }
        self.light = Some(light);
        Ok(())
    }
}

impl ScenePass {
    /// Whether this picture sends rays, once its ray scene, probes and camera are known. A failure costs only this
    /// picture its rays. The next one tries again.
    pub(in crate::renderer) fn select_ray_mirrors(&mut self, gpu: &Gpu, view: &View, frame: &Frame) {
        let Some(mut picture) = self.polish.take() else { return };
        picture.ray_fault = None;
        if let Some(Ok(mirrors)) = &mut picture.mirrors {
            mirrors.light = None;
            let asks = picture.report.draws != 0 && !self.skips("ray mirror") && wanted(&self.batch.environment);
            if asks && self.rays().is_some() {
                picture.ray_fault = mirrors.select(self, gpu, view, frame, &picture.nearest.blocks).err();
            }
        }
        self.polish = Some(picture);
    }

    pub(in crate::renderer) fn trace_mirrors(&self, graph: &mut Graph, plan: &Plan, picture: &polish::Picture) {
        let (Some(scene), Some(Ok(mirrors))) = (self.rays(), &picture.mirrors) else { return };
        let (Some(targets), Some(light)) = (&mirrors.targets, &mirrors.light) else { return };
        {
            let attachment = target(&targets.asked, LoadOp::Clear(Color::TRANSPARENT));
            let depth = depth(&self.depth, LoadOp::Load, StoreOp::Store);
            let mut pass = graph.render("ray mirror surface", &[Some(attachment)], Some(depth));
            self.draw_polish(&mut pass, plan, picture, &mirrors.asking, &picture.group);
        }
        let mut pass = graph.compute("ray mirror");
        pass.set_pipeline(&mirrors.tools.trace[usize::from(self.quality.samples > 1)]);
        pass.set_bind_group(0, &scene.group, &[]);
        pass.set_bind_group(1, &targets.trace, &[]);
        pass.set_bind_group(2, light, &[]);
        pass.dispatch_workgroups(self.width.div_ceil(8), self.height.div_ceil(8), 1);
    }
}

impl Renderer {
    /// Ray reflections of the last recorded view. None if it has no ray scene or shows no polished surface.
    pub fn ray_mirror_report(&self) -> Option<RayMirrorReport> {
        let pass = self.last().ok()?;
        let picture = pass.polished()?;
        pass.rays()?;
        Some(match picture.mirrors.as_ref()? {
            Err(fault) => RayMirrorReport { fault: Some(fault.clone()), ..Default::default() },
            Ok(mirrors) => RayMirrorReport {
                draws: if mirrors.light.is_some() { picture.report.draws } else { 0 },
                bytes: mirrors.targets.as_ref().map_or(0, Targets::bytes),
                fault: picture.ray_fault.as_ref().or(mirrors.fault.as_ref()).cloned(),
            },
        })
    }
}

#[test]
fn the_view_matches_its_shader() -> Result<()> {
    let module = agentengine_gpu::reflect("ray_mirror.wgsl")?.module;
    let size = |name: &str| {
        module.types.iter().find_map(|(_, ty)| match &ty.inner {
            naga::TypeInner::Struct { span, .. } if ty.name.as_deref() == Some(name) => Some(*span as usize),
            _ => None,
        })
    };
    assert_eq!(size("MirrorView"), Some(size_of::<Camera>()));
    assert_eq!(size("MirrorLamp"), Some(size_of::<Light>()));
    Ok(())
}
