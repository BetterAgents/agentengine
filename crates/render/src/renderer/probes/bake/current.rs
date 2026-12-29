//! Keep today's surfaces and shadows apart from the bake that can be saved.
use super::super::{Baker, Name, Still, still};
use super::*;
use crate::renderer::{
    Quality, materials,
    rays::{
        self,
        probes::{Atlas, Programs},
    },
};
use agentengine_core::Fault;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::renderer::probes) struct Key {
    grid: Name,
    surfaces: Name,
}

pub(super) struct Capture<'a> {
    pub graph: &'a mut Graph,
    pub programs: &'a Programs,
    pub previous: Option<Atlas>,
    /// Trace only the rays that can meet a change.
    pub keep: bool,
    pub places: &'a [u32],
}

// Batch registered the meshes and materials of the moving copies before
// filtering. The ordinary bake must not load a live-only shader or image.
pub(super) fn keep_used(batch: &mut Batch) {
    fn keep<'a, T: Clone>(rows: &mut Vec<T>, used: impl Iterator<Item = &'a mut usize>) {
        let mut indices = vec![None; rows.len()];
        let mut kept = Vec::new();
        for index in used {
            let old = *index;
            *index = *indices[old].get_or_insert_with(|| {
                kept.push(rows[old].clone());
                kept.len() - 1
            });
        }
        *rows = kept;
    }
    keep(&mut batch.meshes, batch.instances.iter_mut().map(|one| &mut one.mesh));
    let used = batch.instances.iter_mut().flat_map(|one| one.materials.iter_mut().flatten());
    keep(&mut batch.materials, used.chain(&mut batch.sky).chain(&mut batch.post));
}

struct Current {
    key: Key,
    set: Set,
}

// A failed construction can be expensive. Retry after an edit or an
// abandoned recording, never for the next unchanged submitted picture.
// The shaders depend on the target, so a view with another one can succeed.
struct Failure {
    key: Key,
    target: materials::TargetKey,
    fault: Fault,
    written: std::sync::Weak<()>,
    receipt: agentengine_gpu::Submission,
}

#[derive(Default)]
pub(in crate::renderer::probes) struct Tracer {
    programs: Option<Result<Programs>>,
    current: Option<Box<Current>>,
    failed: Option<Box<Failure>>,
    pending: Vec<(std::sync::Weak<()>, agentengine_gpu::Submission)>,
    pub(in crate::renderer::probes) fault: Option<Fault>,
    pub(in crate::renderer::probes) queried: bool,
}

impl Tracer {
    // The caller can drop a graph or submit several views in reverse order.
    // Only successfully submitted light updates enter the lifetime counter.
    pub(super) fn pending(&mut self, graph: &mut Graph) {
        self.pending.push((graph.recording(), graph.submission()));
    }
    pub(in crate::renderer::probes) fn completed(&self) -> u64 {
        self.pending.iter().filter(|(_, receipt)| receipt.submitted()).count() as u64
    }
    fn collect(&mut self, updates: &mut u64) {
        self.pending.retain(|(graph, receipt)| {
            if receipt.submitted() {
                *updates += 1;
                return false;
            }
            graph.strong_count() != 0
        });
    }

    pub(in crate::renderer::probes) fn atlas(&self) -> Option<&Atlas> {
        self.current.as_ref()?.set.atlas.as_deref()
    }

    /// A picture that waits for its light must not depend on the ones before it.
    pub(super) fn matches(&self, key: Key, graph: &Graph, (inspect, waits): (bool, bool)) -> bool {
        self.current.as_ref().is_some_and(|state| state.key == key)
            && self.atlas().is_some_and(|a| {
                (a.whole || !waits) && if inspect { a.revision().is_some() } else { a.available(graph) }
            })
    }

    pub(super) fn set(&self) -> Option<&Set> {
        Some(&self.current.as_ref()?.set)
    }

    /// Start again at the original shifted homes. Keep no texture that an
    /// unsubmitted picture might still be writing, even at the same revision.
    pub(super) fn record(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        (key, bake, keep): (Key, &Bake, bool),
        (from, names): (&From, &Names),
        cache: &mut Resources,
    ) -> Result<()> {
        let programs = self
            .programs
            .as_ref()
            .ok_or_else(|| {
                Fault::new("The ray scene is missing probe lighting")
                    .fix("Load the view with probes and rays.probes before finish_loading")
            })?
            .as_ref()
            .map_err(Clone::clone)?;
        let previous = self.current.take().and_then(|mut old| old.set.atlas.take()).map(|a| *a);
        let capture = Capture { graph, programs, previous, keep, places: &bake.places };
        let mut plan = bake.plan.clone();
        plan.layers = from.wanted.layers;
        let set = Set::build(gpu, from, names, plan, cache, Some(capture))?;
        self.current = Some(Box::new(Current { key, set }));
        self.queried = true;
        Ok(())
    }
}

