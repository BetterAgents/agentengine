//! Work of the graphics card that is always the same, before and after a picture. The clock of a card moves by several
//! times with its load, and both take longer then, so the time of a picture is compared with that of this work.
use agentengine_core::Result;
use agentengine_gpu::{Gpu, Graph, wgpu};

/// How these passes are called in the times of a picture.
pub const LABEL: &str = "reference";

/// Only arithmetic, about a tenth of a millisecond. The buffer is never written, but the compiler does not know that.
const WORK: &str = "
@group(0) @binding(0) var<storage, read_write> out: array<vec4f>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
    var a = vec4f(vec2f(id.xy), 1.5, 0.5) * 0.001;
    let b = vec4f(0.999, 0.998, 0.997, 0.996);
    let c = vec4f(0.1, 0.2, 0.3, f32(id.x) * 0.0001);
    for (var i = 0u; i < 100u; i++) {
        a = fma(a, b, c);
        a = fma(a, b.yzwx, c.wxyz);
        a = fma(a, b.zwxy, c);
        a = fma(a, b.wxyz, c.zwxy);
    }
    if a.x > 1e20 { out[0] = a; }
}";

pub struct Reference {
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
}
impl Reference {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let source = wgpu::ShaderSource::Wgsl(WORK.into());
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(LABEL), source });
        let pipeline = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(LABEL),
            layout: None,
            module: &module,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(LABEL),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(LABEL),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        gpu.check()?;
        Ok(Self { pipeline, group })
    }
    pub fn record(&self, graph: &mut Graph) {
        let mut pass = graph.compute(LABEL);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(64, 64, 1);
    }
}
