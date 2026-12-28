//! Pack the selected pieces of one material into one indexed draw per view.
use super::super::materials::buffer_entry;
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, Pipeline, Pipelines, initialized, wgpu::*};
use std::ops::Range;

const VIEWS: u32 = 4;
const LANES: u32 = 128;
const COMMAND: u64 = size_of::<[u32; 5]>() as u64;

#[derive(Clone)]
pub(in crate::renderer) struct Programs {
    layout: BindGroupLayout,
    pieces: ComputePipeline,
    blocks: ComputePipeline,
    scatter: ComputePipeline,
}

pub(in crate::renderer) fn load(gpu: &Gpu) -> Result<Programs> {
    let entries = [0, 1, 2, 3, 4, 5].map(|binding| {
        let ty = match binding {
            0 => BufferBindingType::Uniform,
            _ => BufferBindingType::Storage { read_only: binding <= 2 },
        };
        BindGroupLayoutEntry { visibility: ShaderStages::COMPUTE, ..buffer_entry(binding, ty) }
    });
    let layout = gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("join pieces"), entries: &entries });
    let whole = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("join pieces"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let mut set = Pipelines::default();
    for name in ["scan_pieces", "scan_blocks", "scatter_indices"] {
        let whole = whole.clone();
        set.declare_embedded(name, "coalesce.wgsl", include_str!("coalesce.wgsl"), move |device, module, cache| {
            Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(name),
                module,
                cache,
                layout: Some(&whole),
                entry_point: Some(name),
                compilation_options: Default::default(),
            }))
        })?;
    }
    set.load(gpu)?;
    let get = |name| -> Result<ComputePipeline> {
        let Pipeline::Compute(pipeline) = set.get(name)? else { unreachable!() };
        Ok(pipeline.clone())
    };
    Ok(Programs { layout, pieces: get("scan_pieces")?, blocks: get("scan_blocks")?, scatter: get("scatter_indices")? })
}

pub(in crate::renderer) struct Input<'a> {
    /// Four lists from the selector. All commands in the run share a first instance.
    pub commands: &'a Buffer,
    pub stride: u32,
    pub range: Range<u32>,
    pub geometry: &'a Buffer,
    /// First word of the index stream, before applying each command's first_index.
    pub index_word: u32,
    /// Sum of the original index counts, before selection, for one view.
    pub capacity: u32,
}

pub(in crate::renderer) struct Joined {
    pub indices: Buffer,
    pub indirect: Buffer,
    programs: Programs,
    group: BindGroup,
    scan: [u32; 2],
    scatter: [u32; 2],
}

/// Reuse the output of a resident range across topology changes and
/// cameras. Each view prepares it immediately before its render passes.
pub(super) struct Output {
    indices: Buffer,
    indirect: Buffer,
    scratch: Buffer,
}

#[derive(Clone, Copy)]
pub(super) struct Size {
    pub count: u32,
    pub capacity: u32,
}

impl Size {
    fn indices(self) -> u64 {
        u64::from(self.capacity) * 4 * u64::from(VIEWS)
    }

    fn scratch(self) -> u64 {
        (u64::from(self.count) + u64::from(self.count.div_ceil(LANES))) * 4 * u64::from(VIEWS)
    }

    pub fn bytes(self) -> u64 {
        self.indices() + self.scratch() + u64::from(VIEWS) * COMMAND
    }

    pub fn fits(self, device: &Device) -> bool {
        let limits = device.limits();
        let max = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size);
        self.capacity <= u32::MAX / VIEWS && self.indices() <= max && self.scratch() <= max
    }

    pub fn allocate(self, device: &Device) -> Output {
        let buffer = |label, size, usage| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage: BufferUsages::STORAGE | usage,
                mapped_at_creation: false,
            })
        };
        Output {
            indices: buffer("joined indices", self.indices(), BufferUsages::INDEX | BufferUsages::COPY_SRC),
            indirect: buffer(
                "joined commands",
                u64::from(VIEWS) * COMMAND,
                BufferUsages::INDIRECT | BufferUsages::COPY_SRC,
            ),
            scratch: buffer("piece offsets", self.scratch(), BufferUsages::empty()),
        }
    }
}

impl Output {
    pub fn bytes(&self) -> u64 {
        self.indices.size() + self.indirect.size() + self.scratch.size()
    }
}

// Y is the view. Fold long lists over Z with at most one short row.
fn grid(groups: u32, limit: u32) -> Result<[u32; 2]> {
    let limit = limit.min(65_535);
    if limit < VIEWS || groups == 0 || groups.div_ceil(limit) > limit {
        return Err(Fault::new(format!("Cannot dispatch {groups} piece groups in four views"))
            .fix("Choose a shorter nonempty range of pages for each mesh"));
    }
    let rows = groups.div_ceil(limit);
    Ok([groups.div_ceil(rows), rows])
}

