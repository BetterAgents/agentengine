//! One current camera image for all the assembly and piece lists of a view.
use super::super::View;
use crate::renderer::materials::buffer_entry;
use agentengine_gpu::{Gpu, wgpu::*};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

use super::super::covers::{HEIGHT, WIDTH};
// Below the original image, pack the farthest depth of 4, 16 and 64
// cell squares side by side. At most four rows and columns are read per
// projected box, even when its nearest vertex nearly touches the camera.
const ROWS: usize = HEIGHT + HEIGHT / 4;

fn packed(values: &[f32], near: f32) -> Vec<u32> {
    let mut out = Vec::with_capacity(WIDTH * ROWS);
    out.extend_from_slice(bytemuck::cast_slice(values));
    out.resize(WIDTH * ROWS, u32::MAX);
    let (mut source, mut target) = (0, WIDTH * HEIGHT);
    let (mut w, mut h) = (WIDTH, HEIGHT);
    for _ in 0..3 {
        for y in (0..h).step_by(4) {
            for x in (0..w).step_by(4) {
                let mut far = 0;
                let mut close = u32::MAX;
                for row in y..(y + 4).min(h) {
                    let at = source + row * WIDTH + x;
                    for &z in &out[at..at + 4] {
                        far = far.max(z);
                        close = close.min(z);
                    }
                }
                out[target + y / 4 * WIDTH + x / 4] = if close < near.to_bits() { u32::MAX } else { far };
            }
        }
        source = target;
        w /= 4;
        h = h.div_ceil(4);
        target += w;
    }
    out
}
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
        let data = values.filter(|v| v.len() == WIDTH * HEIGHT);
        let Some((values, camera)) = data.and_then(|v| Some((v, camera(view)?))) else {
            self.shared.enabled.store(false, Relaxed);
            return;
        };
        let image = self
            .shared
            .image
            .get_or_init(|| Image::new(&gpu.device, &pipeline.get_bind_group_layout(1), WIDTH as u32, ROWS as u32));
        gpu.queue.write_buffer(&image.camera, 0, bytemuck::cast_slice(&camera));
        let rows = TexelCopyBufferLayout { bytes_per_row: Some(WIDTH as u32 * 4), ..Default::default() };
        let cells = packed(values, camera[4][0]);
        gpu.queue.write_texture(image.cells.as_image_copy(), bytemuck::cast_slice(&cells), rows, image.cells.size());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_keeps_the_farthest_value_and_every_gap() {
        let mut values = vec![2.; WIDTH * HEIGHT];
        values[WIDTH * HEIGHT - 1] = 19.;
        values[137 * WIDTH + 90] = f32::INFINITY;
        values[5 * WIDTH + 8] = 0.;
        let image = packed(&values, 0.1);
        assert_eq!(&image[..values.len()], bytemuck::cast_slice::<_, u32>(&values));
        for (size, left) in [(4, 0), (16, 64), (64, 80)] {
            for y in (0..HEIGHT).step_by(size) {
                for x in (0..WIDTH).step_by(size) {
                    let at = (HEIGHT + y / size) * WIDTH + left + x / size;
                    let expected = (y..(y + size).min(HEIGHT))
                        .flat_map(|row| &values[row * WIDTH + x..row * WIDTH + x + size])
                        .map(|&z| if z >= 0.1 { z.to_bits() } else { u32::MAX })
                        .max()
                        .unwrap();
                    assert_eq!(image[at], expected, "group {size} at {x},{y}");
                }
            }
        }
    }
}
