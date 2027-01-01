use super::*;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// Metal has 32 of these for a whole program, and the device is lost with one more. Some are given back late.
const COUNTERS: usize = 24;
static MADE: AtomicUsize = AtomicUsize::new(0);
/// For tests that need a counter for sure, and for the one that takes all of them.
#[cfg(test)]
pub(crate) static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Counters {
    queries: QuerySet,
    resolve: Buffer,
    read: Buffer,
}

struct Timer {
    max_passes: u32,
    slots: Vec<Arc<Counters>>,
    /// Without one a frame has no times.
    active: Option<usize>,
    /// Once a pass has gone untimed, the whole frame must go untimed.
    missed: bool,
    labels: Vec<&'static str>,
}

struct Transient {
    texture: Texture,
    idle: bool,
}

/// One ordered command stream. Submit before reusing transient textures.
pub struct Graph {
    pub encoder: CommandEncoder,
    finished: Vec<CommandBuffer>,
    timer: Option<Timer>,
    pool: Vec<Transient>,
    recording: Arc<()>,
    submission: Option<Submission>,
    used: usize,
    recording_times: Option<RecordingTimes>,
}

/// Whether one recording reached the queue successfully.
#[derive(Clone, Debug)]
pub struct Submission(Arc<AtomicBool>);

