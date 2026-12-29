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
use sp_fidelity::fsr2::{ffx_fsr2_get_jitter_offset, ffx_fsr2_get_jitter_phase_count};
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

    fn phases(self) -> i32 {
        ffx_fsr2_get_jitter_phase_count(self.render[0] as i32, self.display[0] as i32)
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

/// Geometry displacement in render pixels, positive right and down. The sample
/// at the centre of pixel p represents the unshifted scene at p + 0.5 - jitter.
pub(super) fn jitter(input: [u32; 2], output: [u32; 2], index: u32) -> [f32; 2] {
    if input[0] == 0 || output[0] < input[0] {
        return [0.; 2];
    }
    let phases = Size { render: input, display: output }.phases().max(1);
    let (x, y) = ffx_fsr2_get_jitter_offset((index % phases as u32) as i32, phases).unwrap_or_default();
    [-x, -y]
}

#[derive(Clone, PartialEq, Eq)]
struct Sources {
    color: TextureView,
    depth: TextureView,
    vectors: TextureView,
    reactive: TextureView,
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

/// What the last recorded view actually used. The count starts at one after a reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpscaleReport {
    pub requested: Method,
    pub used: Method,
    pub render: [u32; 2],
    pub display: [u32; 2],
    pub samples: u32,
}

/// Only pipelines live across views. Each target has its own history and bindings.
#[derive(Default)]
pub(super) struct Pool {
    kernels: Option<Arc<fsr::Kernels>>,
    resolve: Vec<(TextureFormat, RenderPipeline)>,
}

impl Pool {
    pub(super) fn count(&self) -> usize {
        self.resolve.len() + self.kernels.as_ref().map_or(0, |k| k.count())
    }

    pub(super) fn prepare(&mut self, gpu: &Gpu, format: TextureFormat, sealed: bool) -> Result<()> {
        if self.resolve.iter().any(|(f, _)| *f == format) {
            return Ok(());
        }
        if sealed {
            return Err(Fault::new(format!("Temporal upscaling was not prepared for {format:?}"))
                .fix("Call Renderer::prepare_temporal before finish_loading, or set sky.upscale to off"));
        }
        if self.kernels.is_none() {
            self.kernels = Some(Arc::new(fsr::Kernels::load(gpu)?));
        }
        self.resolve.push((format, display::pipeline(gpu, format)?));
        Ok(())
    }
}

pub(super) struct Reconstruction {
    size: Size,
    selection: select::Selection,
    fsr: fsr::Fsr,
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
    ) -> Result<Box<Self>> {
        use TextureUsages as U;
        let t = screen[0].texture();
        let format = t.format();
        let display = [t.width(), t.height()];
        let size = Size { render, display };
        let kernels = pool.kernels.as_ref().expect("prepared before allocating the view");
        let (_, pipeline) = pool.resolve.iter().find(|(f, _)| *f == format).expect("prepared this format");
        let fsr = fsr::Fsr::new(gpu, size, kernels.clone())?;
        let selection = select::Selection::new(gpu, size, method)?;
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
        Ok(Box::new(Self { size, selection, fsr, resolve, screen, depth, half, veils, behind, report: None }))
    }

    pub(super) fn warning(&mut self) -> Option<Fault> {
        self.selection.warning.take()
    }
}

impl ScenePass {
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
        };
        let (n, f) = (view.near, view.far);
        let [a, b] = if view.parallel { [f, n - f] } else { [-n / (f - n), n * f / (f - n)] };
        let mut picture = Picture {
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
        let image = match t.selection.record(gpu, graph, &mut picture)? {
            Some(image) => image,
            None => t.fsr.record(gpu, graph, &picture)?,
        };
        t.resolve.draw(gpu, graph, &picture, &image, &t.screen[0], &t.depth, store_depth);
        t.report = Some(UpscaleReport {
            requested: method,
            used: t.selection.used(),
            render: t.size.render,
            display: t.size.display,
            samples: picture.index.saturating_add(1),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
