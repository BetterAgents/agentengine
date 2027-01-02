//! Device resources are shared. Each view recorded before submission needs
//! independent frame buffers, even when two cameras use the same target size.
pub(super) mod timing;
use super::batch::Rebuild;
use timing::Phase;

use super::world::{
    Part, Stream,
    cells::{Cells, Frame as CellFrame, StreamBudget, StreamReport},
};
use super::{Batch, Gpu, Graph, Layouts, OUTPUT, Quality, ScenePass, Stats, Submitted, materials};
use crate::{LampQuality, LampReport, Scene, Target, Texture, View};
use agentengine_core::{Fault, Result};
use agentengine_gpu::Coming;
use agentengine_gpu::wgpu::{self, util::TextureBlitter};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, Weak},
};

pub(super) struct Resources {
    pub shaders: PathBuf,
    pub samples: [u32; 4],
    pub layouts: Layouts,
    pub pages: super::world::Pages,
    pub rays: super::rays::Cache,
    pub programs: materials::Programs,
    pub temporal: super::temporal::Pool,
    pub textures: materials::Textures,
    pub covers: super::cover::Tiles,
    pub copy: Arc<TextureBlitter>,
}
type Stamp = (u64, u64, u64);
struct Slot {
    busy: Weak<()>,
    reported: Weak<CellFrame>,
    /// Views that share buffers have the same number.
    family: u64,
    /// When it was drawn last, 0 for never.
    drawn: u64,
    owner: Weak<crate::scene::Identity>,
    loaded: bool,
    age: u32,
    stamp: Stamp,
    target: Target,
    /// Meshes that are not ready.
    pending: usize,
    /// Meshes that are ready for nodes which are not listed yet.
    kept: Vec<(crate::Mesh, Arc<Part>)>,
    reload: bool,
    layers: u32,
    material_revisions: Vec<u64>,
    pass: ScenePass,
}
impl Slot {
    /// Loading a view and then recording it in the same picture prepares
    /// the same lists twice. Count the view once and rows as they are sent.
    fn report(&mut self, cells: Option<&mut Cells>, built: Option<std::time::Duration>) {
        let (Some(cells), Some(lists)) = (cells, &self.pass.batch.lists) else { return };
        let report = &mut cells.report;
        report.rows += self.pass.world.take_written_rows();
        let frame = Arc::downgrade(&cells.frame);
        if !self.reported.ptr_eq(&frame) {
            report.list_total += lists.cells.len();
            if built.is_none() {
                report.reused += lists.links.len();
            }
            self.reported = frame;
        }
        if let Some(elapsed) = built {
            report.list_time += elapsed;
            report.lists += lists.changed;
            report.reused += lists.reused;
        }
    }

    /// Whether this is the same scene for the same target. The window has two of them: its live
    /// view, and the still picture behind a page.
    fn shows(&self, scene: &Scene, view: &View) -> bool {
        self.stamp.0 == scene.stamp().0
            && self.layers == view.layers
            && self.pass.batch.environment.mirror.is_some() == view.environment.mirror.is_some()
            && match (&self.target, &view.target) {
                (Target::Window, Target::Window) => true,
                (Target::Texture(a), Target::Texture(b)) => a.same(b),
                _ => false,
            }
    }
    /// Whether it waits to be submitted.
    fn busy(&self) -> bool {
        self.busy.strong_count() != 0
    }
    fn can_keep(&self, quality: Quality) -> bool {
        !self.reload && self.pass.quality == quality
    }
    fn same_view(&self, view: &View, quality: Quality) -> bool {
        let b = &self.pass.batch;
        let same = |slot: Option<usize>, m: Option<&crate::Material>| match (slot, m) {
            (None, None) => true,
            (Some(i), Some(m)) => b.materials[i].same(m),
            _ => false,
        };
        super::targets(&quality, &b.environment) == super::targets(&quality, &view.environment)
            && same(b.sky, view.environment.behind())
            && same(b.post, view.environment.post())
    }
    /// A parameter edit needs no new targets. A different texture or variant
    /// needs a new binding.
    fn patch(&mut self, gpu: &Gpu, index: usize) -> bool {
        let m = &self.pass.batch.materials[index];
        let revision = m.revision();
        if self.material_revisions[index] != revision {
            let _materials = Phase::Materials.start();
            if !self.pass.materials.patch(gpu, index, m, self.pass.quality.variants).unwrap_or(false) {
                return false;
            }
            self.material_revisions[index] = revision;
            self.pass.world.edited(index, &self.pass.batch, &self.pass.materials);
        }
        true
    }
    /// Keep the complete geometry and its bindings until a replacement is
    /// ready. The current camera still chooses the sky, lens and targets.
    fn follow(&mut self, gpu: &Gpu, view: &View, cache: &mut Resources) -> Result<bool> {
        let b = &self.pass.batch;
        let quality = self.pass.quality;
        let view_rows = [b.sky, b.post];
        if self.same_view(view, quality) && view_rows.into_iter().flatten().all(|i| self.patch(gpu, i)) {
            return Ok(false);
        }
        let (batch, surfaces) = self.pass.batch.with_environment(&view.environment);
        let mut revisions = self.material_revisions[..surfaces].to_vec();
        revisions.extend(batch.materials[surfaces..].iter().map(|m| m.revision()));
        let old = materials::Previous::Visible(&self.pass.materials, surfaces);
        self.pass = ScenePass::new(gpu, batch, cache, quality, Some(old))?;
        self.material_revisions = revisions;
        Ok(true)
    }
    /// Bring the draw list up to date without making it again. Give the first reason it needs replacing.
    fn matches(
        &mut self,
        gpu: &Gpu,
        scene: &Scene,
        view: &View,
        quality: Quality,
        stream: &Stream,
        uploads: &mut u64,
    ) -> std::result::Result<(), Rebuild> {
        let b = &self.pass.batch;
        let stamp = scene.stamp();
        if b.origin != view.origin() {
            return Err(Rebuild::View("origin"));
        }
        if self.pass.quality != quality {
            return Err(Rebuild::View("quality or size"));
        }
        if !self.same_view(view, quality) {
            return Err(Rebuild::View("targets, sky or post material"));
        }
        if self.layers != view.layers || self.stamp.0 != stamp.0 {
            return Err(Rebuild::View("layers or scene"));
        }
        if b.cells.is_some() != stream.cells.is_some() {
            return Err(Rebuild::View("cell streaming"));
        }
        if let (Some(old), Some(next)) = (&b.cells, &stream.cells) {
            if old.waiting != next.waiting {
                return Err(Rebuild::View("waiting cells"));
            }
            if old.hidden != next.hidden {
                return Err(Rebuild::View("hidden cells"));
            }
            if old.stamp.1 != next.stamp.1 && !old.same_surfaces(next) {
                return Err(Rebuild::View("cell topology"));
            }
        }
        if let (Some(old), Some(next)) = (&b.cells, &stream.cells)
            && old.coverage != next.coverage
        {
            let _upload = Phase::Upload.start();
            self.pass.world.cover(gpu, next);
        }
        if let Some(i) = (0..b.materials.len()).find(|&i| !self.patch(gpu, i)) {
            return Err(Rebuild::Material(i));
        }
        // A mesh gets ready without a change of the scene. Nodes that come and go
        // count only if they draw: many are hidden or still wait for their mesh.
        if self.stamp.2 != stamp.2 || self.pending != 0 {
            self.pass.batch.rooms.clone_from(&scene.rooms);
            self.pass.batch.blockers.clone_from(&scene.blockers);
            self.pass.batch.moves(scene, view.layers, stream)?;
            // The report needs matching lamp indices even if a later patch fails.
            self.pass.world.move_lamps(&self.pass.batch);
            let _upload = Phase::Upload.start();
            let patched = self
                .pass
                .batch
                .assemblies
                .patch(gpu, scene, uploads)
                .map_err(|id| Rebuild::Node(id, "assembly edit history"))?;
            self.pass.world.patched(&patched, &self.pass.batch, &self.pass.materials);
            self.pass.world.move_nodes(gpu, &self.pass.batch);
            self.pass.batch.instances.iter_mut().for_each(|o| o.changed.clear());
            self.stamp = stamp;
        }
        if stream.cells.is_some() {
            self.pass.batch.cells.clone_from(&stream.cells);
            self.pass.batch.update_panels(scene, view);
        }
        Ok(())
    }
}
struct WorldPipelines {
    recipes: materials::Recipes,
    active: u32,
    ready: Vec<u32>,
    pending: Option<(u32, agentengine_core::jobs::Pending<Result<materials::Programs>>)>,
}

