//! Meshes belong to the device. The instance list, material rows and cutouts
//! belong to the view, just like the rest of a picture waiting for submission.
mod mesh;
mod paint;
mod scene;
mod select;
mod show;

use super::{Batch, Gpu, Graph, Materials, Renderer, ScenePass, View};
use agentengine_core::{Fault, Result};
use agentengine_gpu::wgpu::*;
use mesh::{Geometry, Shape};
use paint::{Palette, Row};
use show::{Overlay, Tools};
use std::{collections::HashMap, path::Path, sync::Arc};

/// The last picture's ray scene. A fault leaves the ordinary picture intact.
/// No report is made for a view that did not request rays.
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

    pub fn collect(&mut self) {
        self.meshes.retain(|_, geometry| Arc::strong_count(&geometry.shape) > 1);
    }
}

#[derive(PartialEq)]
struct Placement {
    mesh: usize,
    transform: [f32; 12],
    mask: u8,
}

pub(super) struct Traced {
    pub group: BindGroup,
    pub revision: u64,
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
}

impl Renderer {
    /// Counts, work and any fallback reason for the last recorded view.
    pub fn ray_report(&self) -> Option<&RayReport> {
        Some(&self.last().ok()?.ray.as_ref()?.report)
    }

    /// Group zero for a compute shader including `include/trace_scene.wgsl`.
    /// Use it after recording the view, in that same graph. A missing group
    /// means the caller should use its ordinary path.
    pub fn ray_group(&self) -> Option<&BindGroup> {
        Some(&self.last().ok()?.rays()?.group)
    }
}

impl ScenePass {
    pub(super) fn rays(&self) -> Option<&Traced> {
        self.ray.as_ref()?.traced.as_ref()
    }

    pub(super) fn load_rays(
        &mut self,
        gpu: &Gpu,
        cache: &mut Cache,
        scene: &crate::Scene,
        view: &crate::View,
    ) -> Result<()> {
        if cache.layout().is_none() || view.environment.mirror.is_some() {
            return Ok(());
        }
        let mut graph = Graph::new(gpu, 0)?;
        self.step_rays(gpu, &mut graph, cache, scene, view, None)?;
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
        scene: &crate::Scene,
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
        // Never turn a pre-existing device error into a ray fallback.
        gpu.check()?;
        let mut report = RayReport::default();
        let previous = self.ray.take().and_then(|state| state.traced);
        let build = || {
            if view.environment.rays.is_none() {
                return Err(Fault::new("The rays overlay needs a ray scene")
                    .fix("Set rays = {} on the sky before opening the game"));
            }
            gpu.can_trace()?;
            let tools = cache
                .tools
                .as_ref()
                .ok_or_else(|| {
                    Fault::new("Ray queries were not prepared before drawing")
                        .fix("Load a view with rays or call Renderer::prepare_rays before finish_loading")
                })?
                .clone()?;
            let mut camera = View::new(view, [self.width, self.height]);
            camera.pose = camera.pose.relative(self.batch.origin);
            let picture = scene::Picture { scene, pass: self, camera, tools };
            cache.build(gpu, graph, picture, previous, &mut report)
        };
        let traced = match build() {
            Ok(scene) => Some(scene),
            Err(error) => {
                // No failed build is inserted into the picture. In particular
                // its mesh builds must not be reused later in this recording.
                let mut reason = gpu.check().err().unwrap_or(error);
                if reason.fix.is_empty() {
                    reason = reason.fix("Reduce the nearby scene or leave out rays on the sky");
                }
                report = RayReport { fault: Some(reason), ..Default::default() };
                None
            }
        };
        self.ray = Some(Box::new(State { report, traced }));
        cache.collect();
        Ok(())
    }
}
