//! One current camera image for all the assembly and piece lists of a view.
use super::super::View;
use crate::renderer::materials::buffer_entry;
use agentengine_gpu::{Gpu, wgpu::*};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

const WIDTH: u32 = 256;
const HEIGHT: u32 = 144;
type Camera = [[f32; 4]; 5];

fn camera(view: &View) -> Option<Camera> {
    if view.parallel || view.mirror.is_some() || !view.far.is_finite() || view.near >= view.far {
        return None;
    }
    let [x, y, z] = view.pose.inverse().rows();
    let near = view.near as f32;
    let projection =
        [1. / view.width, 1. / view.height, view.shift[0] / view.width, view.shift[1] / view.height].map(|v| v as f32);
    let rows = [x, y, z, projection, [near, 0., 0., 0.]];
    (near > 0. && projection[0] > 0. && projection[1] > 0. && rows.iter().flatten().all(|v| v.is_finite()))
        .then_some(rows)
}

pub(in crate::renderer::world) fn layout(device: &Device) -> BindGroupLayout {
    let visibility = ShaderStages::COMPUTE;
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("camera depth"),
        entries: &[
            BindGroupLayoutEntry { visibility, ..buffer_entry(0, BufferBindingType::Uniform) },
            BindGroupLayoutEntry {
                binding: 1,
                visibility,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Uint,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

struct Image {
    camera: Buffer,
    cells: Texture,
    group: BindGroup,
}

impl Image {
    fn new(device: &Device, layout: &BindGroupLayout, width: u32, height: u32) -> Self {
        let label = Some("camera depth");
        let camera = device.create_buffer(&BufferDescriptor {
            label,
            size: size_of::<Camera>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Positive float bits have the same order as unsigned integers. Keep
        // infinite depths intact even on devices that use fast float maths.
        let cells = device.create_texture(&TextureDescriptor {
            label,
            size: Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Uint,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = cells.create_view(&Default::default());
        let group = device.create_bind_group(&BindGroupDescriptor {
            label,
            layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: camera.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&view) },
            ],
        });
        Self { camera, cells, group }
    }
}

#[derive(Default)]
pub(in crate::renderer::world) struct Depth(Option<Arc<Shared>>);

#[derive(Default)]
struct Shared {
    empty: OnceLock<BindGroup>,
    image: OnceLock<Image>,
    enabled: AtomicBool,
    revision: AtomicU64,
}

impl Depth {
    pub(in crate::renderer::world) fn share(&mut self) -> Self {
        Self(Some(self.0.get_or_insert_default().clone()))
    }

    pub(in crate::renderer::world) fn finish(self, gpu: &Gpu, pipeline: &ComputePipeline) -> Reader {
        let shared = self.0.unwrap_or_default();
        // A zero near plane turns the test off. Views without blockers need
        // only this one texel and never upload a depth image.
        shared.empty.get_or_init(|| Image::new(&gpu.device, &pipeline.get_bind_group_layout(1), 1, 1).group);
        Reader { shared, used: AtomicU64::default() }
    }
}

pub(in crate::renderer::world) struct Reader {
    shared: Arc<Shared>,
    used: AtomicU64,
}

impl Reader {
    pub(in crate::renderer::world) fn set(
        &self,
        gpu: &Gpu,
        pipeline: &ComputePipeline,
        view: &View,
        values: Option<&[f32]>,
    ) {
        let data = values.filter(|v| v.len() == (WIDTH * HEIGHT) as usize);
        let Some((values, camera)) = data.and_then(|v| Some((v, camera(view)?))) else {
            self.shared.enabled.store(false, Relaxed);
            return;
        };
        let image = self
            .shared
            .image
            .get_or_init(|| Image::new(&gpu.device, &pipeline.get_bind_group_layout(1), WIDTH, HEIGHT));
        gpu.queue.write_buffer(&image.camera, 0, bytemuck::cast_slice(&camera));
        let rows = TexelCopyBufferLayout { bytes_per_row: Some(WIDTH * 4), ..Default::default() };
        gpu.queue.write_texture(image.cells.as_image_copy(), bytemuck::cast_slice(values), rows, image.cells.size());
        self.shared.revision.fetch_add(1, Relaxed);
        self.shared.enabled.store(true, Relaxed);
    }

    pub(in crate::renderer::world) fn group(&self) -> &BindGroup {
        if self.shared.enabled.load(Relaxed) {
            // Each list can use the upload once. A second prepare without
            // fresh data must not borrow blockers from an earlier picture.
            let revision = self.shared.revision.load(Relaxed);
            if self.used.swap(revision, Relaxed) != revision {
                return &self.shared.image.get().expect("uploaded depth").group;
            }
        }
        self.shared.empty.get().expect("loaded depth")
    }
}