/// Shaders and scenes that `Renderer::preload_with` prepares for one quality.
#[derive(Clone)]
pub struct Preload<'a> {
    pub shaders: &'a crate::Shaders,
    pub quality: Quality,
    pub scenes: Vec<(&'a Scene, &'a View)>,
}
pub struct Renderer {
    world: Option<WorldPipelines>,
    cells: Option<Box<Cells>>,
    first: Option<materials::Recipes>,
    resources: Resources,
    quality: Quality,
    lamps: LampQuality,
    slots: Vec<Slot>,
    last: Option<usize>,
    uploads: u64,
    allocations: u64,
    /// How many views were drawn.
    drawn: u64,
    rebuilds: u64,
    baker: super::probes::Baker,
    pub(super) rooms: Option<Box<super::mirrors::Cache>>,
    pub width: u32,
    pub height: u32,
    /// Omit one pass or shader when profiling.
    pub skip: Option<String>,
    /// For parity checks, disable performance variants of just this shader.
    pub general: Option<String>,
    /// What blends pictures of half the size in, for each number of samples, and whether the scene holds light.
    halves: Mutex<BTreeMap<(u32, bool), Arc<super::halves::Merge>>>,
    /// See `load_cell_lights`.
    lights: Vec<materials::Needs>,
}
impl Renderer {
    pub fn new(gpu: &Gpu, shaders: impl AsRef<Path>, quality: Quality) -> Result<Self> {
        gpu.poll()?;
        let mut quality = quality;
        let samples = Quality::sample_counts(gpu);
        if matches!(quality.samples, 1 | 2 | 4 | 8) {
            quality.samples = samples[quality.samples.trailing_zeros() as usize];
        }
        let resources = Resources {
            shaders: shaders.as_ref().into(),
            samples,
            pages: Default::default(),
            rays: Default::default(),
            layouts: Layouts::new(&gpu.device),
            programs: Default::default(),
            temporal: Default::default(),
            textures: Default::default(),
            covers: Default::default(),
            copy: Arc::new(gpu.blitter(OUTPUT)),
        };
        gpu.check()?;
        Ok(Self {
            world: None,
            cells: None,
            first: None,
            resources,
            quality,
            lamps: LampQuality::default(),
            slots: vec![],
            last: None,
            uploads: 0,
            allocations: 0,
            drawn: 0,
            rebuilds: 0,
            baker: Default::default(),
            rooms: None,
            width: quality.size[0],
            height: quality.size[1],
            skip: None,
            general: None,
            halves: Default::default(),
            lights: Vec::new(),
        })
    }
    /// Let guests draw soft things at half size, in scenes with this number of samples for each pixel. Call it while
    /// loading, because it makes pipelines, and after `preload_with` if that had a view in [`Range::Scene`](crate::Range).
    /// Without it, and with [`Quality::exact`], everything is drawn in full.
    pub fn prepare_halves(&self, gpu: &Gpu, samples: u32) -> Result<()> {
        let mut halves = self.halves.lock().unwrap_or_else(PoisonError::into_inner);
        for light in [false, true] {
            if (!light || self.resources.programs.hold_light(samples))
                && let Entry::Vacant(place) = halves.entry((samples, light))
            {
                place.insert(Arc::new(super::halves::Merge::new(gpu, samples, light)?));
            }
        }
        Ok(())
    }
    /// That for this view. The one for light comes with the first view that needs it, unless the loading is finished.
    fn merge(&self, gpu: &Gpu, samples: u32, light: bool) -> Result<Option<Arc<super::halves::Merge>>> {
        let has = |light| self.halves.lock().unwrap_or_else(PoisonError::into_inner).get(&(samples, light)).cloned();
        if light && !self.resources.programs.sealed && has(true).is_none() && has(false).is_some() {
            self.prepare_halves(gpu, samples)?;
        }
        Ok(has(light))
    }
    pub fn set_quality(&mut self, mut quality: Quality) {
        quality.samples = self.supported(quality.samples);
        self.quality = quality;
    }
    /// How edges get smooth in the next pictures. A count of samples and a smoothing that were not loaded are made
    /// with the next picture, unless the loading is finished.
    pub fn set_smoothing(&mut self, samples: u32, smoothing: super::Smoothing) {
        self.quality.samples = self.supported(samples);
        self.quality.smoothing = smoothing;
    }
    /// Choose the error limit for visible model pieces in the next view and its shadows.
    pub fn set_piece_detail(&mut self, detail: super::PieceDetail) {
        self.quality.piece_detail = detail;
    }
    /// How many lamps the next pictures can have, and what their shadows can cost.
    pub fn set_lamp_quality(&mut self, quality: LampQuality) {
        self.lamps = quality;
    }
    /// What became of each lamp in the last recorded view: its shadow map, or why it has none.
    pub fn lamps(&self) -> Result<LampReport> {
        let pass = self.last()?;
        Ok(pass.lamps.report(&pass.world, &pass.batch))
    }
    fn supported(&self, count: u32) -> u32 {
        match count {
            1 | 2 | 4 | 8 => self.resources.samples[count.trailing_zeros() as usize],
            _ => count,
        }
    }
    /// Finish the initial world registry before loading the always-visible page views.
    pub fn remember_world(&mut self) {
        let active = self.quality.samples;
        self.world = Some(WorldPipelines {
            recipes: self.first.take().unwrap_or_else(|| self.resources.programs.recipes(active)),
            active,
            ready: vec![active],
            pending: None,
        });
    }
    /// Keep drawing with the old count until all shaders for the requested one are ready.
    /// Changes made during compilation are coalesced. Each count is built at most once.
    pub fn request_samples(&mut self, gpu: &Arc<Gpu>, requested: u32) -> Result<u32> {
        let ready = self.prepare_samples(gpu, requested)?;
        let samples = self.supported(requested);
        let Some(world) = &mut self.world else { return Ok(samples) };
        if ready {
            world.active = samples;
        }
        Ok(world.active)
    }
    /// Prepare an auxiliary world view without switching the player's main view.
    pub fn prepare_samples(&mut self, gpu: &Arc<Gpu>, requested: u32) -> Result<bool> {
        let samples = self.supported(requested);
        if !self.resources.samples.contains(&samples) {
            return Err(Fault::new("Unsupported sample count"));
        }
        let Some(world) = &mut self.world else { return Ok(true) };
        let r = &mut self.resources;
        if let Some((count, job)) = &world.pending {
            match job.try_collect() {
                Ok(programs) => {
                    r.programs.install(programs?);
                    world.ready.push(*count);
                    world.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => (),
                Err(_) => return Err(Fault::new("Sample pipeline loading stopped")),
            }
        }
        if world.ready.contains(&samples) {
            return Ok(true);
        }
        if world.pending.is_none() {
            let mut programs = r.programs.for_samples(samples);
            let (gpu, shaders, layouts, recipes) =
                (gpu.clone(), r.shaders.clone(), r.layouts.clone(), world.recipes.clone());
            world.pending = Some((
                samples,
                agentengine_core::jobs::Pending::isolated(move || {
                    programs.build(&gpu, &shaders, &layouts, samples, recipes)?;
                    drop(gpu);
                    Ok(programs)
                }),
            ));
        }
        Ok(false)
    }
    pub fn set_world_quality(&mut self, mut quality: Quality) {
        if let Some(world) = &self.world {
            quality.samples = world.active;
        }
        self.set_quality(quality);
    }
    /// Prepare the selection of stationary model pieces before loading a scene
    /// that uses them, even if the first such mesh will arrive much later.
    #[cfg(feature = "models")]
    pub fn load_pieces(&mut self, gpu: &Gpu) -> Result<()> {
        if self.resources.pages.select_pieces.is_some() {
            return Ok(());
        }
        if self.resources.programs.sealed {
            return Err(Fault::new("Model pieces were not prepared").fix("Call load_pieces before finish_loading"));
        }
        let select = super::world::segments::load(gpu)?;
        self.resources.pages.combine = Some(super::world::coalesce::load(gpu)?);
        self.resources.pages.select_pieces = Some(select);
        Ok(())
    }
    /// A scene with independent cell resources needs one extra compute entry for
    /// arranging its ready copies in different views. Declare it while loading.
    pub fn load_cells(&mut self, gpu: &Gpu, budget: StreamBudget) -> Result<()> {
        if let Some(cells) = &self.cells {
            if cells.limits != budget {
                return Err(Fault::new("The renderer already has a streaming budget")
                    .fix("Set the budget once before the first cell is loaded"));
            }
            return Ok(());
        }
        let cells = Cells::new(budget)?;
        if self.resources.programs.sealed {
            return Err(Fault::new("Cell loading was not prepared").fix("Call load_cells before finish_loading"));
        }
        let r = &mut self.resources;
        r.programs.cell_fade = true;
        if !r.programs.loaded.is_empty() {
            // The caller may have preloaded some of a map's materials first.
            r.programs =
                r.programs.reload(gpu, &r.shaders, &r.layouts).inspect_err(|_| r.programs.cell_fade = false)?;
            for slot in &mut self.slots {
                slot.reload = true;
            }
        }
        self.resources.pages.place_copies = Some(super::world::cells::copies::prepare(gpu)?);
        self.cells = Some(Box::new(cells));
        Ok(())
    }
    /// Whether every camera can draw while cell uploads are pending. Opening a
    /// new target or changing its quality needs one exact [`Self::stream_cells`]
    /// request first. Check after setting the quality and size for this picture.
    pub fn can_keep_cells(&self, scene: &Scene, views: &[&View]) -> bool {
        views.iter().all(|view| {
            let quality = self.view_quality(view);
            self.available(scene, view, quality.exact, None).is_some_and(|i| self.slots[i].can_keep(quality))
        })
    }
    /// Make one decision for all cameras in a picture. An exact request waits
    /// for completion. A live one keeps the last complete draw until the new
    /// resources can replace it, or reports false if it is still loading.
    pub fn stream_cells(&mut self, gpu: &Gpu, scene: &Scene, views: &[&View], exact: bool) -> Result<bool> {
        let _stream = Phase::Stream.start();
        let Some(cells) = &mut self.cells else {
            return Err(Fault::new("The scene has no upload queue").fix("Call load_cells during loading"));
        };
        let pins = self
            .slots
            .iter()
            .filter(|s| s.busy() || !exact && views.iter().any(|v| s.shows(scene, v)))
            .filter_map(|s| s.pass.batch.cells.as_ref())
            .flat_map(|f| f.keys.iter().copied());
        let resources = &mut self.resources;
        cells.picture(
            gpu,
            (&mut resources.pages, &mut resources.textures),
            scene,
            (views, [self.width, self.height]),
            exact,
            pins,
        )?;
        // Idle captures must not hold on to evicted buffers through an old binding.
        // A slot about to be updated can still donate its targets and unaffected lists.
        let before = self.slots.len();
        self.slots.retain(|s| {
            s.busy()
                || views.iter().any(|view| s.shows(scene, view))
                || s.pass.batch.cells.as_ref().is_none_or(|frame| cells.retained(frame))
        });
        if before != self.slots.len() {
            self.last = None;
            resources.textures.collect();
        }
        Ok(cells.frame.pending == 0)
    }
    /// Complete allocations and bytes in flight, charged once even for shared images.
    pub fn streamed(&self) -> Option<&StreamReport> {
        self.cells.as_ref().map(|cells| &cells.report)
    }
    /// After loading a map view, include one and four samples, smoothing and,
    /// when requested, the single-sample target of a planar reflection.
    pub fn load_cell_targets(&mut self, gpu: &Gpu, view: &View, mirrors: bool) -> Result<()> {
        self.load_cell_lights(gpu, view, std::slice::from_ref(&view.environment), mirrors)
    }
    /// The same for all the light that cells can bring to this loaded view or take from it, its own included: the first
    /// room with mirrors, mist, clouds or probes, or another sky. It takes the materials of the view, and draws nothing.
    /// Only what an environment has counts, so a room needs no size and a grid of probes no place.
    pub fn load_cell_lights(
        &mut self,
        gpu: &Gpu,
        view: &View,
        lights: &[crate::Environment],
        mirrors: bool,
    ) -> Result<()> {
        let samples = self.supported(4);
        let mut done = Vec::new();
        for light in lights {
            let needs = materials::Needs::of(light);
            if done.contains(&needs) {
                continue;
            }
            done.push(needs);
            let r = &mut self.resources;
            let views = (&self.quality, &view.environment, light);
            r.programs.cell_targets(gpu, &r.shaders, &r.layouts, views, samples, mirrors)?;
            if super::rays::mirrors::wanted(light) {
                r.rays.prepare_mirrors(gpu, &r.shaders, r.programs.sealed);
            }
            if light.probes.is_some() {
                self.baker.prepare_live(gpu, r, light.blockers.is_some())?;
                if light.rays.is_some_and(|rays| rays.probes) {
                    r.rays.prepare(gpu, &r.shaders, r.programs.sealed);
                    self.baker.trace_programs(gpu, r);
                }
            }
        }
        self.baker.load(gpu, &self.resources).map_err(|e| gpu.failure(e))?;
        self.lights.extend(done);
        Ok(())
    }
    /// Whether [`Self::load_cell_lights`] had all of these. If not, see [`Self::load_more`].
    pub fn has_cell_lights(&self, lights: &[crate::Environment]) -> bool {
        lights.iter().map(materials::Needs::of).all(|needs| self.lights.iter().any(|known| known.covers(&needs)))
    }
    /// Cumulative part slots uploaded, including edits.
    pub fn assembly_uploads(&self) -> u64 {
        self.uploads
    }
    /// Number of view target allocations since construction.
    pub fn view_allocations(&self) -> u64 {
        self.allocations
    }
    /// Draw list rebuilds. Motion and ordinary parameter writes leave this unchanged.
    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }
    /// Recheck the actual mesh handles, including edits received since the
    /// last frame. An unsealed renderer loads its scene in one operation.
    pub fn standby_ready(&self, scene: &Scene) -> bool {
        if !self.resources.programs.sealed {
            return true;
        }
        let mut ready = true;
        scene.standby_meshes(|_, m| {
            ready &= m.bent().is_some() || (0..m.surfaces().len()).all(|i| self.resources.pages.ready(m, i).is_some());
        });
        ready
    }
    pub fn mesh_bytes(&self) -> u64 {
        self.resources.pages.bytes()
    }
    /// Prepare one complete picture on workers. Keep the ticket alive
    /// through record so that the weak surface cache can hand the parts over.
    pub fn warm_view(&self, gpu: &Gpu, scene: &Scene, view: &View) -> super::Warmup {
        self.resources.pages.warm(gpu, scene, view.layers)
    }
    pub fn view_ready(&mut self, gpu: &Gpu, job: &mut super::Warmup) -> Result<bool> {
        job.ready(gpu, &mut self.resources.pages)
    }
    /// Let go of the views whose scene is gone, when nothing is drawn after it.
    pub fn forget(&mut self) {
        self.slots.retain(|s| s.busy() || s.owner.strong_count() != 0);
        self.last = None;
        self.resources.pages.forget();
        self.resources.rays.collect();
        self.resources.textures.collect();
    }
    pub fn resize(&mut self, width: u32, height: u32) {
        self.quality.size = [width, height];
    }
    /// Enqueue a 2D mip chain once, while its owner is still off screen.
    pub fn warm_texture(&mut self, image: &Texture) {
        self.resources.textures.warm(image);
    }
    /// Stored and resident payload of loaded ASTC materials. Excludes driver padding and pending uploads.
    pub fn astc_bytes(&self) -> Option<(usize, usize)> {
        let bytes = self.resources.textures.astc_bytes;
        (bytes.0 != 0).then_some(bytes)
    }
    /// Advance one chain by at most one MiB per displayed frame.
    pub fn advance_textures(&mut self, gpu: &Gpu) -> Result<()> {
        self.resources.textures.advance(gpu, 1024 * 1024)
    }
    /// Get the very same texture for a canvas image, a canvas render target
    /// or a material. A target is one RGBA8 layer with one sample.
    pub fn texture(&mut self, gpu: &Gpu, image: &Texture) -> Result<wgpu::Texture> {
        let table = &mut self.resources.textures;
        let i = table.bind(gpu, image, wgpu::TextureViewDimension::D2)?;
        Ok(table.views[i].texture().clone())
    }
    /// Show this texture wherever a material names the [`Texture::page`]. It is for as long as somebody has the page,
    /// which stands for no other texture in that time.
    pub fn adopt(&mut self, page: &Texture, texture: &wgpu::Texture) {
        self.resources.textures.adopt(page, texture);
    }
    fn view_quality(&self, view: &View) -> Quality {
        let mut quality = self.quality;
        if view.environment.mirror.is_some() {
            quality.samples = 1;
            quality.smoothing = super::Smoothing::Samples;
        }
        if let Target::Texture(t) = &view.target {
            if view.environment.temporal.is_none() {
                quality.size = t.size();
            }
            // The directional shadow binding is still required by the shaders.
            // Spotlights have their own map.
            if view.environment.shadows.is_none() {
                quality.shadow_size = 2;
            }
        }
        quality
    }
    fn available(&self, scene: &Scene, view: &View, still: bool, family: Option<u64>) -> Option<usize> {
        // The two views of the window share buffers, and writes come before all draws of a
        // submission. So of each family only one can wait to be submitted.
        let window = matches!(view.target, Target::Window);
        self.slots.iter().position(|s| {
            s.shows(scene, view)
                && (!window || s.pass.quality.exact == still)
                && family.is_none_or(|f| s.family == f)
                && !self.slots.iter().any(|o| o.family == s.family && o.busy())
        })
    }
    fn prepare(&mut self, gpu: &Gpu, scene: &Scene, view: &View) -> Result<usize> {
        let i = self.prepare_scene(gpu, scene, view)?;
        self.slots[i].pass.prepare_cover(gpu, &mut self.resources.covers, &view.environment)?;
        Ok(i)
    }
    fn prepare_scene(&mut self, gpu: &Gpu, scene: &Scene, view: &View) -> Result<usize> {
        view.check()?;
        if view.environment.rays.is_some_and(|r| r.probes) && view.environment.probes.is_some() {
            self.baker.trace_programs(gpu, &self.resources);
        }
        self.resources.programs.prepare_clouds(gpu, &self.resources.shaders, view.environment.cloud_shadows)?;
        let quality = self.view_quality(view);
        if let Some(request) = view.environment.temporal {
            if let Target::Texture(t) = &view.target
                && t.size() != request.output
            {
                return Err(Fault::new("The temporal display and its target differ in size")
                    .fix("Use a texture target at the full display size and resize the renderer to the scene size"));
            }
            request.check(gpu, &quality, &view.environment)?;
            self.prepare_temporal(gpu, &view.environment)?;
        }
        let window = matches!(view.target, Target::Window);
        let slot = self.available(scene, view, quality.exact, None);
        let cells = self.cells.as_ref().filter(|c| c.frame.stamp.0 == scene.stamp().0);
        if let Some(cells) = cells {
            if !cells.valid || cells.frame.stamp != scene.stamp() {
                return Err(Fault::new("The scene changed after its uploads were selected")
                    .fix("Call stream_cells after preparing the scene and before recording its views"));
            }
            if view.layers & !cells.frame.layers != 0 {
                return Err(Fault::new("The camera sees layers outside this picture's upload request")
                    .fix("Include every camera in the same call to stream_cells"));
            }
            if cells.frame.pending != 0 {
                let Some(i) = slot.filter(|&i| self.slots[i].can_keep(quality)) else {
                    return Err(Fault::new("The new camera has no complete cell list")
                        .fix("Wait for an exact stream_cells request when opening a view"));
                };
                if self.slots[i].pass.batch.lists.as_ref().is_none_or(|lists| lists.replaces(&cells.frame)) {
                    if self.slots[i].follow(gpu, view, &mut self.resources)? {
                        self.allocations += 1;
                        self.resources.textures.collect();
                    }
                    self.slots[i].report(self.cells.as_deref_mut(), None);
                    return Ok(i);
                }
            }
        }
        let live = (window && quality.exact)
            .then(|| self.available(scene, view, false, slot.map(|i| self.slots[i].family)))
            .flatten();
        if let Some(i) = slot
            && !self.slots[i].reload
            && scene.standby.is_none()
            && self.slots[i].pending == 0
            && self.slots[i].stamp.1 == scene.stamp().1
            && cells.is_none()
            && self.slots[i]
                .matches(
                    gpu,
                    scene,
                    view,
                    quality,
                    &Stream { sealed: self.resources.programs.sealed, ..Default::default() },
                    &mut self.uploads,
                )
                .is_ok()
        {
            return Ok(i);
        }
        let mut stream = if let Some(cells) = cells {
            Stream { sealed: true, cells: Some(cells.frame.clone()), ..Default::default() }
        } else if self.resources.programs.sealed {
            // A mesh that is not ready keeps the last one that was drawn, in either view.
            let _stream = Phase::Stream.start();
            let mut last: Vec<_> = self.slots.iter().filter(|s| s.shows(scene, view)).collect();
            last.sort_by_key(|s| std::cmp::Reverse(s.drawn));
            let last: Vec<_> = last.iter().map(|s| &s.pass.batch).collect();
            self.resources.pages.stream(gpu, scene, view.layers, &last)?
        } else {
            Default::default()
        };
        let (pending, kept) = (stream.waiting, std::mem::take(&mut stream.kept));
        // While tiles wait for a worker, the live draw list lasts until one is ready.
        let reason = match slot {
            None => Rebuild::View("no available slot"),
            Some(i) if self.slots[i].reload => Rebuild::View("reload"),
            Some(i) => match self.slots[i].matches(gpu, scene, view, quality, &stream, &mut self.uploads) {
                Ok(()) => {
                    (self.slots[i].pending, self.slots[i].kept) = (pending, kept);
                    self.slots[i].report(self.cells.as_deref_mut(), None);
                    return Ok(i);
                }
                Err(reason) => reason,
            },
        };
        self.rebuilds += 1;
        let replacing = slot.filter(|&i| {
            !self.slots[i].reload
                && self.slots[i].pass.quality == quality
                && super::targets(&quality, &self.slots[i].pass.batch.environment)
                    == super::targets(&quality, &view.environment)
                && self.slots[i].pass.batch.sky.is_some() == view.environment.behind().is_some()
        });
        let mut assemblies = slot
            .map(|i| {
                let s = &mut self.slots[i];
                // Assembly sync and replacement can fail midway through.
                // Only successful preparation makes these bindings live.
                s.reload = true;
                s.pending = usize::MAX;
                std::mem::take(&mut s.pass.batch.assemblies)
            })
            .or_else(|| live.map(|i| self.slots[i].pass.batch.assemblies.clone()))
            .unwrap_or_default();
        let upload = Phase::Upload.start();
        if let Some(cells) = cells {
            assemblies.sync_filtered(gpu, scene, view.layers, &mut self.uploads, |id| scene.cell(id).is_some())?;
            cells.adopt(scene, &mut assemblies)?;
        } else {
            assemblies.sync(gpu, scene, view.layers, &mut self.uploads)?;
        }
        drop(upload);
        let previous = if stream.cells.is_some() { replacing } else { slot }.map(|i| &self.slots[i].pass.batch);
        let lists = Phase::Lists.start();
        let started = stream.cells.as_ref().map(|_| std::time::Instant::now());
        let batch = Batch::new(scene, view, &stream, assemblies, previous);
        let built = started.map(|start| start.elapsed());
        drop(lists);
        if *super::batch::TRACE {
            let detail = match slot {
                Some(i) => reason.detail(&self.slots[i].pass.batch, &batch),
                None => {
                    let busy = self
                        .slots
                        .iter()
                        .any(|s| s.shows(scene, view) && (!window || s.pass.quality.exact == quality.exact));
                    format!(
                        "window={window} size={:?} exact={} mirror={} busy={busy}",
                        quality.size,
                        quality.exact,
                        view.environment.mirror.is_some()
                    )
                }
            };
            eprintln!(
                "draw list {} after {} views scene {} layers {:#x} {reason:?} {detail}",
                self.rebuilds,
                self.drawn,
                scene.stamp().0,
                view.layers
            );
        }
        if batch.lists.as_ref().is_none_or(|lists| lists.changed != 0) {
            timing::changed();
        }
        let material_revisions: Vec<_> = batch.materials.iter().map(|m| m.revision()).collect();
        if let Some(i) = replacing {
            let s = &mut self.slots[i];
            let same = s.material_revisions == material_revisions
                && s.pass.batch.materials.iter().zip(&batch.materials).all(|(a, b)| a.same(b));
            s.pass.replace(gpu, batch, same, &s.material_revisions, &mut self.resources)?;
            s.reload = false;
            s.report(self.cells.as_deref_mut(), built);
            (s.pending, s.kept) = (pending, kept);
            s.material_revisions = material_revisions;
            s.stamp = scene.stamp();
            s.layers = view.layers;
            self.resources.textures.collect();
            return Ok(i);
        }
        let target = materials::target(&quality, &view.environment);
        let shared = live
            .map(|i| &self.slots[i])
            .filter(|s| {
                !s.reload
                    && s.pass.quality.variants == quality.variants
                    && materials::target(&s.pass.quality, &s.pass.batch.environment) == target
            })
            .map(|s| materials::Previous::Shared(&s.pass, &s.material_revisions));
        let pass = ScenePass::new(gpu, batch, &mut self.resources, quality, shared)?;
        self.allocations += 1;
        let mut new_slot = Slot {
            reported: Weak::new(),
            family: slot.or(live).map_or(self.allocations, |i| self.slots[i].family),
            drawn: 0,
            target: view.target.clone(),
            reload: false,
            owner: Arc::downgrade(&scene.identity),
            loaded: slot.is_some_and(|i| self.slots[i].loaded),
            age: 0,
            pending,
            kept,
            busy: Weak::new(),
            stamp: scene.stamp(),
            layers: view.layers,
            material_revisions,
            pass,
        };
        new_slot.report(self.cells.as_deref_mut(), built);
        let index = if let Some(i) = slot {
            self.slots[i] = new_slot;
            i
        } else {
            self.slots.push(new_slot);
            self.slots.len() - 1
        };
        self.resources.textures.collect();
        Ok(index)
    }
    /// Include this shader's general pipelines when building each view, even if nothing uses
    /// them yet. Call before loading the views. For example a mark left by the first step
    /// can then appear without compiling a shader in play.
    pub fn anticipate(&mut self, gpu: &Gpu, shader: &str) -> Result<()> {
        let r = &mut self.resources;
        r.programs.anticipate(gpu, &r.shaders, shader)
    }
    /// The functions of the game, all that there are: each is prepared for every way that a picture is drawn. Call
    /// before loading, or before [`Self::reload`] after an edit.
    pub fn set_functions(&mut self, all: Vec<crate::Function>) -> Result<()> {
        self.resources.programs.set_functions(all)
    }
    #[cfg(test)]
    pub(in crate::renderer) fn probe_words(&self) -> Option<(&wgpu::Texture, &wgpu::Texture)> {
        self.baker.words()
    }

