//! Pictures in blocks of 4 x 4 texels, which a graphics card reads as they are. 16 bytes for a block in place of 64
//! is a quarter of the memory, and faster to draw.
//!
//! Colors become BC7, with all eight modes available. Bumps become BC5, which keeps red and green apart.
use crate::texture::{Format, WIDEST};
use agentengine_core::{Fault, Result, jobs};
use pnblock::{Effort, PixelFormat, Pixels, PixelsMut, bc7};

type Texel = [u8; 4];

/// One level of RGBA8 in blocks. A side that is no multiple of 4 repeats its last texel.
pub(crate) fn encode(format: Format, width: u32, height: u32, rgba: &[u8], effort: Effort) -> Result<Vec<u8>> {
    if format == Format::Bc7 {
        // Every band starts on a block boundary. Without rate-distortion optimization the bands are independent.
        let encoder = bc7::Encoder::new(bc7::Settings::new(effort).with_exact_extremes(true));
        let stride = width as usize * 4;
        let encode_band = |band: &[u8]| -> Result<Vec<u8>> {
            let rows = (band.len() / stride) as u32;
            let mut blocks = vec![0; format.size(width, rows)];
            encoder.encode(Pixels::rgba8(band, width, rows, stride), &mut blocks).map_err(|error| {
                Fault::new(format!("cannot encode BC7: {error}"))
                    .fix("export the image again or leave out `compress` in assets.toml")
            })?;
            Ok(blocks)
        };
        // Small mips fit in one band. Avoid starting a job and copying them again.
        const ROWS: usize = 16;
        if height as usize <= ROWS {
            return encode_band(rgba);
        }
        let bands = rgba.chunks(stride * ROWS).collect::<Vec<_>>();
        let encoded = jobs::map(&bands, |band| encode_band(band));
        return Ok(encoded.into_iter().collect::<Result<Vec<_>>>()?.concat());
    }
    debug_assert_eq!(format, Format::Bc5);
    let (texels, _) = rgba.as_chunks::<4>();
    let (width, height) = (width as usize, height as usize);
    let rows: Vec<usize> = (0..height.div_ceil(4)).collect();
    let row = |row: &usize| -> Vec<u8> {
        let block = |column: usize| {
            bumps(&std::array::from_fn(|i| {
                let (x, y) = ((column * 4 + i % 4).min(width - 1), (row * 4 + i / 4).min(height - 1));
                texels[y * width + x]
            }))
        };
        (0..width.div_ceil(4)).flat_map(block).collect()
    };
    Ok(jobs::map(&rows, row).concat())
}

/// Check the size of a whole level before decoding, including partial blocks of smaller levels.
pub fn decode_checked(format: Format, width: u32, height: u32, bytes: &[u8]) -> Result<Vec<u8>> {
    if !(1..=WIDEST).contains(&width) || !(1..=WIDEST).contains(&height) || bytes.len() != format.size(width, height) {
        return Err(Fault::new(format!("invalid {width} x {height} {format:?} image with {} bytes", bytes.len()))
            .fix("give the complete rows of this level, including whole blocks at each edge"));
    }
    if format.is_astc() {
        return crate::astc::decode(format, width, height, bytes);
    }
    Ok(decode(format, width, height, bytes))
}

/// The alpha of one texel, counted along rows from the upper left of a compressed block.
/// A ray through a cutout needs no allocation and no other part of the picture.
pub fn block_alpha(format: Format, block: &[u8; 16], texel: usize) -> Option<u8> {
    if texel >= format.block().pow(2) as usize {
        return None;
    }
    match format {
        Format::Rgba8 => None,
        Format::Bc3 => Some(channel_texels(&block[..8])[texel]),
        Format::Bc5 => Some(255),
        Format::Bc7 => Some(color_texels(block)[texel][3]),
        Format::Astc4 | Format::Astc6 => crate::astc::alpha(format, block, texel),
    }
}

