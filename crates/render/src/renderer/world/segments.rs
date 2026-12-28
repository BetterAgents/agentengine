//! Per-piece draw selection for stationary geometry.
use super::super::{PieceDetail, SPOT_SIZE};
use super::{
    Draw, Frame, View,
    compact::{Depth, Lamps, depth},
};
use crate::pose::Plane;
use crate::renderer::materials::buffer_entry;
use agentengine_assets::Piece;
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, Pipeline, Pipelines, initialized, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::ops::Range;

pub(in crate::renderer) fn load(gpu: &Gpu) -> Result<ComputePipeline> {
    // An explicit layout lets the same depth group serve both selectors.
    let entries = [0, 1, 2, 3, 4].map(|binding| {
        let ty = if binding == 0 {
            BufferBindingType::Uniform
        } else {
            BufferBindingType::Storage { read_only: binding != 4 }
        };
        BindGroupLayoutEntry { visibility: ShaderStages::COMPUTE, ..buffer_entry(binding, ty) }
    });
    let group = gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("select pieces"), entries: &entries });
    let layout = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("select pieces"),
        bind_group_layouts: &[Some(&group), Some(&depth::layout(&gpu.device))],
        immediate_size: 0,
    });
    let mut set = Pipelines::default();
    let shader = concat!(include_str!("compact/depth.wgsl"), include_str!("segments.wgsl"));
    set.declare_embedded("pieces", "segments.wgsl", shader, move |device, module, cache| {
        Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("select pieces"),
            module,
            cache,
            layout: Some(&layout),
            entry_point: Some("select_pieces"),
            compilation_options: Default::default(),
        }))
    })?;
    set.load(gpu)?;
    let Pipeline::Compute(pipeline) = set.get("pieces")? else { unreachable!() };
    Ok(pipeline.clone())
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Segment {
    center: [f32; 3],
    first: u32,
    extent: [f32; 3],
    end: u32,
    draw: u32,
    base_vertex: i32,
    margin: f32,
    bias: f32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Level {
    first_index: u32,
    indices: u32,
    error: f32,
    normal_error: f32,
}

#[derive(Default)]
pub(in crate::renderer) struct Builder {
    depth: Depth,
    pieces: Vec<Segment>,
    levels: Vec<Level>,
}

fn too_many() -> Fault {
    Fault::new("Too many pieces or detail levels for one view").fix("Load fewer pages together")
}

const LANES: u32 = 64;
const VIEWS: u32 = 4;

// Balance the rows so crossing the limit by one group does not double the work.
fn grid(commands: u32, limit: u32) -> Result<[u32; 2]> {
    let limit = limit.min(65_535);
    let groups = commands.div_ceil(LANES);
    if groups == 0 || u64::from(groups) > u64::from(limit).pow(2) {
        return Err(too_many());
    }
    let rows = groups.div_ceil(limit);
    Ok([groups.div_ceil(rows), rows])
}

impl Builder {
    pub(super) fn new(depth: &mut Depth) -> Self {
        Self { depth: depth.share(), ..Default::default() }
    }

    /// Keep the page's order. In every view the same piece has the same offset within its list.
    /// The draw row stays live. A change of margin (in world metres) or bias needs a new list.
    pub(in crate::renderer) fn add(
        &mut self,
        pieces: &[Piece],
        first_index: u32,
        base_vertex: i32,
        draw: u32,
        margin: f32,
        bias: f32,
    ) -> Result<Range<u32>> {
        if !margin.is_finite() || margin < 0. || !bias.is_finite() || bias < 0. {
            return Err(Fault::new(format!("Invalid piece margin or detail bias on draw {draw}"))
                .fix("Use finite, nonnegative values for extra_cull_margin and lod_bias"));
        }
        let start = self.pieces.len() as u32;
        let count = u32::try_from(pieces.len()).map_err(|_| too_many())?;
        let end = start.checked_add(count).filter(|&n| n <= u32::MAX / VIEWS).ok_or_else(too_many)?;
        // Check the whole page before changing either list.
        let mut levels = self.levels.len() as u32;
        for (i, piece) in pieces.iter().enumerate() {
            let invalid = |why| {
                Fault::new(format!("Piece {i} of draw {draw} has {why}"))
                    .fix("Cook the model again and check its page offsets")
            };
            let b = piece.bounds;
            if !b.position.is_finite()
                || !b.end().is_finite()
                || !b.has_surface()
                || b.size.to_array().iter().any(|&v| v < 0.)
            {
                return Err(invalid("invalid bounds"));
            }
            if piece.levels.first().is_none_or(|l| l.edge != 0.) {
                return Err(invalid("no original triangles at zero error"));
            }
            if !piece.valid_normal_errors() {
                return Err(invalid("invalid normal errors"));
            }
            let mut previous = -1.;
            for level in &piece.levels {
                if !level.edge.is_finite() || level.edge <= previous {
                    return Err(invalid("invalid or unordered detail errors"));
                }
                if level.indices == 0
                    || !level.indices.is_multiple_of(3)
                    || first_index.checked_add(level.first_index).and_then(|n| n.checked_add(level.indices)).is_none()
                {
                    return Err(invalid("an empty, incomplete or overflowing triangle range"));
                }
                previous = level.edge;
            }
            levels =
                levels.checked_add(u32::try_from(piece.levels.len()).map_err(|_| too_many())?).ok_or_else(too_many)?;
        }
        self.pieces.try_reserve(pieces.len()).map_err(|_| too_many())?;
        self.levels.try_reserve(levels as usize - self.levels.len()).map_err(|_| too_many())?;
        for piece in pieces {
            let first = self.levels.len() as u32;
            self.levels.extend(piece.levels.iter().zip(&piece.normal_errors).map(|(l, &normal_error)| Level {
                first_index: first_index + l.first_index,
                indices: l.indices,
                error: l.edge,
                normal_error,
            }));
            let b = piece.bounds;
            let center = b.get_center();
            // Include both corners even if the midpoint rounded towards one of them.
            let extent = (center - b.position).max(b.end() - center);
            self.pieces.push(Segment {
                center: center.to_array(),
                first,
                extent: extent.to_array(),
                end: self.levels.len() as u32,
                draw,
                base_vertex,
                margin,
                bias,
            });
        }
        Ok(start..end)
    }

    pub(in crate::renderer) fn finish(
        self,
        gpu: &Gpu,
        pipeline: Option<&ComputePipeline>,
        table: &Buffer,
    ) -> Result<Option<Selection>> {
        if self.pieces.is_empty() {
            return Ok(None);
        }
        let pipeline = pipeline.ok_or_else(|| {
            Fault::new("The piece selector is not loaded").fix("Load a scene with pieces before finish_loading")
        })?;
        if !gpu.features.contains(Features::INDIRECT_FIRST_INSTANCE) {
            return Err(Fault::new("Pieces require indirect first instance")
                .fix("Use whole models or a device with INDIRECT_FIRST_INSTANCE"));
        }
        let limits = gpu.device.limits();
        let commands = self.pieces.len() as u32;
        let groups = grid(commands, limits.max_compute_workgroups_per_dimension)?;
        let size = u64::from(commands * VIEWS) * size_of::<[u32; 5]>() as u64;
        let max = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size);
        let pieces = bytemuck::cast_slice(&self.pieces);
        let levels = bytemuck::cast_slice(&self.levels);
        if [size, pieces.len() as u64, levels.len() as u64, table.size()].into_iter().any(|n| n > max) {
            return Err(Fault::new(format!("Piece selection exceeds the device's {max} byte storage limit"))
                .fix("Show fewer pages or draw fewer objects together"));
        }
        if !table.usage().contains(BufferUsages::STORAGE) || !table.size().is_multiple_of(4) {
            return Err(Fault::new("The draw table cannot be bound for piece selection")
                .fix("Give the table STORAGE usage and a size in complete Draw rows"));
        }
        let rows = table.size() / size_of::<Draw>() as u64;
        if let Some(piece) = self.pieces.iter().find(|p| u64::from(p.draw) >= rows) {
            return Err(Fault::new(format!("Pieces refer to draw {} in a table of {rows} rows", piece.draw))
                .fix("Use the row index of the surface in this view's draw table"));
        }
        let pieces = initialized(gpu, "pieces", pieces, BufferUsages::STORAGE)?;
        let levels = initialized(gpu, "piece levels", levels, BufferUsages::STORAGE)?;
        let views = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("piece views"),
            size: size_of::<[Camera; 4]>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let indirect = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("piece commands"),
            size,
            usage: BufferUsages::STORAGE | BufferUsages::INDIRECT | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let buffers = [&views, &pieces, &levels, table, &indirect];
        let entries = [0, 1, 2, 3, 4]
            .map(|binding| BindGroupEntry { binding, resource: buffers[binding as usize].as_entire_binding() });
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("select pieces"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let depth = self.depth.finish(gpu, pipeline);
        gpu.check()?;
        Ok(Some(Selection {
            indirect,
            commands,
            issued: Vec::new(),
            pipeline: pipeline.clone(),
            group,
            groups,
            views,
            depth,
        }))
    }
}

pub(in crate::renderer) struct Selection {
    /// Camera, near and far sun, then the spotlight or lamp atlas.
    pub indirect: Buffer,
    /// Number of commands in each list, including hidden pieces.
    pub commands: u32,
    /// Absolute command ranges issued by the renderer, including repeated uses.
    pub issued: Vec<Range<u32>>,
    pipeline: ComputePipeline,
    group: BindGroup,
    groups: [u32; 2],
    views: Buffer,
    depth: depth::Reader,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Camera {
    eye: [f32; 3],
    focal: f32,
    count: u32,
    projection: u32,
    commands: u32,
    stride: u32,
    planes: [[f32; 4]; 24],
    errors: [f32; 4],
}

impl Selection {
    /// Set here if this view has no assembly to supply the shared image.
    pub(in crate::renderer) fn set_depth(&self, gpu: &Gpu, view: &View, values: Option<&[f32]>) {
        self.depth.set(gpu, &self.pipeline, view, values);
    }

    pub fn prepare(
        &self,
        gpu: &Gpu,
        pass: &mut ComputePass,
        view: &View,
        casters: &[Vec<Plane>; 3],
        width: u32,
        frames: &[Frame; 4],
        shadow_lines: u32,
        lamps: &Lamps,
        detail: PieceDetail,
    ) {
        let mut frustum = view.frustum(view.near, view.far);
        if let Some(level) = view.mirror {
            frustum.planes[0] = Plane { normal: [0., -1., 0.], d: -level };
        }
        let mut data = [Camera::zeroed(); 4];
        for (i, planes) in [&frustum.planes[..], &casters[0], &casters[1], &casters[2]].into_iter().enumerate() {
            let camera = &mut data[i];
            camera.eye = frames[i].camera;
            camera.errors = match detail {
                PieceDetail::Shaded => [1., 0.5, 0., 0.],
                PieceDetail::Pixel => [1., 0., 0., 0.],
                PieceDetail::HalfPixel => [2., 0., 0., 0.],
                PieceDetail::Original => [0.; 4],
            };
            camera.focal = match i {
                0 => (f64::from(width) / (2. * view.width)) as f32,
                3 => frames[i].clip[1][1] * SPOT_SIZE as f32 * 0.5,
                _ => frames[i].clip[1][1] * shadow_lines as f32 * 0.5,
            };
            camera.projection = u32::from(i == 1 || i == 2 || i == 0 && view.parallel);
            camera.commands = self.commands;
            camera.stride = self.groups[0] * LANES;
            camera.count = planes.len().min(camera.planes.len()) as u32;
            // The receiver frustum ends at the last visible point. A tap in
            // soft.wgsl reaches 24 texels farther, plus the normal offset,
            // comparison filter and rounding. Hard shadows can have a larger
            // authored offset. Widen only rejection, never the detail error.
            let margin = if matches!(i, 1 | 2) && camera.focal > 0. {
                let texel = camera.focal.recip();
                (28. * texel).max(frames[0].shadow_normal_bias[i - 1].abs() + 2. * texel)
            } else {
                0.
            };
            for (out, plane) in camera.planes.iter_mut().zip(planes) {
                let [x, y, z] = plane.normal;
                *out = [x, y, z, plane.d].map(|v| v as f32);
                out[3] += margin;
            }
        }
        if lamps.focal > 0. {
            // One list for the entire atlas. An incomplete set of balls could drop a caster.
            let camera = &mut data[3];
            camera.focal = lamps.focal;
            camera.projection = 2;
            let balls = &lamps.balls;
            let n = if balls.len() <= camera.planes.len() { balls.len() } else { 0 };
            camera.count = n as u32;
            camera.planes[..n].copy_from_slice(&balls[..n]);
        }
        gpu.queue.write_buffer(&self.views, 0, bytemuck::cast_slice(&data));
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_bind_group(1, self.depth.group(), &[]);
        pass.dispatch_workgroups(self.groups[0], self.groups[1], 1);
    }
}

#[cfg(test)]
mod tests;