    #[cfg(test)]
    pub(in crate::renderer) fn ray_meshes(&self) -> usize {
        self.resources.rays.meshes()
    }

    /// Include a skin layout used by a later scene. Mixed skins use the dual pipeline.
    /// Call before `finish_loading`, as for [`Self::anticipate`].
    pub fn anticipate_skin(&mut self, gpu: &Gpu, blend: crate::skin::Blend, eight: bool) -> Result<()> {
        self.resources.pages.skins.anticipate(gpu, blend, eight)
    }
    /// Prepare ray queries explicitly when no scene is available to load yet.
    /// A device without rays keeps drawing. See [`Self::ray_report`] after recording.
    pub fn prepare_rays(&mut self, gpu: &Gpu) {
        let r = &mut self.resources;
        r.rays.prepare(gpu, &r.shaders, r.programs.sealed);
    }
    /// Group zero for a compute pipeline including `include/trace_scene.wgsl`.
    /// Returns None if ray queries were not prepared or are unavailable.
    pub fn ray_layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.resources.rays.layout()
    }
    /// Inspect the scene seen by ray queries, in place of the final picture.
    pub fn set_ray_overlay(&mut self, show: bool) {
        self.resources.rays.show = show;
    }
    /// Warm each scene at load, then seal the pipeline list before play.
    pub fn load(&mut self, gpu: &Gpu, scene: &Scene, view: &View) -> Result<()> {
        let i = self.prepare(gpu, scene, view).map_err(|e| gpu.failure(e))?;
        let r = &mut self.resources;
        let key = materials::target(&self.slots[i].pass.quality, &view.environment);
        r.programs.shutter(gpu, &r.shaders, key, &view.environment)?;
        if view.environment.focus.is_some() {
            r.programs.focus(gpu, &r.shaders, &r.layouts, key, Some(&self.slots[i].pass.materials))?;
        }
        if view.environment.temporal.is_some() && view.environment.spread().is_some() {
            r.programs.bloom(gpu, &r.shaders, &r.layouts.blur)?;
        }
        self.baker.prepare_live(gpu, r, view.environment.blockers.is_some())?;
        if view.environment.rays.is_some() {
            if super::rays::mirrors::scene_first(&view.environment) {
                r.rays.prepare(gpu, &r.shaders, r.programs.sealed);
            }
            self.slots[i].pass.load_rays(gpu, &mut r.rays, view)?;
            self.baker.prepare_trace(gpu, r, scene, view, self.slots[i].pass.quality);
        }
        self.slots[i].pass.load_mirrors(gpu, scene, view, r)?;
        self.slots[i].loaded = true;
        self.baker.load(gpu, &self.resources).map_err(|e| gpu.failure(e))
    }
    /// Compile the registry from this renderer's WGSL directory at the current sample count.
    pub fn preload(&mut self, gpu: &Gpu, shaders: &crate::Shaders) -> Result<()> {
        let quality = self.quality;
        self.preload_with(gpu, &[Preload { shaders, quality, scenes: vec![] }])
    }
    /// Compile several registries at once, each with the variants that its scenes need. The
    /// first of several is the world: `remember_world` keeps its pipelines alone.
    pub fn preload_with(&mut self, gpu: &Gpu, sets: &[Preload]) -> Result<()> {
        let quality = |own: Quality| Quality { samples: self.supported(own.samples), ..own };
        let sets: Vec<_> = sets.iter().map(|set| (quality(set.quality), set)).collect();
        let r = &mut self.resources;
        for (_, set) in &sets {
            for (_, view) in &set.scenes {
                if let Some(request) = view.environment.temporal {
                    let format = materials::screen(&view.environment);
                    r.temporal.prepare(gpu, request.method, format, r.programs.sealed)?;
                }
            }
        }
        let first = r.programs.preload(gpu, &r.shaders, &r.layouts, &mut r.pages.skins, &sets)?;
        self.first = (sets.len() > 1).then_some(first);
        let live = sets.iter().flat_map(|(_, set)| &set.scenes).any(|(_, v)| v.environment.blockers.is_some());
        self.baker.prepare_live(gpu, r, live)?;
        let views = || sets.iter().flat_map(|(_, set)| &set.scenes).map(|(_, view)| &view.environment);
        if views().any(super::rays::mirrors::wanted) {
            r.rays.prepare_mirrors(gpu, &r.shaders, r.programs.sealed);
        }
        if views().any(super::rays::mirrors::scene_first) {
            self.prepare_rays(gpu);
            for (quality, set) in &sets {
                for (scene, view) in &set.scenes {
                    self.baker.prepare_trace(gpu, &mut self.resources, scene, view, *quality);
                }
            }
        }
        // Warm common compute pipelines even if the registry has no nodes yet.
        self.load(gpu, &Scene::new(), &View::default())
    }
    /// Material and shared render pipelines plus the four assembly and motion stages, the one that
    /// empties a shadow map and the one for figures.
    pub fn pipeline_count(&self) -> usize {
        let pages = &self.resources.pages;
        #[cfg(feature = "models")]
        let selection = usize::from(pages.select_pieces.is_some()) + 3 * usize::from(pages.combine.is_some());
        #[cfg(not(feature = "models"))]
        let selection = 0usize;
        self.resources.programs.count()
            + self.resources.temporal.count()
            + selection
            + 5 * usize::from(pages.compute.is_some())
            + pages.skins.pipelines()
            + usize::from(pages.place_copies.is_some())
            + usize::from(self.ray_layout().is_some())
            + self.resources.rays.mirrors.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, |tools| tools.count())
            + self.baker.trace_pipelines()
    }
    pub fn finish_loading(&mut self) {
        self.resources.programs.sealed = true;
        self.resources.pages.skins.seal();
    }
    /// Load more after all, between two pictures and until the next [`Self::finish_loading`]: for an edited file, or a
    /// tool with a view of its own. Nobody should do so in play. What is there stays as it is.
    pub fn load_more(&mut self) {
        self.resources.programs.sealed = false;
    }
    pub fn reload(&mut self, gpu: &Gpu, scene: &Scene, view: &View) -> Result<()> {
        let r = &mut self.resources;
        let next = r.programs.reload(gpu, &r.shaders, &r.layouts)?;
        let old = std::mem::replace(&mut r.programs, next);
        // Keep resident geometry and assembly slots. Refresh each view's
        // pipelines and reflection bindings when it is used again.
        for s in &mut self.slots {
            s.reload = true;
        }
        self.baker.forget();
        self.rooms = None;
        if let Err(error) = self.load(gpu, scene, view) {
            self.resources.programs = old;
            return Err(error);
        }
        if let Some(world) = &mut self.world {
            // Do not install variants compiled from the previous shader revision.
            world.pending = None;
        }
        self.resources.programs.sealed = old.sealed;
        Ok(())
    }
    pub fn record(&mut self, gpu: &Gpu, graph: &mut Graph, scene: &Scene, view: &View) -> Result<Stats> {
        self.record_frame(gpu, graph, scene, view, None, None).map_err(|e| gpu.failure(e))
    }
    /// The same with a guest, such as particles, that draws itself inside the scene.
    pub fn record_with(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        scene: &Scene,
        view: &View,
        guest: &mut dyn super::Guest,
    ) -> Result<Stats> {
        self.record_frame(gpu, graph, scene, view, Some(guest), None).map_err(|e| gpu.failure(e))
    }
    /// Draw the sun's shadows once, then the [mirror](View::mirror) into its own texture and the main
    /// view that samples it. The mirror can only use shadows within the sun maps of the main view.
    /// Returns separate counts for the main and reflected pictures. Load both before `finish_loading`.
    pub fn record_reflected(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        scene: &Scene,
        view: &View,
        mirror: &View,
        guest: Option<&mut dyn super::Guest>,
    ) -> Result<(Stats, Stats)> {
        let mut reflected = Stats::default();
        let main = self
            .record_frame(gpu, graph, scene, view, guest, Some((mirror, &mut reflected)))
            .map_err(|e| gpu.failure(e))?;
        Ok((main, reflected))
    }
    pub(super) fn layouts(&self) -> &Layouts {
        &self.resources.layouts
    }
    fn record_frame(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        scene: &Scene,
        view: &View,
        guest: Option<&mut dyn super::Guest>,
        mirror: Option<(&View, &mut Stats)>,
    ) -> Result<Stats> {
        let dest = match &view.target {
            Target::Texture(t) => Some(self.texture(gpu, t)?),
            _ => None,
        };
        let before = self.slots.len();
        self.slots.retain_mut(|s| {
            if s.busy() {
                return true;
            }
            if s.owner.strong_count() == 0 {
                return false;
            }
            // Page illustrations can outnumber world frames by hundreds.
            // Only another window view should age out the live world.
            if s.loaded || (matches!(s.target, Target::Window) && !matches!(view.target, Target::Window)) {
                return true;
            }
            s.age += 1;
            s.age <= 60
        });
        if before != self.slots.len() {
            self.resources.rays.collect();
            self.resources.textures.collect();
        }
        self.last = None;
        let index = self.prepare(gpu, scene, view)?;
        let capture = if let Some((camera, stats)) = mirror {
            let Target::Texture(texture) = &camera.target else {
                return Err(
                    Fault::new("A mirror needs a texture target").fix("Use View::mirror with a new Texture::target")
                );
            };
            if camera.environment.mirror.is_none()
                || view.environment.mirror.is_some()
                || matches!(&view.target, Target::Texture(t) if texture.same(t))
            {
                return Err(Fault::new("Invalid pair of views")
                    .fix("Use a main view and its View::mirror with a separate target"));
            }
            let image = self.texture(gpu, texture)?;
            let second = self.prepare(gpu, scene, camera)?;
            Some((second, camera, image, stats))
        } else {
            None
        };
        self.slots[index].pass.step_rays(gpu, graph, &mut self.resources.rays, view, self.skip.as_deref())?;
        let probes = view.environment.probes.as_ref();
        if let Some(wanted) = probes {
            let pass = &self.slots[index].pass;
            self.baker.follow(gpu, scene, view, wanted, (pass, graph), &mut self.resources)?;
        } else if view.environment.mirror.is_none() {
            self.baker.rest(&mut self.resources);
        }
        self.slots[index].pass.surround(gpu, probes.map(|_| &self.baker));
        self.slots[index].pass.prepare_mirrors(
            gpu,
            scene,
            view,
            &mut self.resources,
            &mut self.rooms,
            self.baker.store.as_deref(),
            self.cells.as_deref(),
        )?;
        let light = materials::holds_light(materials::screen(&view.environment));
        let merge = self.merge(gpu, self.slots[index].pass.quality.samples, light)?;
        let r = &mut self.resources;
        let bloom =
            view.environment.spread().map(|_| r.programs.bloom(gpu, &r.shaders, &r.layouts.blur)).transpose()?;
        let focus = view.environment.focus.map(|_| {
            let pass = &self.slots[index].pass;
            let key = materials::target(&pass.quality, &view.environment);
            r.programs.focus(gpu, &r.shaders, &r.layouts, key, Some(&pass.materials))
        });
        let focus = focus.transpose()?;
        let screens = match &view.environment.screen {
            Some(_) => r.programs.screens(gpu, &r.shaders)?,
            None => None,
        };
        self.drawn += 1;
        let begin = |slot: &mut Slot| {
            (slot.age, slot.drawn) = (0, self.drawn);
            slot.busy = graph.recording();
            slot.pass.skip.clone_from(&self.skip);
            slot.pass.general.clone_from(&self.general);
            slot.pass.world.again.clone_from(&scene.again);
            slot.pass.lamps.quality = self.lamps;
        };
        let (slot, reflection) = if let Some((second, camera, image, stats)) = capture {
            let [slot, target] = self
                .slots
                .get_disjoint_mut([index, second])
                .map_err(|_| Fault::new("The reflected picture needs its own target"))?;
            begin(target);
            (slot, Some(super::MirrorPass::Draw { pass: &mut target.pass, camera, image, stats }))
        } else {
            (&mut self.slots[index], None)
        };
        begin(slot);
        let pass = &mut slot.pass;
        pass.smoke.pipeline.clone_from(&r.programs.cloud_shadow);
        let key = materials::target(&pass.quality, &view.environment);
        let shutter = r.programs.shutter(gpu, &r.shaders, key, &view.environment)?;
        pass.prepare_shutter(gpu, view, shutter)?;
        let mut camera = view.clone();
        camera.camera = camera.camera.relative(pass.batch.origin);
        let record = Phase::Record.start();
        let rays = Some(&mut r.rays);
        let (merge, bloom) = (merge.as_deref(), bloom.as_ref());
        let stats = pass.encode(gpu, graph, &camera, guest, merge, bloom, focus, reflection, rays, screens.as_ref())?;
        if let Some(t) = dest {
            graph.encoder.copy_texture_to_texture(pass.output.as_image_copy(), t.as_image_copy(), t.size());
        }
        drop(record);
        self.last = Some(index);
        self.width = pass.width;
        self.height = pass.height;
        gpu.check()?;
        Ok(stats)
    }
    pub fn draw(&mut self, gpu: &Gpu, graph: &mut Graph, scene: &Scene, view: &View) -> Result<(Submitted, Stats)> {
        let stats = self.record(gpu, graph, scene, view).inspect_err(|_| graph.begin(gpu))?;
        Ok((Self::submit(gpu, graph)?, stats))
    }
    pub(super) fn last(&self) -> Result<&ScenePass> {
        self.last.and_then(|i| self.slots.get(i)).map(|s| &s.pass).ok_or_else(|| Fault::new("No recorded view"))
    }
    /// The probes of the last picture, if it had some, see [`Probes`](crate::Probes).
    /// Reading individual live values waits for their submission. For counters alone use [`Self::probe_stats`].
    pub fn probes(&self) -> Option<super::ProbeReport> {
        self.baker.report(true)
    }
    /// Counts and costs of the last picture, without reading individual values from the card.
    pub fn probe_stats(&self) -> Option<super::ProbeReport> {
        self.baker.report(false)
    }
    /// When drawing the probe overlay, make live values available even before the view is submitted.
    pub fn inspect_probes(&mut self, inspect: bool) {
        self.baker.inspect = inspect;
    }
    /// Where the light of probes and the surfaces and masks of rooms are kept between two starts.
    pub fn keep_probes(&mut self, store: Option<Box<dyn super::ProbeStore>>) {
        self.baker.store = store;
    }
    /// Work the light of probes out in small steps, one for each picture. Until it is ready, pictures have the light of
    /// before. Light of rays then keeps each ray that meets no change. Without this a picture waits for it and traces
    /// every ray again, and so it is what follows from the scene alone.
    pub fn wait_for_probes(&mut self, waits: bool) {
        self.baker.is_patient = !waits;
    }
    /// The actual number of samples per pixel in the last recorded scene.
    pub fn recorded_samples(&self) -> Result<u32> {
        Ok(self.last()?.quality.samples)
    }
    /// Keep the last complete world on screen during a landing, even when
    /// a page illustration was the last view recorded.
    pub fn previous_window(&self, scene: &Scene) -> Option<wgpu::TextureView> {
        self.slots
            .iter()
            .filter(|s| s.stamp.0 == scene.stamp().0 && matches!(s.target, Target::Window) && !s.pass.quality.exact)
            .max_by_key(|s| s.drawn)
            .map(|s| s.pass.output())
    }
    pub fn output(&self) -> Result<wgpu::TextureView> {
        Ok(self.last()?.output())
    }
    /// Prepare the temporal resolver for this colour format, and FSR 2 if the view asks for it or for
    /// no method. Loading a temporal view also does this. Call before `finish_loading`. MetalFX is
    /// made for one size of the scene and the display, so load each view that uses it.
    pub fn prepare_temporal(&mut self, gpu: &Gpu, environment: &crate::Environment) -> Result<()> {
        let r = &mut self.resources;
        let method = environment.temporal.map_or(crate::Method::Fsr, |t| t.method);
        r.temporal.prepare(gpu, method, materials::screen(environment), r.programs.sealed)
    }

    /// The reconstruction actually recorded, including any fallback.
    pub fn upscale(&self) -> Option<super::UpscaleReport> {
        self.last().ok()?.temporal.as_ref()?.report
    }

    /// Why the requested method cannot run, once. The last view was only enlarged, from one sample
    /// per pixel. Leave out `Environment::temporal` for the better spatial way.
    pub fn take_upscale_warning(&mut self) -> Option<Fault> {
        self.slots.get_mut(self.last?)?.pass.temporal.as_mut()?.warning()
    }

    /// Before `finish_loading`, for views whose 3D picture may be smaller than the window.
    pub fn prepare_enlargement(&mut self, gpu: &Gpu) -> Result<()> {
        self.resources.programs.enlargement(gpu, &self.resources.shaders)
    }
    /// Interpolate the last picture into a separate single-sampled RGBA8 unorm attachment,
    /// leaving the original available. Draw labels or an interface on the attachment afterwards.
    pub fn enlarge(&self, gpu: &Gpu, graph: &mut Graph, output: &wgpu::TextureView) -> Result<()> {
        let pass = self.resources.programs.enlarge.as_ref().ok_or_else(super::enlarge::missing)?;
        let input = self.output()?;
        let t = output.texture();
        if t == input.texture()
            || t.format() != OUTPUT
            || t.sample_count() != 1
            || !t.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(Fault::new("Invalid enlargement target")
                .fix("Use a separate Rgba8Unorm render attachment with one sample."));
        }
        pass.draw(gpu, graph, &input, output);
        Ok(())
    }
    /// Begin to bring the last picture into main memory, see [`Gpu::bring`]. Its alpha means nothing.
    pub fn bring(&self, gpu: &Gpu) -> Result<Coming> {
        self.last()?.bring(gpu)
    }
    pub fn read_back(&self, gpu: &Gpu) -> Result<Vec<u8>> {
        self.last()?.read_back(gpu)
    }
    pub fn costs(&self) -> Vec<String> {
        self.last().map_or_else(|_| vec![], ScenePass::costs)
    }
    /// Read the GPU-selected camera and two sun counts after submitting the last frame.
    pub fn assembly_triangles(&self, gpu: &Gpu) -> Result<[u64; 3]> {
        let [camera, near, far, _] = self.last()?.indirect(gpu)?;
        Ok([camera, near, far])
    }
    /// Include indirect triangles in the statistics returned by the last record. Call after
    /// submission and before recording another view. This can wait for the graphics card.
    pub fn counts_with_assemblies(
        &self,
        gpu: &Gpu,
        main: Stats,
        mirror: Option<Stats>,
    ) -> Result<(Stats, Option<Stats>)> {
        let main = self.last()?.counted(gpu, main)?;
        let reflected = if let Some(stats) = mirror {
            // Both slots carry this recording's number. An older mirror could be of the
            // same size and scene but have a different camera or different contents.
            let slot = self
                .slots
                .iter()
                .find(|s| s.drawn == self.drawn && s.pass.batch.environment.mirror.is_some())
                .ok_or_else(|| {
                Fault::new("No mirror in the last recording")
                    .fix("pass the counts returned by record_reflected or use None for an ordinary view")
            })?;
            Some(slot.pass.counted(gpu, stats)?)
        } else {
            None
        };
        Ok((main, reflected))
    }
}

