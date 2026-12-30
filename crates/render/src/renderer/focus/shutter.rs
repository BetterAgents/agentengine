//! Sample the depth under the eye, meter this scene and blur what moved during its exposure.
//! All three steps read this picture. The only other inputs are the two poses of the same tick.
mod tools;
pub(super) use tools::Made;
use tools::Tools;

use super::{Gpu, Graph, Result, ScenePass, View, at, numbers, target};
use crate::{Motion, Mover, Pose, Range, pose::to_f32};
use agentengine_core::{Fault, Transform3D, Vec3};
use agentengine_gpu::wgpu::*;
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;

/// See include/shutter.wgsl. At most half a tile to either side, so the nearest
/// four tiles hold every subject that can reach a pixel.
const TILE: u32 = 32;
type Matrix = [[f32; 4]; 4];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Camera {
    extent: [f32; 4],
    lens: [f32; 4],
    depth: [f32; 4],
    adjust: [f32; 4],
    eyes: [Matrix; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Subject {
    local: Matrix,
    ends: [Matrix; 2],
    lo: [f32; 4],
    hi: [f32; 4],
    rect: [f32; 4],
}

/// First narrow the work to the projected box. The shader tests the actual visible point
/// against the turned box, so a post in front or a wall behind keeps its own motion.
fn subject(view: &View, eyes: &[Pose; 2], mover: &Mover) -> Option<Subject> {
    let Mover { place, bounds, samples } = *mover;
    if !place.is_finite() || place.basis.determinant().abs() < 1e-12 || !samples.iter().all(|p| p.is_finite()) {
        return None;
    }
    let eye = view.pose;
    let held = eye.inverse().mul(&place.into());
    let mut rect = [1., 1., -1., -1.];
    let mut in_front = false;
    for i in 0..8 {
        let [x, y, z] = held.apply(bounds.get_endpoint(i).to_array().map(f64::from));
        in_front |= -z >= view.near;
        let size = if view.parallel { 1. } else { (-z).max(view.near) };
        let x = (x / size - view.shift[0]) / view.width;
        let y = (y / size - view.shift[1]) / view.height;
        rect = [x.min(rect[0]), y.min(rect[1]), x.max(rect[2]), y.max(rect[3])];
    }
    let rect = rect.map(|v| v.clamp(-1., 1.) as f32);
    if !in_front || rect[0] >= rect[2] || rect[1] >= rect[3] {
        return None;
    }
    let inverse = Transform3D { basis: place.basis.inverse(), origin: Vec3::ZERO };
    let local = Pose::from(inverse).mul(&eye.relative(place.origin.to_array().map(f64::from)));
    let ends = [0, 1].map(|i| to_f32(&eyes[i].inverse().mul(&samples[i].into()).matrix()));
    let pad = bounds.size.abs() * 0.0001 + Vec3::splat(0.0001);
    let vector = |p: Vec3| [p.x, p.y, p.z, 0.];
    Some(Subject {
        local: to_f32(&local.matrix()),
        ends,
        lo: vector(bounds.position - pad),
        hi: vector(bounds.position + bounds.size + pad),
        rect,
    })
}

fn buffer(device: &Device, size: u64, usage: BufferUsages) -> Buffer {
    device.create_buffer(&BufferDescriptor { label: Some("shutter"), size, usage, mapped_at_creation: false })
}

fn group(device: &Device, layout: BindGroupLayout, entries: &[BindGroupEntry]) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor { label: Some("shutter"), layout: &layout, entries })
}

fn bound(binding: u32, buffer: &Buffer) -> BindGroupEntry<'_> {
    BindGroupEntry { binding, resource: buffer.as_entire_binding() }
}

pub struct Shutter {
    tools: Arc<Tools>,
    uniform: Buffer,
    /// The first word replaces the distance term of the lens uniform.
    measured: Buffer,
    autofocus: Option<BindGroup>,
    exposure: Option<(BindGroup, BindGroup)>,
    moving: Option<Moving>,
    subjects: Vec<Subject>,
    active: bool,
}