/// One level as RGBA8, for whatever cannot read blocks. The blue of bumps is made again from the other two.
/// Use [`decode_checked`] for untrusted slices. A malformed ASTC level here gives an empty image.
pub fn decode(format: Format, width: u32, height: u32, bytes: &[u8]) -> Vec<u8> {
    if format.is_astc() {
        return decode_checked(format, width, height, bytes).unwrap_or_default();
    }
    if format == Format::Rgba8 {
        return bytes.to_vec();
    }
    let mut out = vec![0; width as usize * height as usize * 4];
    if out.is_empty() {
        return out;
    }
    // Let the SIMD decoder write a whole image directly. A single alpha sample for a probe needs just one
    // block. The block path also keeps any complete blocks in a short slice.
    if format == Format::Bc7 && bytes.len() > 16 {
        let pixels = PixelsMut::new(&mut out, width, height, width as usize * 4, PixelFormat::Rgba8);
        if pnblock::decode(pnblock::Format::Bc7, bytes, pixels).is_ok() {
            return out;
        }
    }
    visit(format, width, height, bytes, |i, texel| out[i..i + 4].copy_from_slice(&texel));
    out
}

/// Sum of squared changes in the channels kept by the blocks. Check a large image
/// while it is still on hand, without making another full-size copy.
pub(crate) fn loss(format: Format, width: u32, height: u32, bytes: &[u8], rgba: &[u8], kept: usize) -> u64 {
    let mut sum = 0;
    visit(format, width, height, bytes, |i, texel| {
        for c in 0..kept {
            sum += u64::from(rgba[i + c].abs_diff(texel[c])).pow(2);
        }
    });
    sum
}

fn visit(format: Format, width: u32, height: u32, bytes: &[u8], mut see: impl FnMut(usize, Texel)) {
    let one: fn(&[u8; 16]) -> [Texel; 16] = match format {
        Format::Rgba8 | Format::Astc4 | Format::Astc6 => unreachable!("only BC blocks"),
        Format::Bc3 => old_texels,
        Format::Bc5 => bump_texels,
        Format::Bc7 => color_texels,
    };
    let (width, height) = (width as usize, height as usize);
    for (at, block) in bytes.as_chunks::<16>().0.iter().enumerate() {
        let (left, top) = (at % width.div_ceil(4) * 4, at / width.div_ceil(4) * 4);
        for (i, texel) in one(block).into_iter().enumerate() {
            let (x, y) = (left + i % 4, top + i / 4);
            if x < width && y < height {
                see((y * width + x) * 4, texel);
            }
        }
    }
}

#[derive(Default)]
struct Bits {
    all: u128,
    at: u32,
}
impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.all |= u128::from(value) << self.at;
        self.at += count;
    }
    fn take(&mut self, count: u32) -> i32 {
        let value = (self.all >> self.at) as u32 & ((1 << count) - 1);
        self.at += count;
        value as i32
    }
}

/// A reserved prefix (no mode bit) decodes to transparent black.
fn color_texels(block: &[u8; 16]) -> [Texel; 16] {
    bc7::Block::parse(block).map_or([[0; 4]; 16], |block| block.decode())
}

/// Red and green, each with 8 steps between its smallest and its largest value.
fn bumps(texels: &[Texel; 16]) -> [u8; 16] {
    let mut out = [0; 16];
    for c in 0..2 {
        out[c * 8..][..8].copy_from_slice(&channel(texels.map(|t| t[c])));
    }
    out
}

fn channel(values: [u8; 16]) -> [u8; 8] {
    let (low, high) = values.iter().fold((255, 0), |(low, high), v| (low.min(*v), high.max(*v)));
    let mut best = (u32::MAX, [0; 8]);
    // Ends a little inside are often better, because few values lie at the edge.
    for inset in 0..=(high - low).min(24) / 8 {
        let (first, last) = (high - inset, low + inset);
        if first <= last && inset > 0 {
            break;
        }
        let shades = shades(first, last);
        let (mut bits, mut error) = (Bits::default(), 0);
        for value in values {
            let far = |i: &usize| u32::from(shades[*i].abs_diff(value)).pow(2);
            let step = (0..8).min_by_key(far).unwrap_or(0);
            error += far(&step);
            bits.put(step as u32, 3);
        }
        if error < best.0 {
            let mut block = [0; 8];
            (block[0], block[1]) = (first, last);
            block[2..].copy_from_slice(&bits.all.to_le_bytes()[..6]);
            best = (error, block);
        }
    }
    best.1
}

