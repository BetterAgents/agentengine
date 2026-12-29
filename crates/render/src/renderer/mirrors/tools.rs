//! Only a target with rooms asks for these pipelines. The capture uses the plain light
//! layout, so it can never read the cube array it helps to make.
use super::super::{
    Gpu, Layouts, Result,
    materials::{DEPTH, Kind, depth_state},
    passes::{Recipe, exits},
};
use crate::{Cull, Pass};
use agentengine_core::jobs;
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};
use std::{collections::HashMap, path::Path};

pub(super) const PACKED: TextureFormat = TextureFormat::Rgba32Float;
pub(super) const NEAR: f64 = 0.0001;
pub(super) const FAR: f64 = 4000.;

#[derive(Clone)]
pub(in crate::renderer) struct Tools {
    pub mask: ComputePipeline,
    pub light: ComputePipeline,
    pub blur: ComputePipeline,
    pub text: u64,
    silent: ShaderModule,
    surfaces: HashMap<(u64, String), RenderPipeline>,
}

impl Tools {
    pub(in crate::renderer) fn count(&self) -> usize {
        3 + self.surfaces.len()
    }

    pub fn surface(&self, kind: &Kind) -> Option<&RenderPipeline> {
        self.surfaces.get(&(kind.number, kind.label.clone()))
    }

    pub(in crate::renderer) fn load(
        own: &mut Option<Box<Self>>,
        gpu: &Gpu,
        shaders: &Path,
        layouts: &Layouts,
        kinds: &[Kind],
    ) -> Result<()> {
        if own.is_none() {
            *own = Some(Box::new(Self::new(gpu, shaders)?));
        }
        let tools = own.as_mut().expect("made above");
        let mut missing = vec![];
        for kind in kinds.iter().filter(|k| k.state.pass == Pass::Opaque) {
            let key = (kind.number, kind.label.clone());
            if tools.surfaces.contains_key(&key) || missing.iter().any(|(known, _)| *known == key) {
                continue;
            }
            let tells = !kind.state.reads_scene && !kind.state.early && exits(kind, true);
            let both = kind.state.cull == Cull::None;
            let mut constants = kind.constants.clone();
            if tells {
                constants.push(("SURFACE_PASS".to_owned(), if both { 34. } else { 32. }));
            }
            let groups = [Some(&layouts.frame), Some(&kind.layout), Some(&layouts.light)];
            let layout = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("room surfaces"),
                bind_group_layouts: &groups,
                immediate_size: 0,
            });
            let recipe = Recipe {
                layout,
                module: kind.module.clone(),
                constants,
                pixel: (!tells).then(|| (tools.silent.clone(), if both { "either" } else { "fs" })),
                cull: None,
                depth: depth_state(DEPTH, true, true),
                target: PACKED.into(),
            };
            missing.push((key, recipe));
        }
        let made = jobs::map(&missing, |(_, recipe)| {
            gpu.count_pipeline();
            recipe.build(gpu)
        });
        gpu.check()?;
        tools.surfaces.extend(missing.into_iter().map(|(key, _)| key).zip(made));
        Ok(())
    }

    fn new(gpu: &Gpu, shaders: &Path) -> Result<Self> {
        let file = shaders.join("mirror_light.wgsl");
        let mut list = Pipelines::default();
        for name in ["mask", "light", "blur"] {
            list.declare(name, &file, move |device, module, cache| {
                Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some("rooms"),
                    layout: None,
                    module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache,
                }))
            })?;
        }
        list.load(gpu)?;
        let find = |name| -> Result<_> {
            let Pipeline::Compute(pipeline) = list.get(name)? else { unreachable!() };
            Ok(pipeline.clone())
        };
        // An opaque shader without surface_exit still closes the room.
        let source = format!(
            "fn surface(at: vec4f, front: bool) -> vec4f {{
                let depth = {:?} / (at.z * {:?} + {NEAR:?});
                return vec4f(0.0, 0.0, 0.0, f32(pack2x16float(vec2f(select(-depth, depth, front), 0.0))));
            }}
            @fragment fn fs(@builtin(position) at: vec4f, @builtin(front_facing) front: bool) -> @location(0) vec4f {{
                return surface(at, front);
            }}
            @fragment fn either(@builtin(position) at: vec4f) -> @location(0) vec4f {{
                return surface(at, true);
            }}",
            NEAR * FAR,
            FAR - NEAR
        );
        let silent = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("opaque room depth"),
            source: ShaderSource::Wgsl(source.into()),
        });
        let text = super::super::probes::hash(agentengine_gpu::compose(&file)?.as_bytes());
        Ok(Self {
            mask: find("mask")?,
            light: find("light")?,
            blur: find("blur")?,
            text,
            silent,
            surfaces: HashMap::new(),
        })
    }
}