impl Shutter {
    fn new(pass: &ScenePass, tools: Arc<Tools>) -> Self {
        let device = &pass.device;
        let uniform = buffer(device, size_of::<Camera>() as u64, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let measured = buffer(device, 16, BufferUsages::UNIFORM | BufferUsages::STORAGE | BufferUsages::COPY_SRC);
        let autofocus = tools.focus.as_ref().map(|p| {
            group(
                device,
                p.get_bind_group_layout(0),
                &[bound(0, &uniform), at(2, pass.post_depth()), bound(3, &measured)],
            )
        });
        let exposure = tools.exposure.as_ref().map(|(meter, expose)| {
            let picture = &pass.display()[0];
            (
                group(
                    device,
                    meter.get_bind_group_layout(0),
                    &[bound(0, &uniform), at(1, picture), bound(3, &measured)],
                ),
                group(device, expose.get_bind_group_layout(0), &[at(1, picture), bound(4, &measured)]),
            )
        });
        Self { tools, uniform, measured, autofocus, exposure, moving: None, subjects: Vec::new(), active: false }
    }
}

/// No textures or passes for a still camera in a still scene.
struct Moving {
    velocity: TextureView,
    movers: Buffer,
    write: BindGroup,
    longest: BindGroup,
    streak: BindGroup,
}

impl Moving {
    fn new(pass: &ScenePass, shutter: &Shutter, steps: &(RenderPipeline, ComputePipeline, RenderPipeline)) -> Self {
        let device = &pass.device;
        let make = |label, divisor: u32, usage| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width: pass.display_size()[0].div_ceil(divisor),
                        height: pass.display_size()[1].div_ceil(divisor),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::Rgba16Float,
                    usage: TextureUsages::TEXTURE_BINDING | usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default())
        };
        let velocity = make("motion", 1, TextureUsages::RENDER_ATTACHMENT);
        let tiles = make("longest motion", TILE, TextureUsages::STORAGE_BINDING);
        let size = shutter.subjects.len().next_power_of_two() * size_of::<Subject>();
        let movers = buffer(device, size as u64, BufferUsages::STORAGE | BufferUsages::COPY_DST);
        let write = group(
            device,
            steps.0.get_bind_group_layout(0),
            &[bound(0, &shutter.uniform), at(2, pass.post_depth()), bound(5, &movers)],
        );
        let longest = group(device, steps.1.get_bind_group_layout(0), &[at(6, &velocity), at(7, &tiles)]);
        let streak = group(
            device,
            steps.2.get_bind_group_layout(0),
            &[
                bound(0, &shutter.uniform),
                at(1, &pass.display()[0]),
                bound(4, &shutter.measured),
                at(6, &velocity),
                at(8, &tiles),
                BindGroupEntry { binding: 9, resource: BindingResource::Sampler(&pass.samplers[2]) },
            ],
        );
        Self { velocity, movers, write, longest, streak }
    }
}

impl crate::Renderer {
    /// Focus distance in metres and multiplier applied by the light meter for the most
    /// recently submitted view. An inactive meter has no value, even if it ran before.
    /// Only an inspector needs this wait. Drawing a picture never reads the meters back.
    pub fn camera_readings(&self, gpu: &Gpu) -> Result<[Option<f32>; 2]> {
        let pass = self.last()?;
        let Some(s) = &pass.shutter else { return Ok([None; 2]) };
        let env = &pass.batch.environment;
        let focus = env.autofocus
            && pass.focus.is_some()
            && s.autofocus.is_some()
            && !pass.skips("autofocus")
            && !pass.skips("focus");
        let light = env.auto_exposure && s.exposure.is_some() && !pass.skips("auto exposure");
        if !focus && !light {
            return Ok([None; 2]);
        }
        let copy = buffer(&gpu.device, 16, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&s.measured, 0, &copy, 0, 16);
        let bytes = gpu.map_read(&copy, gpu.submit(encoder)?)?;
        let [_, gain, metres, _]: [f32; 4] = bytemuck::pod_read_unaligned(&bytes);
        Ok([focus.then_some(metres), light.then_some(gain)])
    }
}