fn shades(first: u8, last: u8) -> [u8; 8] {
    let (a, b) = (u32::from(first), u32::from(last));
    let mix = |i: u32, steps: u32| ((a * (steps - i) + b * i + steps / 2) / steps) as u8;
    if first > last {
        [first, last, mix(1, 7), mix(2, 7), mix(3, 7), mix(4, 7), mix(5, 7), mix(6, 7)]
    } else {
        [first, last, mix(1, 5), mix(2, 5), mix(3, 5), mix(4, 5), 0, 255]
    }
}

fn channel_texels(block: &[u8]) -> [u8; 16] {
    let shades = shades(block[0], block[1]);
    let mut six = [0; 16];
    six[..6].copy_from_slice(&block[2..8]);
    let mut bits = Bits { all: u128::from_le_bytes(six), at: 0 };
    std::array::from_fn(|_| shades[bits.take(3) as usize])
}

fn bump_texels(block: &[u8; 16]) -> [Texel; 16] {
    let (red, green) = (channel_texels(&block[..8]), channel_texels(&block[8..]));
    std::array::from_fn(|i| {
        let [x, y] = [red[i], green[i]].map(|v| f32::from(v) / 127.5 - 1.);
        let up = (1. - x * x - y * y).max(0.).sqrt();
        [red[i], green[i], (up * 127.5 + 127.5).round() as u8, 255]
    })
}

