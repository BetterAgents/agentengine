//! Copy only new or relocated runs into the view's local instance buffer.
//! Retained copies already contain their draw index and destination.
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
    parts: Vec<(u32, u32, &'a Buffer)>,
    pub count: usize,
    /// None on the ordinary, densely packed path.
    pub extent: Option<usize>,
    pub previous: Option<&'a Buffer>,
}

impl<'a> Runs<'a> {
    pub fn push(&mut self, draw: u32, first: u32, source: &'a Buffer) {
        self.parts.push((draw, first, source));
        self.count += source.size() as usize / size_of::<Instance>();
    }

    pub fn source(&self, gpu: &Gpu, pipeline: Option<&ComputePipeline>, local: &[Instance]) -> Result<Buffer> {
        let use_as = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let Some(extent) = self.extent else {
            return initialized(gpu, "local instances", bytemuck::cast_slice(local), use_as);
        };
        let width = size_of::<Instance>() as u64;
        let bytes = extent as u64 * width;
        let limits = gpu.device.limits();
        let limit = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size);
        let old = self.previous;
        let source = old.filter(|b| b.size() >= bytes && b.size() / 4 <= bytes).cloned().unwrap_or_else(|| {
            gpu.device.create_buffer(&BufferDescriptor {
                label: Some("view instances"),
                size: bytes.next_power_of_two().min(limit),
                usage: use_as | BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        });
        let relocate = old.filter(|b| **b != source && self.count + local.len() < extent);
        if relocate.is_some() || !self.parts.is_empty() {
            let mut list = gpu.device.create_command_encoder(&CommandEncoderDescriptor { label: Some("place copies") });
            if let Some(before) = relocate {
                // All retained rows keep their addresses, even during growth.
                list.copy_buffer_to_buffer(before, 0, &source, 0, before.size().min(source.size()));
            }
            if !self.parts.is_empty() {
                self.place(gpu, &mut list, &source, pipeline.expect("cell copy pipeline loaded"))?;
            }
            gpu.queue.submit([list.finish()]);
        }
        // Queue writes precede the next submission. Issue these *after* any
        // relocation, so an old row cannot overwrite its new occupant.
        for run in local.chunk_by(|a, b| a.pad[0] + 1 == b.pad[0]) {
            gpu.queue.write_buffer(&source, u64::from(run[0].pad[0]) * width, bytemuck::cast_slice(run));
        }
        Ok(source)
    }

    fn place(&self, gpu: &Gpu, list: &mut CommandEncoder, source: &Buffer, pipeline: &ComputePipeline) -> Result<()> {
        let width = size_of::<Instance>() as u64;
        let mut blocks = Vec::<[u32; 4]>::new();
        for &(draw, first, part) in &self.parts {
            list.copy_buffer_to_buffer(part, 0, source, u64::from(first) * width, part.size());
            let count = (part.size() / width) as u32;
            for i in (0..count).step_by(64) {
                blocks.push([first + i, (count - i).min(64), draw, 0]);
            }
        }
        let runs = initialized(gpu, "cell runs", bytemuck::cast_slice(&blocks), BufferUsages::STORAGE)?;
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("place copies"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry { binding: 0, resource: runs.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: source.as_entire_binding() },
            ],
        });
        let mut pass = list.begin_compute_pass(&ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        let n = blocks.len() as u32;
        pass.dispatch_workgroups(n.min(65535), n.div_ceil(65535), 1);
        Ok(())
    }
}
