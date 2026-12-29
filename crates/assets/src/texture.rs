//! Textures: single images, arrays and atlases, with all their levels.
//!
//! Levels are averaged from the stored numbers without a conversion to linear
//! light, because the reference game does that and distant surfaces would look
//! different otherwise. Whether a shader reads the colours as sRGB is up to the
//! shader.
use crate::assets::Asset;
use crate::manifest::Kind;
use crate::recipe::{Compress, TextureSettings};
use crate::{TextureTarget, astc, blob, blocks, dds, svg};
use agentengine_core::{Fault, Rect2i, Result, Vec2i};
use indexmap::IndexMap;
use pnblock::Effort;
use serde::{Deserialize, Serialize};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// Four bytes per texel, not multiplied by alpha.
    Rgba8,
    /// Blocks of 4 x 4 texels in 16 bytes, also called DXT5. Only from files that have them.
    Bc3,
    /// Bumps in blocks of 16 bytes: only red and green.
    Bc5,
    /// Colors in blocks of 16 bytes.
    Bc7,
    /// LDR colour, 16 bytes per 4 x 4 or 6 x 6 texels.
    Astc4,
    Astc6,
}

impl Format {
    /// Texels along each side of a block, or one for uncompressed pixels.
    pub fn block(self) -> u32 {
        match self {
            Self::Rgba8 => 1,
            Self::Bc3 | Self::Bc5 | Self::Bc7 | Self::Astc4 => 4,
            Self::Astc6 => 6,
        }
    }

    pub(crate) fn is_astc(self) -> bool {
        matches!(self, Self::Astc4 | Self::Astc6)
    }

    /// Bytes of one row of texels or blocks, and the number of such rows.
    pub fn rows(self, width: u32, height: u32) -> (usize, usize) {
        let side = self.block();
        let unit = if side == 1 { 4 } else { 16 };
        (width.div_ceil(side) as usize * unit, height.div_ceil(side) as usize)
    }

    pub(crate) fn size(self, width: u32, height: u32) -> usize {
        let (row, rows) = self.rows(width, height);
        row * rows
    }
}

/// The widest texture and the most layers that every graphics card we support
/// can hold.
pub(crate) const WIDEST: u32 = 16384;
const MOST_LAYERS: u32 = 2048;
/// From how many texels on an image inside a model is worth blocks. Smaller ones take less than 2 MB.
const LARGE: usize = 512 * 512;
/// The mean square by which its blocks may be off, of 255: a signal of 36 dB.
const WORST: u64 = 16;

/// Where an image went in an array or atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub layer: u32,
    /// In texels of the largest level.
    pub rect: Rect2i,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Texture {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub levels: u32,
    /// The images of an array or atlas by their asset path, in recipe order.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub regions: IndexMap<String, Region>,
    #[serde(skip)]
    data: Vec<u8>,
}

impl Texture {
    /// From RGBA8 texels, row by row from the upper left, with one level.
    pub fn new(width: u32, height: u32, texels: Vec<u8>) -> Result<Self> {
        Self::single(Format::Rgba8, width, height, 1, texels)
    }

