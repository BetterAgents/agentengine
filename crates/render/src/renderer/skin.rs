//! Bends the vertices of figures on the graphics card, before the passes that draw them.
//!
//! The figures of one surface stand side by side in a few buffers, so one dispatch bends many of them, and
//! each is drawn like any mesh, with its own first vertex.
use super::world::{Part, load_apart, upload_for};
use super::{Gpu, Graph, materials::Attributes, weld};
use crate::{
    Bends, Mesh,
    skin::{Blend, Pose, Rest},
};
use agentengine_core::{Fault, Result, Vec3};
use agentengine_gpu::{Pipeline, Pipelines, initialized, wgpu::*};
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

/// Most figures in one buffer.
const ROOM: u32 = 64;
/// Numbers per vertex and morph target: the offsets of position and normal.
const OFFSET: usize = 6;

#[derive(Clone, Copy, Default)]
struct Variant {
    dual: bool,
    eight: bool,
}

impl Variant {
    fn of(rest: &Rest, own: &Bends) -> Self {
        Self { dual: rest.blend == Blend::Dual, eight: !own.more.is_empty() }
    }

    fn index(self) -> usize {
        usize::from(self.dual) + 2 * usize::from(self.eight)
    }

    /// Position, normal, tangent, four joints and weights. Then four more if present and the blend.
    fn words(self) -> usize {
        9 + 4 * usize::from(self.eight) + usize::from(self.dual)
    }

    fn missing(self) -> Fault {
        let method = if self.dual { "dual or mixed" } else { "linear" };
        let count = if self.eight { 8 } else { 4 };
        Fault::new(format!("No pipeline for a {method} skin with {count} joints per vertex"))
            .fix("Call Renderer::anticipate_skin or load a figure of this kind before finish_loading")
    }
}

