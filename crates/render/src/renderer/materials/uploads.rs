//! Only complete images have a view. The caller chooses which upload to advance and how far.
use super::*;
use std::{collections::VecDeque, sync::mpsc::TryRecvError};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::renderer) struct Textures {
    pub views: Vec<TextureView>,
    images: Vec<(Image, TextureViewDimension)>,
    warming: VecDeque<Chain>,
    /// Stored ASTC bytes and the corresponding payload on the card, including decoded copies.
    pub astc_bytes: (usize, usize),
}

fn astc_bytes(image: &Image, view: &TextureView) -> (usize, usize) {
    let (Image::Image(p) | Image::Mipmapped(p, _)) = image else { return (0, 0) };
    if !matches!(p.format, Format::Astc4 | Format::Astc6) {
        return (0, 0);
    }
    let texture = view.texture();
    let resident = if texture.format() == format_of(p.format) {
        p.bytes.len()
    } else {
        payload(p, texture.mip_level_count(), Format::Rgba8) * p.size[2] as usize
    };
    (p.bytes.len(), resident)
}

fn pixels(image: &Image) -> Option<(&Arc<Pixels>, u32)> {
    match image {
        Image::Image(p) if p.kind == TextureKind::D2 => Some((p, 1)),
        Image::Mipmapped(p, n) if p.kind == TextureKind::D2 => Some((p, *n)),
        _ => None,
    }
}

fn blocks(p: &Pixels, level: u32, format: Format) -> [u32; 2] {
    let [w, h, _] = p.size;
    [w, h].map(|n| (n >> level).max(1).div_ceil(format.block()))
}

fn payload(p: &Pixels, levels: u32, format: Format) -> usize {
    (0..levels)
        .map(|level| {
            let [w, h] = blocks(p, level, format);
            w as usize * h as usize * format.bytes()
        })
        .sum()
}

struct Chain {
    image: Image,
    /// The shared budget takes over even if warm_texture has already written some rows.
    scheduled: bool,
    worker: Option<jobs::Pending<Result<Vec<u8>>>>,
    plain: Option<Vec<u8>>,
    texture: Option<Texture>,
    level: u32,
    /// Blocks within this level and bytes across all levels.
    at: u32,
    offset: usize,
}

impl Chain {
    fn new(image: &Image, scheduled: bool) -> Self {
        Self { image: image.clone(), scheduled, worker: None, plain: None, texture: None, level: 0, at: 0, offset: 0 }
    }

    fn finish(&mut self, wait: bool) -> Result<bool> {
        let Some(job) = self.worker.take() else { return Ok(true) };
        let stopped = || Fault::new("Texture decoder stopped").fix("Retry the upload or supply an uncompressed image");
        let bytes = if wait {
            job.collect().ok_or_else(stopped)??
        } else {
            match job.try_collect() {
                Ok(done) => done?,
                Err(TryRecvError::Empty) => {
                    self.worker = Some(job);
                    return Ok(false);
                }
                Err(TryRecvError::Disconnected) => return Err(stopped()),
            }
        };
        self.plain = Some(bytes);
        Ok(true)
    }

