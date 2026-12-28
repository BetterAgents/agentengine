//! Prepare only the passes a view asks for. Motion needs its pipelines before the first thing moves.
use super::super::{Gpu, Needed, Programs, Result, TargetKey, holds_light, needed};
use crate::Environment;
use agentengine_core::Fault;
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};
use std::{path::Path, sync::Arc};

#[derive(Clone, Default)]
pub struct Made(Vec<(Needed, Arc<Tools>)>);

#[derive(Clone, Default)]
pub struct Tools {
    pub focus: Option<ComputePipeline>,
    pub exposure: Option<(ComputePipeline, RenderPipeline)>,
    pub motion: Option<(RenderPipeline, ComputePipeline, RenderPipeline)>,
}

#[derive(Default)]
struct Wants {
    focus: bool,
    exposure: bool,
    motion: bool,
}

impl Wants {
    fn any(&self) -> bool {
        self.focus || self.exposure || self.motion
    }
    fn include(&mut self, tools: &Tools) {
        self.focus |= tools.focus.is_some();
        self.exposure |= tools.exposure.is_some();
        self.motion |= tools.motion.is_some();
    }
}

impl Made {
    pub fn count(&self) -> usize {
        self.0
            .iter()
            .map(|(_, t)| {
                usize::from(t.focus.is_some())
                    + 2 * usize::from(t.exposure.is_some())
                    + 3 * usize::from(t.motion.is_some())
            })
            .sum()
    }
    pub fn install(&mut self, compiled: Self) {
        for (key, added) in compiled.0 {
            if let Some((_, there)) = self.0.iter_mut().find(|(k, _)| *k == key) {
                if !Arc::ptr_eq(there, &added) {
                    let t = Arc::make_mut(there);
                    t.focus = t.focus.take().or_else(|| added.focus.clone());
                    t.exposure = t.exposure.take().or_else(|| added.exposure.clone());
                    t.motion = t.motion.take().or_else(|| added.motion.clone());
                }
            } else {
                self.0.push((key, added));
            }
        }
    }
}

impl Programs {
    pub fn shutter(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        key: TargetKey,
        env: &Environment,
    ) -> Result<Option<Arc<Tools>>> {
        let want = Wants {
            focus: env.autofocus && env.focus.is_some(),
            exposure: env.auto_exposure,
            motion: env.motion.as_ref().is_some_and(|m| m.fraction > 0.),
        };
        self.prepare_camera(gpu, shaders, needed(key), want)
    }

    pub fn build_shutter(&mut self, gpu: &Gpu, shaders: &Path, key: TargetKey) -> Result<()> {
        let mut want = Wants::default();
        for ((_, format), tools) in &self.focus.shutter.0 {
            if *format == key.1 {
                want.include(tools);
            }
        }
        self.prepare_camera(gpu, shaders, needed(key), want)?;
        Ok(())
    }

    pub fn reload_shutter(&self, gpu: &Gpu, shaders: &Path, key: TargetKey, out: &mut Self) -> Result<()> {
        if let Some((key, tools)) = self.focus.shutter.0.iter().find(|(k, _)| *k == needed(key)) {
            let mut want = Wants::default();
            want.include(tools);
            out.prepare_camera(gpu, shaders, *key, want)?;
        }
        Ok(())
    }

    fn prepare_camera(
        &mut self,
        gpu: &Gpu,
        shaders: &Path,
        key: Needed,
        mut want: Wants,
    ) -> Result<Option<Arc<Tools>>> {
        if !want.any() {
            return Ok(None);
        }
        let known = &mut self.focus.shutter.0;
        let found = known.iter().position(|(k, _)| *k == key);
        if let Some(i) = found {
            let t = &known[i].1;
            want.focus &= t.focus.is_none();
            want.exposure &= t.exposure.is_none();
            want.motion &= t.motion.is_none();
            if !want.any() {
                return Ok(Some(t.clone()));
            }
        }
        if self.sealed {
            let effect = if want.focus {
                "autofocus"
            } else if want.exposure {
                "auto exposure"
            } else {
                "motion blur"
            };
            return Err(Fault::new(format!("Unloaded {effect} in play")).fix(format!(
                "Give a view with {effect} at this quality to Renderer::load or preload_with before finish_loading."
            )));
        }
        let tools = Tools::new(gpu, shaders, key, want)?;
        self.focus.shutter.install(Made(vec![(key, Arc::new(tools))]));
        Ok(self.focus.shutter.0.iter().find(|(k, _)| *k == key).map(|(_, t)| t.clone()))
    }
}

impl Tools {
    fn new(gpu: &Gpu, shaders: &Path, (single, format): Needed, wants: Wants) -> Result<Self> {
        let file = shaders.join(if single { "shutter_single.wgsl" } else { "shutter.wgsl" });
        let light = f64::from(u8::from(holds_light(format)));
        let mut list = Pipelines::default();
        let mut step = |name: &'static str, target: Option<TextureFormat>| {
            list.declare(name, &file, move |device, module, cache| {
                let constants = [("SCENE_LIGHT", light)];
                let compilation_options = PipelineCompilationOptions { constants: &constants, ..Default::default() };
                // Private entry points, each with its own bindings and no material layouts.
                let Some(format) = target else {
                    return Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                        label: Some(name),
                        layout: None,
                        module,
                        entry_point: Some(name),
                        compilation_options,
                        cache,
                    }));
                };
                let vertex = if name == "velocity" { "bounds" } else { "vs" };
                Pipeline::Render(device.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(name),
                    layout: None,
                    vertex: VertexState {
                        module,
                        entry_point: Some(vertex),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module,
                        entry_point: Some(name),
                        compilation_options,
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache,
                }))
            })
        };
        if wants.focus {
            step("autofocus", None)?;
        }
        if wants.exposure {
            step("meter", None)?;
            step("expose", Some(format))?;
        }
        if wants.motion {
            step("velocity", Some(TextureFormat::Rgba16Float))?;
            step("longest", None)?;
            step("streak", Some(format))?;
        }
        list.load(gpu)?;
        let compute = |name| match list.get(name)? {
            Pipeline::Compute(p) => Ok::<_, Fault>(p.clone()),
            Pipeline::Render(_) => unreachable!(),
        };
        let draw = |name| match list.get(name)? {
            Pipeline::Render(p) => Ok::<_, Fault>(p.clone()),
            Pipeline::Compute(_) => unreachable!(),
        };
        Ok(Self {
            focus: if wants.focus { Some(compute("autofocus")?) } else { None },
            exposure: if wants.exposure { Some((compute("meter")?, draw("expose")?)) } else { None },
            motion: if wants.motion { Some((draw("velocity")?, compute("longest")?, draw("streak")?)) } else { None },
        })
    }
}
