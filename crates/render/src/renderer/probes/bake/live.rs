//! Light for the current boxes. Keep the still pictures and their original visibility intact.
//! The light, depths and masks of a live view are separate, so a box leaves no trace when it moves.
use super::super::{Baker, GRIDS, Grid, Shade, ask, roots_of, shift_of, sources};
use super::*;
use crate::{Blocker, renderer::rays::probes::Visibility};
use agentengine_core::Fault;
use agentengine_gpu::Submission;
use std::sync::{OnceLock, Weak};

const PER_GRID: usize = 32;
const TOUCHES: f64 = 0.002;
const FULL_BOUNCES: usize = 256;
const FULL: usize = 1000;
const DIRTY: u32 = u32::from_le_bytes([0, 0, 0, 127]);

pub(in crate::renderer::probes) fn rays(count: usize) -> u32 {
    let side = if count > FULL { SIDE / 2 } else { SIDE };
    6 * side * side
}

/// Only the three later bounces can take every other ray. Keep all the
/// rays when there are few points or the primary rays are already sparse.
pub(in crate::renderer::probes) fn bounce_rays(count: usize) -> u32 {
    if count > FULL_BOUNCES && count <= FULL { rays(count) / 2 } else { rays(count) }
}

/// For each grid choose the closest boxes to its center. Stable keys also break ties between coincident faces.
fn nearest(grid: &Grid, boxes: &[Blocker]) -> Vec<Blocker> {
    let center = std::array::from_fn(|i| grid.first[i] + (f64::from(grid.count[i]) - 1.) * grid.cell[i] * 0.5);
    let mut selected = boxes.to_vec();
    if selected.len() > PER_GRID {
        let distance = |b: &Blocker| {
            let local = b.place.inverse().apply(center);
            local.into_iter().zip(b.half).map(|(v, h)| (v.abs() - f64::from(h)).max(0.).powi(2)).sum::<f64>()
        };
        selected.sort_by(|a, b| distance(a).total_cmp(&distance(b)).then(a.key.cmp(&b.key)));
        selected.truncate(PER_GRID);
    }
    selected.sort_by_key(|b| b.key);
    selected
}

fn packed(b: &Blocker) -> [[f32; 4]; 4] {
    let [x, y, z] = b.place.inverse().rows();
    let [r, g, blue] = b.color.map(|c| (c.sqrt() * 255. + 0.5) as u32);
    let [a, b, c] = b.half;
    [x, y, z, [a, b, c, (r | (g << 8) | (blue << 16)) as f32]]
}

/// A probe cannot use its stored rays from a new place. Let its neighbours take over until it is clear again.
fn covered(point: V3, b: &Blocker) -> bool {
    let delta = sub(point, b.place.origin);
    b.place.axes.into_iter().zip(b.half).all(|(axis, h)| dot(axis, delta).abs() <= f64::from(h) + TOUCHES)
}

/// Cells where the baked interpolation could look through the box. The extra part around each grid already
/// asks all eight neighbours. Include another cell for a part that borrows a more distant probe.
fn cells(grid: &Grid, row: u32, reach: V3, b: &Blocker) -> Option<(Origin3d, Extent3d)> {
    let bounds = [0, 1, 2].map(|i| {
        let half = b.place.axes.into_iter().zip(b.half).map(|(a, h)| a[i].abs() * f64::from(h)).sum::<f64>();
        let center = (b.place.origin[i] - grid.first[i]) / grid.cell[i];
        let radius = (half + TOUCHES) / grid.cell[i] + reach[i];
        let part = |cell: f64| ((cell + 0.5).clamp(0., f64::from(grid.count[i])) * f64::from(grid.parts[i])) as u32;
        let start = part((center - radius).floor());
        let end = part((center + radius).floor() + 1.);
        (start + 1, end - start)
    });
    let [(x, width), (y, height), (z, depth_or_array_layers)] = bounds;
    if width == 0 || height == 0 || depth_or_array_layers == 0 {
        return None;
    }
    Some((Origin3d { x, y: y + row, z }, Extent3d { width, height, depth_or_array_layers }))
}