    /// All bytes, ready for an upload in layer-major order: every level of the
    /// first layer from large to small, then the next layer.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn level_size(&self, level: u32) -> (u32, u32) {
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }

    pub fn level(&self, layer: u32, level: u32) -> &[u8] {
        let size = |levels| (0..levels).map(|l| self.bytes(l)).sum::<usize>();
        let start = layer as usize * size(self.levels) + size(level);
        &self.data[start..start + self.bytes(level)]
    }

    fn bytes(&self, level: u32) -> usize {
        let (width, height) = self.level_size(level);
        self.format.size(width, height)
    }

    pub(crate) fn single(format: Format, width: u32, height: u32, levels: u32, data: Vec<u8>) -> Result<Self> {
        let texture = Self { format, width, height, layers: 1, levels, regions: IndexMap::new(), data };
        texture.checked()
    }

    fn checked(self) -> Result<Self> {
        let side = 1..=WIDEST;
        let most_levels = 1 + self.width.max(self.height).max(1).ilog2();
        if !side.contains(&self.width)
            || !side.contains(&self.height)
            || !(1..=MOST_LAYERS).contains(&self.layers)
            || !(1..=most_levels).contains(&self.levels)
        {
            return Err(Fault::new(format!(
                "a texture of {} x {} with {} layers and {} levels",
                self.width, self.height, self.layers, self.levels
            ))
            .fix(format!("export it again, with at most {WIDEST} x {WIDEST} texels")));
        }
        let fits = |region: &Region| {
            let (from, size) = (region.rect.position, region.rect.size);
            let inside = |from: i64, size: i64, all: u32| from >= 0 && size > 0 && from + size <= i64::from(all);
            region.layer < self.layers
                && inside(from.x(), size.x(), self.width)
                && inside(from.y(), size.y(), self.height)
        };
        let block = self.format.block();
        if self.format.is_astc() && (!self.width.is_multiple_of(block) || !self.height.is_multiple_of(block)) {
            return Err(Fault::new(format!(
                "{} x {} does not fit {block} x {block} ASTC blocks",
                self.width, self.height
            ))
            .fix("cook this texture again with both sides divisible by the block size"));
        }
        if let Some((name, _)) = self.regions.iter().find(|(_, region)| !fits(region)) {
            return Err(Fault::new(format!("{name} lies outside the texture")).fix("cook the assets again"));
        }
        let size = self.layers as usize * (0..self.levels).map(|l| self.bytes(l)).sum::<usize>();
        if self.data.len() != size {
            return Err(Fault::new(format!("{} bytes of texels instead of {size}", self.data.len()))
                .fix("export the image again"));
        }
        Ok(self)
    }

    /// Model images use blocks only when large enough and accurate enough.
    pub(crate) fn compressed(
        self,
        compress: Compress,
        automatic: bool,
        effort: Effort,
        target: TextureTarget,
    ) -> Result<Self> {
        let texels = self.width as usize * self.height as usize;
        let format = match compress {
            Compress::None => return Ok(self),
            Compress::Small => {
                if automatic && texels < LARGE {
                    return Ok(self);
                }
                return match astc::small(&self, target, effort)? {
                    Some((format, data)) => Self { format, data, ..self }.checked(),
                    None => Ok(self),
                };
            }
            Compress::Sky if self.width != self.height * 2 || self.width < 1024 || !self.height.is_multiple_of(4) => {
                return Ok(self);
            }
            Compress::Color | Compress::Sky => Format::Bc7,
            Compress::Normal => Format::Bc5,
        };
        let fits = self.width.is_multiple_of(4) && self.height.is_multiple_of(4);
        if automatic && (texels < LARGE || !fits) {
            return Ok(self);
        }
        if !fits {
            let cause = format!("{} x {} texels cannot be compressed in blocks of 4 x 4", self.width, self.height);
            return Err(Fault::new(cause).fix("give it sides that 4 divides, or leave out `compress` in assets.toml"));
        }
        let mut data = Vec::with_capacity(level_bytes(format, self.width, self.height, self.levels) + HEADER);
        for level in 0..self.levels {
            let (width, height) = self.level_size(level);
            let rgba = self.level(0, level);
            let encoded = blocks::encode(format, width, height, rgba, effort)?;
            if level == 0 && automatic {
                let kept = if compress == Compress::Normal { 2 } else { 4 };
                let sum = blocks::loss(format, width, height, &encoded, rgba, kept);
                if sum > WORST * (texels * kept) as u64 {
                    return Ok(self);
                }
            }
            data.extend(encoded);
        }
        Self { format, data, ..self }.checked()
    }

    /// A level as RGBA8, whatever its format is.
    pub fn rgba(&self, layer: u32, level: u32) -> Vec<u8> {
        let (width, height) = self.level_size(level);
        blocks::decode(self.format, width, height, self.level(layer, level))
    }

    pub(crate) fn encode(mut self) -> Result<Vec<u8>> {
        let data = std::mem::take(&mut self.data);
        blob::pack(&self, data)
    }
}

impl Asset for Texture {
    const KIND: Kind = Kind::Texture;

    fn decode(_path: &str, bytes: &[u8]) -> Result<Self> {
        let (mut texture, data): (Self, _) = blob::unpack(bytes)?;
        texture.data = data;
        let texture = texture.checked()?;
        if texture.format.is_astc() {
            astc::check(texture.format, &texture.data)?;
        }
        Ok(texture)
    }
}

/// One image file with its levels.
pub(crate) fn cook(name: &str, bytes: &[u8], settings: &TextureSettings) -> Result<Texture> {
    if name.ends_with(".dds") {
        return dds::read(bytes);
    }
    let (width, height, data) = pixels(name, bytes, settings)?;
    prepare(width, height, data, settings)?.compressed(settings.compress, false, settings.effort, settings.target)
}