fn position_usage(features: Features) -> BufferUsages {
    let mut usage = BufferUsages::STORAGE | BufferUsages::VERTEX;
    if features.intersects(Features::EXPERIMENTAL_RAY_QUERY | Features::EXPERIMENTAL_RAY_TRACING_PIPELINES) {
        usage |= BufferUsages::BLAS_INPUT;
    }
    usage
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// All figures on the card.
#[derive(Default)]
pub struct Skins {
    /// By skin, surface, and whether its triangles keep their order.
    herds: Mutex<HashMap<(usize, usize, bool), Herd>>,
    tools: [Option<Arc<Tools>>; 4],
    sealed: bool,
}

struct Tools {
    variant: Variant,
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    /// Buffers for poses, each with the recording that uses it.
    poses: Mutex<Vec<(Buffer, Weak<()>)>>,
}

/// The figures of one surface.
struct Herd {
    skin: Weak<Rest>,
    /// What stays the same for all of them: colours, texture coordinates and indices.
    still: Part,
    shape: Arc<Shape>,
    flocks: Vec<Arc<Flock>>,
}

struct Shape {
    tools: Arc<Tools>,
    /// The vertices without a pose, then only the targets that move this surface.
    source: Buffer,
    /// Their indices in the model's pose, in order. None when every target is here.
    targets: Option<Box<[u32]>>,
    vertices: u32,
}

/// Room for some figures in one buffer: all positions, then all other attributes, then the indices.
struct Flock {
    number: u64,
    buffer: Buffer,
    previous: OnceLock<Buffer>,
    room: u32,
    free: Mutex<Vec<u32>>,
}

/// The place of one figure. Dropping it makes room for another one.
pub struct Place {
    mesh: Mesh,
    shape: Arc<Shape>,
    flock: Arc<Flock>,
    slot: u32,
    /// The recording that bent it last, and to which pose. Only within the same one it can be left out: a
    /// recording may be abandoned, and nobody hears of it.
    done: Mutex<(Weak<()>, u64)>,
}

impl Place {
    pub fn first_vertex(&self) -> u32 {
        self.slot * self.shape.vertices
    }

    pub fn vertex_count(&self) -> u32 {
        self.shape.vertices
    }

    /// After `bend`, read `vertex_count` Float32x3 positions from `first_vertex` in the same recording.
    pub fn positions(&self) -> &Buffer {
        &self.flock.buffer
    }

    /// Same range and lifetime as [`Self::positions`], only for a pose that requested motion.
    pub fn previous(&self) -> Option<&Buffer> {
        let buffer = self.flock.previous.get()?;
        let now = self.mesh.bent()?.now();
        let done = lock(&self.done);
        (now.previous().is_some() && done.1 == now.revision && done.0.strong_count() != 0).then_some(buffer)
    }

    fn motion(&self, gpu: &Gpu) -> &Buffer {
        self.flock.previous.get_or_init(|| {
            gpu.device.create_buffer(&BufferDescriptor {
                label: Some("previous positions"),
                size: u64::from(self.vertex_count()) * u64::from(self.flock.room) * 12,
                usage: position_usage(gpu.device.features()),
                mapped_at_creation: false,
            })
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        lock(&self.flock.free).push(self.slot);
    }
}

impl Flock {
    fn is_empty(&self) -> bool {
        lock(&self.free).len() == self.room as usize
    }
}

impl Skins {
    pub fn pipelines(&self) -> usize {
        self.tools.iter().flatten().count()
    }

    pub fn bytes(&self) -> u64 {
        let herds = lock(&self.herds);
        let one = |herd: &Herd| {
            let flocks = herd
                .flocks
                .iter()
                .map(|flock| flock.buffer.size() + flock.previous.get().map_or(0, Buffer::size))
                .sum::<u64>();
            herd.still.geometry.size() + herd.shape.source.size() + flocks
        };
        herds.values().map(one).sum()
    }

    pub fn seal(&mut self) {
        self.sealed = true;
    }

    pub fn anticipate(&mut self, gpu: &Gpu, blend: Blend, eight: bool) -> Result<()> {
        self.warm(gpu, Variant { dual: blend == Blend::Dual, eight })
    }

    fn warm(&mut self, gpu: &Gpu, variant: Variant) -> Result<()> {
        let tools = &mut self.tools[variant.index()];
        if tools.is_none() {
            if self.sealed {
                return Err(variant.missing());
            }
            *tools = Some(Arc::new(Tools::new(gpu, variant)?));
        }
        Ok(())
    }

    /// Warm the usual pipeline with the first scene, and other ones only when a figure needs them.
    pub fn prepare(&mut self, gpu: &Gpu, meshes: &[Mesh]) -> Result<()> {
        let variants = meshes
            .iter()
            .filter_map(Mesh::bent)
            .flat_map(|bent| bent.rest.surfaces.iter().map(|own| Variant::of(&bent.rest, own)));
        for variant in std::iter::once(Variant::default()).chain(variants) {
            self.warm(gpu, variant)?;
        }
        let herds = self.herds.get_mut().unwrap_or_else(PoisonError::into_inner);
        herds.retain(|_, herd| herd.skin.strong_count() > 0);
        for herd in herds.values_mut() {
            // One empty buffer stays for those who come back.
            let mut spare = herd.flocks.iter().any(|flock| !flock.is_empty() && !lock(&flock.free).is_empty());
            herd.flocks.retain(|flock| !flock.is_empty() || !std::mem::replace(&mut spare, true));
        }
        Ok(())
    }

    /// Find a place for a surface of a figure.
    pub fn add(&self, gpu: &Gpu, mesh: &Mesh, surface: usize, sorted: bool) -> Result<Part> {
        let Some(bent) = mesh.bent() else {
            return Err(Fault::new("The mesh has no skin").fix("Pass the mesh of a figure"));
        };
        let variant = Variant::of(&bent.rest, &bent.rest.surfaces[surface]);
        let tools = self.tools[variant.index()].as_ref().ok_or_else(|| variant.missing())?;
        let mut herds = lock(&self.herds);
        let key = (Arc::as_ptr(&bent.rest) as usize, surface, sorted);
        let herd = match herds.entry(key) {
            std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::hash_map::Entry::Vacant(new) => {
                new.insert(Herd::new(gpu, tools.clone(), &bent.rest, surface, sorted)?)
            }
        };
        let taken = herd.flocks.iter().find_map(|flock| Some((flock.clone(), lock(&flock.free).pop()?)));
        let (flock, slot) = match taken {
            Some(taken) => taken,
            None => {
                let flock = Arc::new(herd.grow(gpu)?);
                herd.flocks.push(flock.clone());
                let slot = lock(&flock.free).pop().unwrap_or(0);
                (flock, slot)
            }
        };
        let parts = herd.parts(flock.room);
        let (buffer, shape) = (flock.buffer.clone(), herd.shape.clone());
        let place = Place { mesh: mesh.clone(), shape, flock, slot, done: Mutex::default() };
        Ok(herd.still.at(buffer, parts, place))
    }
}

fn source_words(variant: Variant, vertices: usize, targets: usize, limits: &Limits) -> Result<usize> {
    let words = vertices.saturating_mul(variant.words().saturating_add(OFFSET.saturating_mul(targets)));
    if words as u64 > limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / 4 {
        return Err(Fault::new("The skin is too large for the graphics card")
            .fix("Split the surface into smaller parts or give it fewer morph targets"));
    }
    Ok(words)
}

impl Herd {
    fn new(gpu: &Gpu, tools: Arc<Tools>, rest: &Arc<Rest>, surface: usize, sorted: bool) -> Result<Self> {
        let (own, shape) = (&rest.surfaces[surface], &rest.mesh.surfaces()[surface]);
        let variant = tools.variant;
        let count = own.weights.len();
        let mut more = Vec::with_capacity(own.more.len());
        let weights: Vec<[u16; 4]> = (0..count)
            .map(|i| {
                let [first, extra] = own.packed(i);
                if let Some(&(joints, _)) = own.more.get(i) {
                    more.push([joints, extra]);
                }
                first
            })
            .collect();
        // Vertices that lie together now may part in a pose.
        let mut apart = weld::same(count, |i| (own.joints[i], weights[i]));
        if variant.eight {
            apart = weld::same(count, |i| (apart[i], more[i]));
        }
        let mut blend = Vec::new();
        if variant.dual {
            blend.extend((0..count).map(|i| u32::from(own.share(i)) | (u32::from(rest.pivot(surface, i)) << 16)));
            apart = weld::same(count, |i| (apart[i], blend[i]));
        }
        for target in own.morphs.iter().filter(|target| !target.is_empty()) {
            let bits = |v: Vec3| v.to_array().map(f32::to_bits);
            apart = weld::same(count, |i| (apart[i], bits(target[i].0), bits(target[i].1)));
        }
        let loaded = load_apart(shape, sorted, &apart)?;
        let vertices = loaded.kept.len();
        let present = own.morphs.iter().filter(|target| !target.is_empty()).count();
        let targets = (present != rest.targets).then(|| {
            own.morphs.iter().enumerate().filter_map(|(i, target)| (!target.is_empty()).then_some(i as u32)).collect()
        });
        let words = source_words(variant, vertices, present, &gpu.device.limits())?;
        let mut source: Vec<u32> = Vec::with_capacity(words);
        for ((position, look), kept) in loaded.positions.iter().zip(&loaded.rest).zip(&loaded.kept) {
            let kept = *kept as usize;
            source.extend(position.map(f32::to_bits));
            source.extend([bytemuck::cast::<_, u32>(look.normal), bytemuck::cast(look.tangent)]);
            source.extend(bytemuck::cast::<_, [u32; 2]>(own.joints[kept]));
            source.extend(bytemuck::cast::<_, [u32; 2]>(weights[kept]));
            if variant.eight {
                source.extend(bytemuck::cast::<_, [u32; 4]>(more[kept]));
            }
            if variant.dual {
                source.push(blend[kept]);
            }
        }
        for target in own.morphs.iter().filter(|target| !target.is_empty()) {
            for kept in &loaded.kept {
                let (offset, normal) = target[*kept as usize];
                source.extend(offset.to_array().into_iter().chain(normal.to_array()).map(f32::to_bits));
            }
        }
        let source = initialized(gpu, "skin", bytemuck::cast_slice(&source), BufferUsages::STORAGE)?;
        let still = upload_for(&gpu.device, loaded, BufferUsages::COPY_SRC)?;
        let shape = Arc::new(Shape { tools, source, targets, vertices: vertices as u32 });
        Ok(Self { skin: Arc::downgrade(rest), still, shape, flocks: Vec::new() })
    }

    /// Where the attributes and the indices begin in a buffer for this many figures.
    fn parts(&self, room: u32) -> [u64; 2] {
        let count = u64::from(self.shape.vertices) * u64::from(room);
        let attributes = count * size_of::<[f32; 3]>() as u64;
        [attributes, attributes + count * size_of::<Attributes>() as u64]
    }

    /// Twice as much room as before.
    fn grow(&self, gpu: &Gpu) -> Result<Flock> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let limits = gpu.device.limits();
        let limit = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size);
        let still = &self.still;
        let indices = still.geometry.size() - still.indices;
        let size = |room: u32| self.parts(room)[1] + indices;
        let mut room = self.flocks.iter().map(|flock| flock.room).sum::<u32>().clamp(1, ROOM);
        while room > 1 && size(room) > limit {
            room /= 2;
        }
        if size(room) > limit {
            return Err(Fault::new("A figure exceeds the buffer limit of the graphics card"));
        }
        gpu.check()?;
        let device = &gpu.device;
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("figures"),
            size: size(room),
            usage: position_usage(device.features()) | BufferUsages::INDEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // What no pose changes is written here once. This goes to the card now, so no recording that comes to
        // nothing can lose it.
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor { label: Some("figures") });
        let ([first, end], length) = (self.parts(room), still.indices - still.attributes);
        for slot in 0..u64::from(room) {
            encoder.copy_buffer_to_buffer(&still.geometry, still.attributes, &buffer, first + slot * length, length);
        }
        encoder.copy_buffer_to_buffer(&still.geometry, still.indices, &buffer, end, indices);
        gpu.queue.submit([encoder.finish()]);
        gpu.check()?;
        let free = Mutex::new((0..room).rev().collect());
        Ok(Flock { number: NEXT.fetch_add(1, Ordering::Relaxed), buffer, room, free, previous: OnceLock::new() })
    }
}

