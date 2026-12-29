//! Clouds and particles add to one map. Each light face needs only one draw for all its clouds.
use super::{LightView, Map};
use crate::{
    pose::*,
    renderer::{Renderer, ScenePass, View, air, materials::Programs},
};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, Pipeline, Pipelines, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::path::Path;

/// The work of cloud shadows in the last picture. A cloud can appear in several maps or faces.
#[derive(Clone, Copy, Debug, Default)]
pub struct CloudReport {
    /// Distinct clouds drawn into any map.
    pub clouds: usize,
    /// Instances drawn for the sun, then for the lamps.
    pub sun: usize,
    pub lamps: usize,
    /// One draw for each face or cascade with clouds.
    pub draws: usize,
    /// Bytes of instance data uploaded for this picture.
    pub uploaded: usize,
    /// Bytes of the maps used by the clouds, shared with any particles.
    pub maps: u64,
    /// How strongly the even mist takes light from the sun.
    pub mist: f32,
}

impl Renderer {
    pub fn cloud_shadows(&self) -> Option<CloudReport> {
        let pass = self.last().ok()?;
        let env = &pass.batch.environment;
        let mist = env.air.as_ref().map_or(0., |air| air.sun);
        if !env.cloud_shadows && mist == 0. {
            return None;
        }
        let smoke = &pass.smoke;
        let mut report = smoke.clouds.report;
        report.mist = mist;
        for (count, map) in [(report.sun, &smoke.sun), (report.lamps, &smoke.lamps)] {
            if let Some(map) = map.as_ref().filter(|_| count > 0) {
                report.maps += u64::from(map.texture().width()) * u64::from(map.texture().height()) * 8;
            }
        }
        Some(report)
    }
}

impl Programs {
    /// An ordinary guest needs only the readers. The writer is the same for every target and sample count.
    pub fn prepare_clouds(&mut self, gpu: &Gpu, shaders: &Path, wanted: bool) -> Result<()> {
        if !wanted || self.cloud_shadow.is_some() {
            return Ok(());
        }
        if self.sealed {
            return Err(Fault::new("Unloaded cloud shadows in play")
                .fix("Give Renderer::preload_with a view with Environment::cloud_shadows before finish_loading"));
        }
        let mut list = Pipelines::default();
        list.declare("clouds", shaders.join("cloud_shadow.wgsl"), |device, module, cache| {
            let add = BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            };
            let target = ColorTargetState {
                format: Renderer::GUEST_SMOKE,
                blend: Some(BlendState { color: add, alpha: add }),
                write_mask: ColorWrites::ALL,
            };
            let vertices = VertexBufferLayout {
                array_stride: size_of::<Cast>() as u64,
                step_mode: VertexStepMode::Instance,
                attributes: &vertex_attr_array![
                    0 => Float32x4, 1 => Float32x4, 2 => Float32x4,
                    3 => Float32x4, 4 => Float32x4, 5 => Float32x4,
                    6 => Float32x4, 7 => Float32x2,
                ],
            };
            Pipeline::Render(device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("cloud shadows"),
                layout: None,
                vertex: VertexState {
                    module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(vertices)],
                },
                primitive: PrimitiveState { cull_mode: Some(Face::Front), ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(target)],
                }),
                multiview_mask: None,
                cache,
            }))
        })?;
        list.load(gpu)?;
        let Pipeline::Render(pipeline) = list.get("clouds")? else { unreachable!() };
        self.cloud_shadow = Some(pipeline.clone());
        Ok(())
    }
}

pub(super) struct Caster {
    place: Pose,
    bounds: Bounds,
    density: f32,
    edge: f32,
    round: bool,
}

/// One instance of the back faces of a box. See `cloud_shadow.wgsl`.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Cast {
    to_light: [[f32; 4]; 3],
    to_cloud: [[f32; 4]; 3],
    face: [f32; 4],
    parallel_near: [f32; 2],
}

#[derive(Default)]
pub(super) struct Casters {
    pub(super) list: Vec<Caster>,
    buffer: Option<Buffer>,
    report: CloudReport,
}