/// A picture inside a model may have more than eight bits per channel. Round it while
/// converting the decoded image to RGBA, and keep the same size limits as for a file.
pub(crate) fn embedded(bytes: &[u8], compress: Compress, effort: Effort, target: TextureTarget) -> Result<Texture> {
    let image = decode(bytes)?;
    let (width, height) = (image.width(), image.height());
    let settings = TextureSettings { alpha_border: image.color().has_alpha(), ..TextureSettings::default() };
    prepare(width, height, rgba(image, true), &settings)?.compressed(compress, true, effort, target)
}

fn prepare(width: u32, height: u32, mut data: Vec<u8>, settings: &TextureSettings) -> Result<Texture> {
    if settings.alpha_border {
        spread_colour(width, height, &mut data);
    }
    let levels = if settings.mipmaps { add_levels(width, height, &mut data) } else { 1 };
    Texture::single(Format::Rgba8, width, height, levels, data)
}

/// A picture file as it is, for tools that measure it or show it: width, height and RGBA with 8 bits, row by row from the
/// top.
pub fn picture(name: &str, bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    pixels(name, bytes, &TextureSettings { mipmaps: false, ..TextureSettings::default() })
}

fn pixels(name: &str, bytes: &[u8], settings: &TextureSettings) -> Result<(u32, u32, Vec<u8>)> {
    if name.ends_with(".svg") {
        return svg::draw(bytes, settings.scale);
    }
    let image = decode(bytes)?;
    if image.color().bytes_per_pixel() / image.color().channel_count() != 1 {
        return Err(Fault::new(format!("{:?} has more than 8 bits per channel", image.color()))
            .fix("save it with 8 bits per channel"));
    }
    Ok((image.width(), image.height(), rgba(image, settings.mipmaps)))
}

// A single cooked image has a short JSON header and its length at the end.
// Leave room in large allocations so adding those bytes does not copy all the texels.
const HEADER: usize = 96;

/// Convert a three-channel source directly into the buffer that will hold all the
/// levels. Keep an existing RGBA buffer and the image library's high bit depth conversion.
fn rgba(image: image::DynamicImage, mipmaps: bool) -> Vec<u8> {
    if mipmaps && let image::DynamicImage::ImageRgb8(ref source) = image {
        let (w, h) = source.dimensions();
        let mut data = Vec::with_capacity(level_bytes(Format::Rgba8, w, h, levels(w, h)) + HEADER);
        for &[r, g, b] in source.as_raw().as_chunks::<3>().0 {
            data.extend_from_slice(&[r, g, b, 255]);
        }
        return data;
    }
    image.into_rgba8().into_raw()
}

fn decode(bytes: &[u8]) -> Result<image::DynamicImage> {
    let bad = |e: String| Fault::new(e).fix("export the image again");
    let mut reader =
        image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| bad(e.to_string()))?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(WIDEST), Some(WIDEST));
    limits.max_alloc = Some(4 * u64::from(WIDEST) * u64::from(WIDEST));
    reader.limits(limits);
    reader.decode().map_err(|e| bad(e.to_string()))
}

/// Give each nearly transparent texel the colour of the closest visible one
/// within four texels. The first in reading order wins a tie.
fn spread_colour(width: u32, height: u32, data: &mut [u8]) {
    const RADIUS: usize = 4;
    const VISIBLE: u8 = 20;
    if data.as_chunks::<4>().0.iter().all(|p| p[3] >= VISIBLE) {
        return;
    }
    // Only invisible texels change. Their alpha never changes, so they cannot
    // pass colour on to the next texel and the source stays valid in place.
    let (width, height) = (width as usize, height as usize);
    for y in 0..height {
        for x in 0..width {
            let at = (y * width + x) * 4;
            if data[at + 3] >= VISIBLE {
                continue;
            }
            let mut best = usize::MAX;
            for v in y.saturating_sub(RADIUS)..=(y + RADIUS).min(height - 1) {
                for u in x.saturating_sub(RADIUS)..=(x + RADIUS).min(width - 1) {
                    let distance = x.abs_diff(u).pow(2) + y.abs_diff(v).pow(2);
                    let from = (v * width + u) * 4;
                    if distance < best && data[from + 3] >= VISIBLE {
                        best = distance;
                        data.copy_within(from..from + 3, at);
                    }
                }
            }
        }
    }
}