impl Baker {
    /// Load the pipelines and any material seen only on the probe layers.
    /// Missing ray support must leave the ordinary view usable.
    pub fn prepare_trace(
        &mut self,
        gpu: &Gpu,
        cache: &mut Resources,
        scene: &Scene,
        view: &crate::View,
        quality: Quality,
    ) {
        let Some(plan) = &view.environment.probes else { return };
        if !view.environment.rays.is_some_and(|r| r.probes) || cache.rays.layout().is_none() {
            return;
        }
        self.trace_programs(gpu, cache);
        let layers = plan.layers & !view.layers;
        if layers == 0 || cache.programs.sealed || !matches!(&self.tracer.programs, Some(Ok(_))) {
            return;
        }
        let mut warm = || -> Result<()> {
            let mut assemblies = Assemblies::default();
            assemblies.sync(gpu, scene, layers, &mut 0)?;
            let extra = crate::View { layers, ..view.clone() };
            let batch = Batch::new(scene, &extra, &Stream::default(), assemblies, None);
            Materials::new(
                gpu,
                &batch,
                &cache.shaders,
                &cache.layouts,
                &quality,
                &mut cache.programs,
                &mut cache.textures,
                None,
            )?;
            Ok(())
        };
        if let Err(error) = warm() {
            self.tracer.programs = Some(Err(gpu.check().err().unwrap_or(error)));
        }
    }

    pub fn trace_programs(&mut self, gpu: &Gpu, cache: &Resources) {
        if self.tracer.programs.is_some() {
            return;
        }
        let Some(layout) = cache.rays.layout() else { return };
        let programs = if cache.programs.sealed {
            Err(Fault::new("Ray lighting for the probes was not prepared")
                .fix("Load a view with probes and rays.probes before finish_loading"))
        } else {
            self.prepare_live(gpu, cache, true).and_then(|_| Programs::new(gpu, &cache.shaders, layout))
        };
        self.tracer.programs = Some(programs.map_err(|e| gpu.check().err().unwrap_or(e)));
    }

    pub fn trace_pipelines(&self) -> usize {
        2 * usize::from(matches!(&self.tracer.programs, Some(Ok(_))))
    }

    /// Whether there was light of rays. Then its meshes wait for `Cache::collect`.
    pub(in crate::renderer::probes) fn stop_trace(&mut self) -> bool {
        self.tracer.queried = false;
        let stops = self.tracer.current.take().is_some();
        if stops {
            self.live = None;
            self.colors.clear();
        }
        stops
    }

    pub(in crate::renderer::probes) fn trace(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        from: &From,
        cache: &mut Resources,
    ) -> Result<bool> {
        self.tracer.collect(&mut self.live_updates);
        self.tracer.fault = None;
        self.tracer.queried = false;
        if !from.env.rays.is_some_and(|r| r.probes) || from.pass.rays().is_none() {
            self.tracer.failed = None;
            return Ok(false);
        }
        gpu.check()?;
        if let Some(Err(fault)) = &self.tracer.programs {
            self.tracer.fault = Some(fault.clone());
            return Ok(false);
        }
        let mut grid = still::boxes(from.wanted);
        grid.add(from.scene.identity());
        grid.add(u64::from(from.wanted.layers));
        let now = Still::collect(from.scene, from.wanted, true);
        let key = Key { grid, surfaces: now.stamp };
        let most = rays::most_copies(gpu);
        if now.copies > most {
            // Nothing is built for this, so it costs no more than the drawn bake.
            let cause = format!("The probes see {} copies, and a ray scene holds {most}", now.copies);
            let fix = "Leave some copies off Probes::layers or disable rays.probes. The drawn bake lights this view";
            self.tracer.fault = Some(Fault::new(cause).fix(fix));
            return Ok(false);
        }
        let target = materials::target(&from.pass.quality, from.env);
        if let Some(failed) = &self.tracer.failed
            && failed.key == key
            && failed.target == target
            && (failed.receipt.submitted() || failed.written.ptr_eq(&graph.recording()))
        {
            self.tracer.fault = Some(failed.fault.clone());
            return Ok(false);
        }
        self.tracer.failed = None;
        if self.tracer.current.as_ref().is_none_or(|state| state.key.grid != grid) {
            self.stop_trace();
            let drawn = self.authored(gpu, from, cache)?;
            if self.going.is_some() || self.bake.is_none() {
                self.moving(gpu, graph, from, &drawn.lamps, cache, None)?;
                return Ok(true);
            }
            // An explicit bake must write the very same lamp sums as a
            // drawn start. A window follows the existing incremental bake.
            let boxes = from.env.blockers.as_ref().is_some_and(|b| !b.is_empty());
            if !self.is_patient
                && self.store.is_some()
                && !boxes
                && self.bake.as_ref().is_some_and(|bake| bake.sums.is_empty())
            {
                self.shine(gpu, from, &drawn.lamps, cache)?;
            }
        }
        self.nodes = now.nodes;
        self.unused = 0;
        match self.moving(gpu, graph, from, &now.lamps, cache, Some(key)) {
            Ok(()) => Ok(true),
            Err(error) => {
                let mut fault = gpu.check().err().unwrap_or(error);
                if fault.fix.is_empty() {
                    fault = fault.fix("Reduce the probe scene or disable rays.probes");
                }
                // Only a failed scene build depends solely on the surface key.
                // A shadow or lighting failure can recover when a lamp moves.
                if self.tracer.current.is_none() {
                    self.tracer.failed = Some(Box::new(Failure {
                        key,
                        target,
                        fault: fault.clone(),
                        written: graph.recording(),
                        receipt: graph.submission(),
                    }));
                }
                self.stop_trace();
                self.tracer.fault = Some(fault);
                self.live = None;
                self.colors.clear();
                Ok(false)
            }
        }
    }
}