impl ScenePass {
    /// The coarser texel grid must not move hard shadows just because the writer was prepared.
    pub(in crate::renderer) fn coarse_shadows(&self) -> bool {
        self.batch.environment.guest_shadows || !self.smoke.clouds.list.is_empty()
    }

    /// A cloud can stand outside the picture and still be between it and a light.
    pub(in crate::renderer) fn cloud_casters(&mut self, view: &View) -> Vec<Bounds> {
        let env = &self.batch.environment;
        let casters = &mut self.smoke.clouds;
        casters.list.clear();
        casters.report = CloudReport::default();
        let Some(air) = env.air.as_ref().filter(|_| env.cloud_shadows) else { return Vec::new() };
        let distance = |bounds: &Bounds| bounds.distance(view.pose.origin);
        for cloud in air.clouds.iter().filter(|c| c.shadow > 0. && c.density > 0.) {
            let place = air::shape(cloud, self.batch.origin);
            let bounds = Bounds::new(&place, &[-1., -1., -1., 2., 2., 2.], 0.);
            if distance(&bounds) <= air::END && air::inverse(&place).is_some() {
                casters.list.push(Caster {
                    bounds,
                    place,
                    density: cloud.density * cloud.shadow,
                    edge: cloud.edge.clamp(0.01, 1.),
                    round: cloud.round,
                });
            }
        }
        if casters.list.len() > air::CLOUDS {
            casters.list.sort_by(|a, b| distance(&a.bounds).total_cmp(&distance(&b.bounds)));
            casters.list.truncate(air::CLOUDS);
        }
        casters.list.iter().map(|c| c.bounds).collect()
    }
}

impl Casters {
    pub(super) fn write(&mut self, gpu: &Gpu, views: &mut [LightView]) {
        let mut rows = Vec::new();
        let mut seen = 0u64;
        for view in views {
            let first = rows.len();
            let into = view.camera.inverse();
            for (i, cloud) in self.list.iter().enumerate() {
                if !cloud.bounds.inside(&view.planes) {
                    continue;
                }
                let mut place = into.mul(&cloud.place);
                // Reversing one axis leaves the shape alone and keeps the winding outward.
                if place.mirrored() {
                    place.axes[0] = scale(place.axes[0], -1.);
                }
                let Some(mut to_cloud) = air::inverse(&place) else { continue };
                to_cloud[0][3] = cloud.density;
                to_cloud[1][3] = cloud.edge;
                to_cloud[2][3] = f32::from(u8::from(cloud.round));
                rows.push(Cast {
                    to_light: place.rows(),
                    to_cloud,
                    face: [1. / view.half[0], 1. / view.half[1], view.zero, view.per_metre].map(|x| x as f32),
                    parallel_near: [f32::from(u8::from(view.parallel)), view.near as f32],
                });
                seen |= 1 << i;
            }
            view.clouds = first as u32..rows.len() as u32;
            if !view.clouds.is_empty() {
                self.report.draws += 1;
                match view.map {
                    Map::Sun => self.report.sun += view.clouds.len(),
                    Map::Lamps => self.report.lamps += view.clouds.len(),
                }
            }
        }
        if rows.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice(&rows);
        self.report.clouds = seen.count_ones() as usize;
        self.report.uploaded = bytes.len();
        let size = bytes.len() as u64;
        if self.buffer.as_ref().is_none_or(|b| b.size() < size) {
            self.buffer = Some(gpu.device.create_buffer(&BufferDescriptor {
                label: Some("cloud shadows"),
                size: size.next_power_of_two(),
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        gpu.queue.write_buffer(self.buffer.as_ref().expect("room for the clouds"), 0, bytes);
    }

    pub(super) fn draw(&self, pass: &mut RenderPass, pipeline: &RenderPipeline, light: &LightView) {
        if let Some(buffer) = self.buffer.as_ref().filter(|_| !light.clouds.is_empty()) {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..36, light.clouds.clone());
        }
    }
}