fn level_bytes(format: Format, width: u32, height: u32, levels: u32) -> usize {
    (0..levels).map(|i| format.size((width >> i).max(1), (height >> i).max(1))).sum()
}

fn levels(width: u32, height: u32) -> u32 {
    1 + width.max(height).max(1).ilog2()
}

/// Append levels of an RGBA8 picture down to a single texel. Returns how many there are now.
pub fn add_levels(width: u32, height: u32, data: &mut Vec<u8>) -> u32 {
    let levels = levels(width, height);
    let size = level_bytes(Format::Rgba8, width, height, levels);
    if size > data.capacity() {
        let mut all = Vec::with_capacity(size + HEADER);
        all.extend_from_slice(data);
        *data = all;
    }
    let (mut w, mut h, mut start) = (width as usize, height as usize, 0);
    for _ in 1..levels {
        let next = data.len();
        data.resize(next + (w / 2).max(1) * (h / 2).max(1) * 4, 0);
        let (previous, out) = data.split_at_mut(next);
        halve(w, h, &previous[start..], out);
        start = next;
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
    }
    levels
}

/// Average 2 x 2 texels, rounding halves up. The last row or column of an odd
/// size is left out.
fn halve(w: usize, h: usize, source: &[u8], out: &mut [u8]) {
    let right = if w == 1 { 0 } else { 4 };
    let down = if h == 1 { 0 } else { w * 4 };
    for y in 0..(h / 2).max(1) {
        for x in 0..(w / 2).max(1) {
            let at = y * 2 * w * 4 + x * 8;
            let write = (y * (w / 2).max(1) + x) * 4;
            for (offset, c) in (at..at + 4).enumerate() {
                let sum = u16::from(source[c])
                    + u16::from(source[c + right])
                    + u16::from(source[c + down])
                    + u16::from(source[c + right + down]);
                out[write + offset] = ((sum + 2) / 4) as u8;
            }
        }
    }
}

/// Stack images of one size into the layers of one texture.
pub(crate) fn stack(images: Vec<(String, Texture)>) -> Result<Texture> {
    let Some((_, first)) = images.first() else {
        return Err(Fault::new("an array without layers"));
    };
    let shape = |t: &Texture| (t.format, t.width, t.height, t.levels);
    if let Some((name, odd)) = images.iter().find(|(_, t)| shape(t) != shape(first)) {
        return Err(Fault::new(format!(
            "{name} is {} x {} with {} levels, the first layer {} x {} with {}",
            odd.width, odd.height, odd.levels, first.width, first.height, first.levels
        ))
        .fix("give all layers one size and the same settings"));
    }
    let mut array =
        Texture { layers: images.len() as u32, regions: IndexMap::new(), data: Vec::new(), ..first.clone() };
    let rect = Rect2i { position: Vec2i::ZERO, size: Vec2i::new(first.width as i32, first.height as i32) };
    for (layer, (name, image)) in images.into_iter().enumerate() {
        array.regions.insert(name, Region { layer: layer as u32, rect });
        array.data.extend(image.data);
    }
    array.checked()
}