    fn write(&mut self, gpu: &Gpu, mut budget: usize) -> Result<Option<TextureView>> {
        let (p, levels) = pixels(&self.image).ok_or_else(missing)?;
        let (format, data) = match &self.plain {
            Some(bytes) => (Format::Rgba8, bytes),
            None => (p.format, &p.bytes),
        };
        let unit = format.bytes();
        if self.worker.is_some() || budget < unit {
            return Ok(None);
        }
        // A chain from warm_texture may have changed hands before its first write.
        if self.texture.is_none() {
            Textures::bytes(gpu, &self.image)?;
        }
        let texture = self.texture.get_or_insert_with(|| {
            gpu.device.create_texture(&TextureDescriptor {
                label: Some("streamed material"),
                size: Extent3d { width: p.size[0], height: p.size[1], depth_or_array_layers: 1 },
                mip_level_count: levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: format_of(format),
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        gpu.check()?;
        let side = format.block();
        while self.level < levels && budget >= unit {
            let [w, h] = blocks(p, self.level, format);
            let (x, y) = (self.at % w, self.at / w);
            let left = (budget / unit).min((w * h - self.at) as usize) as u32;
            // Join whole rows in one write. A small allowance can also finish or begin a row.
            let (columns, rows) = if x == 0 && left >= w {
                (w, left / w)
            } else if self.scheduled {
                (left.min(w - x), 1)
            } else {
                break;
            };
            let pitch = columns as usize * unit;
            let bytes = rows as usize * pitch;
            gpu.queue.write_texture(
                TexelCopyTextureInfo {
                    texture,
                    mip_level: self.level,
                    origin: Origin3d { x: x * side, y: y * side, z: 0 },
                    aspect: TextureAspect::All,
                },
                &data[self.offset..self.offset + bytes],
                TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch as u32), rows_per_image: None },
                Extent3d { width: columns * side, height: rows * side, depth_or_array_layers: 1 },
            );
            self.offset += bytes;
            budget -= bytes;
            self.at += columns * rows;
            if self.at == w * h {
                self.at = 0;
                self.level += 1;
            }
        }
        let view = (self.level == levels).then(|| texture.create_view(&Default::default()));
        gpu.check()?;
        Ok(view)
    }
}

fn missing() -> Fault {
    Fault::new("No pending 2D texture upload").fix("Start the upload again if the image is still needed")
}

impl Textures {
    /// Total bytes on the card and the smallest possible copy, including whole blocks at mip edges.
    pub fn bytes(gpu: &Gpu, image: &Image) -> Result<Option<(usize, usize)>> {
        let Some((p, levels)) = pixels(image) else { return Ok(None) };
        let [w, h, d] = p.size;
        let limit = gpu.device.limits().max_texture_dimension_2d;
        let side = p.format.block();
        if w == 0
            || h == 0
            || d != 1
            || w.max(h) > limit
            || !w.is_multiple_of(side)
            || !h.is_multiple_of(side)
            || levels == 0
            || levels > u32::BITS - w.max(h).leading_zeros()
            || p.bytes.len() != payload(p, levels, p.format)
        {
            return Err(Fault::new(format!(
                "Invalid {:?} texture {:?} with {levels} levels and {} bytes",
                p.format,
                p.size,
                p.bytes.len()
            ))
            .fix(format!(
                "Use one layer, sides up to {limit} divisible by {side}, and the exact bytes of each mip level"
            )));
        }
        Ok(Some(if needs_decode(gpu, p.format) {
            (payload(p, levels, Format::Rgba8), Format::Rgba8.bytes())
        } else {
            (p.bytes.len(), p.format.bytes())
        }))
    }

    fn find(&self, image: &Image, view: TextureViewDimension) -> Option<usize> {
        self.images.iter().position(|(other, d)| other.same(image) && *d == view)
    }

    fn pending(&self, image: &Image) -> Option<usize> {
        self.warming.iter().position(|c| c.image.same(image))
    }

    /// A clone shares the same allocation, including one first uploaded synchronously.
    pub fn resident(&self, image: &Image) -> Option<usize> {
        let (p, _) = pixels(image)?;
        let texture = self.views[self.find(image, TextureViewDimension::D2)?].texture();
        Some(if texture.format() == format_of(p.format) {
            p.bytes.len()
        } else {
            payload(p, texture.mip_level_count(), Format::Rgba8)
        })
    }

    /// Native texels and blocks are already prepared. Only the fallback needs a worker.
    pub fn start(&mut self, gpu: &Gpu, image: &Image) -> Result<()> {
        let (p, levels) = pixels(image).ok_or_else(|| {
            Fault::new("Only 2D images can stream").fix("Bind targets, constants and other texture dimensions directly")
        })?;
        Self::bytes(gpu, image)?;
        if self.resident(image).is_some() {
            return Ok(());
        }
        if let Some(i) = self.pending(image) {
            self.warming[i].scheduled = true;
            return Ok(());
        }
        let mut chain = Chain::new(image, true);
        if needs_decode(gpu, p.format) {
            let p = p.clone();
            chain.worker = Some(jobs::Pending::spawn(move || unblocked(&p, levels)));
        }
        self.warming.push_back(chain);
        Ok(())
    }

    /// Collect the CPU result. Waiting is for an exact picture.
    pub fn finish(&mut self, image: &Image, wait: bool) -> Result<bool> {
        let Some(i) = self.pending(image) else { return self.resident(image).map(|_| true).ok_or_else(missing) };
        let result = self.warming[i].finish(wait);
        if result.is_err() {
            self.warming.remove(i);
        }
        result
    }

    /// Return the actual bytes written and whether this image can now be bound.
    pub fn advance_image(&mut self, gpu: &Gpu, image: &Image, budget: usize) -> Result<(usize, bool)> {
        let Some(i) = self.pending(image) else {
            return self.resident(image).map(|_| (0, true)).ok_or_else(missing);
        };
        self.write(gpu, i, budget)
    }

    fn write(&mut self, gpu: &Gpu, i: usize, budget: usize) -> Result<(usize, bool)> {
        let chain = &mut self.warming[i];
        let before = chain.offset;
        let view = chain.write(gpu, budget);
        let written = chain.offset - before;
        match view {
            Ok(None) => Ok((written, false)),
            Ok(Some(view)) => {
                let chain = self.warming.remove(i).expect("the chain just written");
                self.insert(chain.image, TextureViewDimension::D2, view);
                Ok((written, true))
            }
            Err(fault) => {
                self.warming.remove(i);
                Err(fault)
            }
        }
    }

    /// Dropping the receiver also discards a late worker result.
    pub fn cancel(&mut self, image: &Image) -> bool {
        self.pending(image).and_then(|i| self.warming.remove(i)).is_some()
    }

    fn insert(&mut self, image: Image, dimension: TextureViewDimension, view: TextureView) {
        let (stored, resident) = astc_bytes(&image, &view);
        self.astc_bytes.0 += stored;
        self.astc_bytes.1 += resident;
        self.images.push((image, dimension));
        self.views.push(view);
    }

    fn remove(&mut self, i: usize) {
        let (image, _) = self.images.swap_remove(i);
        let view = self.views.swap_remove(i);
        let (stored, resident) = astc_bytes(&image, &view);
        self.astc_bytes.0 -= stored;
        self.astc_bytes.1 -= resident;
    }

    /// The caller has checked that no draw or other owner still pins this image.
    pub fn evict(&mut self, image: &Image) -> bool {
        if pixels(image).is_some()
            && let Some(i) = self.find(image, TextureViewDimension::D2)
        {
            self.remove(i);
            return true;
        }
        false
    }

    pub fn warm(&mut self, image: &Image) {
        if matches!(image, Image::Mipmapped(p, _) if p.kind == TextureKind::D2 && p.format.block() == 1)
            && self.resident(image).is_none()
            && self.pending(image).is_none()
        {
            self.warming.push_back(Chain::new(image, false));
        }
    }

    pub fn advance(&mut self, gpu: &Gpu, bytes: usize) -> Result<()> {
        if let Some(i) = self.warming.iter().position(|chain| !chain.scheduled) {
            self.write(gpu, i, bytes)?;
        }
        Ok(())
    }

    pub fn bind(&mut self, gpu: &Gpu, image: &Image, view: TextureViewDimension) -> Result<usize> {
        if let Some(i) = self.find(image, view) {
            return Ok(i);
        }
        let index = self.views.len();
        if view == TextureViewDimension::D2
            && let Some(i) = self.pending(image)
        {
            if self.warming[i].scheduled {
                return Err(Fault::new("The material texture is still uploading")
                    .fix("Finish its upload before binding the material"));
            }
            self.write(gpu, i, usize::MAX)?;
        } else {
            let v = upload(gpu, image, view)?;
            self.insert(image.clone(), view, v);
        }
        Ok(index)
    }

    /// Materials with this page show a texture that somebody else draws.
    pub fn adopt(&mut self, image: &Image, texture: &Texture) {
        if self.find(image, TextureViewDimension::D2).is_none() {
            let view = texture.create_view(&TextureViewDescriptor::default());
            self.insert(image.clone(), TextureViewDimension::D2, view);
        }
    }

    pub fn collect(&mut self) {
        for i in (0..self.images.len()).rev() {
            let unused = match &self.images[i].0 {
                Image::White | Image::Black => false,
                Image::Image(p) | Image::Mipmapped(p, _) => Arc::strong_count(p) == 1,
                Image::Target(p) | Image::Page(p) => Arc::strong_count(p) == 1,
            };
            if unused {
                self.remove(i);
            }
        }
    }
}