fn reach(bake: &Bake, grid: &Grid) -> V3 {
    let count = grid.count.into_iter().product::<u32>() as usize;
    let mut far = [0_f64; 3];
    for &place in &bake.places[grid.start..grid.start + count] {
        if place != NOWHERE {
            for (v, d) in far.iter_mut().zip(shift_of(place)) {
                *v = v.max(d.abs() * 0.5);
            }
        }
    }
    let mut extra = [false; 3];
    for &part in &bake.parts[grid.part..grid.part + grid.parts()] {
        let bytes = part.to_le_bytes();
        for i in 0..3 {
            extra[i] |= (bytes[i] as i8).unsigned_abs() > 75;
        }
    }
    std::array::from_fn(|i| far[i] + f64::from(u8::from(extra[i])))
}

pub struct Programs {
    layout: BindGroupLayout,
    measure: ComputePipeline,
    sort: ComputePipeline,
    light: ComputePipeline,
}
impl Programs {
    fn new(gpu: &Gpu, tools: &Tools, shaders: &std::path::Path) -> Result<Self> {
        let device = &gpu.device;
        let file = shaders.join("live_probes.wgsl");
        let entries = [0, 1, 2].map(|binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only: binding != 1 },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
        let layout = device
            .create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("moving boxes"), entries: &entries });
        let whole = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("live probes"),
            bind_group_layouts: &[Some(&tools.layouts[0]), Some(&layout), Some(&tools.layouts[1])],
            immediate_size: 0,
        });
        let mut list = Pipelines::default();
        for name in ["live_measure", "live_sort", "live_light"] {
            let whole = whole.clone();
            list.declare(name, &file, move |device, module, cache| {
                Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&whole),
                    module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache,
                }))
            })?;
        }
        list.load(gpu)?;
        let find = |name| -> Result<_> {
            match list.get(name)? {
                Pipeline::Compute(pipeline) => Ok(pipeline.clone()),
                Pipeline::Render(_) => unreachable!(),
            }
        };
        Ok(Self { layout, measure: find("live_measure")?, sort: find("live_sort")?, light: find("live_light")? })
    }
}

/// The same shadow maps as a bake. Each group can have one sun and up to AT_ONCE sources in all.
struct Sources {
    first: usize,
    jobs: Vec<Job>,
    emitters: Buffer,
    moving: BindGroup,
    forward: [BindGroup; 2],
    maps: [TextureView; 2],
}
impl Sources {
    fn write(&self, gpu: &Gpu, rays: u32, colors: &[(Source, [f32; 3])], outside: Light, shade: Option<&Shade>) {
        let mut data = Vec::with_capacity(self.emitters.size() as usize);
        let header = [rays, self.jobs.len() as u32, self.first as u32, u32::from(shade.is_some())];
        data.extend_from_slice(bytemuck::bytes_of(&header));
        data.extend_from_slice(bytemuck::bytes_of(&outside));
        data.extend_from_slice(bytemuck::bytes_of(shade.map_or(&[1.; GRIDS], |s| &s.through)));
        for (i, (mut job, (_, [r, g, b]))) in self.jobs.iter().copied().zip(&colors[self.first..]).enumerate() {
            if job.kind == SUN
                && let Some(shade) = shade
            {
                // The sky field is unused on directional lights. Preserve the unshaded part of a mixed source.
                job.sky[..3].copy_from_slice(&shade.share(self.first + i));
            }
            data.extend_from_slice(bytemuck::bytes_of(&job));
            data.extend_from_slice(bytemuck::bytes_of(&[*r, *g, *b, 0.]));
        }
        gpu.queue.write_buffer(&self.emitters, 0, &data);
    }
}

fn batches(sources: &[Source]) -> impl Iterator<Item = (usize, &[Source])> {
    let mut first = 0;
    std::iter::from_fn(move || {
        let mut sun = false;
        let n = sources[first..]
            .iter()
            .take(AT_ONCE)
            .take_while(|source| source[0] != SUN || !std::mem::replace(&mut sun, true))
            .count();
        let at = first;
        first += n;
        (n > 0).then_some((at, &sources[at..first]))
    })
}

