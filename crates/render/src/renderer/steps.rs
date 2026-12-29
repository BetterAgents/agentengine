//! Resources the optional steps share with the shaders of the scene.
use super::{Gpu, Result, materials::Textures};
use agentengine_gpu::wgpu::*;

pub(super) struct LightMaps {
    pub room_mirrors: TextureView,
    pub rooms: Buffer,
    pub cover_tile: TextureView,
    pub cover: Option<super::CoverReport>,
}

impl LightMaps {
    pub fn empty(gpu: &Gpu, textures: &mut Textures, white: &TextureView) -> Result<Self> {
        let index = textures.bind(gpu, &crate::Texture::White, TextureViewDimension::CubeArray)?;
        // Rooms in include/rooms.wgsl. A zero count followed by sixteen boxes of three vectors each.
        let rooms = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("empty room mirrors"),
            size: 16 + 16 * 48,
            usage: BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        Ok(Self { room_mirrors: textures.views[index].clone(), rooms, cover_tile: white.clone(), cover: None })
    }
}
