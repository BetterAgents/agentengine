//! Reconstruct linear light after transparency and motion, before the lens.
mod display;
mod fsr;
mod select;
mod world;
pub(super) use world::maps;

use super::{Gpu, Graph, ScenePass, View, materials};
use crate::{Method, Temporal};
use agentengine_core::{Fault, Result};
use agentengine_gpu::wgpu::*;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    render: [u32; 2],
    display: [u32; 2],
}

impl Size {
    fn check(self, limit: u32) -> Result<()> {
        let [w, h] = self.render;
        let [x, y] = self.display;
        if w.min(h) == 0
            || w > x
            || h >= y
            || x.max(y) > limit
            || (u64::from(w) * u64::from(y)).abs_diff(u64::from(h) * u64::from(x)) > u64::from(y)
        {
            return Err(Fault::new(format!("Cannot upscale {w} by {h} to {x} by {y}")).fix(format!(
                "Give a smaller scene with the display's aspect ratio and at most {limit} pixels per side"
            )));
        }
        Ok(())
    }

    /// Eight for each display pixel that one of the scene covers.
    fn phases(self) -> u32 {
        let ratio = self.display[0] as f32 / self.render[0] as f32;
        (8. * ratio * ratio) as u32
    }
}

impl Temporal {
    pub(super) fn check(&self, gpu: &Gpu, quality: &super::Quality, env: &crate::Environment) -> Result<()> {
        if quality.samples != 1 || env.mirror.is_some() {
            return Err(Fault::new("Temporal upscaling needs a single-sampled main view")
                .fix("Set Quality.samples to 1 and disable temporal for reflections"));
        }
        Size { render: quality.size, display: self.output }.check(gpu.device.limits().max_texture_dimension_2d)
    }
}

/// The digits of a whole number behind the point, in reverse.
fn halton(mut n: u32, base: u32) -> f32 {
    let (mut part, mut sum) = (1., 0.);
    while n > 0 {
        part /= base as f32;
        sum += part * (n % base) as f32;
        n /= base;
    }
    sum
}

/// Geometry displacement in render pixels, positive right and down. The sample
/// at the centre of pixel p represents the unshifted scene at p + 0.5 - jitter.
fn jitter(input: [u32; 2], output: [u32; 2], index: u32) -> [f32; 2] {
    if input[0] == 0 || output[0] < input[0] {
        return [0.; 2];
    }
    let n = index % Size { render: input, display: output }.phases().max(1) + 1;
    [2, 3].map(|base| 0.5 - halton(n, base))
}

#[derive(Clone, PartialEq, Eq)]
struct Sources {
    color: TextureView,
    depth: TextureView,
    vectors: TextureView,
    reactive: TextureView,
    blend: TextureView,
}

struct Picture<'a> {
    sources: &'a Sources,
    jitter: [f32; 2],
    exposure: f32,
    seconds: f32,
    /// Zero when nothing has been presented since a cut. Only motion advances it.
    index: u32,
    depth_to_view: [f32; 4],
}

impl Picture<'_> {
    fn check(&self, size: Size) -> Result<()> {
        use TextureFormat::*;
        let input = self.sources;
        for (name, view, format) in [
            ("colour", &input.color, Rgba16Float),
            ("depth", &input.depth, R32Float),
            ("motion", &input.vectors, Rg16Float),
            ("reactivity", &input.reactive, R8Unorm),
            ("blend", &input.blend, R8Unorm),
        ] {
            let t = view.texture();
            if t.format() != format
                || [t.width(), t.height()] != size.render
                || t.dimension() != TextureDimension::D2
                || t.depth_or_array_layers() != 1
                || t.mip_level_count() != 1
                || t.sample_count() != 1
                || !t.usage().contains(TextureUsages::TEXTURE_BINDING)
            {
                return Err(Fault::new(format!("Invalid {name} input for temporal upscaling"))
                    .fix(format!("Use a single-sampled {format:?} texture at scene size with one layer and mip")));
            }
        }
        if !self.exposure.is_finite()
            || self.exposure <= 0.
            || !self.seconds.is_finite()
            || self.seconds < 0.
            || !self.jitter.iter().all(|v| v.abs() <= 0.5)
            || !self.depth_to_view.iter().all(|v| v.is_finite())
        {
            return Err(Fault::new("Invalid temporal camera input").fix(
                "Use finite projection, positive exposure, nonnegative seconds and at most half a pixel of jitter",
            ));
        }
        Ok(())
    }
}

fn texture(
    gpu: &Gpu,
    label: &str,
    [width, height]: [u32; 2],
    format: TextureFormat,
    extra: TextureUsages,
) -> TextureView {
    let size = Extent3d { width, height, depth_or_array_layers: 1 };
    agentengine_gpu::texture(&gpu.device, label, size, format, 1, TextureUsages::TEXTURE_BINDING | extra)
        .create_view(&Default::default())
}

/// What the last recorded view actually used. The count starts at one after a reset
/// and stays there without a method: then the picture is only enlarged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpscaleReport {
    pub requested: Method,
    pub used: Option<Method>,
    pub render: [u32; 2],
    pub display: [u32; 2],
    pub samples: u32,
}

/// Only pipelines live across views. Each target has its own history and bindings.
#[derive(Default)]
pub(super) struct Pool {
    /// Or why this card cannot run them. Nothing until a view asks for FSR.
    fsr: Option<Result<Arc<fsr::Kernels>>>,
    resolve: Vec<(TextureFormat, RenderPipeline)>,
}

impl Pool {
    pub(super) fn count(&self) -> usize {
        self.resolve.len() + self.fsr.iter().flatten().map(|k| k.count()).sum::<usize>()
    }

