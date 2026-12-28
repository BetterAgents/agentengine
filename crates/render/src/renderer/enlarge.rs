//! Enlarge a low resolution 3D picture before adding a higher resolution overlay.
use super::{Gpu, Graph, OUTPUT, full_screen, materials::Programs, target};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};
use std::{path::Path, sync::Arc};

pub(super) struct Tools {
    layout: BindGroupLayout,
    draw: RenderPipeline,
}

impl Programs {
    pub fn enlargement(&mut self, gpu: &Gpu, shaders: &Path) -> Result<()> {
        if self.enlarge.is_some() {
            return Ok(());
        }
        if self.sealed {
            return Err(missing());
        }
        let layout = gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("enlarge"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: false },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline = gpu.device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("enlarge"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let mut list = Pipelines::default();
        list.declare("enlarge", shaders.join("enlarge.wgsl"), move |device, module, cache| {
            full_screen(device, module, cache, &pipeline, "enlarge", OUTPUT, &[])
        })?;
        list.load(gpu)?;
        let Pipeline::Render(draw) = list.get("enlarge")? else { unreachable!() };
        self.enlarge = Some(Arc::new(Tools { layout, draw: draw.clone() }));
        Ok(())
    }
}

pub(super) fn missing() -> Fault {
    Fault::new("Enlargement has not been prepared")
        .fix("Call Renderer::prepare_enlargement before finish_loading or draw at the display size.")
}

impl Tools {
    pub fn draw(&self, gpu: &Gpu, graph: &mut Graph, input: &TextureView, output: &TextureView) {
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("enlarge"),
            layout: &self.layout,
            entries: &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(input) }],
        });
        let mut pass = graph.render("enlarge", &[Some(target(output, LoadOp::Clear(Color::BLACK)))], None);
        pass.set_pipeline(&self.draw);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}
