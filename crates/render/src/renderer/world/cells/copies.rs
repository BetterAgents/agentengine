//! An upload lives independently of any list. On a topology change assemble the view
//! from complete buffers on the card, then fix up its draw and instance indices once.
use super::super::Instance;
use agentengine_core::Result;
use agentengine_gpu::{Gpu, Pipeline, Pipelines, initialized, wgpu::*};

pub(in crate::renderer) fn prepare(gpu: &Gpu) -> Result<ComputePipeline> {
    let mut set = Pipelines::default();
    set.declare_embedded("place_copies", "copies.wgsl", include_str!("copies.wgsl"), |device, module, cache| {
        Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("place copies"),
            module,
            cache,
            layout: None,
            entry_point: Some("place_copies"),
            compilation_options: Default::default(),
        }))
    })?;
    set.load(gpu)?;
    let Pipeline::Compute(p) = set.get("place_copies")? else { unreachable!() };
    Ok(p.clone())
}

#[derive(Default)]
pub(in crate::renderer::world) struct Runs<'a> {
    parts: Vec<(u32, &'a Buffer)>,
    pub count: usize,
}

impl<'a> Runs<'a> {
    pub fn push(&mut self, draw: u32, source: &'a Buffer) {
        self.parts.push((draw, source));
        self.count += source.size() as usize / size_of::<Instance>();
    }

    pub fn source(&self, gpu: &Gpu, pipeline: Option<&ComputePipeline>, local: &[Instance]) -> Result<Buffer> {
        let use_as = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        if self.parts.is_empty() {
            return initialized(gpu, "local instances", bytemuck::cast_slice(local), use_as);
        }
        let width = size_of::<Instance>() as u64;
        let source = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("view instances"),
            size: (local.len() + self.count) as u64 * width,
            usage: use_as,
            mapped_at_creation: false,
        });
        if !local.is_empty() {
            gpu.queue.write_buffer(&source, 0, bytemuck::cast_slice(local));
        }
        let mut list = gpu.device.create_command_encoder(&CommandEncoderDescriptor { label: Some("place copies") });
        let mut first = local.len() as u32;
        let mut blocks = Vec::<[u32; 4]>::new();
        for &(draw, part) in &self.parts {
            list.copy_buffer_to_buffer(part, 0, &source, u64::from(first) * width, part.size());
            let count = (part.size() / width) as u32;
            for i in (0..count).step_by(64) {
                blocks.push([first + i, (count - i).min(64), draw, 0]);
            }
            first += count;
        }
        let runs = initialized(gpu, "cell runs", bytemuck::cast_slice(&blocks), BufferUsages::STORAGE)?;
        let pipeline = pipeline.expect("cell copy pipeline loaded");
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("place copies"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry { binding: 0, resource: runs.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: source.as_entire_binding() },
            ],
        });
        {
            let mut pass = list.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            let n = blocks.len() as u32;
            pass.dispatch_workgroups(n.min(65535), n.div_ceil(65535), 1);
        }
        gpu.queue.submit([list.finish()]);
        Ok(source)
    }
}
