//! The inspection picture uses the same queries and scene as a lighting pass.
use super::super::{Gpu, Graph, ScenePass, View, at};
use agentengine_core::Result;
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::path::Path;

pub(super) struct Tools {
    pub layout: BindGroupLayout,
    camera: BindGroupLayout,
    show: ComputePipeline,
    /// Does nothing. Only on Metal, see the end of the ray build.
    pub reach: Option<ComputePipeline>,
}

impl Tools {
    pub fn new(gpu: &Gpu, shaders: &Path) -> Result<Self> {
        gpu.can_trace()?;
        let device = &gpu.device;
        let layout = |label, types: &[BindingType]| {
            let entries: Vec<_> = types
                .iter()
                .enumerate()
                .map(|(i, &ty)| BindGroupLayoutEntry {
                    binding: i as u32,
                    visibility: ShaderStages::COMPUTE,
                    ty,
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(label), entries: &entries })
        };
        let buffer = |ty| BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
        let read = buffer(BufferBindingType::Storage { read_only: true });
        let scene = layout(
            "ray scene",
            &[
                BindingType::AccelerationStructure { vertex_return: false },
                read,
                read,
                BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: false },
                    view_dimension: TextureViewDimension::D2Array,
                    multisampled: false,
                },
            ],
        );
        let camera = layout(
            "ray inspection",
            &[
                buffer(BufferBindingType::Uniform),
                BindingType::StorageTexture {
                    access: StorageTextureAccess::WriteOnly,
                    view_dimension: TextureViewDimension::D2,
                    format: TextureFormat::Rgba8Unorm,
                },
            ],
        );
        let mut list = Pipelines::default();
        let file = shaders.join("ray_scene.wgsl");
        let mut declare = |name, entry, groups: &[Option<&BindGroupLayout>]| {
            let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            list.declare(name, &file, move |device, module, cache| {
                Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&layout),
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache,
                }))
            })
        };
        declare("ray inspection", "show_rays", &[Some(&scene), Some(&camera)])?;
        let metal = gpu.adapter.get_info().backend == Backend::Metal;
        if metal {
            declare("ray reach", "reach", &[Some(&scene)])?;
        }
        gpu.check()?;
        list.load(gpu)?;
        let get = |name| -> Result<_> {
            match list.get(name)? {
                Pipeline::Compute(p) => Ok(p.clone()),
                Pipeline::Render(_) => unreachable!(),
            }
        };
        let show = get("ray inspection")?;
        let reach = if metal { Some(get("ray reach")?) } else { None };
        Ok(Self { layout: scene, camera, show, reach })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Eye {
    eye: [f32; 3],
    near: f32,
    right: [f32; 3],
    far: f32,
    up: [f32; 3],
    parallel: u32,
    forward: [f32; 3],
    pad: u32,
    half_size: [f32; 2],
    shift: [f32; 2],
}

pub(super) struct Overlay {
    camera: Buffer,
    view: TextureView,
    group: BindGroup,
}

impl Overlay {
    pub fn new(gpu: &Gpu, tools: &Tools, [width, height]: [u32; 2]) -> Result<Self> {
        let camera = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("ray camera"),
            size: size_of::<Eye>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let image = agentengine_gpu::texture(
            &gpu.device,
            "ray inspection",
            Extent3d { width, height, depth_or_array_layers: 1 },
            TextureFormat::Rgba8Unorm,
            1,
            TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
        );
        gpu.check()?;
        let view = image.create_view(&Default::default());
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("ray inspection"),
            layout: &tools.camera,
            entries: &[BindGroupEntry { binding: 0, resource: camera.as_entire_binding() }, at(1, &view)],
        });
        gpu.check()?;
        Ok(Self { camera, view, group })
    }

    pub fn update(&self, gpu: &Gpu, view: &View) {
        let [right, up, back] = view.pose.axes;
        let eye = Eye {
            eye: view.pose.origin.map(|v| v as f32),
            near: view.near as f32,
            right: right.map(|v| v as f32),
            far: view.far as f32,
            up: up.map(|v| v as f32),
            parallel: view.parallel.into(),
            forward: back.map(|v| -v as f32),
            pad: 0,
            half_size: [view.width as f32, view.height as f32],
            shift: view.shift.map(|v| v as f32),
        };
        gpu.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&eye));
    }
}

impl ScenePass {
    pub(in crate::renderer) fn show_rays(&self, graph: &mut Graph) {
        let Some(scene) = self.rays() else { return };
        let Some(overlay) = &scene.overlay else { return };
        {
            let mut pass = graph.compute("ray inspection");
            pass.set_pipeline(&scene.tools.show);
            pass.set_bind_group(0, &scene.group, &[]);
            pass.set_bind_group(1, &overlay.group, &[]);
            pass.dispatch_workgroups(self.width.div_ceil(8), self.height.div_ceil(8), 1);
        }
        self.copy.copy(&self.device, &mut graph.encoder, &overlay.view, &self.output());
    }
}