#[cfg(test)]
mod residency {
    use super::*;
    use crate::{Mesh, Surface, Visibility};
    fn renderer(gpu: &Gpu) -> Result<Renderer> {
        Renderer::new(gpu, "", Quality { size: [64, 64], samples: 1, ..Default::default() })
    }
    #[test]
    fn a_chain_is_bound_only_when_complete() -> Result<()> {
        use crate::{Format, Pixels, TextureKind};
        let gpu = Gpu::headless()?;
        let mut r = renderer(&gpu)?;
        let image = Texture::mipmapped(
            Pixels {
                size: [1024, 512, 1],
                kind: TextureKind::D2,
                format: Format::Rgba8,
                bytes: vec![110; 1024 * 512 * 4 + 512 * 256 * 4],
            },
            2,
        )?;
        let start = r.resources.textures.views.len();
        r.warm_texture(&image);
        r.warm_texture(&image);
        for _ in 0..2 {
            r.advance_textures(&gpu)?;
            assert_eq!(r.resources.textures.views.len(), start);
        }
        r.advance_textures(&gpu)?;
        assert_eq!(r.resources.textures.views.len(), start + 1);
        let bound = r.texture(&gpu, &image)?;
        assert_eq!(bound.mip_level_count(), 2);
        r.advance_textures(&gpu)?;
        assert_eq!(r.resources.textures.views.len(), start + 1);
        Ok(())
    }