/// Record the frames in the same command stream as the shadow draws. A later batch or another unsubmitted
/// view can refer to the same frame buffer.
fn shadows(gpu: &Gpu, graph: &mut Graph, set: &Set, [lamps, sun]: &[TextureView; 2], group: &mut Lighting) {
    let start = group.faces.len();
    group.faces.append(&mut group.suns);
    if group.faces.is_empty() {
        return;
    }
    let bytes = set.frame_bytes(gpu, &group.faces);
    let frames = buffer(gpu, &bytes, BufferUsages::COPY_SRC);
    graph.encoder.copy_buffer_to_buffer(&frames, 0, &set.frames, 0, bytes.len() as u64);
    let mut shade = |map: &TextureView, faces: &[Face], first| {
        if set.atlas.is_some() {
            let pass = graph.render("probe shadows", &[], Some(depth(map, LoadOp::Clear(0.), StoreOp::Store)));
            set.shade_in(pass, faces, first);
        } else {
            set.shade(&mut graph.encoder, map, faces, first);
        }
    };
    if start > 0 {
        shade(lamps, &group.faces[..start], 0);
    }
    if start < group.faces.len() {
        shade(sun, &group.faces[start..], start);
    }
}

/// Each grid occupies consecutive rows of the texture. Pack its interior
/// separately in the same scratch buffer that held the depths before the sort.
struct Mask {
    origin: Origin3d,
    size: Extent3d,
    layout: TexelCopyBufferLayout,
}

/// The sort revisits the marked cells. At reduced resolution ask all their neighbours directly.
/// Where there is only one probe along an axis, asking for the next one could read another grid.
fn markers(plan: &Plan, traced: bool) -> Vec<u32> {
    let mut parts = Vec::new();
    for grid in &plan.grids {
        let mut mask = 255;
        for (count, lower) in grid.count.into_iter().zip([0x55, 0x33, 0x0f]) {
            if count == 1 {
                mask &= lower;
            }
        }
        let mark = if mask != 255 {
            ask(mask)
        } else if !traced && plan.count <= FULL {
            DIRTY
        } else {
            continue;
        };
        parts.resize(grid.part, ask(255));
        parts.resize(grid.part + grid.parts(), mark);
    }
    parts
}

fn masks(plan: &Plan, jobs: &mut Vec<Job>) -> (Vec<Mask>, usize) {
    if plan.count > FULL {
        return (Vec::new(), 0);
    }
    let mut masks = Vec::with_capacity(plan.grids.len());
    let mut row = 0;
    let mut first = 0;
    for (index, grid) in plan.grids.iter().enumerate() {
        jobs.push(Job { kind: index as u32, row, first, ..Default::default() });
        let [x, y, z] = std::array::from_fn(|i| grid.count[i] * grid.parts[i]);
        let pitch = x.next_multiple_of(64);
        masks.push(Mask {
            origin: Origin3d { x: 1, y: row + 1, z: 1 },
            size: Extent3d { width: x, height: y, depth_or_array_layers: z },
            layout: TexelCopyBufferLayout {
                offset: 4 * u64::from(first),
                bytes_per_row: Some(4 * pitch),
                rows_per_image: Some(y),
            },
        });
        first += pitch * y * z;
        row += y + 2;
    }
    // Room counts 16-bit words. Each mask takes two.
    (masks, 2 * first as usize)
}

/// What an inspection reads back: the light, the homes and how many rays each point traced last.
type Inspected = (Vec<Light>, Vec<u32>, Vec<u32>);

/// Resources of a live run. The last light texture belongs to the picture as well.
pub struct State {
    pub homes: Buffer,
    pub parts: TextureView,
    pub depths: TextureView,
    pub lights: TextureView,
    pub boxes: Vec<Blocker>,
    pub places: Vec<u32>,
    pub bounce_rays: u32,
    reach: Vec<V3>,
    marker: TextureView,
    masks: Vec<Mask>,
    points: Buffer,
    walls: Buffer,
    found: Buffer,
    sums: Buffer,
    groups: Vec<Sources>,
    back: [BindGroup; 2],
    written: Weak<()>,
    receipt: Submission,
    readers: Vec<Weak<()>>,
    // Only the explicit request for individual probes ever reads the light back.
    device: Device,
    queue: Queue,
    visibility: Option<Visibility>,
    report: OnceLock<Inspected>,
}

