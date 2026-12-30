//! Meshes belong to the device. The instance list, material rows and cutouts
//! belong to the view, just like the rest of a picture waiting for submission.
mod mesh;
pub(super) mod mirrors;
mod paint;
pub(super) mod probes;
mod scene;
mod select;
mod show;

use super::{Batch, Gpu, Graph, Materials, Renderer, ScenePass, View};
use agentengine_core::{Fault, Result};
use agentengine_gpu::wgpu::*;
use mesh::{Geometry, Shape};
use paint::{Palette, Row};
use show::{Overlay, Tools};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// The last picture's ray scene. A fault leaves the ordinary picture intact.
/// No report is made for a view that did not request rays, or that wants them for mirrors and shows none.
#[derive(Clone, Default, Debug)]
pub struct RayReport {
    /// Changes when the selected geometry, transforms or materials change.
    pub revision: u64,
    pub instances: usize,
    pub meshes: usize,
    /// Triangles in the distinct meshes, before instancing.
    pub triangles: usize,
    /// New mesh builds in this recording.
    pub built: usize,
    /// Meshes already using their compact storage.
    pub compacted: usize,
    /// Instances beyond the nearest set, and bent figures left out of it.
    pub omitted: usize,
    pub figures: usize,
    /// Cutout images represented by their mean alpha.
    pub reduced: usize,
    /// GPU bytes for triangle attributes, material rows and cutout masks.
    /// The driver manages the acceleration structures separately.
    pub bytes: u64,
    /// Primary rays in the inspection picture.
    pub queries: u64,
    pub fault: Option<Fault>,
}

#[derive(Default)]
pub(super) struct Cache {
    tools: Option<Result<Arc<Tools>>>,
    meshes: HashMap<usize, Geometry>,
    revision: u64,
    pub show: bool,
    pub mirrors: Option<Result<Arc<mirrors::Tools>>>,
}

/// Instance and material indices always come from one batch. A probe bake
/// supplies its own layer selection and never borrows the player's TLAS.
pub(super) struct Source<'a> {
    pub batch: &'a Batch,
    pub materials: &'a Materials,
    /// Distance selection in scene axes relative to batch.origin.
    pub eye: [f64; 3],
    /// Match the material transfer of the drawn probe baker.
    pub probes: bool,
    pub overlay: Option<(&'a View, [u32; 2])>,
}

impl Cache {
    pub fn prepare(&mut self, gpu: &Gpu, shaders: &Path, sealed: bool) {
        if !sealed && self.tools.is_none() {
            self.tools = Some(Tools::new(gpu, shaders).map(Arc::new));
        }
    }

    pub fn layout(&self) -> Option<&BindGroupLayout> {
        Some(&self.tools.as_ref()?.as_ref().ok()?.layout)
    }

    /// Build in the caller's graph. Use the returned group in the same
    /// recording. Keep separate history for each view or probe batch.
    pub fn trace(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        source: Source<'_>,
        previous: Option<Traced>,
        report: &mut RayReport,
    ) -> Result<Traced> {
        // Never rewrite the inputs of an earlier query in the recording.
        let old = previous.filter(|t| t.recording.strong_count() == 0);
        *report = RayReport::default();
        let copied = Arc::new(AtomicBool::new(false));
        let result = self.build(gpu, graph, source, old, report, &copied);
        // One callback for all the meshes whose compact copy began here.
        if Arc::strong_count(&copied) > 1 {
            gpu.queue.on_submitted_work_done(move || copied.store(true, Ordering::Release));
        }
        // An aborted build has not entered the graph. Drop its new meshes
        // before another batch in this recording can find them.
        self.collect();
        result
    }

    #[cfg(test)]
    pub fn meshes(&self) -> usize {
        self.meshes.len()
    }

    pub fn collect(&mut self) {
        self.meshes.retain(|_, geometry| Arc::strong_count(&geometry.shape) > 1);
    }
}

/// The most copies that one ray scene holds on this device.
pub(super) fn most_copies(gpu: &Gpu) -> usize {
    select::MAX.min(gpu.device.limits().max_tlas_instance_count as usize)
}

#[derive(PartialEq)]
struct Placement {
    mesh: usize,
    // Its first material row.
    row: u32,
    transform: [f32; 12],
    mask: u8,
    // Rays need no look at its cutouts.
    solid: bool,
}

pub(super) struct Traced {
    pub group: BindGroup,
    pub revision: u64,
    recording: std::sync::Weak<()>,
    /// Whether the card got the build of `tlas`, and which of its meshes were compact then.
    built: (agentengine_gpu::Submission, Vec<bool>),
    tools: Arc<Tools>,
    overlay: Option<Overlay>,
    tlas: Tlas,
    shapes: Vec<Arc<Shape>>,
    faces: Buffer,
    palette: Arc<Palette>,
    table: Buffer,
    rows: Vec<Row>,
    origin: [f64; 3],
    placements: Vec<Placement>,
}

