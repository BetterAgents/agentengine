//! The screen function of a game over the whole picture, see `include/screen.wgsl` and [`Function`].
use super::{Gpu, Graph, OUTPUT, ScenePass, View, at, full_screen, materials::DEPTH, materials::Programs, target};
use crate::{Function, SCREEN_NUMBERS, Screen};
use agentengine_core::{Fault, Result, closest};
use agentengine_gpu::{Pipeline, Pipelines, wgpu::util::DeviceExt, wgpu::*};
use std::{path::Path, sync::Arc};

/// A prepared function.
struct Tool {
    function: Function,
    /// For a scene with one sample for each pixel and for one with several.
    draw: [RenderPipeline; 2],
}

/// Every screen function of a game, prepared. A scene has them in its [`Renderer`](super::Renderer), and only a flat
/// picture asks for these itself.
pub struct Screens {
    all: Vec<Tool>,
    /// As in `Tool::draw`.
    layouts: [BindGroupLayout; 2],
    linear: Sampler,
    /// Where there is no scene.
    empty: TextureView,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Numbers {
    numbers: [f32; SCREEN_NUMBERS],
    clip: [[f32; 4]; 4],
    inv_view: [[f32; 4]; 4],
    size: [f32; 2],
    corner: [f32; 2],
    extent: [f32; 2],
    time: f32,
    parallel: u32,
}
/// What the function sees besides the picture.
pub(super) struct Seen<'a> {
    depth: Option<(&'a TextureView, bool)>,
    clip: [[f32; 4]; 4],
    inv_view: [[f32; 4]; 4],
    parallel: bool,
}

impl Screens {
    /// Of these functions the ones for the whole picture, with the includes of this folder. None if there are none.
    pub fn new(gpu: &Gpu, shaders: &Path, functions: &[Function]) -> Result<Option<Self>> {
        if !functions.iter().any(Function::is_screen) {
            return Ok(None);
        }
        let entry = |binding, ty| BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty, count: None };
        let picture = |sample_type, multisampled| BindingType::Texture {
            sample_type,
            view_dimension: TextureViewDimension::D2,
            multisampled,
        };
        let uniform =
            BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let layouts = [false, true].map(|sampled| {
            gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("screen function"),
                entries: &[
                    entry(0, uniform),
                    entry(1, picture(TextureSampleType::Float { filterable: true }, false)),
                    entry(2, BindingType::Sampler(SamplerBindingType::Filtering)),
                    entry(3, picture(TextureSampleType::Depth, sampled)),
                ],
            })
        });
        let mut all = Vec::new();
        let mut list = Pipelines::default();
        for function in functions.iter().filter(|function| function.is_screen()) {
            for (sampled, layout) in layouts.iter().enumerate() {
                let layout = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("screen function"),
                    bind_group_layouts: &[Some(layout)],
                    immediate_size: 0,
                });
                let module = gpu.module(function.name(), function.over(shaders, sampled == 1)?);
                let name = format!("{}/{sampled}", function.name());
                list.declare_prepared(&name, function.file(), &module, move |device, module, cache| {
                    full_screen(device, module, cache, &layout, "fs", OUTPUT, &[])
                })?;
            }
        }
        list.load(gpu)?;
        for function in functions.iter().filter(|function| function.is_screen()) {
            let get = |sampled: usize| match list.get(&format!("{}/{sampled}", function.name())) {
                Ok(Pipeline::Render(pipeline)) => Ok(pipeline.clone()),
                Ok(Pipeline::Compute(_)) => unreachable!(),
                Err(fault) => Err(fault),
            };
            all.push(Tool { function: function.clone(), draw: [get(0)?, get(1)?] });
        }
        let size = Extent3d { width: 1, height: 1, depth_or_array_layers: 1 };
        // New textures are zero, which is the sky.
        let usage = TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        let empty = agentengine_gpu::texture(&gpu.device, "no depth", size, DEPTH, 1, usage);
        let linear = super::sampler(&gpu.device, true, false, false, 1);
        Ok(Some(Self { all, layouts, linear, empty: empty.create_view(&Default::default()) }))
    }
    fn get(&self, name: &str) -> Option<&Tool> {
        self.all.iter().find(|tool| tool.function.name() == name)
    }
    pub(super) fn count(&self) -> usize {
        2 * self.all.len()
    }
    /// Over a picture without a scene. `picture` is what was drawn and `output` another texture.
    pub fn draw(
        &self,
        gpu: &Gpu,
        graph: &mut Graph,
        (screen, time): (&Screen, f32),
        picture: &TextureView,
        output: &TextureView,
    ) -> Result<()> {
        let identity = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];
        let seen = Seen { depth: None, clip: identity, inv_view: identity, parallel: true };
        self.draw_over(gpu, graph, (screen, time), picture, output, &seen)
    }
    fn draw_over(
        &self,
        gpu: &Gpu,
        graph: &mut Graph,
        (screen, time): (&Screen, f32),
        picture: &TextureView,
        output: &TextureView,
        seen: &Seen,
    ) -> Result<()> {
        let tool = self.get(&screen.shader).ok_or_else(|| unknown(&screen.shader, self))?;
        let (depth, sampled) = seen.depth.unwrap_or((&self.empty, false));
        let numbers = Numbers {
            numbers: screen.numbers,
            clip: seen.clip,
            inv_view: seen.inv_view,
            size: screen.size,
            corner: screen.corner,
            extent: screen.extent,
            time,
            parallel: u32::from(seen.parallel),
        };
        let uniform = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("screen function"),
            contents: bytemuck::bytes_of(&numbers),
            usage: BufferUsages::UNIFORM,
        });
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("screen function"),
            layout: &self.layouts[usize::from(sampled)],
            entries: &[
                BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                at(1, picture),
                BindGroupEntry { binding: 2, resource: BindingResource::Sampler(&self.linear) },
                at(3, depth),
            ],
        });
        let mut pass = graph.render("screen function", &[Some(target(output, LoadOp::Clear(Color::BLACK)))], None);
        pass.set_pipeline(&tool.draw[usize::from(sampled)]);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}