    #[test]
    fn a_forgotten_scene_leaves_no_mesh_on_its_way() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut r = renderer(&gpu)?;
        let mut scene = Scene::new();
        r.load(&gpu, &scene, &View::default())?;
        r.finish_loading();
        let surface = Surface { positions: vec![agentengine_core::Vec3::ONE; 24_000], ..Default::default() };
        scene.add(Mesh::single(surface)?);
        r.prepare(&gpu, &scene, &View::default())?;
        assert_eq!(r.resources.pages.preparing(), 1);
        drop(scene);
        r.forget();
        assert_eq!((r.resources.pages.preparing(), r.slots.len()), (0, 0));
        Ok(())
    }
    #[test]
    fn shadowless_inset_has_no_large_atlas() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut r = renderer(&gpu)?;
        let view = View::to(&Texture::target(80, 64)?)?;
        r.draw(&gpu, &mut Graph::new(&gpu, 0)?, &Scene::new(), &view)?.0.wait(&gpu)?;
        assert_eq!(r.last()?.shadow.texture().width(), 2);
        Ok(())
    }
    #[test]
    fn flight_keeps_one_tile_per_slot_through_a_burst() -> Result<()> {
        use agentengine_core::Vec3;
        let gpu = Gpu::headless()?;
        let mut r = renderer(&gpu)?;
        let mut scene = Scene::new();
        let mut graph = Graph::new(&gpu, 0)?;
        let mut view = View::default();
        let material = crate::Material::new(crate::library::Glass::default());
        let tile = |x: f32, count: usize| {
            let mut positions = Vec::with_capacity(3 * count);
            for j in 0..count {
                let y = j as f32 * 2. / count as f32 - 1.;
                positions.extend([
                    Vec3::new(x, y, -2.),
                    Vec3::new(x, y + 1.5 / count as f32, -2.),
                    Vec3::new(x + 0.055, y, -2.),
                ]);
            }
            Mesh::single(Surface { positions, material: Some(material.clone()), ..Default::default() })
        };
        let mut rows = Vec::new();
        for i in 0..32 {
            let x = i as f32 / 16. - 1.;
            let old = tile(x, 1)?;
            let n = if i < 16 { 512 } else { 2048 };
            rows.push((scene.add(old.clone()), old, tile(x, n)?, n as u64 * 3 * 48));
        }
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        for (id, _, mesh, _) in &rows {
            scene[*id].content = crate::Content::Mesh(mesh.clone());
        }
        let mut done = vec![false; rows.len()];
        let list = |r: &Renderer| -> Result<Vec<_>> {
            let b = &r.last()?.batch;
            Ok(b.instances.iter().map(|o| (o.id, b.meshes[o.mesh].key())).collect())
        };
        for i in 0..500 {
            view.camera.origin[0] = -((4 - i.min(4)) as f64) * 0.25;
            r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            let shown = list(&r)?;
            assert_eq!(shown.len(), rows.len());
            let (mut new_buffers, mut bytes, mut total) = (0, 0, 0);
            for (((id, old, mesh, size), active), (node, key)) in rows.iter().zip(&mut done).zip(shown) {
                assert_eq!(*id, node);
                if key == mesh.key() {
                    if !*active {
                        // One surface, one packed buffer, one worker result.
                        new_buffers += 1;
                        bytes += size;
                        *active = true;
                    }
                    total += size;
                } else {
                    assert!(!*active);
                    assert_eq!(key, old.key());
                    total += 3 * 48;
                }
            }
            assert!(new_buffers <= 8 && bytes <= 2 * 1024 * 1024);
            assert_eq!(r.mesh_bytes(), total);
            if done.iter().all(|v| *v) {
                break;
            }
        }
        assert!(done.iter().all(|v| *v));
        assert_eq!(r.view_allocations(), 1);
        let mut full = renderer(&gpu)?;
        full.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_eq!(list(&r)?, list(&full)?);
        let image = r.read_back(&gpu)?;
        assert!(image.chunks_exact(4).any(|pixel| pixel != &image[..4]));
        assert_eq!(image, full.read_back(&gpu)?);
        Ok(())
    }

    #[test]
    fn moving_copies_keep_local_rows_when_a_tile_arrives() -> Result<()> {
        use crate::{Instance, MultiMesh};
        use agentengine_core::Vec3;
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut r = renderer(&gpu)?;
        let mut scene = Scene::new();
        let view = View::default();
        let mesh = Mesh::single(Surface {
            positions: vec![Vec3::new(-1., -1., -2.), Vec3::new(0., 1., -2.), Vec3::new(1., -1., -2.)],
            material: Some(crate::Material::new(crate::library::Glass::default())),
            ..Default::default()
        })?;
        let mut ids = vec![];
        for i in 0..32 {
            let id = scene.add(MultiMesh::new(mesh.clone(), vec![Instance::default()]));
            scene[id].transform.origin.x = (i + 1) as f32;
            ids.push(id);
        }
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        for &id in &ids {
            scene[id].transform.origin.x -= 1.;
        }
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        let before = r.read_back(&gpu)?;
        let tile = scene.add(mesh);
        scene[tile].transform.origin.x = -100.;
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_eq!(r.rebuilds(), 2);
        assert_eq!(r.read_back(&gpu)?, before);
        assert!(r.last()?.world.items.iter().all(|i| !i.baked));
        Ok(())
    }

    #[test]
    fn removing_a_shader_keeps_the_other_parameter_table() -> Result<()> {
        use crate::library::Unshaded;
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut r = renderer(&gpu)?;
        let mut scene = Scene::new();
        let view = View::default();
        let tile = |m| {
            Mesh::single(Surface {
                positions: vec![
                    agentengine_core::Vec3::ZERO,
                    agentengine_core::Vec3::UP,
                    agentengine_core::Vec3::RIGHT,
                ],
                material: Some(m),
                ..Default::default()
            })
        };
        let first = scene.add(tile(crate::Material::new(crate::library::Glass::default()))?);
        let patch = crate::Material::new(Unshaded::default());
        scene.add(tile(patch)?);
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        let groups = r.last()?.materials.groups.clone();
        assert_eq!(groups.len(), 2);
        scene.remove(first);
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_eq!(r.last()?.materials.groups, groups[1..]);
        assert_eq!(r.last()?.materials.bound[0].as_ref().unwrap().group, 0);
        scene.add(tile(crate::Material::new(Unshaded::default()))?);
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_ne!(r.last()?.materials.groups, groups[1..]);
        Ok(())
    }

    #[test]
    fn sleeping_mesh_outlives_its_cache_key() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut r = renderer(&gpu)?;
        let mut scene = Scene::new();
        let mut graph = Graph::new(&gpu, 0)?;
        let view = View::default();
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        let mesh = Mesh::single(Surface {
            positions: vec![agentengine_core::Vec3::ZERO, agentengine_core::Vec3::UP, agentengine_core::Vec3::RIGHT],
            ..Default::default()
        })?;
        let id = scene.add(mesh.clone());
        scene[id].range = Some(Visibility::NEVER);
        for _ in 0..100 {
            r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            if !r.slots[0].kept.is_empty() {
                break;
            }
        }
        assert!(!r.slots[0].kept.is_empty());
        scene.remove(id);
        assert!(mesh.shared(), "cache still holds geometry without the mesh");
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert!(!mesh.shared());
        Ok(())
    }
}

#[cfg(test)]
mod walk;
