//! Per-view, unjittered motion in fractions of the picture, positive right and down.
//! Only a presented picture can supply the earlier camera, rows, time and depth.
mod history;
mod read;
pub(super) mod repeat;
pub(super) mod shader;
mod tools;
pub use read::{MotionPixel, MotionReport};
pub(super) use tools::Tools;

use super::{
    Call, Frame, Gpu, Graph, Plan, Renderer, Result, Rows, ScenePass, View, at, depth, guest::Visit, halves::Step,
    materials, target,
};
use crate::{MotionVectors, pose::*};
use agentengine_core::Fault;
use agentengine_gpu::{Submission, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::{
    cell::Cell,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

/// A receipt for this particular recording, independent of subsequent views.
/// Call [`Self::presented`] only after successful submission and presentation.
/// Dropping it skips promotion, including on failed frames and warmups.
pub struct MotionFrame {
    shown: Arc<AtomicBool>,
    recording: Weak<()>,
    submission: Submission,
}

impl MotionFrame {
    pub fn presented(self) {
        if self.recording.strong_count() == 0 && self.submission.submitted() {
            self.shown.store(true, Ordering::Release);
        }
    }
}

impl Renderer {
    /// Save this before recording another view or taking an independent photograph.
    pub fn recorded_motion(&self) -> Option<MotionFrame> {
        let motion = self.last().ok()?.motion.as_ref()?;
        let frame = motion.before.as_ref()?;
        if frame.shot {
            return None;
        }
        Some(MotionFrame {
            shown: frame.shown.clone(),
            recording: frame.recording.clone(),
            submission: frame.submission.clone(),
        })
    }
}

/// Whole, one-layer, one-level, single-sample inputs at the render size.
pub(super) struct Inputs {
    pub color: TextureView,
    pub depth: TextureView,
    pub vectors: TextureView,
    /// How little of the earlier picture is worth here. One where it shows something else.
    pub reactive: TextureView,
    /// Only what blended in over the surface that gave depth and motion.
    pub blend: TextureView,
    pub jitter: [f32; 2],
    pub exposure: f32,
    pub reset: bool,
    pub index: u32,
}

struct Before {
    frame: Frame,
    camera: Pose,
    origin: V3,
    ids: (u64, Option<u64>),
    shown: Arc<AtomicBool>,
    recording: Weak<()>,
    submission: Submission,
    vectors: Option<Arc<MotionVectors>>,
    shot: bool,
}

fn jump(a: Pose, b: Pose) -> bool {
    let delta = sub(a.origin, b.origin);
    dot(delta, delta) > 16. || a.axes.into_iter().zip(b.axes).any(|(x, y)| dot(normalize(x), normalize(y)) < 0.9)
}

/// Displace geometry by a fraction of a pixel without moving the eye or
/// changing culling, shadow maps or the two projections used for velocity.
fn jitter(frame: &mut Frame, [x, y]: [f32; 2]) {
    let [dx, dy] = [2. * x * frame.pixel[0], 2. * y * frame.pixel[1]];
    for (clip, p) in frame.clip.iter_mut().zip(&mut frame.projection) {
        clip[0] += dx * clip[3];
        clip[1] -= dy * clip[3];
        p[0] += dx * p[3];
        p[1] += dy * p[3];
    }
    let inv = &mut frame.inv_projection;
    for i in 0..4 {
        inv[3][i] -= dx * inv[0][i] + dy * inv[1][i];
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Camera {
    pixel: [f32; 2],
    jitter: [f32; 2],
    clip: [[f32; 4]; 4],
    before: [[f32; 4]; 4],
    last_jitter: [f32; 2],
    reset: u32,
    compare: u32,
    light: u32,
    parallel: u32,
    veils: u32,
    pad: u32,
}

fn buffer(gpu: &Gpu, label: &str, size: u64, usage: BufferUsages) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
fn binding(binding: u32, buffer: &Buffer) -> BindGroupEntry<'_> {
    BindGroupEntry { binding, resource: buffer.as_entire_binding() }
}

/// All allocations are private to one scene pass. While it is busy the renderer
/// gives another recording its own pass, so neither can overwrite the other.
pub(super) struct Motion {
    inputs: Inputs,
    before: Option<Before>,
    earlier_depth: TextureView,
    earlier_blend: TextureView,
    surfaces: TextureView,
    rows: history::History,
    frame: Buffer,
    camera: Buffer,
    draws: Cell<usize>,
}

impl Motion {
    fn new(gpu: &Gpu, pass: &ScenePass) -> Self {
        let [width, height] = pass.quality.size;
        let size = Extent3d { width, height, depth_or_array_layers: 1 };
        let view = |format, samples, usage| {
            let usage = TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT | usage;
            agentengine_gpu::texture(&gpu.device, "motion", size, format, samples, usage)
                .create_view(&Default::default())
        };
        let input = |format| view(format, 1, TextureUsages::COPY_SRC);
        let [color, depth, vectors, reactive, blend] = tools::FORMATS.map(input);
        Self {
            inputs: Inputs {
                color,
                depth,
                vectors,
                reactive,
                blend,
                jitter: [0.; 2],
                exposure: 1.,
                reset: true,
                index: 0,
            },
            before: None,
            earlier_depth: input(TextureFormat::R32Float),
            earlier_blend: input(TextureFormat::R8Unorm),
            surfaces: view(materials::HALF, pass.quality.samples, TextureUsages::empty()),
            rows: history::History::new(gpu, &pass.world, &pass.batch),
            frame: buffer(gpu, "previous camera", size_of::<Frame>() as u64, BufferUsages::UNIFORM),
            camera: buffer(gpu, "motion camera", size_of::<Camera>() as u64, BufferUsages::UNIFORM),
            draws: Cell::new(0),
        }
    }

    fn surfaces(&self, pass: &ScenePass, tools: &Tools, behind: bool) -> BindGroup {
        let mut entries = vec![
            binding(3, &self.frame),
            binding(4, &self.rows.earlier),
            binding(5, &self.camera),
            binding(6, &self.rows.earlier),
        ];
        if behind {
            entries.extend([at(0, &pass.behind), at(1, &pass.behind_depth)]);
        }
        pass.device.create_bind_group(&BindGroupDescriptor {
            label: Some("previous surface"),
            layout: &tools.surface[usize::from(behind)],
            entries: &entries,
        })
    }
}

impl ScenePass {
    pub(super) fn motion_inputs(&self) -> Option<&Inputs> {
        Some(&self.motion.as_ref()?.inputs)
    }

    pub(super) fn motion_active(&self) -> bool {
        self.motion.is_some()
    }

    pub(super) fn prepare_motion(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        view: &View,
        frame: &mut Frame,
    ) -> Result<()> {
        let env = &self.batch.environment;
        if self.materials.motion_tools.is_none() || env.mirror.is_some() || self.skips("motion") {
            self.motion = None;
            return Ok(());
        }
        let default = MotionVectors::default();
        let vectors = env.vectors.as_deref().unwrap_or(&default);
        let ids = (vectors.camera, vectors.subject);
        let origin = self.batch.origin;
        let camera = Pose { origin: add(view.pose.origin, origin), ..view.pose };
        let mut motion = self.motion.take().unwrap_or_else(|| Box::new(Motion::new(gpu, self)));
        let sample = vectors.previous.as_ref();
        let finite = |pose: &Pose| pose.origin.iter().chain(pose.axes.iter().flatten()).all(|v| v.is_finite());
        if !vectors.jitter.into_iter().all(f32::is_finite)
            || !frame.time.is_finite()
            || !finite(&camera)
            || sample.is_some_and(|s| {
                !s.time.is_finite() || !finite(&s.camera) || s.instances.iter().any(|(_, _, pose)| !finite(pose))
            })
        {
            return Err(Fault::new("Non-finite motion sample")
                .fix("Use finite times, camera and object poses and projection offsets in render pixels"));
        }
        let cut = vectors.cut || env.temporal.is_some_and(|t| t.cut);
        let last = motion.before.as_ref().filter(|b| {
            !cut && !b.shot
                && b.shown.load(Ordering::Acquire)
                && b.ids == ids
                && b.frame.time <= frame.time
                && !jump(b.camera, camera)
        });
        let inputs = &mut motion.inputs;
        let last_jitter = inputs.jitter;
        frame.now_clip = frame.clip;
        let prior = if let Some(sample) = sample {
            (!cut && !jump(sample.camera, camera) && sample.time <= frame.time).then(|| {
                let pose = sample.camera.relative(origin);
                let old = Frame {
                    view: to_f32(&pose.inverse().matrix()),
                    inv_view: to_f32(&pose.matrix()),
                    camera: pose.origin.map(|v| v as f32),
                    time: sample.time,
                    ..*frame
                };
                (old, sample.camera, origin)
            })
        } else {
            last.map(|b| (b.frame, b.camera, b.origin))
        };
        inputs.reset = prior.is_none();
        inputs.index = if inputs.reset || sample.is_some() { 0 } else { inputs.index.wrapping_add(1) };
        inputs.jitter = env.temporal.map_or(vectors.jitter, |t| self.shift(t.output, inputs.index));
        let light = matches!(env.range, crate::Range::Scene { .. });
        inputs.exposure = if light { frame.exposure } else { 1. };
        let (old, previous, prior_origin) = prior.unwrap_or((*frame, camera, origin));
        // Subtract floating origins in f64 before building any GPU transform.
        let change = previous.relative(camera.origin).inverse().mul(&camera.relative(camera.origin));
        frame.before_clip = to_f32(&mul(&old.clip.map(|c| c.map(f64::from)), &change.matrix()));
        frame.time_before = old.time;
        let params = Camera {
            pixel: frame.pixel,
            jitter: inputs.jitter,
            clip: frame.clip,
            before: frame.before_clip,
            last_jitter: if sample.is_some() { [0.; 2] } else { last_jitter },
            reset: u32::from(inputs.reset),
            compare: u32::from(sample.is_none() && !inputs.reset),
            light: u32::from(light),
            parallel: u32::from(view.parallel),
            // The first picture has no surfaces, so it does not know what blended in.
            veils: u32::from(inputs.index > 1),
            pad: 0,
        };
        gpu.queue.write_buffer(&motion.frame, 0, bytemuck::bytes_of(&old));
        gpu.queue.write_buffer(&motion.camera, 0, bytemuck::bytes_of(&params));
        let previous = last.and_then(|b| b.vectors.as_deref());
        motion.rows.prepare(gpu, graph, &self.world, &self.batch, vectors, previous, prior_origin, inputs.reset);
        motion.before = Some(Before {
            frame: *frame,
            camera,
            origin,
            ids,
            shown: Arc::default(),
            recording: graph.recording(),
            submission: graph.submission(),
            vectors: env.vectors.clone(),
            shot: sample.is_some(),
        });
        std::mem::swap(&mut inputs.depth, &mut motion.earlier_depth);
        std::mem::swap(&mut inputs.blend, &mut motion.earlier_blend);
        jitter(frame, inputs.jitter);
        motion.draws.set(0);
        self.motion = Some(motion);
        Ok(())
    }

    /// Repeat moved solids and everything that blends in exactly its order
    /// among the transparent offers of the guest. The depth is read-only.
    fn repeat_motion(&self, pass: &mut RenderPass, plan: &Plan, visit: &Visit, motion: &Motion, tools: &Tools) {
        let groups = [false, true].map(|behind| motion.surfaces(self, tools, behind));
        let calls = |pass: &mut RenderPass, list: &[Call], solid: bool| {
            for call in list {
                if solid && !motion.rows.moved(call) {
                    continue;
                }
                let Some(pipeline) = &self.materials.motion[call.kind] else { continue };
                let reads = self.materials.kinds[call.kind].state.reads_scene;
                pass.set_pipeline(pipeline);
                self.material(pass, call);
                pass.set_bind_group(3, &groups[usize::from(reads)], &[]);
                self.world.bind(pass, call.page);
                self.world.bind_earlier(pass, call.page);
                self.issue(pass, call);
                motion.draws.set(motion.draws.get() + 1);
            }
        };
        self.shared(pass);
        calls(pass, &plan.opaque, true);
        let offer = |pass: &mut RenderPass, which| {
            if let Some(guest) = visit.guest {
                pass.set_bind_group(3, &self.behind_group, &[]);
                guest.draw_motion(pass, which);
                self.shared(pass);
            }
        };
        if visit.solid_motion() {
            offer(pass, None);
        }
        if visit.steps.is_empty() {
            calls(pass, &plan.transparent, false);
        }
        for step in &visit.steps {
            match step {
                Step::Calls(range) => calls(pass, &plan.transparent[range.clone()], false),
                Step::Offer(i) => offer(pass, Some(*i)),
                Step::Layer { offers, .. } => {
                    for i in offers {
                        offer(pass, Some(*i));
                    }
                }
            }
        }
    }

    pub(super) fn step_motion(&self, graph: &mut Graph, plan: &Plan, visit: &Visit) {
        let (Some(motion), Some(tools)) = (&self.motion, &self.materials.motion_tools) else { return };
        let inputs = &motion.inputs;
        motion.rows.record(&self.device, graph, self.world.rows(), tools, inputs.reset);
        {
            let empty = Color { a: -1., ..Color::TRANSPARENT };
            let targets = [Some(target(&motion.surfaces, LoadOp::Clear(empty)))];
            let depth = depth(&self.depth, LoadOp::Load, StoreOp::Store);
            let mut pass = graph.render("motion surfaces", &targets, Some(depth));
            if !inputs.reset {
                self.repeat_motion(&mut pass, plan, visit, motion, tools);
            }
        }
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("motion inputs"),
            layout: &tools.resolve.get_bind_group_layout(0),
            entries: &[
                binding(0, &motion.camera),
                at(1, &self.screen[0]),
                at(2, &motion.earlier_depth),
                at(3, &self.depth),
                at(4, &motion.surfaces),
                at(5, &motion.earlier_blend),
            ],
        });
        let targets = [&inputs.color, &inputs.depth, &inputs.vectors, &inputs.reactive, &inputs.blend]
            .map(|view| Some(target(view, LoadOp::Clear(Color::TRANSPARENT))));
        let mut pass = graph.render("motion", &targets, None);
        pass.set_pipeline(&tools.resolve);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub(super) fn show_motion(&self, graph: &mut Graph, output: &TextureView) {
        if !self.batch.environment.vectors.as_ref().is_some_and(|v| v.overlay) {
            return;
        }
        let (Some(inputs), Some(tools)) = (self.motion_inputs(), &self.materials.motion_tools) else { return };
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("motion overlay"),
            layout: &tools.overlay.get_bind_group_layout(0),
            entries: &[at(0, &inputs.color), at(1, &inputs.vectors), at(2, &inputs.reactive)],
        });
        let mut pass = graph.render("motion overlay", &[Some(target(output, LoadOp::Clear(Color::BLACK)))], None);
        pass.set_pipeline(&tools.overlay);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