/// Place images of any size on one sheet.
///
/// Every level of the sheet holds the same texels as that level of the image
/// alone, with its edge texels repeated around it, so neighbours never bleed
/// into each other. That limits the levels to those at which every image still
/// starts and ends on a whole texel.
pub(crate) fn atlas(images: Vec<(String, Texture)>) -> Result<Texture> {
    const WIDEST_SHEET: u32 = 4096;
    let levels =
        images.iter().map(|(_, t)| t.levels.min(1 + t.width.trailing_zeros()).min(1 + t.height.trailing_zeros())).min();
    let Some(levels) = levels else {
        return Err(Fault::new("an atlas without images"));
    };
    if let Some((name, _)) = images.iter().find(|(_, t)| t.format != Format::Rgba8) {
        return Err(Fault::new(format!("{name} is block compressed")).fix("leave it out of the atlas"));
    }
    // One texel of border in the smallest level.
    let border = 1 << (levels - 1);
    let cell = |t: &Texture| (t.width + 2 * border, t.height + 2 * border);
    let area: u64 = images.iter().map(|(_, t)| u64::from(cell(t).0) * u64::from(cell(t).1)).sum();
    let widest = images.iter().map(|(_, t)| cell(t).0).max().unwrap_or(0);
    let width = ((area as f64).sqrt() as u32).max(widest).next_power_of_two();

    // Shelves of falling height. Names break ties, for the same result everywhere.
    let mut order: Vec<usize> = (0..images.len()).collect();
    order.sort_by_key(|i| (std::cmp::Reverse(images[*i].1.height), &images[*i].0));
    let mut corners = vec![(0, 0); images.len()];
    let (mut x, mut y, mut shelf) = (0, 0, 0);
    for i in order {
        let (w, h) = cell(&images[i].1);
        if x + w > width {
            (x, y, shelf) = (0, y + shelf, 0);
        }
        corners[i] = (x + border, y + border);
        x += w;
        shelf = shelf.max(h);
    }
    let height = (y + shelf).next_multiple_of(border);
    if width > WIDEST_SHEET || height > WIDEST_SHEET {
        return Err(Fault::new(format!("the atlas would be {width} x {height}, more than {WIDEST_SHEET}"))
            .fix("split it, or use an array"));
    }

    let mut sheet =
        Texture { format: Format::Rgba8, width, height, layers: 1, levels, regions: IndexMap::new(), data: Vec::new() };
    for level in 0..levels {
        let (sheet_width, sheet_height) = sheet.level_size(level);
        let mut texels = vec![0; Format::Rgba8.size(sheet_width, sheet_height)];
        for ((_, image), (left, top)) in images.iter().zip(&corners) {
            let source = image.level(0, level);
            let (w, h) = image.level_size(level);
            let edge = border >> level;
            for v in 0..h + 2 * edge {
                let row = (v.saturating_sub(edge).min(h - 1) * w) as usize * 4;
                let mut to = (((top >> level) - edge + v) * sheet_width + (left >> level) - edge) as usize * 4;
                for u in 0..w + 2 * edge {
                    let from = row + u.saturating_sub(edge).min(w - 1) as usize * 4;
                    texels[to..to + 4].copy_from_slice(&source[from..from + 4]);
                    to += 4;
                }
            }
        }
        sheet.data.extend(texels);
    }
    for ((name, image), (left, top)) in images.into_iter().zip(corners) {
        let rect = Rect2i {
            position: Vec2i::new(left as i32, top as i32),
            size: Vec2i::new(image.width as i32, image.height as i32),
        };
        sheet.regions.insert(name, Region { layer: 0, rect });
    }
    sheet.checked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: u32, height: u32, shade: u8) -> Texture {
        let mut data: Vec<u8> = (0..width * height).flat_map(|i| [shade, i as u8, (i / width) as u8, 255]).collect();
        let levels = add_levels(width, height, &mut data);
        Texture::single(Format::Rgba8, width, height, levels, data).unwrap()
    }

    #[test]
    fn an_rgb_picture_and_its_copy_in_a_model_share_the_same_pixels() {
        let rgb = image::RgbImage::from_fn(19, 7, |x, y| image::Rgb([x as u8 * 5, y as u8 * 13, (x * y) as u8]));
        let mut bytes = Cursor::new(Vec::new());
        rgb.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let file = bytes.get_ref();
        let (_, _, expected) = picture("sheet.png", file).unwrap();
        let model = embedded(file, Compress::None, Effort::Default, TextureTarget::DESKTOP).unwrap();
        let image = cook("sheet.png", file, &TextureSettings::default()).unwrap();
        assert_eq!(model.level(0, 0), expected);
        assert_eq!(image.data, model.data);
        assert_eq!(image.levels, 5);
        assert_eq!(model.encode().unwrap(), image.encode().unwrap());
    }

    #[test]
    fn a_border_does_not_reach_through_a_pixel_it_just_painted() {
        let mut data = [0; 6 * 4];
        data[..4].copy_from_slice(&[1, 2, 3, 255]);
        data[4 * 4 + 3] = 19;
        spread_colour(6, 1, &mut data);
        assert_eq!(data[4 * 4..], [1, 2, 3, 19, 0, 0, 0, 0]);
    }

    #[test]
    fn an_embedded_image_can_be_deep_but_still_has_the_same_border_and_levels() {
        let pair = vec![0u16, 32768, 65535, 65535, 10, 20, 30, 0];
        let deep = image::ImageBuffer::<image::Rgba<u16>, _>::from_raw(2, 1, pair).unwrap();
        let mut png = Cursor::new(Vec::new());
        deep.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        assert!(picture("deep.png", &bytes).unwrap_err().cause.contains("8 bits"));
        let embedded = embedded(&bytes, Compress::None, Effort::Default, TextureTarget::DESKTOP).unwrap();
        assert_eq!(embedded.level(0, 0), [0, 128, 255, 255, 0, 128, 255, 0]);
        assert_eq!(embedded.level(0, 1), [0, 128, 255, 128]);
    }

    #[test]
    fn both_kinds_of_image_observe_the_size_limit() {
        let mut png = Cursor::new(Vec::new());
        image::GrayImage::new(WIDEST + 1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        let plain = picture("wide.png", &bytes).unwrap_err();
        assert_eq!(
            embedded(&bytes, Compress::None, Effort::Default, TextureTarget::DESKTOP).unwrap_err().cause,
            plain.cause
        );
    }

    #[test]
    fn levels_keep_the_last_column_in_a_narrow_picture() {
        let strip = flat(1, 17, 50);
        assert_eq!(strip.levels, 5);
        assert_eq!(strip.data().len(), 4 * (17 + 8 + 4 + 2 + 1));
        assert_eq!(strip.level(0, 4), [50, 8, 8, 255]);
        let tile =
            flat(12, 4, 50).compressed(Compress::Normal, false, Effort::Default, TextureTarget::DESKTOP).unwrap();
        assert_eq!(tile.data().len(), 16 * (3 + 2 + 1 + 1));
        assert_eq!(tile.level(0, 3).len(), 16);
    }

    #[test]
    fn odd_sizes_drop_the_last_row() {
        let texture = flat(5, 3, 9);
        assert_eq!((0..texture.levels).map(|l| texture.level_size(l)).collect::<Vec<_>>(), [(5, 3), (2, 1), (1, 1)]);
        // Green counts texels: (0 + 1 + 5 + 6 + 2) / 4, then (2 + 3 + 7 + 8 + 2) / 4.
        assert_eq!(texture.level(0, 1), [9, 3, 1, 255, 9, 5, 1, 255]);
    }

    #[test]
    fn colour_spreads_from_the_closest_visible_texel() {
        let mut data = vec![0; 7 * 4];
        data[..4].copy_from_slice(&[10, 20, 30, 255]);
        data[24..].copy_from_slice(&[40, 50, 60, 20]);
        spread_colour(7, 1, &mut data);
        let reds: Vec<u8> = data.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(reds, [10, 10, 10, 10, 40, 40, 40]);
        assert_eq!(data[7], 0, "alpha stays");
    }

    #[test]
    fn arrays_need_one_size() {
        let array = stack(vec![("a".into(), flat(8, 8, 1)), ("b".into(), flat(8, 8, 2))]).unwrap();
        assert_eq!((array.layers, array.level(1, 2)), (2, flat(8, 8, 2).level(0, 2)));
        let fault = stack(vec![("a".into(), flat(8, 8, 1)), ("b".into(), flat(8, 4, 2))]).unwrap_err();
        assert!(fault.cause.starts_with("b is 8 x 4"), "{fault}");
    }

    #[test]
    fn atlas_levels_equal_those_of_each_image() {
        let images: Vec<(String, Texture)> = [(16, 16), (32, 8), (8, 24), (16, 16)]
            .iter()
            .enumerate()
            .map(|(i, (w, h))| (format!("{i}.png"), flat(*w, *h, 10 + i as u8)))
            .collect();
        let sheet = atlas(images.clone()).unwrap();
        assert_eq!(sheet.levels, 4);
        for (name, image) in &images {
            let rect = sheet.regions[name].rect;
            for level in 0..sheet.levels {
                let (w, h) = image.level_size(level);
                let sheet_width = sheet.level_size(level).0 as i64;
                // One texel beyond every edge repeats the edge.
                for v in -1..=h as i64 {
                    for u in -1..=w as i64 {
                        let at = (((rect.position.y() >> level) + v) * sheet_width + (rect.position.x() >> level) + u)
                            as usize
                            * 4;
                        let from = (v.clamp(0, h as i64 - 1) * w as i64 + u.clamp(0, w as i64 - 1)) as usize * 4;
                        assert_eq!(
                            sheet.level(0, level)[at..at + 4],
                            image.level(0, level)[from..from + 4],
                            "{name} level {level} at {u}, {v}"
                        );
                    }
                }
            }
        }
    }
}
