//! Extra maps of a bank in the two slots of an ordinary terrain layer. Cache by file names:
//! adjacent pieces and models share the same pixels until the library changes.
use crate::library::Library;
use agentengine_assets::{Texture as Stored, add_levels};
use agentengine_core::{Fault, Result};
use agentengine_render::{Format, Pixels, Texture, TextureKind};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Channel {
    /// Height in the alpha of opaque colour.
    Height,
    /// Occlusion and roughness beside tangent normal XY. Ground is a dielectric.
    Orm,
}

#[derive(Default)]
pub(super) struct Packed(HashMap<(Channel, Option<String>, String), Option<Texture>>);

impl Packed {
    pub(super) fn get(
        &mut self,
        channel: Channel,
        image: Option<&str>,
        map: Option<&str>,
        library: &Library,
    ) -> Option<Texture> {
        let file = map?;
        let key = (channel, image.map(str::to_owned), file.to_owned());
        self.0
            .entry(key)
            .or_insert_with(|| {
                let read = |name: &str| {
                    let (path, stored) = library.find::<Stored>(name)?;
                    if stored.layers != 1 {
                        return Err(Fault::new("a terrain layer takes a single picture")
                            .at(format!("assets/{path}"), 0)
                            .fix("use one picture instead of an array in assets.toml"));
                    }
                    Ok(stored)
                };
                let load = || {
                    let map = read(file)?;
                    let base = image.map(read).transpose()?;
                    pack(channel, base.as_deref(), &map)
                };
                load().map_err(|fault| library.fault(fault)).ok()
            })
            .clone()
    }
}

fn pack(channel: Channel, base: Option<&Stored>, map: &Stored) -> Result<Texture> {
    let (width, height) = base.unwrap_or(map).level_size(0);
    let mut bytes = match base {
        Some(image) => image.rgba(0, 0),
        // A constant base colour (neutral grain) or a level normal.
        None => [128u8; 4].repeat(width as usize * height as usize),
    };
    let level = (0..map.levels)
        .rfind(|&i| {
            let (w, h) = map.level_size(i);
            w >= width && h >= height
        })
        .unwrap_or(0);
    let (w, h) = map.level_size(level);
    let data = map.rgba(0, level);
    let put = |out: &mut [u8; 4], r, g| match channel {
        Channel::Height => out[3] = r,
        Channel::Orm => (out[2], out[3]) = (r, g),
    };
    if (w, h) == (width, height) {
        for (out, pixel) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(data.as_chunks::<4>().0) {
            put(out, pixel[0], pixel[1]);
        }
    } else {
        // A smaller map still covers the entire tile. Sample at centres and wrap at its edges.
        let axis = |count: u32, source: u32, at: u32| {
            let position = (at as f32 + 0.5) * source as f32 / count as f32 - 0.5;
            let first = (position.floor() as i32).rem_euclid(source as i32) as u32;
            (first, (first + 1) % source, position - position.floor())
        };
        let columns = (0..width).map(|x| axis(width, w, x)).collect::<Vec<_>>();
        for (y, row) in bytes.chunks_exact_mut(width as usize * 4).enumerate() {
            let (top, bottom, v) = axis(height, h, y as u32);
            for (out, &(left, right, u)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                let sample = |part: usize| {
                    let at = |x: u32, y: u32| f32::from(data[(y * w + x) as usize * 4 + part]);
                    let across = |y| at(left, y) * (1. - u) + at(right, y) * u;
                    (across(top) * (1. - v) + across(bottom) * v).round() as u8
                };
                put(out, sample(0), sample(1));
            }
        }
    }
    let levels = add_levels(width, height, &mut bytes);
    let pixels = Pixels { size: [width, height, 1], kind: TextureKind::D2, format: Format::Rgba8, bytes };
    Texture::mipmapped(pixels, levels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_levels_keep_height_cavity_roughness_and_normal_xy() {
        let image = Stored::new(4, 2, [64, 127, 189, 231].repeat(8)).unwrap();
        let mask = Stored::new(2, 1, vec![0, 128, 255, 255, 200, 32, 255, 255]).unwrap();
        let bytes = |channel| {
            let Texture::Mipmapped(image, levels) = pack(channel, Some(&image), &mask).unwrap() else { unreachable!() };
            assert_eq!((image.size, levels, image.format), ([4, 2, 1], 3, Format::Rgba8));
            image.bytes.clone()
        };
        let colors = bytes(Channel::Height);
        let bumps = bytes(Channel::Orm);
        // Across one tile the centres in source texels are -0.25, 0.25, 0.75, 1.25.
        for (i, height) in [50, 50, 150, 150, 50, 50, 150, 150, 50, 150, 100].into_iter().enumerate() {
            assert_eq!(colors.as_chunks::<4>().0[i], [64, 127, 189, height]);
            let roughness = match height {
                50 => 104,
                150 => 56,
                _ => 80,
            };
            assert_eq!(bumps.as_chunks::<4>().0[i], [64, 127, height, roughness]);
        }
    }
}
