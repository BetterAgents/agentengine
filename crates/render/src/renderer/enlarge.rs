//! Enlarge a low resolution 3D picture before adding a higher resolution overlay.
use super::{Gpu, Graph, OUTPUT, at, full_screen, materials::Programs, sampler, target};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};
use std::{path::Path, sync::Arc};

pub(super) struct Tools {
    layout: BindGroupLayout,
    draw: RenderPipeline,
    linear: Sampler,
}

impl Programs {
    pub fn enlargement(&mut self, gpu: &Gpu, shaders: &Path) -> Result<()> {
        if self.enlarge.is_some() {
            return Ok(());
        }
        if self.sealed {
            return Err(missing());
        }
        let entry = |binding, ty| BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty, count: None };
        let picture = BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("enlarge"),
            entries: &[entry(0, picture), entry(1, BindingType::Sampler(SamplerBindingType::Filtering))],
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
        let linear = sampler(&gpu.device, true, false, false, 1);
        self.enlarge = Some(Arc::new(Tools { layout, draw: draw.clone(), linear }));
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
            entries: &[at(0, input), BindGroupEntry { binding: 1, resource: BindingResource::Sampler(&self.linear) }],
        });
        let mut pass = graph.render("enlarge", &[Some(target(output, LoadOp::Clear(Color::BLACK)))], None);
        pass.set_pipeline(&self.draw);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_pan_keeps_a_slanted_edge_in_place() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut programs = Programs::default();
        programs.enlargement(&gpu, Path::new(""))?;
        programs.sealed = true;
        let ready = gpu.pipelines_made();
        programs.enlargement(&gpu, Path::new(""))?;
        let tools = programs.enlarge.unwrap();
        let mut draw = |[width, height]: [u32; 2], pixels: &[[u8; 4]], [w, h]: [u32; 2]| -> Result<Vec<u8>> {
            let make = |width, height, usage| {
                let size = Extent3d { width, height, depth_or_array_layers: 1 };
                agentengine_gpu::texture(&gpu.device, "edge", size, OUTPUT, 1, usage)
            };
            let input = make(width, height, TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST);
            let output = make(w, h, TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC);
            let row = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: None };
            gpu.queue.write_texture(input.as_image_copy(), bytemuck::cast_slice(pixels), row, input.size());
            let view = |image: &Texture| image.create_view(&Default::default());
            tools.draw(&gpu, &mut graph, &view(&input), &view(&output));
            graph.submit(&gpu)?.wait(&gpu)?;
            gpu.arrived(gpu.bring(&output)?)
        };

        // Move a coloured edge by a quarter of a display pixel at a time.
        // Integrate its area independently at both resolutions. At each of
        // eight heights the segment to the right of the edge is known.
        let mut previous = Vec::new();
        let (mut error, mut crawling) = (0u32, 0u32);
        for step in 0..9 {
            let picture = |side: u32| {
                let scale = 16. / side as f32;
                (0..side * side)
                    .map(|i| {
                        let (x, y) = ((i % side) as f32, (i / side) as f32);
                        let segment = |j| {
                            let height = (y + (j as f32 + 0.5) / 8.) * scale;
                            let edge = 7. + 0.25 * (step as f32 + height - 8.);
                            (x + 1. - edge / scale).clamp(0., 1.)
                        };
                        let a = (0..8).map(segment).sum::<f32>() / 8.;
                        [20. + 200. * a, 45. + 160. * a, 210. - 160. * a, 255.].map(|v| v.round() as u8)
                    })
                    .collect::<Vec<_>>()
            };
            let image = draw([8, 8], &picture(8), [16, 16])?;
            let mut residual = Vec::new();
            for (pixel, expected) in image.chunks_exact(4).zip(picture(16)) {
                assert_eq!(pixel[3], 255);
                for channel in 0..3 {
                    let d = i32::from(pixel[channel]) - i32::from(expected[channel]);
                    error += d.unsigned_abs();
                    residual.push(d);
                }
            }
            for (now, last) in residual.iter().zip(&previous) {
                crawling += now.abs_diff(*last);
            }
            previous = residual;
        }
        let count = (16 * 16 * 3) as f64;
        let mean = f64::from(error) / (9. * count);
        let crawl = f64::from(crawling) / (8. * count);
        println!("slanted edge of 255, mean error {mean:.3}, crawling {crawl:.3}");
        assert!(mean < 3. && crawl < 3., "the edge moved or spread: {mean}, {crawl}");

        let flat = [33, 131, 227, 255];
        assert_eq!(draw([1, 1], &[flat], [5, 3])?, flat.repeat(15));
        // Equal brightness gives no direction. Keep the colours in their
        // corners and mix all four equally in the middle of an odd size.
        let corners = [[192, 0, 0, 255], [0, 96, 0, 255], [0, 0, 192, 255], [48, 48, 48, 255]];
        let mixed = draw([2, 2], &corners, [5, 3])?;
        let pixels = mixed.as_chunks::<4>().0;
        assert_eq!([pixels[0], pixels[4], pixels[10], pixels[14]], corners);
        assert_eq!(pixels[7], [60, 36, 60, 255]);
        assert_eq!(draw([2, 2], &corners, [2, 2])?, corners.concat());
        assert_eq!(gpu.pipelines_made(), ready);
        Ok(())
    }
}
