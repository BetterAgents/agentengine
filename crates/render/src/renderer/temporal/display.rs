//! Resolve to the lens inputs, and enlarge a picture that no method has. No postprocessing pass writes to FSR's history.
use super::{Gpu, Graph, Picture, Result, Sources, materials};
use crate::{
    Method,
    renderer::{at, depth, target},
};
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};

pub(super) fn pipeline(gpu: &Gpu, format: TextureFormat) -> Result<RenderPipeline> {
    let mut list = Pipelines::default();
    let name = "temporal resolve";
    list.declare_embedded(name, "display.wgsl", include_str!("display.wgsl"), move |device, module, cache| {
        let constants = [
            ("encoded", f64::from(u8::from(!materials::holds_light(format)))),
            ("coverage", f64::from(u8::from(materials::is_clear(format)))),
        ];
        Pipeline::Render(device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(name),
            layout: None,
            vertex: VertexState {
                module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(materials::depth_state(materials::DEPTH, true, false)),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module,
                entry_point: Some("resolve"),
                compilation_options: PipelineCompilationOptions { constants: &constants, ..Default::default() },
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache,
        }))
    })?;
    list.load(gpu)?;
    let Pipeline::Render(resolve) = list.get(name)? else { unreachable!() };
    Ok(resolve.clone())
}

pub(super) struct Resolve {
    pipeline: RenderPipeline,
    shift: Buffer,
    bindings: [Option<(TextureView, Sources, BindGroup)>; 2],
}

impl Resolve {
    pub(super) fn new(gpu: &Gpu, pipeline: RenderPipeline) -> Self {
        let shift = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("temporal displacement"),
            size: 32,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline, shift, bindings: [None, None] }
    }

    pub(super) fn draw(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        picture: &Picture<'_>,
        (image, method): (&TextureView, Option<Method>),
        destination: &TextureView,
        z: &TextureView,
        store_depth: bool,
    ) {
        let size = [destination.texture().width() as f32, destination.texture().height() as f32];
        let metalfx = [f32::from(u8::from(method == Some(Method::MetalFx))), 0.];
        gpu.queue.write_buffer(&self.shift, 0, bytemuck::cast_slice(&[picture.jitter, size, metalfx, [0.; 2]]));
        let binding = &mut self.bindings[(picture.index % 2) as usize];
        if binding.as_ref().is_none_or(|(old, sources, _)| old != image || sources != picture.sources) {
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("temporal resolve"),
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    at(0, image),
                    at(1, &picture.sources.depth),
                    at(2, &picture.sources.color),
                    BindGroupEntry { binding: 3, resource: self.shift.as_entire_binding() },
                ],
            });
            *binding = Some((image.clone(), picture.sources.clone(), group));
        }
        let store = if store_depth { StoreOp::Store } else { StoreOp::Discard };
        let depth = depth(z, LoadOp::Clear(0.), store);
        let mut pass = graph.render(
            "temporal resolve",
            &[Some(target(destination, LoadOp::Clear(Color::TRANSPARENT)))],
            Some(depth),
        );
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &binding.as_ref().expect("bound").2, &[]);
        pass.draw(0..3, 0..1);
    }
}