impl Tools {
    fn new(gpu: &Gpu, variant: Variant) -> Result<Self> {
        let entry = |binding, read_only| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("figures"),
            entries: &[entry(0, true), entry(1, true), entry(2, true), entry(3, false)],
        });
        let whole = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("figures"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let mut pipelines = Pipelines::default();
        pipelines.declare_embedded("bend", "skin.wgsl", include_str!("skin.wgsl"), move |device, module, cache| {
            Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("bend"),
                module,
                cache,
                layout: Some(&whole),
                entry_point: Some("bend"),
                compilation_options: PipelineCompilationOptions {
                    constants: &[("DUAL", f64::from(variant.dual)), ("EIGHT", f64::from(variant.eight))],
                    ..Default::default()
                },
            }))
        })?;
        pipelines.load(gpu)?;
        let Pipeline::Compute(pipeline) = pipelines.get("bend")? else { unreachable!() };
        Ok(Self { variant, pipeline: pipeline.clone(), layout, poses: Mutex::default() })
    }

    /// A buffer that no open recording uses. The queue keeps the order of writes and pictures.
    fn poses(&self, gpu: &Gpu, bytes: &[u8], capacity: u64, recording: &Weak<()>) -> Buffer {
        let mut pool = lock(&self.poses);
        let fits =
            |(buffer, user): &(Buffer, Weak<()>)| user.strong_count() == 0 && buffer.size() >= bytes.len() as u64;
        let i = pool.iter().position(fits).unwrap_or_else(|| {
            // One that is too small has served its time.
            pool.retain(|(_, user)| user.strong_count() > 0);
            let buffer = gpu.device.create_buffer(&BufferDescriptor {
                label: Some("poses"),
                size: capacity,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            pool.push((buffer, Weak::new()));
            pool.len() - 1
        });
        pool[i].1 = recording.clone();
        gpu.queue.write_buffer(&pool[i].0, 0, bytes);
        pool[i].0.clone()
    }
}

fn pose_capacity(bytes: u64, limits: &Limits) -> Result<u64> {
    // Binding 2 spans the whole allocation, including any spare rows. The device limits
    // need not be powers of two.
    let limit = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / 16 * 16;
    if bytes > limit {
        return Err(Fault::new("Too many figures in one picture").fix("Show fewer, or give their models fewer bones"));
    }
    Ok(bytes.next_power_of_two().max(65536).min(limit))
}

/// First joint, first morph weight and number of weights.
fn write_pose(rows: &mut Vec<[u32; 4]>, pose: &Pose) -> [u32; 3] {
    let joints = rows.len() as u32;
    if pose.turns.is_empty() {
        rows.extend(pose.joints.iter().flatten().map(|row| row.map(f32::to_bits)));
    } else {
        for (matrix, turn) in pose.joints.iter().zip(&pose.turns) {
            rows.extend(matrix.iter().map(|row| row.map(f32::to_bits)));
            rows.push(turn.to_array().map(f32::to_bits));
        }
    }
    let morphs = rows.len() as u32;
    rows.extend(pose.morphs.iter().map(|(target, weight)| [*target, weight.to_bits(), 0, 0]));
    [joints, morphs, pose.morphs.len() as u32]
}

#[derive(Clone, Copy)]
struct Written {
    current: [u32; 3],
    previous: Option<[u32; 3]>,
    revision: u64,
}

impl Written {
    /// Reuse the joint rows. Only the indices of active weights differ between surfaces.
    fn on(self, rows: &mut Vec<[u32; 4]>, targets: &[u32]) -> Self {
        let mut local = |[joints, first, count]: [u32; 3]| {
            if targets.is_empty() || count == 0 {
                return [joints, 0, 0];
            }
            let start = rows.len() as u32;
            for i in first..first + count {
                let [global, weight, ..] = rows[i as usize];
                if let Ok(index) = targets.binary_search(&global) {
                    rows.push([index as u32, weight, 0, 0]);
                }
            }
            [joints, start, rows.len() as u32 - start]
        };
        let current = local(self.current);
        let previous = self.previous.map(|old| if old == self.current { current } else { local(old) });
        Self { current, previous, ..self }
    }
}

/// Bend figures to the poses that they have now.
pub fn bend(gpu: &Gpu, graph: &mut Graph, mut places: Vec<&Place>) -> Result<()> {
    places.sort_unstable_by_key(|place| (place.flock.number, place.slot));
    places.dedup_by_key(|place| (place.flock.number, place.slot));
    let recording = graph.recording();
    let mut rows: Vec<[u32; 4]> = Vec::new();
    // Where the pose of each figure lies in the rows. Its surfaces share it.
    let mut poses = HashMap::new();
    let mut work = Vec::with_capacity(places.len());
    for place in places {
        let Some(bent) = place.mesh.bent() else { continue };
        let written = *poses.entry(place.mesh.key()).or_insert_with(|| {
            let now = bent.now();
            let current = write_pose(&mut rows, &now.pose);
            let previous = now
                .previous()
                .map(|pose| if std::ptr::eq(pose, &now.pose) { current } else { write_pose(&mut rows, pose) });
            Written { current, previous, revision: now.revision }
        });
        let done = lock(&place.done);
        if done.1 != written.revision || !done.0.ptr_eq(&recording) {
            let written = match &place.shape.targets {
                Some(targets) => written.on(&mut rows, targets),
                None => written,
            };
            work.push((place, written));
        }
    }
    let Some((first, _)) = work.first() else { return Ok(()) };
    let tools = &first.shape.tools;

    let limits = gpu.device.limits();
    let step = (limits.min_storage_buffer_offset_alignment as usize).div_ceil(16).max(1);
    let mut jobs = Vec::new();
    for flock in work.chunk_by(|a, b| a.0.flock.number == b.0.flock.number) {
        let place = flock[0].0;
        let vertices = place.vertex_count();
        let morphs = vertices * place.shape.tools.variant.words() as u32;
        let mut dispatch = |attributes, buffer| {
            rows.resize(rows.len().next_multiple_of(step), [0; 4]);
            let start = rows.len();
            rows.push([vertices, attributes, morphs, 0]);
            for (place, written) in flock {
                let pose = if attributes == 0 { written.previous } else { Some(written.current) };
                if let Some([joints, morphs, count]) = pose {
                    rows.push([place.slot, joints, morphs, count]);
                }
            }
            let figures = (rows.len() - start - 1) as u32;
            rows[start][3] = figures;
            jobs.push((place, buffer, start..rows.len(), figures));
        };
        dispatch(vertices * place.flock.room * 3, place.positions());
        // The same pipeline writes just positions to a second buffer for the slots that asked for them.
        if let Some((before, _)) = flock.iter().find(|(_, written)| written.previous.is_some()) {
            dispatch(0, before.previous().unwrap_or_else(|| before.motion(gpu)));
        }
    }
    let bytes: &[u8] = bytemuck::cast_slice(&rows);
    let capacity = pose_capacity(bytes.len() as u64, &limits)?;
    let poses = tools.poses(gpu, bytes, capacity, &recording);
    let mut pass = graph.compute("figures");
    let mut active = None;
    for (place, buffer, range, figures) in jobs {
        let tools = &place.shape.tools;
        let index = tools.variant.index();
        if active != Some(index) {
            pass.set_pipeline(&tools.pipeline);
            active = Some(index);
        }
        let job = BufferBinding {
            buffer: &poses,
            offset: range.start as u64 * 16,
            size: BufferSize::new(range.len() as u64 * 16),
        };
        let resources = [
            place.shape.source.as_entire_binding(),
            BindingResource::Buffer(job),
            poses.as_entire_binding(),
            buffer.as_entire_binding(),
        ];
        let entries: Vec<_> =
            (0..).zip(resources).map(|(binding, resource)| BindGroupEntry { binding, resource }).collect();
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("figures"),
            layout: &tools.layout,
            entries: &entries,
        });
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(place.vertex_count().div_ceil(64), figures, 1);
    }
    for (place, written) in work {
        *lock(&place.done) = (recording.clone(), written.revision);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Quality, Renderer, Scene, Skin, Surface, View};
    use agentengine_core::{Basis, Quat, Transform3D};

    #[test]
    fn the_whole_pose_buffer_fits_the_binding_even_after_growth() -> Result<()> {
        let mib = 1024 * 1024;
        for (storage, buffer) in [(192, 256), (256, 192)] {
            let limits = Limits {
                max_storage_buffer_binding_size: storage * mib,
                max_buffer_size: buffer * mib,
                ..Limits::default()
            };
            assert_eq!(pose_capacity(16, &limits)?, 65536);
            assert_eq!(pose_capacity(65 * mib, &limits)?, 128 * mib);
            let capacity = pose_capacity(129 * mib, &limits)?;
            assert!((129 * mib..=192 * mib).contains(&capacity), "{capacity} bytes");
            assert_eq!(pose_capacity(192 * mib, &limits)?, 192 * mib);
            assert!(pose_capacity(192 * mib + 16, &limits).is_err());
        }
        Ok(())
    }

    fn triangle(dual: bool, eight: bool) -> Result<Skin> {
        let mesh = Mesh::single(Surface {
            positions: vec![Vec3::RIGHT, Vec3::UP, Vec3::BACK],
            // The upload puts the last corner first.
            indices: vec![1, 2, 0],
            ..Default::default()
        })?;
        let mut own = Bends {
            joints: vec![[0, 1, 2, 3]; 3],
            weights: vec![[6., 10., 17., 20.]; 3],
            morphs: vec![vec![(Vec3::new(0.2, -0.1, 0.4), Vec3::ZERO); 3]],
            ..Default::default()
        };
        if eight {
            own.more = vec![([4, 5, 6, 7], [23., 31., 67., 81.]); 3];
            own.weights[1] = [0.42, 0.22, 0.11, 0.08];
            own.more[1].1 = [0.07, 0.05, 0.03, 0.02];
        }
        if dual {
            own.dual = vec![0, 117, 255];
        }
        Ok(Skin::new(mesh, vec![own], 8)?.blend(if dual { Blend::Dual } else { Blend::Linear }))
    }

    fn turned(t: f64) -> [Transform3D; 8] {
        std::array::from_fn(|i| {
            let axis = [Vec3::UP, Vec3::RIGHT, Vec3::BACK][i % 3];
            let q = Quat::from_axis_angle(axis, t * (i as f64 - 3.5));
            let mut basis = Basis::from(q).scaled_local(Vec3::new(0.6 + i as f32 * 0.1, 0.8, 1.2));
            basis.rows[1].z += 0.07;
            Transform3D { basis, origin: axis * (t * 0.2) }
        })
    }

    // Read through storage bindings, just like a motion pass. Neither position buffer needs COPY_SRC.
    fn reader(gpu: &Gpu) -> ComputePipeline {
        let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("read positions"),
            source: ShaderSource::Wgsl(
                r#"
                @group(0) @binding(0) var<storage, read> a: array<f32>;
                @group(0) @binding(1) var<storage, read> b: array<f32>;
                @group(0) @binding(2) var<storage, read_write> out: array<vec2f>;
                @compute @workgroup_size(1)
                fn read_both(@builtin(global_invocation_id) id: vec3u) {
                    out[id.x] = vec2f(a[id.x], b[id.x]);
                }
            "#
                .into(),
            ),
        });
        gpu.device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("read positions"),
            layout: None,
            module: &module,
            entry_point: Some("read_both"),
            compilation_options: Default::default(),
            cache: None,
        })
    }

    fn read(gpu: &Gpu, graph: &mut Graph, pipeline: &ComputePipeline, place: &Place) -> Result<Vec<[Vec3; 2]>> {
        let end = place.first_vertex() + place.vertex_count();
        let size = u64::from(end) * 24;
        let buffer =
            |usage| gpu.device.create_buffer(&BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
        let out = buffer(BufferUsages::STORAGE | BufferUsages::COPY_SRC);
        let copy = buffer(BufferUsages::MAP_READ | BufferUsages::COPY_DST);
        let bound = [place.positions(), place.previous().unwrap(), &out];
        let entries: Vec<_> = bound
            .iter()
            .enumerate()
            .map(|(i, b)| BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
            .collect();
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        {
            let mut pass = graph.compute("read positions");
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(end * 3, 1, 1);
        }
        graph.encoder.copy_buffer_to_buffer(&out, 0, &copy, 0, size);
        let bytes = gpu.map_read(&copy, graph.submit(gpu)?.index)?;
        let points = bytemuck::cast_slice::<_, [[f32; 2]; 3]>(&bytes);
        Ok(points[place.first_vertex() as usize..]
            .iter()
            .map(|p| std::array::from_fn(|i| Vec3::new(p[0][i], p[1][i], p[2][i])))
            .collect())
    }

    #[cfg(feature = "models")]
    #[test]
    fn exact_and_near_ties_keep_the_source_hemisphere_on_the_processor_and_card() -> Result<()> {
        use crate::models::{Skinning, pivot_model, skin_with};
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let pipeline = reader(&gpu);
        let mut skins = Skins::default();
        for exact in [false, true] {
            let mut model = pivot_model(exact)?;
            // The same mesh again with its first four bindings in reverse order.
            // A different inverse bind keeps the seam pass from joining the two copies.
            let mut other = model.skins[0].clone();
            other.nodes = vec![model.nodes.len() as u32];
            other.joints[..4].reverse();
            other.inverse_binds[..4].reverse();
            other.inverse_binds[0].origin.x = 0.25;
            model.nodes.push(model.nodes[0].clone());
            model.skins.push(other);
            let pose: Vec<_> = model
                .joints()
                .iter()
                .map(|joint| {
                    let degrees: f64 = match joint.node {
                        2 => 120.,
                        3 => -120.,
                        _ => 0.,
                    };
                    let basis = Quat::from_axis_angle(Vec3::RIGHT, degrees.to_radians()).into();
                    Transform3D { basis, origin: Vec3::ZERO }
                })
                .collect();
            for limit in [4, 8] {
                let suit = skin_with(&model, &[], Skinning::Dual, limit, None)?;
                let shape = &suit.mesh().surfaces()[0];
                let apart = weld::same(shape.positions.len(), |i| suit.surfaces()[0].joints[i]);
                let kept = load_apart(shape, true, &apart)?.kept;
                let a = shape.positions.iter().position(|&p| p == Vec3::UP).unwrap();
                let b = shape.positions.iter().position(|p| p.x > 0.).unwrap();
                // Reproduce both old decisions: the first file slot for an exact tie,
                // and the largest rounded weight for a unique source winner.
                let control = if exact {
                    let plain = skin_with(&model, &[], Skinning::Linear, limit, None)?;
                    assert_eq!(plain.surfaces()[0].joints[a], [0, 3, 1, 2]);
                    assert_eq!(plain.surfaces()[0].joints[b], [1, 3, 0, 2]);
                    assert_eq!(plain.surfaces()[0].weights, suit.surfaces()[0].weights);
                    let switched = plain.clone().blend(Blend::Dual);
                    assert_eq!(switched.surfaces()[0].joints, suit.surfaces()[0].joints);
                    assert_eq!(switched.blend(Blend::Linear).surfaces()[0].joints, plain.surfaces()[0].joints);
                    Skin::prepare(plain.mesh().clone(), plain.surfaces().to_vec(), plain.joints(), Some(Vec::new()))?
                } else {
                    Skin::new(suit.mesh().clone(), suit.surfaces().to_vec(), suit.joints())?
                };
                let old = control.blend(Blend::Dual).figure();
                old.pose(&pose, &[])?;
                let mesh = old.mesh();
                let points = mesh.points(0);

                let figure = suit.figure();
                figure.pose(&pose, &[])?;
                figure.previous_pose(None)?;
                let bent = figure.mesh();
                skins.prepare(&gpu, std::slice::from_ref(&bent))?;
                let part = skins.add(&gpu, &bent, 0, true)?;
                let place = part.figure.as_ref().unwrap();
                bend(&gpu, &mut graph, vec![place])?;
                let got = read(&gpu, &mut graph, &pipeline, place)?;
                assert_eq!(got.len(), 6);
                let cpu = bent.points(0);
                let mut card = [Vec3::ZERO; 6];
                for ([now, before], &i) in got.into_iter().zip(&kept) {
                    let i = i as usize;
                    card[i] = now;
                    assert_eq!(now, before);
                    assert!((now - cpu[i]).length() < 1e-5);
                    assert!((now - shape.positions[i]).length() < 1e-5);
                }
                for (base, pivot) in [(0, 0), (3, if exact { 8 } else { 5 })] {
                    let (a, b) = (base + a, base + b);
                    assert_eq!([suit.0.pivot(0, a), suit.0.pivot(0, b)], [pivot; 2]);
                    let split = (points[a] - points[b]).length();
                    assert!(split > 1.3, "{split}");
                    let processor = (cpu[a] - cpu[b]).length();
                    let graphics = (card[a] - card[b]).length();
                    eprintln!(
                        "{limit} joints, exact={exact}, pivot={pivot}, 1 mm at rest: old {split} m, CPU {processor} m, GPU {graphics} m"
                    );
                    assert!((processor - 0.001).abs() < 1e-6 && (graphics - 0.001).abs() < 1e-6);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn cancelling_large_translations_preserve_a_small_offset_on_the_processor_and_card() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let pipeline = reader(&gpu);
        let mut skins = Skins::default();
        let x = 0.00012;
        let p = Vec3::new(x, 0., 0.);
        let mesh = Mesh::single(Surface { positions: vec![p, p + Vec3::UP, p + Vec3::BACK], ..Default::default() })?;
        let kept = load_apart(&mesh.surfaces()[0], true, &[])?.kept;
        let pose = [8192., -4096.].map(|x| Transform3D { origin: Vec3::RIGHT * x, ..Transform3D::IDENTITY });
        let mut worst = 0_f64;
        for eight in [false, true] {
            let mut own = Bends {
                joints: vec![[0, 1, 0, 0]; 3],
                weights: vec![[1., 2., 0., 0.]; 3],
                dual: vec![255, 128, 0],
                ..Default::default()
            };
            if eight {
                own.weights.fill([1., 0., 0., 0.]);
                own.more = vec![([1, 0, 0, 0], [2., 0., 0., 0.]); 3];
            }
            let figure = Skin::new(mesh.clone(), vec![own], 2)?.blend(Blend::Dual).figure();
            figure.pose(&pose, &[])?;
            figure.previous_pose(None)?;
            let bent = figure.mesh();
            skins.prepare(&gpu, std::slice::from_ref(&bent))?;
            let part = skins.add(&gpu, &bent, 0, true)?;
            let place = part.figure.as_ref().unwrap();
            bend(&gpu, &mut graph, vec![place])?;
            let got = read(&gpu, &mut graph, &pipeline, place)?;
            assert_eq!(got.len(), 3);
            let points = bent.points(0);
            for ([now, before], &i) in got.into_iter().zip(&kept) {
                let cpu = points[i as usize];
                assert_eq!(now, before);
                assert!((cpu.x - x).abs() < 1e-8 && (now.x - x).abs() < 1e-6, "{cpu:?} {now:?}");
                let gap = (cpu - now).length();
                assert!(gap < 0.0001, "{cpu:?} {now:?}");
                worst = worst.max(gap);
            }
        }
        eprintln!("largest position difference after cancelling translations = {} mm", worst * 1000.);
        Ok(())
    }

    #[test]
    fn near_opposite_turns_use_the_same_weights_on_the_processor_and_card() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let pipeline = reader(&gpu);
        let mut skins = Skins::default();
        let mesh = Mesh::single(Surface { positions: vec![Vec3::UP, Vec3::RIGHT, Vec3::BACK], ..Default::default() })?;
        let kept = load_apart(&mesh.surfaces()[0], true, &[])?.kept;
        let mut errors = Vec::new();
        for angles in [&[0., 3.13, -3.13, -3.13][..], &[0., 0., 3.13, 3.13, 3.13, -3.13, -3.13, -3.13]] {
            let mut own = Bends { joints: vec![[0, 1, 2, 3]; 3], weights: vec![[1.; 4]; 3], ..Default::default() };
            if angles.len() == 8 {
                own.more = vec![([4, 5, 6, 7], [1.; 4]); 3];
            }
            let figure = Skin::new(mesh.clone(), vec![own], angles.len())?.blend(Blend::Dual).figure();
            let pose: Vec<_> = angles
                .iter()
                .map(|&angle| Transform3D {
                    basis: Quat::from_axis_angle(Vec3::RIGHT, angle).into(),
                    origin: Vec3::ZERO,
                })
                .collect();
            figure.pose(&pose, &[])?;
            figure.previous_pose(None)?;
            skins.prepare(&gpu, &[figure.mesh()])?;
            let part = skins.add(&gpu, &figure.mesh(), 0, true)?;
            let place = part.figure.as_ref().unwrap();
            bend(&gpu, &mut graph, vec![place])?;
            let got = read(&gpu, &mut graph, &pipeline, place)?;
            assert_eq!(got.len(), 3);
            let bent = figure.mesh();
            let expected = bent.points(0);
            let mut worst = 0_f64;
            for ([a, b], &i) in got.into_iter().zip(&kept) {
                assert_eq!(a, b);
                let gap = (a - expected[i as usize]).length() * 1000.;
                assert!(gap.is_finite());
                worst = worst.max(gap);
            }
            errors.push(worst);
        }
        eprintln!("near opposite turns, four and eight joints = {errors:?} mm");
        assert!(errors.iter().all(|&error| error < 0.1), "{errors:?} mm");
        Ok(())
    }

    #[test]
    fn current_and_previous_positions_match_the_processor() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let pipeline = reader(&gpu);
        let mut skins = Skins::default();
        skins.prepare(&gpu, &[])?;
        assert_eq!(skins.pipelines(), 1);
        let mut sets = Vec::new();
        for (i, (dual, eight)) in [(false, false), (true, false), (false, true), (true, true)].into_iter().enumerate() {
            let skin = triangle(dual, eight)?;
            let figures = std::array::from_fn::<_, 4, _>(|_| skin.figure());
            skins.prepare(&gpu, &[figures[0].mesh()])?;
            assert_eq!(skins.pipelines(), i + 1);
            let parts = figures.iter().map(|f| skins.add(&gpu, &f.mesh(), 0, true)).collect::<Result<Vec<_>>>()?;
            sets.push((skin, figures, parts));
        }
        skins.seal();
        let all = || sets.iter().flat_map(|(_, _, parts)| parts.iter().map(|p| p.figure.as_ref().unwrap())).collect();
        let bytes = skins.bytes();
        bend(&gpu, &mut graph, all())?;
        assert_eq!(skins.bytes(), bytes);
        let (now, before) = (turned(0.94), turned(-0.73));
        for (_, figures, parts) in &sets {
            let place = parts[3].figure.as_ref().unwrap();
            assert_eq!((place.first_vertex(), place.vertex_count()), (3, 3));
            assert!(place.previous().is_none());
            figures[3].pose(&now, &[0.75])?;
            figures[3].previous_pose(Some((&before, &[-0.3])))?;
        }
        // A new pose in this very recording, then another recording after abandoning the first.
        bend(&gpu, &mut graph, all())?;
        graph.begin(&gpu);
        assert!(sets[0].2[3].figure.as_ref().unwrap().previous().is_none());
        bend(&gpu, &mut graph, all())?;
        assert_eq!(skins.bytes() - bytes, 4 * 2 * 3 * 12);
        let mut worst = 0_f64;
        for (skin, figures, mut parts) in sets {
            let place = parts[3].figure.as_ref().unwrap();
            let neighbour = parts[2].figure.as_ref().unwrap();
            bend(&gpu, &mut graph, vec![place])?;
            assert!(neighbour.previous().is_none());
            assert_eq!(place.previous().unwrap().size(), 2 * 3 * 12);
            let old = skin.figure();
            old.pose(&before, &[-0.3])?;
            let expected = [figures[3].mesh().points(0).into_owned(), old.mesh().points(0).into_owned()];
            let got = read(&gpu, &mut graph, &pipeline, place)?;
            for (i, both) in got.iter().enumerate() {
                for j in 0..2 {
                    let distance = (both[j] - expected[j][i]).length();
                    assert!(distance < 0.0001, "vertex {i}, pose {j}: {distance} m, {both:?} vs {expected:?}");
                    worst = worst.max(distance);
                }
            }
            // A fresh pose turns motion off even when the flock has a previous buffer. A cut uses today twice.
            figures[3].pose(&before, &[0.1])?;
            assert!(place.previous().is_none());
            bend(&gpu, &mut graph, vec![place])?;
            assert!(place.previous().is_none());
            figures[3].previous_pose(None)?;
            bend(&gpu, &mut graph, vec![place])?;
            for [a, b] in read(&gpu, &mut graph, &pipeline, place)? {
                assert_eq!(a, b);
            }
            // The next tenant of this slot has no motion until asked. Its first sample must come
            // from its own pose, even though the GPU buffer still contains the last tenant's data.
            let slot = (place.flock.number, place.slot);
            parts.pop();
            let fresh = skin.figure();
            let part = skins.add(&gpu, &fresh.mesh(), 0, true)?;
            let place = part.figure.as_ref().unwrap();
            assert_eq!((place.flock.number, place.slot), slot);
            assert!(place.previous().is_none());
            fresh.previous_pose(None)?;
            assert!(place.previous().is_none());
            bend(&gpu, &mut graph, vec![place])?;
            for ([a, b], &p) in read(&gpu, &mut graph, &pipeline, place)?.into_iter().zip(fresh.mesh().points(0).iter())
            {
                assert_eq!(a, b);
                assert!((p - a).length() < 0.0001);
            }
        }
        eprintln!("largest position difference = {} mm", worst * 1000.);
        Ok(())
    }

    #[test]
    fn hidden_targets_take_no_vertex_storage_and_sparse_weights_keep_model_indices() -> Result<()> {
        let limits = Limits { max_storage_buffer_binding_size: 128 << 20, ..Limits::default() };
        let linear = Variant::default();
        assert_eq!(source_words(linear, 90_000, 0, &limits)? * 4, 3_240_000);
        assert!(source_words(linear, 90_000, 64, &limits).is_err());

        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let pipeline = reader(&gpu);
        let mut skins = Skins::default();
        let surface = Surface { positions: vec![Vec3::UP, Vec3::RIGHT, Vec3::BACK], ..Default::default() };
        let mesh = Mesh::new(vec![surface.clone(), surface.clone(), surface])?;
        let mut bends = vec![Bends { morphs: vec![vec![]; 64], ..Default::default() }; 3];
        bends[1].morphs[7] = vec![(Vec3::UP, Vec3::ZERO); 3];
        bends[1].morphs[63] = vec![(Vec3::RIGHT, Vec3::ZERO); 3];
        bends[2].morphs[63] = vec![(Vec3::BACK, Vec3::ZERO); 3];
        let skin = Skin::new(mesh.clone(), bends, 1)?;
        assert_eq!(skin.targets(), 64);
        let figure = skin.figure();
        let previous = skin.figure();
        let mut weights = [0.; 64];
        weights[2] = 1.;
        weights[7] = -0.25;
        weights[63] = 0.75;
        let joint = [Transform3D::IDENTITY];
        figure.pose(&joint, &weights)?;
        weights[7] = 0.;
        weights[63] = -0.5;
        figure.previous_pose(Some((&joint, &weights)))?;
        previous.pose(&joint, &weights)?;
        skins.prepare(&gpu, &[figure.mesh()])?;
        let parts = (0..3).map(|s| skins.add(&gpu, &figure.mesh(), s, true)).collect::<Result<Vec<_>>>()?;
        let places: Vec<_> = parts.iter().map(|part| part.figure.as_ref().unwrap()).collect();
        for (s, targets) in [0, 2, 1].into_iter().enumerate() {
            let place = places[s];
            assert_eq!(place.shape.source.size(), 3 * (9 + 6 * targets) * 4);
            let kept = load_apart(&mesh.surfaces()[s], true, &[])?.kept;
            // All three surfaces share the pose rows, but each numbers the targets differently.
            bend(&gpu, &mut graph, places.clone())?;
            let positions = read(&gpu, &mut graph, &pipeline, place)?;
            assert_eq!(positions.len(), 3);
            for ([now, old], i) in positions.into_iter().zip(kept) {
                assert_eq!(now, figure.mesh().points(s)[i as usize]);
                assert_eq!(old, previous.mesh().points(s)[i as usize]);
            }
        }
        Ok(())
    }

    #[test]
    fn skin_history_selects_the_main_view_once_and_skips_unfinished_cells() -> Result<()> {
        use crate::{DrawCell, Material, Shadow, StreamBudget, Texture, library::Standard};
        use std::collections::HashSet;
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let quality = Quality { size: [48; 2], samples: 1, shadow_size: 128, ..Quality::default() };
        let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
        let mut main = View { layers: 1, ..View::default() };
        main.camera.origin[2] = 3.;
        let other = View { layers: 2, camera: main.camera, ..View::to(&Texture::target(32, 32)?)? };
        let mut scene = Scene::new();
        let suit = triangle(false, false)?;
        let a = scene.add(suit.figure().mesh());
        scene[a].layers = 1;
        let mut two = Material::new(Standard::default());
        two.next_pass = Some(Arc::new(Material::new(Standard::default())));
        scene[a].material_override = Some(two);
        let b = scene.add(suit.figure().mesh());
        scene[b].layers = 2;
        scene[b].material_override = Some(Material::new(Standard::default()));
        let shadow = scene.add(suit.figure().mesh());
        scene[shadow].shadow = Shadow::Only;
        scene[shadow].material_override = Some(Material::new(Standard::default()));
        let views = [&main, &other];
        renderer.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
        renderer.stream_cells(&gpu, &scene, &views, true)?;
        for view in views {
            renderer.load(&gpu, &scene, view)?;
        }
        renderer.finish_loading();
        let late = scene.add(suit.figure().mesh());
        scene[late].layers = 1;
        let image = Texture::rgba8(16, 16, vec![180; 16 * 16 * 4])?;
        scene[late].material_override = Some(Material::new(Standard { albedo_texture: image, ..Default::default() }));
        scene.set_cell(late, Some(DrawCell { name: "0_1".into(), door: false }));
        assert!(!renderer.stream_cells(&gpu, &scene, &views, false)?);
        renderer.record(&gpu, &mut graph, &scene, &other)?;
        assert_eq!(renderer.recorded_figures()?, HashSet::from([b]));
        renderer.record(&gpu, &mut graph, &scene, &main)?;
        let first = renderer.recorded_figures()?;
        assert_eq!(first, HashSet::from([a]));
        graph.submit(&gpu)?.wait(&gpu)?;
        assert!(renderer.stream_cells(&gpu, &scene, &views, true)?);
        renderer.draw(&gpu, &mut graph, &scene, &main)?.0.wait(&gpu)?;
        assert_eq!(renderer.recorded_figures()?, HashSet::from([a, late]));
        assert_eq!(first, HashSet::from([a]));
        Ok(())
    }

    #[test]
    fn skin_history_follows_final_camera_calls_even_when_nodes_share_a_page() -> Result<()> {
        use crate::{
            BlockerBox, Blockers, Material, RoomBox, Rooms,
            library::{Glass, Standard},
        };
        use std::collections::HashSet;
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let quality = Quality { size: [48; 2], samples: 1, shadow_size: 128, ..Quality::default() };
        let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
        let mut view = View::default();
        view.camera.origin[2] = 3.;
        let mut scene = Scene::new();
        let mesh = triangle(false, false)?.figure().mesh();
        let solid = Material::new(Standard::default());
        let [a, b, behind, pane] = std::array::from_fn(|_| scene.add(mesh.clone()));
        for id in [a, b, behind] {
            scene[id].material_override = Some(solid.clone());
        }
        scene[behind].transform.origin.z = 6.;
        scene[pane].material_override = Some(Material::new(Glass::default()));
        let wall = scene.add(crate::library::cuboid(Vec3::new(4., 4., 0.1))?);
        scene[wall].material_override = Some(solid);
        scene[wall].transform.origin.z = 6.;
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        let mut shown = |scene: &Scene, skip: Option<&str>| -> Result<_> {
            renderer.skip = skip.map(str::to_owned);
            renderer.draw(&gpu, &mut graph, scene, &view)?.0.wait(&gpu)?;
            renderer.recorded_figures()
        };
        assert_eq!(shown(&scene, None)?, HashSet::from([a, b, pane]));
        scene[behind].transform.origin.z = 0.;
        scene[b].transform.origin.z = 6.;
        assert_eq!(shown(&scene, None)?, HashSet::from([a, behind, pane]));
        assert_eq!(shown(&scene, Some("solid"))?, HashSet::from([pane]));
        assert_eq!(shown(&scene, Some("transparent"))?, HashSet::from([a, behind]));
        assert!(shown(&scene, Some("all"))?.is_empty());

        scene.set_rooms(Some(Rooms {
            boxes: vec![RoomBox { min: [-1.; 3], max: [2.; 3] }],
            members: [(a, 0)].into(),
            ..Rooms::default()
        }));
        assert_eq!(shown(&scene, None)?, HashSet::from([behind, pane]));
        scene.set_rooms(None);
        scene[wall].transform.origin.z = 2.;
        let cover = BlockerBox { pose: scene[wall].transform.into(), size: [4., 4., 0.1], inset: false };
        scene.set_blockers(Some(Blockers { boxes: [(wall, vec![cover])].into(), ..Blockers::default() }));
        assert!(shown(&scene, None)?.is_empty());
        scene.set_blockers(None);
        scene[wall].transform.origin.z = 6.;
        assert_eq!(shown(&scene, None)?, HashSet::from([a, behind, pane]));
        Ok(())
    }

    #[test]
    fn preload_warms_only_the_skin_layouts_of_supplied_scenes() -> Result<()> {
        let gpu = Gpu::headless()?;
        let quality = Quality { size: [48; 2], samples: 1, shadow_size: 128, ..Quality::default() };
        let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
        let shaders = crate::Shaders::default();
        let view = View::default();
        let mut scene = Scene::new();
        scene.add(triangle(true, false)?.figure().mesh());
        renderer.preload_with(&gpu, &[crate::Preload { shaders: &shaders, quality, scenes: vec![(&scene, &view)] }])?;
        renderer.finish_loading();
        let ready = renderer.pipeline_count();
        renderer.draw(&gpu, &mut Graph::new(&gpu, 0)?, &scene, &view)?.0.wait(&gpu)?;
        renderer.anticipate_skin(&gpu, Blend::Dual, false)?;
        assert!(renderer.anticipate_skin(&gpu, Blend::Dual, true).is_err());
        assert!(renderer.anticipate_skin(&gpu, Blend::Linear, true).is_err());
        assert_eq!(renderer.pipeline_count(), ready);
        Ok(())
    }

    #[test]
    fn finishing_and_reloading_keep_the_same_skin_pipelines() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut renderer = Renderer::new(
            &gpu,
            "no folder",
            Quality { size: [48; 2], samples: 1, shadow_size: 128, ..Quality::default() },
        )?;
        let view = View::default();
        let mut scene = Scene::new();
        scene.add(triangle(true, false)?.figure().mesh());
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        let ready = renderer.pipeline_count();
        renderer.reload(&gpu, &scene, &view)?;
        assert_eq!(renderer.pipeline_count(), ready);
        scene.add(triangle(true, true)?.figure().mesh());
        let fault = renderer.load(&gpu, &scene, &view).unwrap_err();
        assert!(fault.cause.contains('8') && fault.fix.contains("finish_loading"), "{fault}");
        assert!(renderer.reload(&gpu, &scene, &view).is_err());
        assert_eq!(renderer.pipeline_count(), ready);
        Ok(())
    }

    #[test]
    fn positions_are_blas_inputs_only_with_ray_tracing() {
        for features in [Features::EXPERIMENTAL_RAY_QUERY, Features::EXPERIMENTAL_RAY_TRACING_PIPELINES] {
            assert!(position_usage(features).contains(BufferUsages::BLAS_INPUT));
        }
        assert!(!position_usage(Features::empty()).contains(BufferUsages::BLAS_INPUT));
    }
}