impl Submission {
    /// True once the queue accepted this recording without an error. A recording
    /// that was abandoned or returned a submission error stays false. This does
    /// not tell whether work has finished or a frame has been presented.
    pub fn submitted(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// For a single capture. Starting the next pass closes the previous interval, so setup in
/// between belongs to the earlier pass. The first interval begins with the first pass.
#[derive(Default)]
struct RecordingTimes {
    last: Option<(&'static str, Instant)>,
    done: Vec<(&'static str, Duration)>,
}

impl RecordingTimes {
    fn mark(&mut self, label: Option<&'static str>) {
        let now = Instant::now();
        if let Some((name, start)) = self.last.take() {
            self.done.push((name, now - start));
        }
        self.last = label.map(|name| (name, now));
    }
}

#[derive(Debug)]
pub struct Timings {
    pub passes: Vec<(&'static str, f64)>,
    /// Earliest to latest valid timestamp. Passes may overlap.
    pub span_ms: f64,
    /// The time of each pass after the end of all before it. Together they are not more than the span.
    pub own_ms: Vec<f64>,
    /// Begin and end of each pass on the clock of the card.
    ticks: Vec<[u64; 2]>,
    /// Milliseconds.
    period: f64,
}
impl Timings {
    fn new(labels: impl Iterator<Item = &'static str>, ticks: Vec<[u64; 2]>, period: f64) -> Self {
        let ms = |a: u64, b: u64| b.saturating_sub(a) as f64 * period;
        let valid = ticks.iter().flatten().copied().filter(|&v| v != 0 && v != u64::MAX);
        let span_ms = ms(valid.clone().min().unwrap_or(0), valid.max().unwrap_or(0));
        let passes = labels.zip(&ticks).map(|(label, pair)| (label, ms(pair[0], pair[1]))).collect();
        let own_ms = own(&ticks).into_iter().map(|t| ms(0, t)).collect();
        Self { passes, span_ms, own_ms, ticks, period }
    }
    /// The same with work that was submitted after this, as if it were one. A card begins with the next before it has
    /// ended the last, so their spans together are longer than what it needs.
    pub fn and(self, next: &Self) -> Self {
        let labels = self.passes.iter().chain(&next.passes).map(|(label, _)| *label);
        Self::new(labels, [&self.ticks[..], &next.ticks].concat(), self.period)
    }
}
impl Graph {
    pub fn new(gpu: &Gpu, max_passes: u32) -> Result<Self> {
        gpu.poll()?;
        if max_passes > QUERY_SET_MAX_QUERIES / 2 {
            return Err(Fault::new("Too many timestamp queries"));
        }

        let device = &gpu.device;
        let timer = (max_passes > 0 && gpu.features.contains(Features::TIMESTAMP_QUERY)).then(|| {
            let mut timer = Timer { max_passes, slots: Vec::new(), active: None, missed: false, labels: Vec::new() };
            timer.take_slot(device);
            timer
        });
        let graph = Self {
            recording: Arc::new(()),
            submission: None,
            encoder: device.create_command_encoder(&Default::default()),
            finished: Vec::new(),
            timer,
            pool: Vec::new(),
            used: 0,
            recording_times: None,
        };
        gpu.check()?;
        Ok(graph)
    }

    /// Start a frame. Discard an abandoned command stream and make its
    /// transients available again after an early return.
    pub fn begin(&mut self, gpu: &Gpu) {
        drop(self.replace_encoder(gpu));
        self.finished.clear();
        if let Some(t) = &mut self.timer {
            t.labels.clear();
            t.missed = false;
        }
        self.recycle();
    }
    fn replace_encoder(&mut self, gpu: &Gpu) -> CommandEncoder {
        std::mem::replace(&mut self.encoder, gpu.device.create_command_encoder(&Default::default()))
    }
    /// Insert a command buffer after the commands so far and continue on a fresh encoder.
    /// All parts of the recording go to the queue together at [`Self::submit`].
    ///
    /// Use the same device for the graph and the buffer. For commands outside wgpu's
    /// tracking, keep shared resources alive until the GPU finishes and restore the
    /// states wgpu expects. Initialize even the outputs through wgpu before insertion
    /// so that a later first read does not clear them.
    pub fn insert(&mut self, gpu: &Gpu, buffer: CommandBuffer) {
        let encoder = self.replace_encoder(gpu);
        self.finished.push(encoder.finish());
        self.finished.push(buffer);
    }
    /// Measure processor time from the start of each pass to the next, or to submission.
    /// Includes the work in between. No processor clock is read outside a capture.
    pub fn start_recording_times(&mut self) {
        self.recording_times = Some(RecordingTimes::default());
    }
    /// End the capture, even when drawing failed.
    pub fn take_recording_times(&mut self) -> Vec<(&'static str, Duration)> {
        self.recording_times.take().map(|trace| trace.done).unwrap_or_default()
    }
    /// Remains live until the whole recording is submitted, abandoned or dropped.
    pub fn recording(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.recording)
    }
    /// Follow the current recording across insertions. A native pass that depends
    /// on its previous commands must drop that history if the recording ended
    /// without a successful submission. Requesting this allocates once per recording.
    pub fn submission(&mut self) -> Submission {
        self.submission.get_or_insert_with(|| Submission(Arc::new(AtomicBool::new(false)))).clone()
    }
    fn recycle(&mut self) {
        self.submission = None;
        self.recording = Arc::new(());
        for slot in &mut self.pool[..self.used] {
            slot.idle = false
        }
        self.pool.retain(|s| !s.idle);
        for slot in &mut self.pool[self.used..] {
            slot.idle = true
        }
        self.used = 0;
    }

    /// Match the description among unused textures, independent of pass order.
    pub fn transient(
        &mut self,
        gpu: &Gpu,
        size: Extent3d,
        format: TextureFormat,
        samples: u32,
        usage: TextureUsages,
    ) -> Result<TextureView> {
        gpu.check()?;
        let limits = gpu.device.limits();
        if size.width == 0
            || size.height == 0
            || size.depth_or_array_layers == 0
            || size.width.max(size.height) > limits.max_texture_dimension_2d
            || size.depth_or_array_layers > limits.max_texture_array_layers
            || !matches!(samples, 1 | 4)
            || usage.is_empty()
        {
            return Err(Fault::new("Invalid transient texture descriptor"));
        }
        let free = self.pool[self.used..].iter().position(|slot| {
            let t = &slot.texture;
            t.size() == size && t.format() == format && t.sample_count() == samples && t.usage() == usage
        });
        let index = if let Some(i) = free {
            self.used + i
        } else {
            let t = texture(&gpu.device, "transient", size, format, samples, usage);
            gpu.check()?;
            self.pool.push(Transient { texture: t, idle: false });
            self.pool.len() - 1
        };
        self.pool.swap(index, self.used);
        self.used += 1;
        let view = self.pool[self.used - 1].texture.create_view(&Default::default());
        gpu.check()?;
        Ok(view)
    }
    pub fn compute(&mut self, label: &'static str) -> ComputePass<'_> {
        if let Some(trace) = &mut self.recording_times {
            trace.mark(Some(label));
        }
        let timestamp_writes = self.timer.as_mut().and_then(|timer| {
            let (counters, i) = timer.start(label)?;
            Some(ComputePassTimestampWrites {
                query_set: &counters.queries,
                beginning_of_pass_write_index: Some(i),
                end_of_pass_write_index: Some(i + 1),
            })
        });
        self.encoder.begin_compute_pass(&ComputePassDescriptor { label: Some(label), timestamp_writes })
    }
    pub fn render(
        &mut self,
        label: &'static str,
        colors: &[Option<RenderPassColorAttachment<'_>>],
        depth: Option<RenderPassDepthStencilAttachment<'_>>,
    ) -> RenderPass<'_> {
        if let Some(trace) = &mut self.recording_times {
            trace.mark(Some(label));
        }
        let timestamp_writes = self.timer.as_mut().and_then(|timer| {
            let (counters, i) = timer.start(label)?;
            Some(RenderPassTimestampWrites {
                query_set: &counters.queries,
                beginning_of_pass_write_index: Some(i),
                end_of_pass_write_index: Some(i + 1),
            })
        });
        self.encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            color_attachments: colors,
            depth_stencil_attachment: depth,
            timestamp_writes,
            ..Default::default()
        })
    }
    pub fn submit(&mut self, gpu: &Gpu) -> Result<Frame> {
        if let Some(trace) = &mut self.recording_times {
            trace.mark(None);
        }
        let encoder = self.replace_encoder(gpu);
        let submitted = if self.finished.is_empty() {
            gpu.submit(encoder)
        } else {
            // Drain even if device loss prevents the closure from running.
            let earlier = self.finished.drain(..);
            gpu.submit_commands(|| earlier.chain([encoder.finish()]))
        };
        if let Some(submission) = &self.submission {
            submission.0.store(submitted.is_ok(), Ordering::Release);
        }
        self.recycle();
        let index = submitted.inspect_err(|_| {
            if let Some(timer) = &mut self.timer {
                timer.labels.clear();
            }
        })?;
        let timestamps = self.timer.as_mut().and_then(|timer| {
            let Some(active) = timer.active else {
                timer.take_slot(&gpu.device);
                return None;
            };
            if timer.labels.is_empty() {
                return None;
            }
            let counters = timer.slots[active].clone();
            let completed = Arc::new(AtomicBool::new(false));
            let signal = completed.clone();
            gpu.queue.on_submitted_work_done(move || signal.store(true, Ordering::Release));
            timer.take_slot(&gpu.device);
            Some(Pending { counters, labels: std::mem::take(&mut timer.labels), completed, mapping: None })
        });
        gpu.check()?;
        Ok(Frame { index, timestamps })
    }
}
impl Counters {
    /// Nothing when the program has too many already.
    fn new(device: &Device, max_passes: u32) -> Option<Self> {
        let more = |made: usize| (made < COUNTERS).then_some(made + 1);
        MADE.try_update(Ordering::Relaxed, Ordering::Relaxed, more).ok()?;
        let buffer = |usage| {
            device.create_buffer(&BufferDescriptor {
                label: Some("timestamps"),
                size: u64::from(max_passes) * 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Counters {
            queries: device.create_query_set(&QuerySetDescriptor {
                label: Some("pass times"),
                ty: QueryType::Timestamp,
                count: max_passes * 2,
            }),
            resolve: buffer(BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC),
            read: buffer(BufferUsages::COPY_DST | BufferUsages::MAP_READ),
        })
    }
}
impl Drop for Counters {
    fn drop(&mut self) {
        MADE.fetch_sub(1, Ordering::Relaxed);
    }
}
impl Timer {
    fn free(&self) -> Option<usize> {
        self.slots.iter().position(|slot| Arc::strong_count(slot) == 1)
    }
    /// Counters that no frame waits for, or new ones.
    fn take_slot(&mut self, device: &Device) {
        self.missed = false;
        self.active = self.free().or_else(|| {
            self.slots.push(Arc::new(Counters::new(device, self.max_passes)?));
            Some(self.slots.len() - 1)
        });
    }
    fn start(&mut self, label: &'static str) -> Option<(&Counters, u32)> {
        // At the counter limit, submit could not get a second slot while the previous
        // frame still had the first. A caller timing consecutive frames waits for that
        // frame between submit and this pass, so the first slot may now be free.
        if self.active.is_none() && !self.missed {
            self.active = self.free();
            self.missed = self.active.is_none();
        }
        let i = self.labels.len() as u32 * 2;
        let counters = &self.slots[self.active?];
        if i >= counters.queries.count() {
            return None;
        }
        self.labels.push(label);
        Some((counters, i))
    }
}
struct Pending {
    labels: Vec<&'static str>,
    counters: Arc<Counters>,
    completed: Arc<AtomicBool>,
    mapping: Option<(SubmissionIndex, mpsc::Receiver<Result<(), BufferAsyncError>>)>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        if self.mapping.is_some() {
            self.counters.read.unmap();
        }
    }
}
pub struct Frame {
    pub index: SubmissionIndex,
    timestamps: Option<Pending>,
}
impl Frame {
    /// Whether its times can still be had. Without a free counter a frame never has any.
    pub fn is_timed(&self) -> bool {
        self.timestamps.is_some()
    }
    pub fn wait(mut self, gpu: &Gpu) -> Result<Option<Timings>> {
        gpu.wait(self.index.clone())?;
        self.timings(gpu, true)
    }
    /// Poll later from the frame loop. The first completed poll queues a
    /// resolve, subsequent polls return the timings once mapped, exactly once.
    pub fn try_timings(&mut self, gpu: &Gpu) -> Result<Option<Timings>> {
        gpu.poll()?;
        self.timings(gpu, false)
    }
    fn timings(&mut self, gpu: &Gpu, block: bool) -> Result<Option<Timings>> {
        let Some(p) = &mut self.timestamps else { return Ok(None) };
        if !block && !p.completed.load(Ordering::Acquire) {
            return Ok(None);
        }
        let c = &p.counters;
        if p.mapping.is_none() {
            // Metal can return the previous end-of-fragment sample if counters
            // are resolved in the same submission as the measured passes.
            let count = p.labels.len() as u32 * 2;
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            encoder.resolve_query_set(&c.queries, 0..count, &c.resolve, 0);
            encoder.copy_buffer_to_buffer(&c.resolve, 0, &c.read, 0, u64::from(count) * 8);
            let (tx, rx) = mpsc::channel();
            encoder.map_buffer_on_submit(&c.read, MapMode::Read, .., move |r| {
                let _ = tx.send(r);
            });
            p.mapping = Some((gpu.submit(encoder)?, rx));
        }
        let (index, rx) = p.mapping.as_ref().expect("mapping requested");
        if block {
            gpu.wait(index.clone())?;
            crate::delivered(rx)?.map_err(fault)?;
        } else {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return Ok(None),
                Err(e) => return Err(fault(e)),
                Ok(r) => r.map_err(fault)?,
            }
        }
        let data = c.read.get_mapped_range(..).map_err(|e| gpu.failure(fault(e)))?;
        let ticks: &[u64] = bytemuck::cast_slice(&data);
        let period = f64::from(gpu.queue.get_timestamp_period()) / 1e6;
        let ticks = ticks.as_chunks::<2>().0[..p.labels.len()].to_vec();
        let timings = Timings::new(p.labels.iter().copied(), ticks, period);
        drop(data);
        self.timestamps = None;
        Ok(Some(timings))
    }
}

/// How much of each pass comes after the end of those before it. Some cards begin with the vertices of a later pass
/// while the pixels of an earlier one are drawn, so its whole time says little about what it costs.
fn own(passes: &[[u64; 2]]) -> Vec<u64> {
    let mut done = 0;
    let mut share = |&[begin, end]: &[u64; 2]| {
        let own = end.saturating_sub(begin.max(done));
        done = done.max(end);
        own
    };
    passes.iter().map(&mut share).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pass_does_not_count_the_wait_for_the_one_before() {
        assert_eq!(own(&[[10, 20], [12, 50], [15, 55], [60, 70], [61, 65]]), [10, 30, 5, 10, 0]);
    }
    #[test]
    fn work_in_two_submissions_counts_what_overlaps_once() {
        let of = |label, ticks: &[[u64; 2]]| Timings::new(ticks.iter().map(|_| label), ticks.to_vec(), 1.);
        let both = of("one", &[[10, 20], [20, 50]]).and(&of("two", &[[30, 60]]));
        assert_eq!((both.span_ms, &both.own_ms[..]), (50., &[10., 30., 10.][..]));
        assert_eq!(both.passes[2], ("two", 30.));
    }
    #[test]
    fn processor_capture_ends_at_submission_without_card_timestamps() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        drop(graph.compute("before"));
        graph.start_recording_times();
        drop(graph.compute("one"));
        drop(graph.compute("two"));
        graph.submit(&gpu)?.wait(&gpu)?;
        let names: Vec<_> = graph.take_recording_times().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["one", "two"]);
        drop(graph.compute("after"));
        graph.submit(&gpu)?.wait(&gpu)?;
        assert!(graph.take_recording_times().is_empty());
        Ok(())
    }
    #[test]
    fn inserted_copies_see_each_pass_in_one_submission() -> Result<()> {
        let _counters = ONE_AT_A_TIME.lock();
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 3)?;
        let recording = graph.recording();
        let first = graph.submission();
        let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        let pixel = |g: &mut Graph| g.transient(&gpu, Extent3d::default(), TextureFormat::Rgba8Unorm, 1, usage);
        let view = pixel(&mut graph)?;
        let clear = |g: &mut Graph, name, color| {
            let attachment = RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Clear(color), store: StoreOp::Store },
            };
            drop(g.render(name, &[Some(attachment)], None));
        };
        let read = initialized(&gpu, "pixels", &[0; 12], BufferUsages::COPY_DST | BufferUsages::MAP_READ)?;
        let copy = |encoder: &mut CommandEncoder, offset| {
            let layout = TexelCopyBufferLayout { offset, ..Default::default() };
            let to = TexelCopyBufferInfo { buffer: &read, layout };
            encoder.copy_texture_to_buffer(view.texture().as_image_copy(), to, Extent3d::default());
        };
        // Mapping on the first encoder must wait even for the copy on the last.
        let (tx, rx) = mpsc::channel();
        graph.encoder.map_buffer_on_submit(&read, MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        graph.start_recording_times();
        for (offset, name, color) in [(0, "before", Color::RED), (4, "between", Color::GREEN)] {
            clear(&mut graph, name, color);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            copy(&mut encoder, offset);
            graph.insert(&gpu, encoder.finish());
            assert!(recording.ptr_eq(&graph.recording()));
        }
        assert_ne!(view.texture(), pixel(&mut graph)?.texture());
        clear(&mut graph, "after", Color::BLUE);
        copy(&mut graph.encoder, 8);
        let last = graph.submission();
        assert!(!first.submitted() && !last.submitted());
        let frame = graph.submit(&gpu)?;
        assert!(first.submitted() && last.submitted());
        assert!(recording.upgrade().is_none());
        let times = frame.wait(&gpu)?;
        let names = ["before", "between", "after"];
        if gpu.features.contains(Features::TIMESTAMP_QUERY) {
            assert_eq!(times.unwrap().passes.iter().map(|p| p.0).collect::<Vec<_>>(), names);
        }
        assert_eq!(graph.take_recording_times().iter().map(|p| p.0).collect::<Vec<_>>(), names);
        delivered(&rx)?.map_err(fault)?;
        let pixels = read.get_mapped_range(..).map_err(fault)?;
        assert_eq!(&*pixels, &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]);
        Ok(())
    }
    #[test]
    fn abandonment_and_submission_errors_leave_no_pending_buffers() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let read = initialized(&gpu, "values", &[1; 16], BufferUsages::COPY_DST | BufferUsages::MAP_READ)?;
        let record = |g: &mut Graph| {
            let recording = g.recording();
            g.encoder.clear_buffer(&read, 0, Some(4));
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            encoder.clear_buffer(&read, 4, Some(4));
            g.insert(&gpu, encoder.finish());
            g.encoder.clear_buffer(&read, 8, Some(4));
            recording
        };
        let check = |g: &mut Graph, value| -> Result<()> {
            let bytes = gpu.map_read(&read, g.submit(&gpu)?.index)?;
            assert_eq!(&bytes[..12], &[value; 12]);
            assert_eq!(&bytes[12..], &[0; 4]);
            drop(bytes);
            read.unmap();
            Ok(())
        };
        let abandoned = record(&mut graph);
        let cancelled = graph.submission();
        graph.begin(&gpu);
        assert!(abandoned.upgrade().is_none());
        graph.encoder.clear_buffer(&read, 12, Some(4));
        let ordinary = graph.submission();
        check(&mut graph, 1)?;
        assert!(ordinary.submitted() && !cancelled.submitted());

        // An earlier error is reported, but the copies still go to the queue.
        let submitted = record(&mut graph);
        let uncertain = graph.submission();
        gpu.errors.lock().unwrap().first = Some(Fault::new("earlier"));
        assert_eq!(graph.submit(&gpu).err().unwrap().cause, "earlier");
        assert!(submitted.upgrade().is_none());
        assert!(!uncertain.submitted());
        assert!(graph.finished.is_empty());
        check(&mut graph, 0)?;

        let failed = record(&mut graph);
        let lost = graph.submission();
        gpu.errors.lock().unwrap().lost = Some(crate::DEVICE_LOST);
        assert_eq!(graph.submit(&gpu).err().unwrap().cause, DEVICE_LOST);
        assert!(failed.upgrade().is_none());
        assert!(!lost.submitted());
        assert!(graph.finished.is_empty());
        let pending = graph.submission();
        drop(graph);
        assert!(!pending.submitted() && ordinary.submitted());
        Ok(())
    }
    #[test]
    fn one_slot_times_consecutive_frames_but_never_half_a_frame() -> Result<()> {
        let _counters = ONE_AT_A_TIME.lock();
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 2)?;
        if graph.timer.is_none() {
            return Ok(());
        }
        let _others = (1..COUNTERS).map(|_| Graph::new(&gpu, 2)).collect::<Result<Vec<_>>>()?;
        drop(graph.compute("first"));
        let first = graph.submit(&gpu)?.wait(&gpu)?;
        assert_eq!(first.unwrap().passes[0].0, "first");
        drop(graph.compute("second"));
        let second = graph.submit(&gpu)?;
        drop(graph.compute("third"));
        assert_eq!(second.wait(&gpu)?.unwrap().passes[0].0, "second");
        drop(graph.compute("third again"));
        assert!(graph.submit(&gpu)?.wait(&gpu)?.is_none());
        drop(graph.compute("fourth"));
        assert_eq!(graph.submit(&gpu)?.wait(&gpu)?.unwrap().passes[0].0, "fourth");
        Ok(())
    }
    #[test]
    fn many_graphs_go_without_times_and_lose_no_device() -> Result<()> {
        let _counters = ONE_AT_A_TIME.lock();
        let gpu = Gpu::headless()?;
        let mut graphs = (0..40).map(|_| Graph::new(&gpu, 2)).collect::<Result<Vec<_>>>()?;
        for graph in &mut graphs {
            drop(graph.compute("nothing"));
            graph.submit(&gpu)?.wait(&gpu)?;
        }
        gpu.check()
    }
    #[test]
    fn abandoned_frames_recycle_their_targets() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        for _ in 0..200 {
            graph.begin(&gpu);
            graph.transient(
                &gpu,
                Extent3d { width: 20, height: 30, depth_or_array_layers: 1 },
                HDR,
                1,
                TextureUsages::RENDER_ATTACHMENT,
            )?;
            assert_eq!(graph.pool.len(), 1);
        }
        Ok(())
    }
}