impl Joined {
    #[cfg(test)]
    fn new(gpu: &Gpu, programs: &Programs, input: Input<'_>) -> Result<Self> {
        Self::using(gpu, programs, input, None)
    }

    pub(super) fn using(gpu: &Gpu, programs: &Programs, input: Input<'_>, output: Option<&Output>) -> Result<Self> {
        let Input { commands, stride, range, geometry, index_word, capacity } = input;
        if !gpu.features.contains(Features::INDIRECT_FIRST_INSTANCE) {
            return Err(Fault::new("Joined pieces require indirect first instance")
                .fix("Use whole models or a device with INDIRECT_FIRST_INSTANCE"));
        }
        if range.is_empty()
            || range.end > stride
            || stride > u32::MAX / VIEWS
            || commands.size() < u64::from(stride) * u64::from(VIEWS) * COMMAND
        {
            return Err(Fault::new(format!("Invalid piece run {range:?} for {stride} commands per view"))
                .fix("Choose a nonempty interval in the first of four complete command lists"));
        }
        let count = range.end - range.start;
        if count > capacity / 3
            || !capacity.is_multiple_of(3)
            || capacity > u32::MAX / VIEWS
            || u64::from(index_word) + u64::from(capacity) > geometry.size() / 4
        {
            return Err(Fault::new(format!("Invalid capacity of {capacity} indices for piece run {range:?}"))
                .fix("Sum the original triangle ranges and check the start of the index stream in words"));
        }
        for (buffer, name) in [(commands, "commands"), (geometry, "geometry")] {
            if !buffer.usage().contains(BufferUsages::STORAGE) || !buffer.size().is_multiple_of(4) {
                return Err(Fault::new(format!("Cannot bind piece {name} for run {range:?}"))
                    .fix("Give the buffer STORAGE usage and a size in complete words"));
            }
        }

        let limits = gpu.device.limits();
        let blocks = count.div_ceil(LANES);
        let scan = grid(blocks, limits.max_compute_workgroups_per_dimension)?;
        let scatter = grid(count, limits.max_compute_workgroups_per_dimension)?;
        // The vertex streams can be large. Bind only the index stream and any leading alignment words.
        let start = u64::from(index_word) * 4;
        let offset = start - start % u64::from(limits.min_storage_buffer_offset_alignment);
        let size = Size { count, capacity };
        let max = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size);
        if commands.size() > max || geometry.size() - offset > max || !size.fits(&gpu.device) {
            return Err(Fault::new(format!(
                "Joining piece run {range:?} exceeds the device's {max} byte storage limit"
            ))
            .fix("Load fewer pages together or choose a shorter range for each mesh"));
        }

        let data = [stride, range.start, count, blocks, ((start - offset) / 4) as u32, capacity];
        let run = initialized(gpu, "piece run", bytemuck::cast_slice(&data), BufferUsages::UNIFORM)?;
        let owned;
        let Output { scratch, indices, indirect } = match output {
            Some(ready) => ready,
            None => {
                owned = size.allocate(&gpu.device);
                &owned
            }
        };
        if scratch.size() != size.scratch() || indices.size() != size.indices() {
            return Err(Fault::new("Piece counts differ from the resident allocation")
                .fix("Cook the model again before loading its pages"));
        }
        let buffers = [&run, commands, geometry, scratch, indices, indirect];
        let mut entries = [0, 1, 2, 3, 4, 5]
            .map(|binding| BindGroupEntry { binding, resource: buffers[binding as usize].as_entire_binding() });
        entries[2].resource = BindingResource::Buffer(BufferBinding { buffer: geometry, offset, size: None });
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("join pieces"),
            layout: &programs.layout,
            entries: &entries,
        });
        gpu.check()?;
        Ok(Self {
            indices: indices.clone(),
            indirect: indirect.clone(),
            programs: programs.clone(),
            group,
            scan,
            scatter,
        })
    }

    /// Record after selection, in the same compute pass. Short runs already have their total after the first scan.
    pub(in crate::renderer) fn prepare(&self, pass: &mut ComputePass) {
        pass.set_pipeline(&self.programs.pieces);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(self.scan[0], VIEWS, self.scan[1]);
        if self.scan != [1, 1] {
            pass.set_pipeline(&self.programs.blocks);
            pass.dispatch_workgroups(1, VIEWS, 1);
        }
        pass.set_pipeline(&self.programs.scatter);
        pass.dispatch_workgroups(self.scatter[0], VIEWS, self.scatter[1]);
    }
}

#[cfg(test)]
mod tests;