    pub(super) fn prepare(&mut self, gpu: &Gpu, method: Method, format: TextureFormat, sealed: bool) -> Result<()> {
        if method == Method::Fsr && self.fsr.is_none() && !sealed {
            self.fsr = Some(match fsr::Kernels::refusal(&gpu.device.limits()) {
                Some(fault) => Err(fault),
                None => Ok(Arc::new(fsr::Kernels::load(gpu)?)),
            });
        }
        if self.resolve.iter().any(|(f, _)| *f == format) {
            return Ok(());
        }
        if sealed {
            return Err(Fault::new(format!("Temporal upscaling was not prepared for {format:?}"))
                .fix("Call Renderer::prepare_temporal before finish_loading, or set sky.upscale to off"));
        }
        self.resolve.push((format, display::pipeline(gpu, format)?));
        Ok(())
    }
}

pub(super) struct Reconstruction {
    size: Size,
    selection: select::Selection,
    resolve: display::Resolve,
    pub(super) screen: Vec<TextureView>,
    pub(super) depth: TextureView,
    pub(super) half: TextureView,
    pub(super) veils: TextureView,
    pub(super) behind: TextureView,
    pub(super) report: Option<UpscaleReport>,
}

impl Reconstruction {
    pub(super) fn new(
        gpu: &Gpu,
        pool: &Pool,
        method: Method,
        render: [u32; 2],
        screen: Vec<TextureView>,
        half: TextureView,
        sealed: bool,
    ) -> Result<Box<Self>> {
        use TextureUsages as U;
        let t = screen[0].texture();
        let format = t.format();
        let display = [t.width(), t.height()];
        let size = Size { render, display };
        let (_, pipeline) = pool.resolve.iter().find(|(f, _)| *f == format).expect("prepared this format");
        let selection = select::Selection::new(gpu, pool, size, method, sealed)?;
        let resolve = display::Resolve::new(gpu, pipeline.clone());
        let depth = texture(gpu, "display depth", display, materials::DEPTH, U::RENDER_ATTACHMENT);
        let behind = texture(gpu, "shutter", display, format, U::RENDER_ATTACHMENT | U::COPY_SRC);
        let [width, height] = display.map(|n| n.div_ceil(2));
        let veils = agentengine_gpu::texture(
            &gpu.device,
            "veil depth",
            Extent3d { width, height, depth_or_array_layers: 1 },
            materials::DEPTH,
            1,
            U::RENDER_ATTACHMENT | U::TRANSIENT_ATTACHMENT,
        )
        .create_view(&Default::default());
        Ok(Box::new(Self { size, selection, resolve, screen, depth, half, veils, behind, report: None }))
    }

    pub(super) fn warning(&mut self) -> Option<Fault> {
        self.selection.warning.take()
    }
}

impl ScenePass {
    /// A picture that is only enlarged stands still.
    pub(super) fn shift(&self, output: [u32; 2], index: u32) -> [f32; 2] {
        match &self.temporal {
            Some(t) if t.selection.used().is_none() => [0.; 2],
            _ => jitter(self.quality.size, output, index),
        }
    }
    pub(super) fn display_size(&self) -> [u32; 2] {
        self.temporal.as_ref().map_or(self.quality.size, |t| t.size.display)
    }
    pub(super) fn display(&self) -> &[TextureView] {
        self.temporal.as_ref().map_or(&self.screen, |t| &t.screen)
    }
    pub(super) fn post_depth(&self) -> &TextureView {
        self.temporal.as_ref().map_or(&self.depth, |t| &t.depth)
    }
    pub(super) fn post_half(&self) -> &TextureView {
        self.temporal.as_ref().map_or(&self.half, |t| &t.half)
    }
    pub(super) fn post_behind(&self) -> &TextureView {
        self.temporal.as_ref().map_or(&self.behind, |t| &t.behind)
    }
    pub(super) fn post_veils(&self) -> &TextureView {
        self.temporal.as_ref().map_or(&self.early[1], |t| &t.veils)
    }

    pub(super) fn step_temporal(&mut self, gpu: &Gpu, graph: &mut Graph, view: &View) -> Result<()> {
        let Some(Temporal { method, seconds, .. }) = self.batch.environment.temporal else {
            return Ok(());
        };
        let inputs = self.motion_inputs().ok_or_else(|| {
            Fault::new("No motion inputs for temporal upscaling")
                .fix("Prepare a single-sampled temporal view before recording it")
        })?;
        let sources = Sources {
            color: inputs.color.clone(),
            depth: inputs.depth.clone(),
            vectors: inputs.vectors.clone(),
            reactive: inputs.reactive.clone(),
            blend: inputs.blend.clone(),
        };
        let (n, f) = (view.near, view.far);
        let [a, b] = if view.parallel { [f, n - f] } else { [-n / (f - n), n * f / (f - n)] };
        let picture = Picture {
            sources: &sources,
            jitter: inputs.jitter,
            exposure: inputs.exposure,
            seconds,
            index: if inputs.reset { 0 } else { inputs.index },
            depth_to_view: [a, b, view.width, view.height].map(|x| x as f32),
        };
        let store_depth = self.lens_depth();
        let t = self.temporal.as_mut().expect("prepared temporal scene");
        picture.check(t.size)?;
        let image = t.selection.record(gpu, graph, &picture)?;
        let used = t.selection.used();
        t.resolve.draw(gpu, graph, &picture, (&image, used), &t.screen[0], &t.depth, store_depth);
        t.report = Some(UpscaleReport {
            requested: method,
            used,
            render: t.size.render,
            display: t.size.display,
            samples: if used.is_some() { picture.index.saturating_add(1) } else { 1 },
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