impl ScenePass {
    pub(in crate::renderer) fn prepare_shutter(
        &mut self,
        gpu: &Gpu,
        camera: &crate::View,
        tools: Option<Arc<Tools>>,
    ) -> Result<()> {
        let Some(tools) = tools else {
            self.shutter = None;
            return Ok(());
        };
        let env = &camera.environment;
        let exposure = env.auto_exposure && !self.skips("auto exposure");
        let focus = env.focus.as_ref().filter(|_| env.autofocus && !self.skips("autofocus"));
        let motion = env.motion.as_deref().filter(|m| m.moving() && !self.skips("motion blur"));
        let mut shutter = self
            .shutter
            .take()
            .filter(|s| Arc::ptr_eq(&s.tools, &tools))
            .unwrap_or_else(|| Box::new(Shutter::new(self, tools)));
        let view = View::new(camera, self.display_size());
        let [w, h] = self.display_size().map(|n| n as f32);
        let mut params = Camera {
            extent: [w, h, 1. / w, 1. / h],
            lens: [view.width, view.height, view.shift[0], view.shift[1]].map(|v| v as f32),
            depth: [
                view.near as f32,
                view.far as f32,
                f32::from(u8::from(view.parallel)),
                focus.map_or(0., |f| -numbers(f, &view, self.display_size()[1])[1]),
            ],
            adjust: [
                0.,
                0.,
                match env.range {
                    Range::Scene { exposure, .. } => (-exposure).exp2(),
                    Range::Display => 1.,
                },
                f32::from(u8::from(exposure)),
            ],
            eyes: Default::default(),
        };
        shutter.active = false;
        if let Some(Motion { camera, movers, fraction, part }) = motion
            && let Some(steps) = &shutter.tools.motion
        {
            shutter.subjects.clear();
            shutter.subjects.extend(movers.iter().filter_map(|m| subject(&view, camera, m)));
            shutter.active = camera[0] != camera[1] || !shutter.subjects.is_empty();
            if shutter.active {
                let size = shutter.subjects.len().next_power_of_two() * size_of::<Subject>();
                if size as u64 > gpu.device.limits().max_storage_buffer_binding_size {
                    return Err(Fault::new(format!("{} moving subjects in one view", shutter.subjects.len()))
                        .fix("Group parts of a moving subject or disable motion blur for this view"));
                }
                if shutter.moving.as_ref().is_none_or(|m| m.movers.size() < size as u64) {
                    shutter.moving = Some(Moving::new(self, &shutter, steps));
                }
                if let Some(moving) = &shutter.moving
                    && !shutter.subjects.is_empty()
                {
                    gpu.queue.write_buffer(&moving.movers, 0, bytemuck::cast_slice(&shutter.subjects));
                }
                params.eyes = camera.map(|end| to_f32(&end.inverse().mul(&view.pose).matrix()));
                params.adjust[0] = fraction * 0.5;
                params.adjust[1] = (0.018 * h / part).min(TILE as f32 * 0.5);
            }
        } else if env.motion.is_none() {
            shutter.moving = None;
        }
        if exposure || focus.is_some() || shutter.active {
            gpu.queue.write_buffer(&shutter.uniform, 0, bytemuck::bytes_of(&params));
        }
        self.shutter = Some(shutter);
        Ok(())
    }

    pub(in crate::renderer) fn blurs_motion(&self) -> bool {
        self.shutter.as_ref().is_some_and(|s| s.active)
    }
    pub(in crate::renderer) fn lens_depth(&self) -> bool {
        self.focus.is_some() || self.blurs_motion()
    }

    pub(in crate::renderer) fn take_picture(&self, graph: &mut Graph) {
        let Some(s) = &self.shutter else { return };
        let env = &self.batch.environment;
        if let (Some(lens), Some(step), Some(group)) = (&self.focus, &s.tools.focus, &s.autofocus)
            && env.autofocus
            && !self.skips("autofocus")
            && !self.skips("focus")
        {
            compute(graph, "autofocus", step, group, [1, 1]);
            graph.encoder.copy_buffer_to_buffer(&s.measured, 0, &lens.uniform, 0, 4);
        }
        let exposure = s
            .tools
            .exposure
            .as_ref()
            .zip(s.exposure.as_ref())
            .filter(|_| env.auto_exposure && !self.skips("auto exposure"));
        if let Some(((meter, _), (sample, _))) = exposure {
            compute(graph, "auto exposure", meter, sample, [1, 1]);
        }
        // The original resolved background of transparent objects is free now.
        let (label, step, group) = if let (Some(m), Some((write, longest, streak))) =
            (s.moving.as_ref().filter(|_| s.active), &s.tools.motion)
        {
            draw(graph, "motion blur", &m.velocity, write, &m.write, 6, 1 + s.subjects.len() as u32);
            let tiles = self.display_size().map(|n| n.div_ceil(TILE));
            compute(graph, "motion blur", longest, &m.longest, tiles);
            ("motion blur", streak, &m.streak)
        } else if let Some(((_, expose), (_, group))) = exposure {
            ("auto exposure", expose, group)
        } else {
            return;
        };
        draw(graph, label, self.post_behind(), step, group, 3, 1);
        graph.encoder.copy_texture_to_texture(
            self.post_behind().texture().as_image_copy(),
            self.display()[0].texture().as_image_copy(),
            self.post_behind().texture().size(),
        );
    }
}

fn compute(graph: &mut Graph, name: &'static str, step: &ComputePipeline, group: &BindGroup, groups: [u32; 2]) {
    let mut pass = graph.compute(name);
    pass.set_pipeline(step);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], 1);
}

fn draw(
    graph: &mut Graph,
    name: &'static str,
    view: &TextureView,
    step: &RenderPipeline,
    group: &BindGroup,
    vertices: u32,
    instances: u32,
) {
    let mut pass = graph.render(name, &[Some(target(view, LoadOp::Clear(Color::TRANSPARENT)))], None);
    pass.set_pipeline(step);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..vertices, 0..instances);
}
