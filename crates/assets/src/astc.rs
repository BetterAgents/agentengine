//! A small colour texture has one format for all its layers and levels. Only a cooker needs the encoder.
use crate::{Format, Texture, blocks};
use agentengine_core::{Fault, Result};
use pnblock::Effort;
use rusty_dds::astc::{self, AstcBlockKind, AstcFootprint, AstcProfile};

#[cfg(feature = "astc-encoder")]
mod encoder;
#[cfg(test)]
mod tests;

/// Which blocks a destination can use for `compress = "small"`. With neither, keep RGBA8.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureTarget {
    pub astc: bool,
    pub bc: bool,
}

impl TextureTarget {
    /// A common pack for desktop systems, also used by peers comparing the hashes of their files.
    pub const DESKTOP: Self = Self { astc: false, bc: true };
    /// Exports run on the destination system. Only Apple silicon can count on ASTC among these desktops.
    pub const NATIVE: Self = Self { astc: cfg!(all(target_os = "macos", target_arch = "aarch64")), bc: true };

    pub(crate) fn available(self) -> Self {
        Self { astc: self.astc && cfg!(feature = "astc-encoder"), ..self }
    }
}

fn footprint(format: Format) -> AstcFootprint {
    if format == Format::Astc6 { AstcFootprint::B6X6 } else { AstcFootprint::B4X4 }
}

fn bad(format: Format) -> Fault {
    Fault::new(format!("invalid or HDR blocks in a {format:?} texture")).fix("cook the image again as 8-bit RGBA")
}

/// Validate the header and every partition without reconstructing the pixels on cards that read ASTC.
pub(crate) fn check(format: Format, data: &[u8]) -> Result<()> {
    let fp = footprint(format);
    let (blocks, tail) = data.as_chunks::<16>();
    if !tail.is_empty() {
        return Err(bad(format));
    }
    for block in blocks {
        let info = astc::inspect_block(block, fp);
        match info.kind {
            AstcBlockKind::VoidExtentLdr => {}
            // Only the LDR colour endpoint modes of the ASTC format.
            AstcBlockKind::Normal
                if info.endpoint_modes[..info.partitions as usize]
                    .iter()
                    .all(|mode| matches!(mode, 0 | 1 | 4..=6 | 8..=10 | 12 | 13)) => {}
            _ => return Err(bad(format)),
        }
    }
    Ok(())
}

// The surface decoder prepares lookup tables for an entire image. A probe hits only one block.
pub(crate) fn alpha(format: Format, block: &[u8; 16], texel: usize) -> Option<u8> {
    let mut pixels = [[0; 4]; 6 * 6];
    let status = astc::decode_block_rgba8(block, footprint(format), AstcProfile::Ldr, &mut pixels);
    matches!(status, astc::AstcBlockStatus::Ok).then(|| pixels[texel][3])
}

pub(crate) fn decode(format: Format, w: u32, h: u32, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut rgba = vec![0; Format::Rgba8.size(w, h)];
    let report = astc::decode_rgba8_into(bytes, w, h, 1, footprint(format), AstcProfile::Ldr, &mut rgba)
        .map_err(|_| bad(format))?;
    if report.illegal_blocks != 0 || report.hdr_in_ldr_blocks != 0 {
        return Err(bad(format));
    }
    Ok(rgba)
}

/// Compare the visible pixels, without the repeated edge of a partial block. The material can multiply
/// alpha or choose its own cut, so a count of pixels on one side of a fixed threshold is insufficient.
fn fits(original: &[u8], decoded: &[u8], largest: bool) -> bool {
    let mut error = 0u64;
    for (a, b) in original.as_chunks::<4>().0.iter().zip(decoded.as_chunks::<4>().0) {
        if a[3] != b[3] {
            return false;
        }
        if largest {
            for i in 0..3 {
                error += u64::from(a[i].abs_diff(b[i])).pow(2);
            }
        }
    }
    // Strictly above 40 dB on the largest level of each layer. Use integers to decide on every machine.
    // An exact alpha channel must not dilute a colour error, even on a single translucent pixel.
    let count = (original.len() / 4) as u64 * 3;
    error * 10_000 < count * 255 * 255
}

pub(crate) fn small(image: &Texture, target: TextureTarget, effort: Effort) -> Result<Option<(Format, Vec<u8>)>> {
    let aligned = |side| image.width.is_multiple_of(side) && image.height.is_multiple_of(side);
    #[cfg(feature = "astc-encoder")]
    if target.astc {
        for (format, thorough) in [(Format::Astc6, false), (Format::Astc6, true), (Format::Astc4, false)] {
            if !aligned(format.block()) {
                continue;
            }
            let failed = |e| {
                Fault::new(format!("cannot encode {format:?} blocks ({e:?})"))
                    .fix("use `compress = \"none\"` in assets.toml or export the picture again")
            };
            let mut encoder = encoder::Encoder::new(format.block(), thorough).map_err(failed)?;
            let encode = |w, h, rgba: &[u8]| {
                let mut data = vec![0; format.size(w, h)];
                encoder.write(w, h, rgba, &mut data).map_err(failed)?;
                Ok(data)
            };
            if let Some(data) = try_blocks(image, format, encode)? {
                return Ok(Some((format, data)));
            }
        }
    }
    if target.bc && aligned(4) {
        let encode = |w, h, rgba: &[u8]| blocks::encode(Format::Bc7, w, h, rgba, effort);
        if let Some(data) = try_blocks(image, Format::Bc7, encode)? {
            return Ok(Some((Format::Bc7, data)));
        }
    }
    Ok(None)
}

fn try_blocks(
    image: &Texture,
    format: Format,
    mut encode: impl FnMut(u32, u32, &[u8]) -> Result<Vec<u8>>,
) -> Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    for layer in 0..image.layers {
        for level in 0..image.levels {
            let (w, h) = image.level_size(level);
            let rgba = image.level(layer, level);
            let blocks = encode(w, h, rgba)?;
            let decoded = blocks::decode_checked(format, w, h, &blocks)?;
            if !fits(rgba, &decoded, level == 0) {
                return Ok(None);
            }
            data.extend(blocks);
        }
    }
    Ok(Some(data))
}
