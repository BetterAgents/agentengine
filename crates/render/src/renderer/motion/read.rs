//! A diagnostic read is an explicit request. Drawing a player frame never maps a buffer.
use super::super::{Gpu, Renderer, Result, passes::small};
use agentengine_core::Fault;
use agentengine_gpu::wgpu::*;

#[derive(Clone, Copy, Debug)]
pub struct MotionReport {
    pub size: [u32; 2],
    /// The first presented picture in a sequence has index zero.
    pub index: u32,
    pub reset: bool,
    pub jitter: [f32; 2],
    pub exposure: f32,
    /// Surface commands repeated by the renderer, excluding a guest.
    pub draws: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct MotionPixel {
    /// Current minus previous position, in render pixels, positive right and down.
    pub pixels: [f32; 2],
    /// Zero trusts the previous picture, one rejects it.
    pub reactive: f32,
    /// Reversed device depth. One is the near plane.
    pub depth: f32,
    /// Linear scene color before display processing.
    pub color: [f32; 4],
}

impl Renderer {
    pub fn motion_report(&self) -> Option<MotionReport> {
        let pass = self.last().ok()?;
        let motion = pass.motion.as_ref()?;
        let i = &motion.inputs;
        Some(MotionReport {
            size: pass.quality.size,
            index: i.index,
            reset: i.reset,
            jitter: i.jitter,
            exposure: i.exposure,
            draws: motion.draws.get(),
        })
    }

    /// Read one pixel of the last submitted motion picture. This waits for the GPU.
    pub fn motion_pixel(&self, gpu: &Gpu, [x, y]: [u32; 2]) -> Result<MotionPixel> {
        let pass = self.last()?;
        let inputs = pass.motion_inputs().ok_or_else(|| {
            Fault::new("No motion picture")
                .fix("Draw a view with Environment::vectors or temporal reconstruction first")
        })?;
        let [w, h] = pass.quality.size;
        if x >= w || y >= h {
            return Err(Fault::new(format!("Motion pixel ({x}, {y}) is outside {w} by {h}"))
                .fix("Count from zero at the top left of the rendered picture"));
        }
        const ROW: usize = COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let read = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("motion pixel"),
            size: (4 * ROW) as u64,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        // Give each format its own aligned row, even for one texel.
        for (i, view) in [&inputs.color, &inputs.depth, &inputs.vectors, &inputs.reactive].into_iter().enumerate() {
            let layout = TexelCopyBufferLayout {
                offset: (i * ROW) as u64,
                bytes_per_row: Some(ROW as u32),
                rows_per_image: None,
            };
            let mut from = view.texture().as_image_copy();
            from.origin = Origin3d { x, y, z: 0 };
            encoder.copy_texture_to_buffer(
                from,
                TexelCopyBufferInfo { buffer: &read, layout },
                Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
        }
        let data = gpu.map_read(&read, gpu.submit(encoder)?)?;
        let half = |i: usize| small([data[i], data[i + 1]]);
        Ok(MotionPixel {
            pixels: [half(2 * ROW) * w as f32, half(2 * ROW + 2) * h as f32],
            reactive: f32::from(data[3 * ROW]) / 255.,
            depth: f32::from_le_bytes(std::array::from_fn(|i| data[ROW + i])),
            color: [0, 2, 4, 6].map(half),
        })
    }
}
