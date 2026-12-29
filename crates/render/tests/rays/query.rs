//! Ask both queries directly. A picture alone cannot tell a miss from a black hit.
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, Graph, initialized, wgpu::*};
use agentengine_render::Renderer;
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Ray {
    from: [f32; 4],
    way: [f32; 4],
    pub normal_distance: [f32; 4],
    pub color_metal: [f32; 4],
    pub glow_rough: [f32; 4],
}

impl Ray {
    pub fn new(from: [f32; 3], way: [f32; 3], far: f32) -> Self {
        let [x, y, z] = from;
        let [dx, dy, dz] = way;
        Self { from: [x, y, z, far], way: [dx, dy, dz, 0.], ..Self::zeroed() }
    }
    pub fn back(&self) -> bool {
        self.way[3] >= 2.
    }
    #[track_caller]
    pub fn check(&self, distance: f32, blocked: bool) {
        assert!((self.normal_distance[3] - distance).abs() < 0.001, "wanted {distance} m, got {self:?}");
        assert_eq!(self.way[3] % 2. != 0., blocked, "{self:?}");
        if distance == self.from[3] {
            assert_eq!(self.normal_distance[..3], [0.; 3]);
        }
    }
}

const ASK: &str = r#"
struct TestRay {
    origin: vec4f,
    way: vec4f,
    normal_distance: vec4f,
    color_metal: vec4f,
    glow_rough: vec4f,
}
@group(1) @binding(0) var<storage, read_write> asks: array<TestRay>;

@compute @workgroup_size(1)
fn ask(@builtin(global_invocation_id) id: vec3u) {
    let i = id.x;
    let ray = asks[i];
    let hit = trace(ray.origin.xyz, ray.way.xyz, ray.origin.w);
    let shade = blocked(ray.origin.xyz, ray.way.xyz, ray.origin.w);
    asks[i].way.w = select(0.0, 1.0, shade) + select(0.0, 2.0, hit.back);
    asks[i].normal_distance = vec4f(hit.normal, hit.far);
    asks[i].color_metal = vec4f(hit.color, hit.metallic);
    asks[i].glow_rough = vec4f(hit.glow, hit.roughness);
}
"#;

pub struct Queries {
    layout: BindGroupLayout,
    pipeline: ComputePipeline,
}

fn unavailable(renderer: &Renderer) -> Fault {
    renderer.ray_report().and_then(|r| r.fault.clone()).unwrap_or_else(|| Fault::new("Missing ray scene"))
}

impl Queries {
    pub fn new(gpu: &Gpu, renderer: &Renderer) -> Result<Self> {
        let scene = renderer.ray_layout().ok_or_else(|| unavailable(renderer))?;
        let device = &gpu.device;
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::COMPUTE,
                count: None,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            }],
        });
        let groups = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(scene), Some(&layout)],
            immediate_size: 0,
        });
        let source = agentengine_gpu::compose("include/trace_scene.wgsl")? + ASK;
        let module = device
            .create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(source.into()) });
        gpu.count_pipeline();
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: None,
            layout: Some(&groups),
            module: &module,
            entry_point: Some("ask"),
            compilation_options: Default::default(),
            cache: None,
        });
        gpu.check()?;
        Ok(Self { layout, pipeline })
    }

    pub fn record(&self, gpu: &Gpu, graph: &mut Graph, renderer: &Renderer, rays: &[Ray]) -> Result<Buffer> {
        let scene = renderer.ray_group().ok_or_else(|| unavailable(renderer))?;
        self.group(gpu, graph, scene, rays)
    }

    pub fn group(&self, gpu: &Gpu, graph: &mut Graph, scene: &BindGroup, rays: &[Ray]) -> Result<Buffer> {
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
        let buffer = initialized(gpu, "test rays", bytemuck::cast_slice(rays), usage)?;
        let read = gpu.device.create_buffer(&BufferDescriptor {
            label: None,
            size: buffer.size(),
            mapped_at_creation: false,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        });
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        {
            let mut pass = graph.compute("test rays");
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, scene, &[]);
            pass.set_bind_group(1, &group, &[]);
            pass.dispatch_workgroups(rays.len() as u32, 1, 1);
        }
        graph.encoder.copy_buffer_to_buffer(&buffer, 0, &read, 0, buffer.size());
        gpu.check()?;
        Ok(read)
    }
}

pub fn read(gpu: &Gpu, buffer: &Buffer, index: SubmissionIndex) -> Result<Vec<Ray>> {
    let results = gpu.map_read(buffer, index)?;
    Ok(results.chunks_exact(size_of::<Ray>()).map(bytemuck::pod_read_unaligned).collect())
}
