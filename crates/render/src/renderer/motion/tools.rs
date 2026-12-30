//! Layouts and pipelines made only for a target with motion, while loading.
use super::super::{Gpu, OUTPUT, Result, materials};
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};

pub(in crate::renderer) struct Tools {
    pub surface: [BindGroupLayout; 2],
    pub align: ComputePipeline,
    pub remember: ComputePipeline,
    pub resolve: RenderPipeline,
    pub overlay: RenderPipeline,
}
pub(super) const FORMATS: [TextureFormat; 5] = [
    TextureFormat::Rgba16Float,
    TextureFormat::R32Float,
    TextureFormat::Rg16Float,
    TextureFormat::R8Unorm,
    TextureFormat::R8Unorm,
];

fn texture(binding: u32, filterable: bool, multisampled: bool) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable },
            view_dimension: TextureViewDimension::D2,
            multisampled,
        },
        count: None,
    }
}
fn buffer(binding: u32, visibility: ShaderStages, ty: BufferBindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry { visibility, ..materials::buffer_entry(binding, ty) }
}

impl Tools {
    pub const COUNT: usize = 4;

    pub fn new(gpu: &Gpu, samples: u32) -> Result<Self> {
        let d = &gpu.device;
        let group = |label, entries: &[BindGroupLayoutEntry]| {
            d.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let layout = |label, entries: &[BindGroupLayoutEntry]| {
            d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(&group(label, entries))],
                immediate_size: 0,
            })
        };
        let uniform = BufferBindingType::Uniform;
        let read = BufferBindingType::Storage { read_only: true };
        let write = BufferBindingType::Storage { read_only: false };
        let surface = [false, true].map(|behind| {
            let mut entries = vec![
                buffer(3, ShaderStages::VERTEX, uniform),
                buffer(4, ShaderStages::VERTEX, read),
                buffer(5, ShaderStages::FRAGMENT, uniform),
                buffer(6, ShaderStages::VERTEX, read),
            ];
            if behind {
                entries.extend([texture(0, true, false), texture(1, false, false)]);
            }
            group("previous surface", &entries)
        });
        let mut list = Pipelines::default();
        for (name, count) in [("align_rows", 5), ("remember", 3)] {
            let rows = [read, read, write, read, uniform];
            let entries: Vec<_> =
                rows.iter().enumerate().map(|(i, &ty)| buffer(i as u32, ShaderStages::COMPUTE, ty)).collect();
            let layout = layout(name, &entries[..count]);
            list.declare_embedded(name, "motion/rows.wgsl", include_str!("rows.wgsl"), move |d, module, cache| {
                Pipeline::Compute(d.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    module,
                    cache,
                    layout: Some(&layout),
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                }))
            })?;
        }
        let many = samples > 1;
        let depth = BindGroupLayoutEntry {
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Depth,
                view_dimension: TextureViewDimension::D2,
                multisampled: many,
            },
            ..texture(3, false, many)
        };
        let resolve = layout(
            "motion inputs",
            &[
                buffer(0, ShaderStages::FRAGMENT, uniform),
                texture(1, false, false),
                texture(2, false, false),
                depth,
                texture(4, false, many),
                texture(5, false, false),
            ],
        );
        let overlay = layout("motion overlay", &[0, 1, 2].map(|i| texture(i, false, false)));
        let source = if many {
            concat!(
                "@group(0) @binding(3) var depth: texture_depth_multisampled_2d;\n",
                "@group(0) @binding(4) var moving: texture_multisampled_2d<f32>;\n",
                include_str!("resolve.wgsl")
            )
        } else {
            concat!(
                "@group(0) @binding(3) var depth: texture_depth_2d;\n",
                "@group(0) @binding(4) var moving: texture_2d<f32>;\n",
                include_str!("resolve.wgsl")
            )
        };
        for (name, layout, text, formats) in [
            ("motion inputs", resolve, source, &FORMATS[..]),
            ("motion overlay", overlay, include_str!("overlay.wgsl"), &[OUTPUT]),
        ] {
            let targets: Vec<_> = formats
                .iter()
                .map(|&format| Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL }))
                .collect();
            list.declare_embedded(name, format!("{name}.wgsl"), text, move |d, module, cache| {
                let constants = [("SAMPLES", f64::from(samples))];
                let constants = if name == "motion inputs" { &constants[..] } else { &[] };
                Pipeline::Render(d.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(name),
                    cache,
                    layout: Some(&layout),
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
                        entry_point: Some("fs"),
                        compilation_options: PipelineCompilationOptions { constants, ..Default::default() },
                        targets: &targets,
                    }),
                    multiview_mask: None,
                }))
            })?;
        }
        list.load(gpu)?;
        let compute = |name| -> Result<_> {
            let Pipeline::Compute(p) = list.get(name)? else { unreachable!() };
            Ok(p.clone())
        };
        let render = |name| -> Result<_> {
            let Pipeline::Render(p) = list.get(name)? else { unreachable!() };
            Ok(p.clone())
        };
        Ok(Self {
            surface,
            align: compute("align_rows")?,
            remember: compute("remember")?,
            resolve: render("motion inputs")?,
            overlay: render("motion overlay")?,
        })
    }
}

#[test]
fn load_the_single_and_multisample_passes() -> Result<()> {
    let gpu = Gpu::headless()?;
    for samples in [1, 4] {
        Tools::new(&gpu, samples)?;
    }
    gpu.check()
}
