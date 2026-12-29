//! Current geometry for probes. A picture keeps the drawn bake and its file
//! intact. Only the input to the live light calculation comes from here.
mod changes;

use super::{Cache, Gpu, Graph, RayReport, Source, Traced};
use crate::{pose::V3, renderer::at};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Pipeline, Pipelines, Submission, initialized, texture, wgpu::*};
use changes::Thing;
use std::{path::Path, sync::Weak};

const FORMAT: TextureFormat = TextureFormat::Rgba32Float;
const GROUP: u32 = 64;
const EACH: u64 = 6 * 16 * 16;

// The drawn probe pipeline uses standard.wgsl with SCENE_LIGHT off.
// Match the energy multiplication there and srgb_to_linear in std.wgsl.
pub(super) fn surface_light(color: [f32; 4], energy: f32) -> [f32; 3] {
    std::array::from_fn(|i| {
        let v = color[i] * energy;
        v * (v * (v * 0.305306011 + 0.682171111) + 0.012522878)
    })
}

/// One pair for the device. No target format, sample count or view enters the shader.
pub(in crate::renderer) struct Programs {
    capture: BindGroupLayout,
    reject: BindGroupLayout,
    trace: ComputePipeline,
    exclude: ComputePipeline,
    /// Stands in for the last atlas where there is none.
    empty: TextureView,
}

impl Programs {
    pub fn new(gpu: &Gpu, shaders: &Path, scene: &BindGroupLayout) -> Result<Self> {
        gpu.can_trace()?;
        let device = &gpu.device;
        let entry = |binding, ty| BindGroupLayoutEntry { binding, ty, visibility: ShaderStages::COMPUTE, count: None };
        let buffer = |binding| {
            entry(
                binding,
                BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            )
        };
        let image = BindingType::StorageTexture {
            format: FORMAT,
            view_dimension: TextureViewDimension::D2,
            access: StorageTextureAccess::WriteOnly,
        };
        let capture = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("what the probes see"),
            entries: &[
                buffer(0),
                entry(1, image),
                entry(
                    4,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: false },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    5,
                    BindingType::Buffer {
                        ty: BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let reject = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("probes in solids"),
            entries: &[buffer(0), buffer(2), buffer(3)],
        });
        let mut list = Pipelines::default();
        let file = shaders.join("ray_probes.wgsl");
        for (name, groups) in
            [("trace_probes", [Some(scene), Some(&capture)]), ("exclude_probes", [None, Some(&reject)])]
        {
            let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: &groups,
                immediate_size: 0,
            });
            list.declare(name, &file, move |device, module, cache| {
                Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&layout),
                    module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache,
                }))
            })?;
        }
        gpu.check()?;
        list.load(gpu)?;
        let pipeline = |name| -> Result<_> {
            match list.get(name)? {
                Pipeline::Compute(p) => Ok(p.clone()),
                Pipeline::Render(_) => unreachable!(),
            }
        };
        let size = Extent3d { width: 1, height: 1, depth_or_array_layers: 1 };
        let empty = texture(device, "no earlier probes", size, FORMAT, 1, TextureUsages::TEXTURE_BINDING);
        let empty = empty.create_view(&Default::default());
        Ok(Self { capture, reject, trace: pipeline("trace_probes")?, exclude: pipeline("exclude_probes")?, empty })
    }
}

// Keep the shifted home in world precision until both translations cancel.
// In the live shader the same home stays in world axes, for lamps and bounces.
fn relative(homes: &[V3], origin: V3) -> Vec<[f32; 4]> {
    homes
        .iter()
        .map(|&home| {
            let [x, y, z] = crate::pose::sub(home, origin).map(|v| v as f32);
            [x, y, z, 0.]
        })
        .collect()
}

/// One atlas per distinct probe scene. Readers need only the pixels, never
/// the TLAS of another recording. Its outstanding build belongs to `written`.
pub(in crate::renderer) struct Atlas {
    pub seen: Texture,
    scene: Traced,
    origins: Buffer,
    reject: BindGroupLayout,
    exclude: ComputePipeline,
    written: Weak<()>,
    receipt: Submission,
    count: u32,
    /// Every ray is of this one scene. Where two surfaces lie in the same place, which of them a ray
    /// meets depends on all the copies, so one that was kept can tell of the other.
    pub whole: bool,
    /// What the rays could meet, and from where. The next atlas keeps the rays that meet no change.
    things: Vec<Thing>,
    masks: u64,
    origin: V3,
    positions: Vec<[f32; 4]>,
}