impl State {
    fn new(
        gpu: &Gpu,
        tools: &Tools,
        programs: &Programs,
        (bake, set): (&Bake, &Set),
        colors: &[(Source, [f32; 3])],
        graph: &mut Graph,
    ) -> Result<Self> {
        let plan = &bake.plan;
        let [width, height] = plan.size();
        let traced = set.atlas.is_some();
        let bounce_rays = if traced { rays(plan.count) } else { bounce_rays(plan.count) };
        let mut jobs = [rays(plan.count), bounce_rays, bounce_rays]
            .into_iter()
            .enumerate()
            .map(|(kind, first)| Job { kind: kind as u32, first, ..Default::default() })
            .collect::<Vec<_>>();
        // A new hole can connect cells outside any of the moving boxes.
        // In that case use every neighbour's current depth directly.
        let (masks, words) = if traced { (Vec::new(), 0) } else { masks(plan, &mut jobs) };
        let room = Room { sums: 3 * plan.count, found: ((width * height) as usize).max(words), ..Default::default() };
        let mut run = Run::new(gpu, tools, set, &bake.places, room);
        run.write(&jobs);
        let device = &gpu.device;
        let storage = |label, size| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let walls = storage("boxes of probes", (64 * PER_GRID * plan.grids.len()) as u64);
        let clipped = storage("clipped probe rays", 16 * plan.count as u64 * u64::from(rays(plan.count)));
        let depths = depths_on_card(gpu, plan.size(), None);
        let homes = plan.homes_on_card(gpu, &bake.places);
        let parts =
            solid(gpu, "parts around moving boxes", plan.around(), TextureFormat::Rgba8Snorm, TextureUsages::COPY_DST);
        let sources: Vec<_> = colors.iter().map(|(source, _)| source.clone()).collect();
        let mut groups = Vec::new();
        for (first, some) in batches(&sources) {
            let mut group = set.lighting(some);
            let [width, height] = group.lamps;
            let side = if group.suns.is_empty() { 1 } else { SUN_SIDE };
            run.lamps = shadow_map(device, "lamps of probes", width.max(1), height.max(1));
            run.suns[0] = shadow_map(device, "sun of probes", side, side);
            let maps = [run.lamps.clone(), run.suns[0].clone()];
            shadows(gpu, graph, set, &maps, &mut group);
            let emitters = storage("sources of probes", (64 + 4 * GRIDS + (size_of::<Job>() + 16) * some.len()) as u64);
            let entries = [
                BindGroupEntry { binding: 0, resource: walls.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: clipped.as_entire_binding() },
                BindGroupEntry { binding: 2, resource: emitters.as_entire_binding() },
            ];
            let moving = device.create_bind_group(&BindGroupDescriptor {
                label: Some("live probes"),
                layout: &programs.layout,
                entries: &entries,
            });
            let forward = run.groups(0, 0, &homes, [&depths, &parts]);
            groups.push(Sources { first, jobs: group.jobs, emitters, moving, forward, maps });
        }
        let back = run.groups(1, 0, &homes, [&depths, &parts]);
        let visibility = set.atlas.as_ref().map(|a| a.visibility(gpu, &run.homes, &homes)).transpose()?;
        Ok(Self {
            visibility,
            homes,
            depths,
            parts,
            lights: run.lights[1].clone(),
            walls,
            points: run.homes,
            sums: run.sums,
            found: run.found,
            marker: plan.parts_on_card(gpu, &markers(plan, traced)),
            bounce_rays,
            masks,
            reach: plan.grids.iter().map(|g| reach(bake, g)).collect(),
            groups,
            back,
            boxes: Vec::new(),
            places: bake.places.clone(),
            written: graph.recording(),
            receipt: graph.submission(),
            readers: Vec::new(),
            device: device.clone(),
            queue: gpu.queue.clone(),
            report: OnceLock::new(),
        })
    }
    /// A moving lamp needs its shadow again. Keep the clipped rays, the depths and the masks.
    fn move_lamps(&mut self, gpu: &Gpu, graph: &mut Graph, set: &Set, changes: &[(Source, [f32; 3])]) -> bool {
        let mut start = 0;
        for group in &self.groups {
            for job in &group.jobs {
                let Some((source, _)) = changes.get(start) else { return false };
                if source[0] != job.kind || (job.kind == LAMP && lamp_side(source) as f32 != job.texels) {
                    return false;
                }
                start += 1;
            }
        }
        if start != changes.len() {
            return false;
        }
        for group in &mut self.groups {
            let some = &changes[group.first..group.first + group.jobs.len()];
            let sources: Vec<_> = some.iter().map(|(source, _)| source.clone()).collect();
            let mut lighting = set.lighting(&sources);
            if bytemuck::cast_slice::<_, u8>(&lighting.jobs) == bytemuck::cast_slice::<_, u8>(&group.jobs) {
                continue;
            }
            shadows(gpu, graph, set, &group.maps, &mut lighting);
            group.jobs = lighting.jobs;
        }
        true
    }

