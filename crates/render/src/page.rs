//! A picture that a canvas has drawn, as a texture of materials: its colors without their alpha, and its smaller
//! versions for what is far away.
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, Pipeline, Pipelines, texture};
use wgpu::*;

pub struct PagePass {
    pipeline: RenderPipeline,
    format: TextureFormat,
}

impl PagePass {
    pub fn new(gpu: &Gpu, format: TextureFormat) -> Result<Self> {
        let mut pipelines = Pipelines::default();
        pipelines.declare_embedded(
            "page",
            agentengine_gpu::crate_folder(file!()).unwrap_or_default().join("shaders/page.wgsl"),
            include_str!("../shaders/page.wgsl"),
            move |d, module, cache| {
                Pipeline::Render(d.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("page"),
                    layout: None,
                    vertex: VertexState {
                        module,
                        entry_point: Some("whole"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module,
                        entry_point: Some("level"),
                        compilation_options: Default::default(),
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache,
                }))
            },
        )?;
        pipelines.load(gpu)?;
        let Pipeline::Render(pipeline) = pipelines.get("page")? else {
            return Err(Fault::new("missing page render pipeline"));
        };
        Ok(Self { pipeline: pipeline.clone(), format })
    }

    /// A texture of this size that can have all of its smaller versions.
    pub fn texture(&self, gpu: &Gpu, [width, height]: [u32; 2]) -> Result<Texture> {
        let made = gpu.device.create_texture(&TextureDescriptor {
            label: Some("page"),
            size: Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: width.max(height).max(1).ilog2() + 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: self.format,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::COPY_DST
                | TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        gpu.check()?;
        Ok(made)
    }

    /// What a canvas is drawn on first. It has no smaller versions.
    pub fn sheet(&self, gpu: &Gpu, [width, height]: [u32; 2]) -> Result<Texture> {
        let size = Extent3d { width, height, depth_or_array_layers: 1 };
        let usage = TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        let made = texture(&gpu.device, "page sheet", size, self.format, 1, usage);
        gpu.check()?;
        Ok(made)
    }

    /// Take over a drawn sheet of the same size, without its smaller versions.
    pub fn take(&self, gpu: &Gpu, encoder: &mut CommandEncoder, sheet: &Texture, page: &Texture) {
        self.level(gpu, encoder, &sheet.create_view(&Default::default()), page, 0);
    }

    /// Make the smaller versions from the largest.
    pub fn shrink(&self, gpu: &Gpu, encoder: &mut CommandEncoder, page: &Texture) {
        for level in 1..page.mip_level_count() {
            self.level(gpu, encoder, &view(page, level - 1), page, level);
        }
    }

    fn level(&self, gpu: &Gpu, encoder: &mut CommandEncoder, from: &TextureView, page: &Texture, level: u32) {
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("page level"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(from) }],
        });
        let to = view(page, level);
        let mut pass = clear(encoder, &to, Color::TRANSPARENT);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        let halves = u32::from(level > 0);
        pass.draw(0..3, halves..halves + 1);
    }
}

fn view(page: &Texture, level: u32) -> TextureView {
    page.create_view(&TextureViewDescriptor { base_mip_level: level, mip_level_count: Some(1), ..Default::default() })
}

/// Begin a pass over all of a target that is one color.
pub fn clear<'a>(encoder: &'a mut CommandEncoder, target: &TextureView, color: Color) -> RenderPass<'a> {
    encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("page"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: Operations { load: LoadOp::Clear(color), store: StoreOp::Store },
        })],
        ..Default::default()
    })
}

/// Make all levels of a page one color.
pub fn fill(encoder: &mut CommandEncoder, page: &Texture, color: Color) {
    (0..page.mip_level_count()).for_each(|level| drop(clear(encoder, &view(page, level), color)));
}