impl Atlas {
    /// Record construction *and* all queries in this graph. In particular,
    /// a diagnostic graph cannot query the camera's unsubmitted scene.
    pub fn record(
        gpu: &Gpu,
        graph: &mut Graph,
        cache: &mut Cache,
        programs: &Programs,
        source: Source<'_>,
        (previous, keep): (Option<Self>, bool),
        (homes, [width, height]): (&[V3], [u32; 2]),
    ) -> Result<Self> {
        let origin = source.batch.origin;
        let positions = relative(homes, origin);
        let same = |old: &Self| keep && old.available(graph) && old.origin == origin && old.positions == positions;
        let mut before = None;
        let previous = previous.and_then(|old| {
            if same(&old) {
                before = Some((old.seen, old.things, old.masks, old.scene.palette.masks.clone()));
            }
            old.receipt.submitted().then_some(old.scene)
        });
        let mut report = RayReport::default();
        let scene = cache.trace(gpu, graph, source, previous, &mut report)?;
        if report.omitted != 0 || report.reduced != 0 {
            return Err(Fault::new(format!(
                "The probe scene would omit {} copies and simplify {} cutouts",
                report.omitted, report.reduced
            ))
            .fix("Use fewer copies or smaller cutout images in the probe layers, or disable rays.probes"));
        }
        let origins = initialized(
            gpu,
            "positions of ray probes",
            bytemuck::cast_slice(&positions),
            BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        )?;
        let size = Extent3d { width, height, depth_or_array_layers: 1 };
        let usage = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
        let usage = if cfg!(test) { usage | TextureUsages::COPY_SRC } else { usage };
        let seen = texture(&gpu.device, "surfaces seen by ray probes", size, FORMAT, 1, usage);
        let view = seen.create_view(&Default::default());
        let masks = before.as_ref().map_or(0, |(.., count, old)| count + u64::from(*old != scene.palette.masks));
        let things = Thing::all(&scene, masks);
        let whole = before.is_none();
        let boxes = changes::words(before.as_ref().map(|(_, old, ..)| old.as_slice()), &things);
        let boxes = initialized(gpu, "changes for ray probes", bytemuck::cast_slice(&boxes), BufferUsages::STORAGE)?;
        let old = before.map_or_else(|| programs.empty.clone(), |(seen, ..)| seen.create_view(&Default::default()));
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("what the probes see"),
            layout: &programs.capture,
            entries: &[
                BindGroupEntry { binding: 0, resource: origins.as_entire_binding() },
                at(1, &view),
                at(4, &old),
                BindGroupEntry { binding: 5, resource: boxes.as_entire_binding() },
            ],
        });
        gpu.check()?;
        let count = homes.len() as u32;
        {
            let mut pass = graph.compute("trace probes");
            pass.set_pipeline(&programs.trace);
            pass.set_bind_group(0, &scene.group, &[]);
            pass.set_bind_group(1, &group, &[]);
            pass.dispatch_workgroups(count, 1, 1);
        }
        Ok(Self {
            seen,
            scene,
            origins,
            count,
            whole,
            reject: programs.reject.clone(),
            exclude: programs.exclude.clone(),
            written: graph.recording(),
            receipt: graph.submission(),
            things,
            masks,
            origin,
            positions,
        })
    }

    /// Commands earlier in this recording are ordered. Another recording
    /// must wait for a successful submission or make its own atlas.
    pub fn available(&self, graph: &Graph) -> bool {
        self.receipt.submitted() || self.written.ptr_eq(&graph.recording())
    }

    pub fn revision(&self) -> Option<u64> {
        self.receipt.submitted().then_some(self.scene.revision)
    }

    pub fn queries(&self) -> u64 {
        u64::from(self.count) * EACH
    }

    /// Bind the two home tables of this run. Boxes may cover and uncover a
    /// home many times before a triangle or material changes.
    pub fn visibility(&self, gpu: &Gpu, points: &Buffer, homes: &Buffer) -> Result<Visibility> {
        let entries = [(0, &self.origins), (2, points), (3, homes)]
            .map(|(binding, buffer)| BindGroupEntry { binding, resource: buffer.as_entire_binding() });
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("probes in solids"),
            layout: &self.reject,
            entries: &entries,
        });
        gpu.check()?;
        Ok(Visibility { group, pipeline: self.exclude.clone(), count: self.count, origins: self.origins.clone() })
    }
}

pub(in crate::renderer) struct Visibility {
    group: BindGroup,
    pipeline: ComputePipeline,
    count: u32,
    /// Only copied for an explicit inspection, together with the light.
    pub origins: Buffer,
}

impl Visibility {
    /// Call between resetting the box flags and measuring the clipped rays.
    pub fn exclude(&self, graph: &mut Graph) {
        let mut pass = graph.compute("exclude probes");
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &self.group, &[]);
        pass.dispatch_workgroups(self.count.div_ceil(GROUP), 1, 1);
    }
}

#[cfg(test)]
mod tests;