    /// Replace only the interpolation cells crossed by a box. Restore the others from the original bake.
    fn measure(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        (bake, set): (&Bake, &Set),
        boxes: &[Blocker],
        programs: &Programs,
    ) {
        let plan = &bake.plan;
        let mut walls = Vec::new();
        let mut points = vec![[0u32; 4]; 2 * plan.count];
        let mut visible = vec![[0_f32; 4]; plan.count];
        let mut row = 0;
        let parts = self.parts.texture().as_image_copy();
        let masks = if self.visibility.is_some() { &self.marker } else { &bake.known };
        graph.encoder.copy_texture_to_texture(masks.texture().as_image_copy(), parts, plan.around());
        self.places.clone_from(&bake.places);
        if self.visibility.is_some() {
            for place in &mut self.places {
                if *place == NOWHERE {
                    *place = 0;
                }
            }
        }
        for (grid, &reach) in plan.grids.iter().zip(&self.reach) {
            let selected = nearest(grid, boxes);
            let flags = ((grid.index as u32) << 28) | ((walls.len() as u32) << 16) | ((selected.len() as u32) << 8);
            walls.extend(selected.iter().map(packed));
            for b in &selected {
                if self.visibility.is_none()
                    && let Some((origin, size)) = cells(grid, row, reach, b)
                {
                    let mut from = self.marker.texture().as_image_copy();
                    from.origin = origin;
                    let to = TexelCopyTextureInfo { origin, ..parts };
                    graph.encoder.copy_texture_to_texture(from, to, size);
                }
            }
            row += grid.count[1] * grid.parts[1] + 2;
            let count = grid.count.into_iter().product::<u32>() as usize;
            for i in grid.start..grid.start + count {
                let at = set.homes[i];
                if selected.iter().any(|b| covered(at, b)) {
                    self.places[i] = NOWHERE;
                }
                let [x, y, z] = at.map(|v| v as f32);
                let hidden = self.places[i] == NOWHERE;
                visible[i] = [x, y, z, if hidden { 0. } else { 1. }];
                points[i * 2] = [x.to_bits(), y.to_bits(), z.to_bits(), flags | if hidden { NOWHERE } else { 0 }];
            }
        }
        for (point, spot) in points.chunks_exact_mut(2).zip(plan.spots()) {
            point[1] = spot;
        }
        gpu.queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&points));
        gpu.queue.write_buffer(&self.homes, 0, bytemuck::cast_slice(&visible));
        if !walls.is_empty() {
            gpu.queue.write_buffer(&self.walls, 0, bytemuck::cast_slice(&walls));
        }
        if let Some(visibility) = &self.visibility {
            visibility.exclude(graph);
        }
        let group = &self.groups[0];
        {
            let mut pass = graph.compute("measure blockers");
            pass.set_pipeline(&programs.measure);
            group.dispatch(&mut pass, &group.forward, 0, plan.count);
        }
        let [width, height] = plan.size();
        let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(2 * width), rows_per_image: None };
        let from = TexelCopyBufferInfo { buffer: &self.found, layout };
        let size = Extent3d { width, height, depth_or_array_layers: 1 };
        graph.encoder.copy_buffer_to_texture(from, self.depths.texture().as_image_copy(), size);
        if !self.masks.is_empty() {
            let mut pass = graph.compute("sort blockers");
            pass.set_pipeline(&programs.sort);
            pass.set_bind_group(1, &group.moving, &[]);
            pass.set_bind_group(2, &group.forward[1], &[]);
            for (index, mask) in self.masks.iter().enumerate() {
                let Extent3d { width, height, depth_or_array_layers } = mask.size;
                pass.set_bind_group(0, &group.forward[0], &[((3 + index) * JOB) as u32]);
                pass.dispatch_workgroups(width.div_ceil(4), height.div_ceil(4), depth_or_array_layers.div_ceil(4));
            }
            drop(pass);
            for mask in &self.masks {
                let from = TexelCopyBufferInfo { buffer: &self.found, layout: mask.layout };
                let to = TexelCopyTextureInfo { origin: mask.origin, ..parts };
                graph.encoder.copy_buffer_to_texture(from, to, mask.size);
            }
        }
        self.boxes.clear();
        self.boxes.extend_from_slice(boxes);
    }

    fn light(&mut self, graph: &mut Graph, pipeline: &ComputePipeline) {
        let count = self.places.len();
        {
            let mut pass = graph.compute("light blockers");
            pass.set_pipeline(pipeline);
            for group in &self.groups {
                group.dispatch(&mut pass, &group.forward, 0, count);
            }
        }
        {
            let mut pass = graph.compute("bounce blockers");
            pass.set_pipeline(pipeline);
            let group = &self.groups[0];
            for i in 1..TIMES {
                let pair = if i % 2 == 0 { &group.forward } else { &self.back };
                group.dispatch(&mut pass, pair, if i + 1 == TIMES { 2 } else { 1 }, count);
            }
        }
        self.written = graph.recording();
        self.receipt = graph.submission();
        self.report.take();
    }

    /// Do not overwrite a texture while a view which reads it still awaits submission.
    fn use_in(&mut self, graph: &Graph) {
        self.readers.retain(|r| r.strong_count() > 0);
        let recording = graph.recording();
        if !self.readers.iter().any(|r| r.ptr_eq(&recording)) {
            self.readers.push(recording);
        }
    }

    pub fn submitted(&self) -> bool {
        self.receipt.submitted()
    }

    pub fn known_places(&self) -> &[u32] {
        self.report.get().map_or(self.places.as_slice(), |(_, places, _)| places.as_slice())
    }

    fn copy_light(&self, encoder: &mut CommandEncoder) -> Buffer {
        let size = self.places.len() as u64 * size_of::<Light>() as u64;
        let buffer = self.device.create_buffer(&BufferDescriptor {
            label: Some("inspect live probes"),
            size: size + self.visibility.as_ref().map_or(0, |v| v.origins.size()),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&self.sums, 0, &buffer, 0, size);
        if let Some(v) = &self.visibility {
            encoder.copy_buffer_to_buffer(&v.origins, 0, &buffer, size, v.origins.size());
        }
        buffer
    }

    fn unpack(&self, bytes: &[u8]) -> Inspected {
        let (light, origins) = bytes.split_at(self.places.len() * size_of::<Light>());
        let mut places = self.places.clone();
        let mut traced = Vec::new();
        for (place, origin) in places.iter_mut().zip(origins.chunks_exact(16)) {
            let [_, _, _, inside]: [u32; 4] = bytemuck::pod_read_unaligned(origin);
            if inside & 0x80 != 0 {
                *place = NOWHERE;
            }
            traced.push(inside >> 8);
        }
        (bytemuck::pod_collect_to_vec(light), places, traced)
    }

    /// The overlay needs the numbers before its view. Copy them in the same submission as the lighting.
    fn inspect(&mut self, gpu: &Gpu, graph: &mut Graph) -> Result<()> {
        let buffer = self.copy_light(&mut graph.encoder);
        let index = graph.submit(gpu)?.index;
        let bytes = gpu.map_read(&buffer, index)?;
        self.report = OnceLock::from(self.unpack(&bytes));
        Ok(())
    }

    /// A request after an ordinary view copies the values just once. A frame report only uses the counts.
    pub fn values(&self) -> Option<(&[Light], &[u32], &[u32])> {
        if !self.receipt.submitted() {
            return None;
        }
        if let Some((light, places, traced)) = self.report.get() {
            return Some((light, places, traced));
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let buffer = self.copy_light(&mut encoder);
        let index = self.queue.submit([encoder.finish()])?;
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.map_async(MapMode::Read, .., move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(PollType::Wait { submission_index: Some(index), timeout: None }).ok()?;
        rx.recv_timeout(std::time::Duration::from_secs(5)).ok()?.ok()?;
        let bytes = buffer.get_mapped_range(..).ok()?;
        let (light, places, traced) = self.report.get_or_init(|| self.unpack(&bytes));
        Some((light, places, traced))
    }
}

impl Sources {
    fn dispatch(&self, pass: &mut ComputePass, [own, around]: &[BindGroup; 2], stage: usize, count: usize) {
        pass.set_bind_group(0, own, &[(stage * JOB) as u32]);
        pass.set_bind_group(1, &self.moving, &[]);
        pass.set_bind_group(2, around, &[]);
        pass.dispatch_workgroups(count as u32, 1, 1);
    }
}

impl Baker {
    pub fn prepare_live(&mut self, gpu: &Gpu, cache: &Resources, requested: bool) -> Result<()> {
        if (requested || self.wants_live) && self.live_programs.is_none() {
            if cache.programs.sealed {
                return Err(Fault::new("moving light blockers were not prepared")
                    .fix("load the view with environment.blockers set to Some, even if empty, before finish_loading"));
            }
            let tools = self.tools(gpu, cache)?;
            self.live_programs = Some(Programs::new(gpu, tools, &cache.shaders)?);
            self.wants_live = true;
        }
        Ok(())
    }

    pub(in crate::renderer::probes) fn moving(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        from: &From,
        lamps: &[(Pose, crate::Light, f64)],
        cache: &mut Resources,
        trace: Option<current::Key>,
    ) -> Result<()> {
        let Some(bake) = &mut self.bake else {
            self.show(sources(from.env, &[], &Plan::default(), from.wanted), None);
            return Ok(());
        };
        if self.going.is_some() {
            if let Some(live) = &mut self.live {
                live.use_in(graph);
            }
            return Ok(());
        }
        let boxes = from.env.blockers.as_deref().map(Vec::as_slice).unwrap_or_default();
        let mut ordered;
        let boxes = if boxes.is_sorted_by_key(|b| b.key) {
            boxes
        } else {
            ordered = boxes.to_vec();
            ordered.sort_by_key(|b| b.key);
            &ordered
        };
        let colors = sources(from.env, lamps, &bake.plan, from.wanted);
        let shade = Shade::of(from.env, from.wanted, &colors);
        let fresh = trace.filter(|&key| !self.tracer.matches(key, graph, (self.inspect, !self.is_patient)));
        if fresh.is_none()
            && let Some(live) = self.live.as_mut()
            && live.boxes == boxes
            && self.colors == colors
            && self.shade == shade
            && (live.receipt.submitted() || (!self.inspect && live.written.ptr_eq(&graph.recording())))
        {
            live.use_in(graph);
            return Ok(());
        }

        let programs = self.live_programs.as_ref().expect("loaded above");
        let tools = self.tools.as_mut().expect("made before");
        if trace.is_none() && bake.set.is_none() {
            // The file has distances and light but no surface colors. Draw the still scene once at the saved homes.
            let mut set = Set::new(gpu, tools, from, &self.names, bake.plan.clone(), cache)?;
            set.look_again(gpu, tools, &bake.places)?;
            bake.set = Some(set);
        } else if self.colors.is_empty()
            && bake.seconds.is_some()
            && let Some(store) = &self.store
        {
            store.save(&bake.key, &bake.write());
        }

        // Only a diagnostic that draws the individual values needs them before the picture has been submitted.
        let mut diagnostic = self.inspect.then(|| Graph::new(gpu, 0)).transpose()?;
        let draw = diagnostic.as_mut().unwrap_or(graph);
        if let Some(key) = fresh {
            // A diagnostic owns its build as well as its lighting. Never query
            // an acceleration structure recorded only in the pending view.
            self.tracer.record(gpu, draw, (key, bake, self.is_patient), (from, &self.names), cache)?;
            self.live = None;
        }
        let set = self.tracer.set().or(bake.set.as_ref()).expect("drawn or traced above");
        let same_sources = self.colors.iter().map(|c| &c.0).eq(colors.iter().map(|c| &c.0));
        let available = self.live.as_mut().is_some_and(|live| {
            live.receipt.submitted()
                && live.readers.iter().all(|r| r.strong_count() == 0)
                && (same_sources || live.move_lamps(gpu, draw, set, &colors))
        });
        if !available {
            self.live = Some(Box::new(State::new(gpu, tools, programs, (bake, set), &colors, draw)?));
        }
        let live = self.live.as_mut().expect("prepared");
        self.outside = super::super::outside(&colors);
        if !available || self.colors != colors || self.shade != shade {
            let outside = roots_of(&self.outside);
            for group in &live.groups {
                group.write(gpu, rays(bake.plan.count), &colors, outside, shade.as_ref());
            }
        }
        if !available || live.boxes != boxes {
            live.measure(gpu, draw, (bake, set), boxes, programs);
        }
        live.light(draw, &programs.light);
        if trace.is_some() {
            self.tracer.pending(draw);
        }
        if let Some(mut diagnostic) = diagnostic {
            live.inspect(gpu, &mut diagnostic)?;
        }
        live.use_in(graph);
        self.colors = colors;
        self.shade = shade;
        self.edition += 1;
        if trace.is_none() {
            self.live_updates += 1;
        }
        self.live_changed = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(center: f64) -> Grid {
        Grid {
            index: 0,
            first: [center - 0.5, -0.5, -0.5],
            cell: [1.; 3],
            count: [2; 3],
            start: 0,
            parts: [8; 3],
            part: 0,
            row: 0,
        }
    }

    #[test]
    fn each_grid_selects_its_own_neighbours_and_keys_break_distance_ties() {
        let make = |key, x| Blocker {
            key,
            place: Pose { origin: [x, 0., 0.], ..Default::default() },
            half: [0.1; 3],
            color: [1.; 3],
        };
        let mut boxes: Vec<_> = (0..64).rev().map(|i| make(i, if i < 33 { -2. } else { 2. })).collect();
        let keys = |v: Vec<Blocker>| v.into_iter().map(|b| b.key).collect::<Vec<_>>();
        assert_eq!(keys(nearest(&grid(-2.), &boxes)), (0..32).collect::<Vec<_>>());
        let right = nearest(&grid(2.), &boxes);
        assert_eq!(keys(right.clone()), std::iter::once(0).chain(33..64).collect::<Vec<_>>());
        boxes.reverse();
        assert_eq!(nearest(&grid(2.), &boxes), right);
    }

    #[test]
    fn interpolation_cells_are_local_and_include_the_grid_padding_and_row() {
        let b = Blocker { half: [0.1; 3], ..Default::default() };
        let (at, size) = cells(&grid(0.), 20, [0.; 3], &b).unwrap();
        assert_eq!([at.x, at.y, at.z], [5, 25, 5]);
        assert_eq!([size.width, size.height, size.depth_or_array_layers], [8; 3]);
        assert_eq!(cells(&grid(3.), 20, [0.; 3], &b), None);
        assert_eq!(cells(&grid(0.), 20, [0.5; 3], &b).unwrap().1.width, 16);
    }

    #[test]
    fn large_grids_use_one_ray_of_four_and_all_sources_are_batched_once() {
        assert_eq!([256, 257, 1000, 1001].map(rays), [1536, 1536, 1536, 384]);
        assert_eq!([256, 257, 1000, 1001].map(bounce_rays), [1536, 768, 768, 384]);
        let sources: Vec<_> = [SKY, SUN, SUN].into_iter().chain([LAMP; 64]).map(|kind| vec![kind]).collect();
        let groups: Vec<_> = batches(&sources).map(|(first, group)| (first, group.len())).collect();
        assert_eq!(groups, [(0, 2), (2, 32), (34, 32), (66, 1)]);
    }
}