fn unknown(name: &str, screens: &Screens) -> Fault {
    let names = screens.all.iter().map(|tool| tool.function.name());
    Fault::new(format!("no screen function `{name}` is loaded")).fix(closest(name, names))
}

impl Programs {
    /// Those of all screen functions, made now if they are missing and it is not too late.
    pub fn screens(&mut self, gpu: &Gpu, shaders: &Path) -> Result<Option<Arc<Screens>>> {
        let is_known = |screens: &Arc<Screens>| {
            let known = screens.all.iter().map(|tool| &tool.function);
            known.eq(self.functions.iter().filter(|function| function.is_screen()))
        };
        if !self.sealed && !self.screens.as_ref().is_some_and(is_known) {
            self.screens = Screens::new(gpu, shaders, &self.functions)?.map(Arc::new);
        }
        Ok(self.screens.clone())
    }
}

/// What a view keeps for its function.
pub(super) struct Shown {
    screens: Arc<Screens>,
    /// The picture before.
    picture: TextureView,
    reads_depth: bool,
}

impl ScenePass {
    /// Make the picture that this view needs now, or let go of it.
    pub(super) fn screen_function(&mut self, gpu: &Gpu, screens: Option<&Arc<Screens>>) -> Result<()> {
        let env = &self.batch.environment;
        // What a mirror shows is changed with all that is around it.
        let wanted = env.screen.as_ref().filter(|_| env.mirror.is_none() && !self.skips("screen function"));
        let Some(wanted) = wanted else {
            self.screen_function = None;
            return Ok(());
        };
        let screens = screens.ok_or_else(|| {
            Fault::new(format!("no screen function `{}` is loaded", wanted.shader))
                .fix("give all functions to Renderer::set_functions before loading")
        })?;
        let tool = screens.get(&wanted.shader).ok_or_else(|| unknown(&wanted.shader, screens))?;
        let reads_depth = tool.function.reads_depth();
        if let Some(shown) = &mut self.screen_function {
            (shown.screens, shown.reads_depth) = (screens.clone(), reads_depth);
            return Ok(());
        }
        let [width, height] = self.display_size();
        let size = Extent3d { width, height, depth_or_array_layers: 1 };
        let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        let picture = agentengine_gpu::texture(&gpu.device, "before the screen function", size, OUTPUT, 1, usage);
        let picture = picture.create_view(&Default::default());
        self.screen_function = Some(Shown { screens: screens.clone(), picture, reads_depth });
        Ok(())
    }
    /// Whether the depth of the scene has to last until then.
    pub(super) fn screen_depth(&self) -> bool {
        self.screen_function.as_ref().is_some_and(|shown| shown.reads_depth)
    }
    /// The lens, then the function of the game if there is one.
    pub(super) fn finish(&self, gpu: &Gpu, graph: &mut Graph, view: &View, output: &TextureView) -> Result<()> {
        let env = &self.batch.environment;
        let Some((shown, screen)) = self.screen_function.as_ref().zip(env.screen.as_ref()) else {
            self.lens(graph, output);
            return Ok(());
        };
        self.lens(graph, &shown.picture);
        let time = self.time;
        let frame = self.uniforms(view, time).0[0];
        let mut inv_view = frame.inv_view;
        for i in 0..3 {
            inv_view[3][i] = (view.pose.origin[i] + self.batch.origin[i]) as f32;
        }
        let depth = shown.reads_depth.then_some((&self.depth, self.quality.samples > 1));
        let seen = Seen { depth, clip: frame.clip, inv_view, parallel: view.parallel };
        shown.screens.draw_over(gpu, graph, (screen, time), &shown.picture, output, &seen)
    }
}