pub(super) struct State {
    report: RayReport,
    traced: Option<Traced>,
    /// Kept for a later picture. This one shows nothing polished and has built nothing.
    idle: bool,
}

impl Renderer {
    /// Counts, work and any fallback reason for the last recorded view.
    pub fn ray_report(&self) -> Option<&RayReport> {
        self.last().ok()?.ray.as_ref().filter(|state| !state.idle).map(|state| &state.report)
    }

    /// Group zero for a compute shader including `include/trace_scene.wgsl`.
    /// Use it after recording the view, in that same graph. A missing group
    /// means the caller should use its ordinary path. While a cell uploads,
    /// rays see the same complete assembly as the raster passes.
    pub fn ray_group(&self) -> Option<&BindGroup> {
        Some(&self.last().ok()?.rays()?.group)
    }
}

/// Only polished surfaces need the scene, so wait until the picture is known to have one.
fn waits_for_mirrors(cache: &Cache, env: &crate::Environment) -> bool {
    mirrors::wanted(env) && !cache.show
}

impl ScenePass {
    pub(super) fn rays(&self) -> Option<&Traced> {
        self.ray.as_ref().filter(|state| !state.idle)?.traced.as_ref()
    }

    pub(super) fn load_rays(&mut self, gpu: &Gpu, cache: &mut Cache, view: &crate::View) -> Result<()> {
        if cache.layout().is_none() || view.environment.mirror.is_some() {
            return Ok(());
        }
        let mut graph = Graph::new(gpu, 0)?;
        if waits_for_mirrors(cache, &view.environment) {
            // Also when the camera does not look at one yet, so that turning around costs no wait.
            if super::polish::marked(&self.batch, view.layers).next().is_some() {
                self.build_rays(gpu, &mut graph, cache, &self.ray_eye(view), true)?;
            }
        } else {
            self.step_rays(gpu, &mut graph, cache, view, None)?;
        }
        if self.rays().is_some() {
            graph.submit(gpu)?;
        }
        Ok(())
    }

    pub(super) fn step_rays(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        cache: &mut Cache,
        view: &crate::View,
        skip: Option<&str>,
    ) -> Result<()> {
        if (view.environment.rays.is_none() && !cache.show)
            || view.environment.mirror.is_some()
            || matches!(skip, Some("rays" | "all"))
        {
            if self.ray.take().is_some() {
                cache.collect();
            }
            return Ok(());
        }
        if waits_for_mirrors(cache, &view.environment) {
            // A view that has lost its last polished surface gives the meshes back.
            if super::polish::marked(&self.batch, view.layers).next().is_none() {
                self.ray = None;
                cache.collect();
            } else if let Some(state) = &mut self.ray {
                state.idle = true;
            }
            return Ok(());
        }
        self.build_rays(gpu, graph, cache, &self.ray_eye(view), view.environment.rays.is_some())
    }

    fn ray_eye(&self, view: &crate::View) -> View {
        let mut camera = View::new(view, [self.width, self.height]);
        camera.pose = camera.pose.relative(self.batch.origin);
        camera
    }

    /// The ray scene of a picture that shows a polished surface, once its draws are chosen.
    pub(super) fn step_mirror_rays(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        cache: &mut Cache,
        camera: &crate::View,
    ) -> Result<()> {
        let asks = waits_for_mirrors(cache, &camera.environment) && self.polished().is_some();
        if !asks || self.skips("rays") || self.skips("ray mirror") {
            return Ok(());
        }
        self.build_rays(gpu, graph, cache, &View::new(camera, [self.width, self.height]), true)
    }

    /// `camera` is relative to the origin of the batch. Without `wanted` there is only the overlay that asks.
    fn build_rays(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        cache: &mut Cache,
        camera: &View,
        wanted: bool,
    ) -> Result<()> {
        // Never turn a pre-existing device error into a ray fallback.
        gpu.check()?;
        let mut report = RayReport::default();
        let previous = self.ray.take().and_then(|state| state.traced);
        let result = if wanted {
            let source = Source {
                batch: &self.batch,
                materials: &self.materials,
                eye: camera.pose.origin,
                probes: false,
                overlay: cache.show.then_some((camera, [self.width, self.height])),
            };
            cache.trace(gpu, graph, source, previous, &mut report)
        } else {
            drop(previous);
            cache.collect();
            Err(Fault::new("The rays overlay needs a ray scene")
                .fix("Set rays = {} on the sky before opening the game"))
        };
        let traced = match result {
            Ok(scene) => Some(scene),
            Err(error) => {
                let mut reason = gpu.check().err().unwrap_or(error);
                if reason.fix.is_empty() {
                    reason = reason.fix("Reduce the nearby scene or leave out rays on the sky");
                }
                report = RayReport { fault: Some(reason), ..Default::default() };
                None
            }
        };
        self.ray = Some(Box::new(State { report, traced, idle: false }));
        Ok(())
    }
}
