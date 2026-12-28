//! A lit diagonal means that averaging sun shadows can leave speckles between triangles.
//! Run without a window with `cargo run -p agentengine-gpu --example shadow_edges`.
use agentengine_core::Result;
use agentengine_gpu::{Gpu, Graph, HDR, Target, wgpu::*};

const SHADER: &str = r#"
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1,-1), vec2f(1,-1), vec2f(1,1), vec2f(-1,-1), vec2f(1,1), vec2f(-1,1));
    return vec4f(p[i], 0.5, 1.0);
}

@fragment
fn fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
    // Each pixel and its neighbours outside the triangle get one, after different amounts of work.
    let n = (i32(at.x) & 1) + 1;
    var sum = 0.0;
    for (var i = 0; i < n; i++) {
        sum += 1.0;
    }
    let value = sum / f32(n);
    let change = abs(dpdxFine(value)) + abs(dpdyFine(value));
    return vec4f(change, abs(value - 1.0), 0.0, 1.0);
}
"#;

fn main() -> Result<()> {
    let gpu = Gpu::headless()?;
    let image = Target::new(&gpu, 64, 64, 1)?;
    let shader = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: Some("shadow edges"),
        source: ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline = gpu.device.create_render_pipeline(&RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(HDR.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    gpu.check()?;
    let mut graph = Graph::new(&gpu, 0)?;
    {
        let mut pass = graph.render("two triangles", &[Some(image.color_attachment(Color::WHITE))], None);
        pass.set_pipeline(&pipeline);
        pass.draw(0..6, 0..1);
    }
    graph.submit(&gpu)?.wait(&gpu)?;
    let pixels = image.read_back(&gpu)?;
    let mut diagonal = 0;
    let mut elsewhere = 0;
    let mut wrong = 0;
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if pixel[0] != 0 {
            if (i % 64 + i / 64).abs_diff(63) <= 1 {
                diagonal += 1;
            } else {
                elsewhere += 1;
            }
        }
        if pixel[1] != 0 {
            wrong += 1;
        }
    }
    let card = gpu.adapter.get_info();
    let mut name = card.name;
    if !card.driver_info.is_empty() {
        name.push_str(" with ");
        name.push_str(&card.driver_info);
    }
    let note = if diagonal > 0 { ". Check for dark speckles between triangles in sunlight" } else { "" };
    println!("{name}, {diagonal} lit pixels on the diagonal, {elsewhere} elsewhere, {wrong} wrong values{note}");
    Ok(())
}
