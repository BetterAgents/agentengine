//! Draw marked solids at exactly their first depth, using a copy of the finished solid picture.
use super::{
    Batch, Call, Gpu, Graph, Materials, Plan, Renderer, Result, ScenePass, at, depth,
    device::Resources,
    materials::{self, Extra, Kind},
    target, triangles,
};
use crate::{Blend, Depth, Environment, Pass};
use agentengine_core::Fault;
use agentengine_gpu::wgpu::*;

/// The work recorded for screen reflections in one view. GPU times are in `polish` and `polish blur`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PolishReport {
    /// Additional material draws, including indirect draws.
    pub draws: usize,
    /// Additional triangles of the direct draws. Indirect counts only come back on request.
    pub triangles: u64,
    /// Number of levels in the solid picture, including the original.
    pub levels: u32,
    /// Whether to search at single-pixel intervals near a surface.
    pub fine: bool,
}

impl Renderer {
    /// Screen reflections of the last recorded view, if a visible solid requested them.
    pub fn polish(&self) -> Option<PolishReport> {
        Some(self.last().ok()?.polished()?.report)
    }
}

pub(super) fn quality(env: &Environment) -> Option<bool> {
    env.mirrors.as_ref().filter(|m| m.screen && env.mirror.is_none()).map(|m| m.fine)
}

pub(super) fn extra(first: Extra, fine: bool) -> Extra {
    // Only the first drawing writes motion. The same reflection serves both views.
    Extra { motion: false, polish: true, polish_fine: fine, ..first }
}

/// A preloaded scene can also contain walls visible only to a room. Only the camera needs a second draw.
pub(super) fn marked(batch: &Batch, layers: u32) -> impl Iterator<Item = &crate::Material> {
    let mut visible = vec![false; batch.materials.len()];
    for object in batch.instances.iter().filter(|o| o.layers & layers != 0) {
        for &index in object.materials.iter().flatten() {
            visible[index] = true;
        }
    }
    batch.materials.iter().zip(visible).filter_map(|(m, visible)| (visible && m.polish).then_some(m))
}

pub(super) fn eligible(kind: &Kind) -> bool {
    let s = &kind.state;
    // Every surface has POLISH, and those that trace also have the other one.
    s.pass == Pass::Opaque
        && s.depth == Depth::Write
        && s.blend == Blend::None
        && !s.unshaded
        && !s.early
        && kind.module.overrides.iter().any(|(_, o)| o.name.as_deref() == Some("POLISH_FINE"))
}

struct Second {
    color: RenderPipeline,
    plain: Option<RenderPipeline>,
}

/// The nearest depth in blocks of 2, 4, 8 and more pixels, to tell what a blurred level of the picture has in it.
#[derive(Clone)]
struct Nearest {
    group: BindGroup,
    /// Each level with what it is made from.
    levels: Vec<(TextureView, BindGroup)>,
}

pub(super) struct Picture {
    /// Indexed like the first drawing. The second target has fewer shaders, in a different order.
    pipelines: Vec<Option<Second>>,
    nearest: Nearest,
    calls: Vec<usize>,
    pub(super) report: PolishReport,
}

impl Picture {
    fn pipeline(&self, call: &Call) -> Option<&RenderPipeline> {
        let second = self.pipelines.get(call.kind)?.as_ref()?;
        Some(second.plain.as_ref().filter(|_| call.plain).unwrap_or(&second.color))
    }
}

impl ScenePass {
    /// Both keys keep invariant vertex positions. Share the material rows, draws and vertex buffers.
    pub(super) fn prepare_polish(
        &self,
        gpu: &Gpu,
        cache: &mut Resources,
        batch: &Batch,
        materials: &Materials,
    ) -> Result<Option<Box<Picture>>> {
        let env = &batch.environment;
        let Some(fine) = quality(env) else { return Ok(None) };
        let mut bases = batch
            .materials
            .iter()
            .zip(&materials.bound)
            .filter_map(|(material, bound)| {
                let base = bound.as_ref()?.base;
                (material.polish && eligible(&materials.kinds[base])).then_some(base)
            })
            .collect::<Vec<_>>();
        if bases.is_empty() {
            return Ok(None);
        }
        bases.sort_unstable();
        bases.dedup();
        let (samples, format, first) = materials::target(&self.quality, env);
        let key = (samples, format, extra(first, fine));
        if !cache.programs.sealed {
            let requested = bases
                .iter()
                .map(|&i| {
                    let kind = &materials.kinds[i];
                    (kind.name.as_str(), kind.constants.clone())
                })
                .collect::<Vec<_>>();
            cache.programs.ensure(gpu, &cache.shaders, &cache.layouts, key, &requested)?;
        }
        let loaded = cache.programs.loaded.get(&key);
        let missing = |name: &str| {
            Fault::new(format!("Unloaded screen reflection for shader `{name}`"))
                .fix("Load a scene with this material's polish on and the same screen and fine settings before finish_loading")
        };
        let mut pipelines = (0..materials.kinds.len()).map(|_| None).collect::<Vec<_>>();
        for base in bases {
            let Kind { name, constants, state, .. } = &materials.kinds[base];
            // As in the first drawing, take the general pipelines where nobody loaded these constants. A later
            // cell can polish what was only there without polish. The vertices are invariant in all of them.
            let known = loaded.and_then(|l| Some((l, l.base(name, constants).ok()?)));
            let (loaded, first) = known.ok_or_else(|| missing(name))?;
            // General, each parameter variant and each set of optional fields. A different
            // selection can become current after an edit, even when the renderer is sealed.
            let range = base..=base + state.variants.len() + state.defines.len();
            for (slot, j) in pipelines[range].iter_mut().zip(first..) {
                let color = loaded.color[j].clone().ok_or_else(|| missing(name))?;
                *slot = Some(Second { color, plain: loaded.plain[j].clone() });
            }
        }
        let nearest = match &self.polish {
            Some(previous) => previous.nearest.clone(),
            None => self.nearest(gpu, cache)?,
        };
        Ok(Some(Box::new(Picture { pipelines, nearest, calls: Vec::new(), report: PolishReport::default() })))
    }