/// BC3, which files of others have: alpha like one channel of bumps, and four colors.
fn old_texels(block: &[u8; 16]) -> [Texel; 16] {
    let alpha = channel_texels(&block[..8]);
    let word = |i: usize| u16::from_le_bytes([block[i], block[i + 1]]);
    let wide = |c: u16| {
        let part = |shift: u16, bits: u16| {
            let v = c >> shift & ((1 << bits) - 1);
            i32::from(v << (8 - bits) | v >> (2 * bits - 8))
        };
        [part(11, 5), part(5, 6), part(0, 5)]
    };
    let (a, b) = (wide(word(8)), wide(word(10)));
    let picks = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
    std::array::from_fn(|i| {
        let (x, y) = [(3, 0), (0, 3), (2, 1), (1, 2)][(picks >> (2 * i) & 3) as usize];
        let c: [u8; 3] = std::array::from_fn(|c| ((a[c] * x + b[c] * y + 1) / 3) as u8);
        [c[0], c[1], c[2], alpha[i]]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decoder used for older packs, which only ever wrote mode 6.
    fn mode_six(block: [u8; 16]) -> [Texel; 16] {
        const STEPS: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
        let mut bits = Bits { all: u128::from_le_bytes(block), at: 7 };
        let mut ends = [[0; 4]; 2];
        for c in 0..4 {
            ends[0][c] = bits.take(7);
            ends[1][c] = bits.take(7);
        }
        let [a, b] = ends.map(|end| {
            let shared = bits.take(1);
            end.map(|v| v << 1 | shared)
        });
        std::array::from_fn(|i| {
            let t = STEPS[bits.take(if i == 0 { 3 } else { 4 }) as usize];
            std::array::from_fn(|c| (((64 - t) * a[c] + t * b[c] + 32) >> 6) as u8)
        })
    }

    /// Lay out the blocks with a second decoder, then crop the last row and column of blocks.
    fn independent(width: u32, height: u32, bytes: &[u8]) -> Vec<u8> {
        let across = width.div_ceil(4) as usize;
        let stride = across * 16;
        let mut padded = vec![0; stride * height.next_multiple_of(4) as usize];
        for (i, block) in bytes.chunks_exact(16).enumerate() {
            let start = i / across * 4 * stride + i % across * 16;
            bcdec_rs::bc7(block, &mut padded[start..], stride);
        }
        padded.chunks_exact(stride).take(height as usize).flat_map(|row| &row[..width as usize * 4]).copied().collect()
    }

    #[test]
    fn all_eight_modes_agree_with_an_independent_decoder() {
        let mut random = blake3::Hasher::new().finalize_xof();
        let mut image = Vec::new();
        for mode in 0..8 {
            for _ in 0..256 {
                let mut block = [0; 16];
                random.fill(&mut block);
                // The first set bit is the mode, the following bits already carry data.
                block[0] = (block[0] & (0xff << mode)) | (1 << mode);
                let texels = decode(Format::Bc7, 4, 4, &block);
                assert_eq!(texels, independent(4, 4, &block), "mode {mode}, {block:?}");
                if mode == 6 {
                    assert_eq!(texels, mode_six(block).as_flattened());
                }
                image.extend(block);
            }
        }
        assert_eq!(decode(Format::Bc7, 256, 128, &image), independent(256, 128, &image));
        assert_eq!(decode(Format::Bc7, 4, 4, &[0; 16]), [0; 64]);
        assert_eq!(decode(Format::Bc7, 8, 4, &[0; 32]), [0; 128]);
    }

    #[test]
    fn cutouts_keep_exact_alpha_even_beside_partial_coverage() {
        // More than a band, with partial blocks at both edges, like a smaller mip.
        let (w, h) = (71, 35);
        let mut rgba = vec![0; (w * h * 4) as usize];
        blake3::Hasher::new().finalize_xof().fill(&mut rgba);
        for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
            pixel[3] = [0, 255, pixel[3]][i % 3];
        }
        for effort in [Effort::Fast, Effort::Default] {
            let bytes = encode(Format::Bc7, w, h, &rgba, effort).unwrap();
            let mut whole = vec![0; Format::Bc7.size(w, h)];
            bc7::Encoder::new(bc7::Settings::new(effort).with_exact_extremes(true))
                .encode(Pixels::rgba8(&rgba, w, h, w as usize * 4), &mut whole)
                .unwrap();
            assert_eq!(bytes, whole);
            let back = independent(w, h, &bytes);
            assert_eq!(decode(Format::Bc7, w, h, &bytes), back);
            for (&original, &alpha) in rgba.iter().zip(&back).skip(3).step_by(4) {
                if matches!(original, 0 | 255) {
                    assert_eq!(alpha, original, "{effort:?}");
                }
            }
        }
    }

    #[test]
    fn bc7_quality_on_gradients_cutouts_and_multicolored_cells() {
        const SIDE: u32 = 256;
        let picture = |shade: fn(u32, u32) -> Texel| -> Vec<u8> {
            (0..SIDE * SIDE).flat_map(|i| shade(i % SIDE, i / SIDE)).collect()
        };
        let gradient = picture(|x, y| [x as u8, y as u8, ((2 * x + y) / 3) as u8, 255]);
        let cutout = picture(|x, y| {
            let (u, v) = (x.abs_diff(128), y.abs_diff(128));
            let radius = u * u + v * v;
            let alpha = ((112u32 * 112 + 224).saturating_sub(radius) * 255 / 448).min(255);
            [50 + u as u8, 120 + v as u8, 50 + (u * v / 90) as u8, alpha as u8]
        });
        let cells = picture(|x, y| {
            let noise = |i: u32| {
                let n = i.wrapping_mul(0x9e37_79b1) ^ 0x5bd1_e995;
                let n = (n ^ (n >> 15)).wrapping_mul(0x85eb_ca6b);
                n ^ (n >> 13)
            };
            let grain = (noise(y * SIDE + x) % 13) as i32 - 6;
            let cell = noise((x + (y % 29).abs_diff(14)) / 19 + (y / 17) * 1024);
            let channel = |shift: u32| (((cell >> shift) & 255) as i32 + grain).clamp(0, 255) as u8;
            [channel(0), channel(8), channel(16), 255]
        });
        // Mode 6 alone gave 49.68, 50.42 and 33.10 dB. Score RGB for opaque images and RGBA for the cutout.
        let cases = [
            ("gradient", gradient, 3, [53., 54.]),
            ("cutout", cutout, 4, [52., 52.5]),
            ("cells", cells, 3, [47., 48.]),
        ];
        let mut used = [false; 8];
        for (name, rgba, kept, floors) in cases {
            for (effort, floor) in [Effort::Fast, Effort::Default].into_iter().zip(floors) {
                let bytes = encode(Format::Bc7, SIDE, SIDE, &rgba, effort).unwrap();
                for block in bytes.chunks_exact(16) {
                    used[block[0].trailing_zeros() as usize] = true;
                }
                let back = independent(SIDE, SIDE, &bytes);
                let sum: u64 = rgba
                    .chunks_exact(4)
                    .zip(back.chunks_exact(4))
                    .map(|(a, b)| (0..kept).map(|c| u64::from(a[c].abs_diff(b[c])).pow(2)).sum::<u64>())
                    .sum();
                let db = 10. * (255f64.powi(2) * f64::from(SIDE * SIDE) * kept as f64 / sum as f64).log10();
                assert!(db >= floor, "{name} at {effort:?}: {db:.2} dB");
            }
        }
        assert_eq!(used, [true; 8]);
    }

    /// The mean of the squares of all differences, in the channels that count.
    fn error(format: Format, width: u32, height: u32, rgba: &[u8], channels: usize) -> f64 {
        let bytes = encode(format, width, height, rgba, Effort::Default).unwrap();
        assert_eq!(bytes.len(), format.size(width, height));
        let back = decode(format, width, height, &bytes);
        let far =
            |(i, (a, b)): (usize, (&u8, &u8))| if i % 4 < channels { f64::from(a.abs_diff(*b)).powi(2) } else { 0. };
        let sum = rgba.iter().zip(&back).enumerate().map(far).sum::<f64>();
        assert_eq!(loss(format, width, height, &bytes, rgba, channels), sum as u64);
        sum / f64::from(width * height) / channels as f64
    }

    #[test]
    fn blocks_look_like_what_they_were_made_of() {
        let (width, height) = (20u32, 14u32);
        let picture = |shade: fn(f32, f32) -> [f32; 4]| -> Vec<u8> {
            (0..width * height)
                .flat_map(|i| shade((i % width) as f32 / 20., (i / width) as f32 / 14.).map(|v| (v * 255.) as u8))
                .collect()
        };
        let soft = picture(|x, y| [0.3 + 0.4 * x, 0.5 + 0.2 * y, 0.9 - 0.3 * x, 1.]);
        assert!(error(Format::Bc7, width, height, &soft, 4) < 5.);
        let leaf = picture(|x, y| [0.2, 0.6 * x, 0.1, if x + y > 1. { 1. } else { 0. }]);
        assert!(error(Format::Bc7, width, height, &leaf, 4) < 40.);
        let wave = picture(|x, y| [0.5 + 0.3 * (x * 9.).sin(), 0.5 + 0.3 * (y * 7.).cos(), 1., 1.]);
        assert!(error(Format::Bc5, width, height, &wave, 2) < 12.);
        // Every computer makes the same blocks. The pictures here come from products alone.
        let made = [(Format::Bc7, &soft), (Format::Bc7, &leaf), (Format::Bc5, &soft)];
        let made =
            made.map(|(format, picture)| encode(format, width, height, picture, Effort::Default).unwrap()).concat();
        assert_eq!(&blake3::hash(&made).to_hex()[..16], "586ae20aaca782cd");
        // A single color stays exactly as it is, and solid is solid.
        let plain = [200, 77, 31, 255].repeat(16);
        assert_eq!(decode(Format::Bc7, 4, 4, &encode(Format::Bc7, 4, 4, &plain, Effort::Default).unwrap()), plain);
    }

    #[test]
    fn blocks_of_other_tools_can_be_read() {
        // Red to black, alpha 255 to 0, and each texel of the first row takes another step.
        let mut block = [0u8; 16];
        (block[0], block[1], block[2]) = (255, 0, 0b1000);
        (block[8], block[9], block[12]) = (0, 0xf8, 0b1110_0100);
        let texels = old_texels(&block);
        assert_eq!(texels[..4], [[255, 0, 0, 255], [0, 0, 0, 0], [170, 0, 0, 255], [85, 0, 0, 255]]);
    }
}
