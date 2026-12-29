//! A tile is immutable. Two views in one submission can draw different weather.
use super::{Frame, Gpu, Renderer, Result, ScenePass};
use crate::{Cover, Environment};
use agentengine_gpu::wgpu::{self, util::DeviceExt};

const SIDE: u32 = Cover::SIDE;
const LEVELS: u32 = SIDE.ilog2() + 1;
const BYTES: usize = ((4 * SIDE * SIDE - 1) / 3 * 2) as usize;

/// The tile of the last picture. Each lookup reads one channel at each of two places.
#[derive(Clone, Copy, Debug)]
pub struct CoverReport {
    pub cover: Cover,
    /// Bytes of the two channels and all coarser levels together.
    pub tile_bytes: usize,
    /// Bytes uploaded for this picture. Moving either layer costs no upload.
    pub uploaded: usize,
}

impl Renderer {
    pub fn cover(&self) -> Option<CoverReport> {
        self.last().ok()?.light_maps.cover
    }
}

/// A small cache shared by views of this device. A view keeps its own handle even after eviction.
#[derive(Default)]
pub(super) struct Tiles(Vec<(u32, wgpu::TextureView)>);

impl Tiles {
    fn view(&mut self, gpu: &Gpu, seed: u32) -> Result<(wgpu::TextureView, usize)> {
        if let Some(index) = self.0.iter().position(|(key, _)| *key == seed) {
            let pair = self.0.remove(index);
            let view = pair.1.clone();
            self.0.push(pair);
            return Ok((view, 0));
        }
        let texture = gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("cloud cover"),
                size: wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
                mip_level_count: LEVELS,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&tile(seed)),
        );
        let view = texture.create_view(&Default::default());
        gpu.check()?;
        if self.0.len() == 2 {
            self.0.remove(0);
        }
        self.0.push((seed, view.clone()));
        Ok((view, BYTES))
    }
}

fn tile(seed: u32) -> Vec<[u8; 2]> {
    let mut texels = Vec::with_capacity(BYTES / 2);
    for z in 0..SIDE {
        texels.extend((0..SIDE).map(|x| Cover::texel(seed, x, z)));
    }
    // Each parent spans exactly four children. The repeat sampler wraps across the seam at every level.
    let mut width = SIDE as usize;
    while width > 1 {
        let start = texels.len() - width * width;
        for row in (0..width).step_by(2) {
            for x in (0..width).step_by(2) {
                let a = start + row * width + x;
                let mean = |i: usize| {
                    let total: u16 = [a, a + 1, a + width, a + width + 1].map(|j| u16::from(texels[j][i])).iter().sum();
                    ((total + 2) / 4) as u8
                };
                texels.push([mean(0), mean(1)]);
            }
        }
        width /= 2;
    }
    texels
}

impl ScenePass {
    // A cell under replacement still has its old complete list. A new list would leave a hole.
    // Keep that list and its uploads while changing the light layout, including a plain sky when needed.
    pub(super) fn pending_cover(
        &self,
        gpu: &Gpu,
        cache: &mut super::device::Resources,
        env: &Environment,
    ) -> Result<Self> {
        let mut batch = self.batch.clone();
        batch.environment.cover = env.cover;
        match (batch.sky, batch.environment.behind()) {
            (None, Some(sky)) => {
                batch.sky = Some(batch.materials.len());
                batch.materials.push(sky.clone());
            }
            (Some(index), None) => {
                // The sky and lens come after every material of a surface.
                batch.materials.remove(index);
                batch.sky = None;
                if let Some(post) = &mut batch.post
                    && *post > index
                {
                    *post -= 1;
                }
            }
            _ => {}
        }
        Self::new(gpu, batch, cache, self.quality, None)
    }

    pub(super) fn prepare_cover(&mut self, gpu: &Gpu, tiles: &mut Tiles, env: &Environment) -> Result<()> {
        let Some(cover) = env.cover.filter(|_| env.has_cover()) else { return Ok(()) };
        let mut uploaded = 0;
        if self.light_maps.cover.is_none_or(|old| old.cover.seed != cover.seed) {
            (self.light_maps.cover_tile, uploaded) = tiles.view(gpu, cover.seed)?;
            self.relight();
        }
        self.light_maps.cover = Some(CoverReport { cover, tile_bytes: BYTES, uploaded });
        Ok(())
    }
}

impl Frame {
    pub(super) fn set_cover(&mut self, env: &Environment, [x, y, z]: [f64; 3]) {
        let Some(cover) = env.cover.filter(|_| env.has_cover()) else { return };
        let [[u, v], [s, t]] = cover.phase([x, z]);
        self.cover_offset = [u, v, s, t].map(|n| n as f32);
        self.cover_height = (f64::from(cover.height) - y) as f32;
        let shade = if env.sun.is_some() { cover.shade } else { 0. };
        let edge = if cover.draw { Cover::SOFT } else { -Cover::SOFT };
        let frequency = if env.fill_is_sun() { -1. } else { 1. } / cover.size;
        self.cover = [frequency, cover.threshold(), edge, shade];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_channels_reach_one_texel_and_the_base_matches_a_query() {
        let seed = 173;
        let data = tile(seed);
        assert_eq!(data.len() * 2, 699_050);
        let cover = Cover {
            amount: 0.54,
            size: 612.,
            height: 1400.,
            seed,
            offset: [[75.25, -0.25], [37.625, -0.125]],
            ..Default::default()
        };
        for i in 0..128 {
            let at = [f64::from(i) * 13.7, -f64::from(i) * 17.35];
            assert_eq!(cover.at(at), cover.sample(at, |x, z| data[(z * SIDE + x) as usize]));
        }
        let mut start = 0;
        for level in 0..LEVELS - 1 {
            let width = (SIDE >> level) as usize;
            let next = start + width * width;
            for channel in 0..2 {
                let total: u16 = [0, 1, width, width + 1].map(|i| u16::from(data[start + i][channel])).iter().sum();
                assert_eq!(u16::from(data[next][channel]), (total + 2) / 4);
            }
            start = next;
        }
        assert_eq!(start, data.len() - 1);
    }
}