    fn nearest(&self, gpu: &Gpu, cache: &Resources) -> Result<Nearest> {
        let size = self.behind_depth.texture().size();
        let half = Extent3d { width: (size.width / 2).max(1), height: (size.height / 2).max(1), ..size };
        // The shader asks two levels above the one of the picture.
        let count = half.max_mips(TextureDimension::D2).min(self.screen.len() as u32 + 1);
        let blocks = gpu.device.create_texture(&TextureDescriptor {
            label: Some("nearest depth"),
            size: half,
            mip_level_count: count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut source = self.behind_depth.clone();
        let mut levels = Vec::new();
        for base_mip_level in 0..count {
            let one = TextureViewDescriptor { base_mip_level, mip_level_count: Some(1), ..Default::default() };
            let view = blocks.create_view(&one);
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("nearest depth"),
                layout: &cache.layouts.nearest,
                entries: &[at(0, &source)],
            });
            levels.push((view.clone(), group));
            source = view;
        }
        // The screen pyramid is free until transparency is resolved. While we read it we write
        // only to the multisampled colour and its separate resolve, or directly to that resolve.
        let pyramid = self.screen[0].texture().create_view(&Default::default());
        // The slot of the ray mirror is unused. Reuse the ordinary one-texel binding.
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("solid picture for polished surfaces"),
            layout: &cache.layouts.polish,
            entries: &[
                at(2, &self.white),
                at(3, &pyramid),
                at(4, &self.behind_depth),
                at(5, &blocks.create_view(&Default::default())),
            ],
        });
        gpu.check()?;
        Ok(Nearest { group, levels })
    }

    pub(super) fn select_polish(&mut self, plan: &Plan) {
        let Some(picture) = &mut self.polish else { return };
        picture.calls.clear();
        if self.skip.as_deref() == Some("polish") || self.batch.environment.background_energy <= 0. {
            return;
        }
        let mut report = PolishReport {
            levels: self.screen.len() as u32,
            fine: quality(&self.batch.environment) == Some(true),
            ..Default::default()
        };
        for (i, call) in plan.opaque.iter().enumerate() {
            if call.polish && picture.pipeline(call).is_some() {
                picture.calls.push(i);
                report.draws += 1;
                if call.commands.is_empty() {
                    report.triangles += triangles(std::slice::from_ref(call));
                } else {
                    self.world.issued(call);
                }
            }
        }
        picture.report = report;
    }

    pub(super) fn polished(&self) -> Option<&Picture> {
        self.polish.as_deref().filter(|picture| !picture.calls.is_empty())
    }

    pub(super) fn step_polish(&self, graph: &mut Graph, plan: &Plan) {
        let Some(picture) = self.polished() else { return };
        if self.quality.samples == 1 {
            graph.encoder.copy_texture_to_texture(
                self.behind.texture().as_image_copy(),
                self.screen[0].texture().as_image_copy(),
                self.behind.texture().size(),
            );
        }
        for (view, group) in self.screen[1..].iter().zip(&self.blur_groups) {
            let mut pass = graph.render("polish blur", &[Some(target(view, LoadOp::Clear(Color::BLACK)))], None);
            pass.set_pipeline(&self.materials.blur);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        for (view, group) in &picture.nearest.levels {
            let mut pass = graph.render("polish blur", &[Some(target(view, LoadOp::Clear(Color::BLACK)))], None);
            pass.set_pipeline(&self.materials.nearest);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        let attachment = if self.quality.samples == 1 {
            target(&self.behind, LoadOp::Load)
        } else {
            RenderPassColorAttachment { resolve_target: Some(&self.behind), ..target(&self.color, LoadOp::Load) }
        };
        let depth = depth(&self.depth, LoadOp::Load, StoreOp::Store);
        let mut pass = graph.render("polish", &[Some(attachment)], Some(depth));
        self.shared(&mut pass);
        pass.set_bind_group(3, &picture.nearest.group, &[]);
        for &i in &picture.calls {
            let call = &plan.opaque[i];
            let Some(pipeline) = picture.pipeline(call) else { continue };
            pass.set_pipeline(pipeline);
            self.material(&mut pass, call);
            self.world.bind(&mut pass, call.page);
            self.issue(&mut pass, call);
        }
    }
}
