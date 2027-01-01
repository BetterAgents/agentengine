//! The small, view-independent part of a material that a secondary ray needs.
//! Keep the full alpha of a cutout, even when its other channels are averaged.
use super::{
    super::{Batch, Materials, linear},
    select::Look,
};
use crate::{Cull, Format, Material, Pass, Pixels, ShaderState, Texture, Uniform};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, wgpu};
use bytemuck::{Pod, Zeroable};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq)]
pub(super) struct Row {
    color_metal: [f32; 4],
    glow_rough: [f32; 4],
    uv_x: [f32; 4],
    uv_y: [f32; 4],
    image: [u32; 4],
}

// The low 29 bits of image.w address a face. A mesh can mix materials
// with different visibility even though a TLAS mask applies to a whole copy.
pub(super) const FACE_LIMIT: usize = 1 << 29;
const SHADOW_ONLY: u32 = 1 << 29;
const NO_SHADOW: u32 = 1 << 30;
const BOTH_SIDES: u32 = 1 << 31;
// In image.y, above the texture width. Probes and mirrors reproduce the
// fragment discard of a one-sided model cutout. The overlay alone does not.
const FRONT_ONLY: u32 = 1 << 31;

impl Row {
    /// The same for the same look, wherever the faces of its mesh are in the table. `masks` counts the
    /// tables of cutouts, because a row only tells where its image begins.
    pub fn look(mut self, masks: u64) -> [u64; 2] {
        self.image[3] &= !(FACE_LIMIT as u32 - 1);
        let masks = if self.image[0] == 0 { 0 } else { masks };
        [crate::renderer::probes::hash(bytemuck::bytes_of(&self)), masks]
    }
    pub fn solid(&self) -> bool {
        self.uv_x[3] == 0. && self.image[3] & (SHADOW_ONLY | NO_SHADOW) == 0 && self.image[1] & FRONT_ONLY == 0
    }
}

#[derive(Clone, Copy)]
struct Sample {
    mean: [f32; 4],
    mask: Option<[u32; 3]>,
}

// Different image sizes share a linear sequence of texels. A layer boundary
// may fall inside an image. The shader addresses it after wrapping the UVs.
const SIDE: u32 = 512;
// The weak reference prevents a different image taking the same address
// when a material is edited, without pinning the image's pixel storage.
type Samples = HashMap<(usize, bool), (Weak<Pixels>, Sample)>;

struct Images<'a> {
    previous: Option<&'a Palette>,
    known: Samples,
    masks: Vec<Arc<Pixels>>,
    capacity: usize,
    texels: usize,
    reduced: usize,
    same: bool,
}

impl<'a> Images<'a> {
    fn new(layers: u32, previous: Option<&'a Palette>) -> Self {
        Self {
            previous,
            known: HashMap::new(),
            masks: vec![],
            capacity: (SIDE * SIDE * layers.min(256)) as usize,
            texels: 1, // white, also used by a cutout with vertex alpha alone
            reduced: 0,
            same: true,
        }
    }

    fn sample(&mut self, texture: &Texture, cut: bool) -> Result<Sample> {
        let p = match texture {
            Texture::Image(p) | Texture::Mipmapped(p, _) => p,
            Texture::Target(_) if cut => {
                return Err(Fault::new("A ray cutout uses a live render target with no stored alpha")
                    .fix("Use a cutout image with fixed pixels or leave out rays on the sky"));
            }
            // A page is another one in a moment. All light takes it for a dark one without holes.
            Texture::Black | Texture::Page(_) => return Ok(Sample { mean: [0., 0., 0., 1.], mask: Some([0, 1, 1]) }),
            _ => return Ok(Sample { mean: [1.; 4], mask: Some([0, 1, 1]) }),
        };
        let key = (Arc::as_ptr(p) as usize, cut);
        if let Some((_, sample)) = self.known.get(&key) {
            return Ok(*sample);
        }
        let [w, h, _] = p.size;
        let first = self.texels;
        let keep = cut && u64::from(w) * u64::from(h) <= self.capacity.saturating_sub(first) as u64;
        let previous = self.previous.and_then(|old| old.samples.get(&key)).map(|(_, sample)| *sample);
        let mean = if let Some(sample) = previous {
            sample.mean
        } else {
            let mut sum = [0f64; 4];
            texels(p, |values| {
                for (total, value) in sum.iter_mut().zip(values) {
                    *total += f64::from(value);
                }
            })?;
            sum.map(|s| (s / (f64::from(w) * f64::from(h))) as f32)
        };
        let mask = keep.then_some([first as u32, w, h]);
        if keep {
            self.same &= previous.is_some_and(|s| s.mask == mask);
            self.masks.push(p.clone());
            self.texels += w as usize * h as usize;
        }
        self.reduced += usize::from(cut && !keep);
        let sample = Sample { mean, mask };
        self.known.insert(key, (Arc::downgrade(p), sample));
        Ok(sample)
    }

    fn alpha(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(self.texels);
        bytes.push(255);
        for pixels in &self.masks {
            texels(pixels, |v| bytes.push((v[3] * 255.).round() as u8))?;
        }
        Ok(bytes)
    }

    fn upload(&self, gpu: &Gpu) -> Result<(wgpu::TextureView, usize)> {
        use wgpu::*;
        if let Some(old) = self.previous
            && self.same
            && self.texels == old.texels
        {
            return Ok((old.masks.clone(), old.bytes));
        }
        let mut bytes = self.alpha()?;
        let side = (((bytes.len() - 1) as u32).isqrt() + 1).next_power_of_two().min(SIDE);
        let layers = (bytes.len() as u32).div_ceil(side * side);
        let size = Extent3d { width: side, height: side, depth_or_array_layers: layers };
        let texture = agentengine_gpu::texture(
            &gpu.device,
            "ray cutouts",
            size,
            TextureFormat::R8Unorm,
            1,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        );
        gpu.check()?;
        bytes.resize((side * side * layers) as usize, 255);
        gpu.queue.write_texture(
            texture.as_image_copy(),
            &bytes,
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side), rows_per_image: Some(side) },
            size,
        );
        let view = texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..Default::default()
        });
        gpu.check()?;
        Ok((view, bytes.len()))
    }
}

// The first level alone. Runtime render targets have no immutable pixels.
fn texels(p: &Pixels, mut add: impl FnMut([f32; 4])) -> Result<()> {
    let [w, h, _] = p.size;
    let invalid = || Fault::new("Incomplete texture in a ray material").fix("Supply the full base level of the image");
    let n = (w as usize).checked_mul(h as usize).filter(|&n| n != 0).ok_or_else(invalid)?;
    let bytes = &p.bytes;
    let unit = |v: u8| f32::from(v) / 255.;
    let rgba = |v: &[u8]| [unit(v[0]), unit(v[1]), unit(v[2]), unit(v[3])];
    if p.format.block() > 1 {
        #[cfg(feature = "models")]
        {
            let kind = p.format.compressed().ok_or_else(invalid)?;
            let (row, rows) = kind.rows(w, h);
            let size = row.checked_mul(rows).ok_or_else(invalid)?;
            let data = agentengine_assets::decode_checked(kind, w, h, bytes.get(..size).ok_or_else(invalid)?)?;
            data.chunks_exact(4).for_each(|v| add(rgba(v)));
            return Ok(());
        }
        #[cfg(not(feature = "models"))]
        return Err(Fault::new("Ray materials need the block decoder for this texture")
            .fix("Enable the models feature or supply RGBA8 pixels"));
    }
    let stride = p.format.bytes();
    let level = bytes.get(..n.checked_mul(stride).ok_or_else(invalid)?).ok_or_else(invalid)?;
    for pixel in level.chunks_exact(stride) {
        let float = |i: usize| bytemuck::pod_read_unaligned::<f32>(&pixel[i * 4..i * 4 + 4]);
        let values = match p.format {
            Format::R8 => [unit(pixel[0]), 0., 0., 1.],
            Format::Rg8 => [unit(pixel[0]), unit(pixel[1]), 0., 1.],
            Format::R32Float => [float(0), 0., 0., 1.],
            Format::Rg32Float => [float(0), float(1), 0., 1.],
            Format::Rgba32Float => std::array::from_fn(float),
            Format::Rgba16Float => bytemuck::pod_read_unaligned::<[u16; 4]>(pixel).map(|bits| {
                let sign = if bits >> 15 == 0 { 1. } else { -1. };
                let power = i32::from((bits >> 10) & 31);
                let fraction = f32::from(bits & 1023) / 1024.;
                sign * if power == 0 { fraction / 16384. } else { (1. + fraction) * 2f32.powi(power - 15) }
            }),
            Format::Srgb8 => {
                let v = rgba(pixel);
                let [r, g, b] = linear(v, 1.);
                [r, g, b, v[3]]
            }
            _ => rgba(pixel),
        };
        add(values);
    }
    Ok(())
}

struct Paint {
    material: Material,
    revision: u64,
    row: Row,
    probes: bool,
    vertex: bool,
    model: bool,
    /// Whether `model_surface.wgsl` leaves out the back of it.
    card: bool,
    copy: bool,
    unlit: bool,
    alpha_mean: Option<f32>,
    orm: Option<[f32; 4]>,
    light: [f32; 3],
}

impl Paint {
    fn new(material: &Material, state: &ShaderState, images: &mut Images, probes: bool) -> Result<Self> {
        let linear = if probes { super::probes::surface_light } else { linear };
        let fields = material.fields();
        let field = |key: &str| fields.iter().find(|(name, _)| name == key).map(|(_, v)| v);
        let number = |key, default| match field(key) {
            Some(Uniform::Float(value)) => *value,
            Some(Uniform::Unsigned(value)) => *value as f32,
            Some(Uniform::Numbers(v, _)) if !v.is_empty() => v[0] as f32,
            _ => default,
        };
        let vector = |key, default| match field(key) {
            Some(Uniform::Vec4(value)) => *value,
            Some(Uniform::Vec3([r, g, b])) => [*r, *g, *b, 1.],
            Some(Uniform::Numbers(v, _)) if v.len() >= 4 => std::array::from_fn(|i| v[i] as f32),
            _ => default,
        };
        let texture = |key| match field(key) {
            Some(Uniform::Texture(texture)) => texture,
            _ => &Texture::White,
        };
        let name = material.shader();
        let model = name.starts_with("model") || name.starts_with("soft_model");
        let function = crate::Function::named(name).is_some();
        let soft = name == "soft" || name.starts_with("rich") || function;
        let copy = soft && number("alone", 0.) == 0.;
        let pictures = number("pictures", 0.) as u32;
        let orm = (name.starts_with("rich") && pictures & 2 != 0)
            .then(|| images.sample(texture("orm_texture"), false))
            .transpose()?
            .map(|s| s.mean);
        let vertex = soft || model || name == "canopy" || number("vertex_color", 0.) != 0.;
        let cut = number("alpha_cut", 0.).max(0.);
        let base = images.sample(texture("albedo_texture"), cut > 0.)?;
        let tint = vector("tint", [1., 1., 1., 0.]);
        let albedo = if soft && !copy { tint } else { vector("albedo", [1.; 4]) };
        let mut color = std::array::from_fn(|i| albedo[i] * base.mean[i]);
        let surface = vector("surface", [0., 1., 0., 0.]);
        // Only a surface function knows what its second picture means.
        let metal = if function { [1.; 4] } else { images.sample(texture("metal_texture"), false)?.mean };
        let metallic = if soft { surface[0] } else { number("metallic", 0.) };
        let roughness = if soft { surface[1] } else { number("roughness", 1.) };
        color[3] = metallic * metal[2];
        let mut glow = if soft { [surface[2], surface[3], tint[3], 0.] } else { vector("emission", [0.; 4]) };
        let emission = images.sample(texture("emission_texture"), false)?.mean;
        let light = if pictures & 4 != 0 { linear(emission, 1.) } else { [1.; 3] };
        if soft {
            for i in 0..3 {
                glow[i] *= light[i];
            }
        } else {
            for i in 0..3 {
                glow[i] *= emission[i];
            }
            if !model {
                let emitted = linear(glow, number("emission_energy", 1.));
                glow[..3].copy_from_slice(&emitted);
            }
        }
        glow[3] = roughness * metal[1];
        let mut uv_x = vector("uv_x", [1., 0., 0., 0.]);
        let mut uv_y = vector("uv_y", [0., 1., 0., 0.]);
        uv_x[3] = cut;
        uv_y[3] = if model {
            albedo[3]
        } else if name == "canopy" {
            -2.
        } else {
            -1.
        };
        let [first, w, h] = base.mask.unwrap_or([0, 1, 1]);
        let card = matches!(name, "model_cut" | "soft_model_cut") && number("double_sided", 0.) == 0.;
        let w = if probes && card { w | FRONT_ONLY } else { w };
        let flags = if state.no_shadow { NO_SHADOW } else { 0 } | if state.cull == Cull::None { BOTH_SIDES } else { 0 };
        Ok(Self {
            material: material.clone(),
            probes,
            revision: material.revision(),
            row: Row { color_metal: color, glow_rough: glow, uv_x, uv_y, image: [first, w, h, flags] },
            vertex,
            model,
            card,
            copy,
            orm,
            light,
            unlit: name == "standard_unshaded" || number("unlit", 0.) != 0. || number("unshaded", 0.) != 0.,
            alpha_mean: (cut > 0. && base.mask.is_none()).then_some(base.mean[3]),
        })
    }

    fn row(&self, copy: &Look, vertex: [f32; 4]) -> Row {
        let linear = if self.probes { super::probes::surface_light } else { linear };
        let mut row = self.row;
        let tint = copy.color;
        if self.vertex {
            for i in 0..3 {
                row.color_metal[i] *= tint[i] * vertex[i];
            }
        }
        let color = linear(row.color_metal, 1.);
        row.color_metal[..3].copy_from_slice(&color);
        if self.copy {
            let [metal, rough, red, green] = copy.custom;
            row.color_metal[3] = metal;
            let [r, g, b] = self.light;
            row.glow_rough = [red * r, green * g, tint[3] * vertex[3] * b, rough];
        }
        if let Some(orm) = self.orm {
            row.color_metal[3] = row.color_metal[3].max(orm[2]);
            row.glow_rough[3] = (row.glow_rough[3] / 0.6 * orm[1]).clamp(0., 1.);
        }
        if self.model {
            row.uv_y[3] *= tint[3];
            for i in 0..3 {
                row.glow_rough[i] += copy.custom[i];
            }
            let emitted = linear(row.glow_rough, 1.);
            row.glow_rough[..3].copy_from_slice(&emitted);
            row.glow_rough[3] = row.glow_rough[3].clamp(0.045, 1.);
        }
        if self.unlit {
            row.glow_rough[..3].copy_from_slice(&color);
        }
        if let Some(mean) = self.alpha_mean {
            let alpha = if self.model { mean * row.uv_y[3] * vertex[3] } else { mean };
            row.uv_x[3] = if alpha >= 0.5 { 0. } else { -1. };
        }
        row
    }
}

/// One per view. An edited material or a newly resident image replaces this
/// table. A moving copy updates only its material row and transform.
pub(super) struct Palette {
    paints: Vec<Option<Paint>>,
    samples: Samples,
    texels: usize,
    pub masks: wgpu::TextureView,
    pub bytes: usize,
    pub reduced: usize,
}

impl Palette {
    pub fn ready(materials: &Materials, index: usize) -> bool {
        materials.bound[index].as_ref().is_some_and(|b| materials.kinds[b.kind].state.pass == Pass::Opaque)
    }

    pub fn prepare(
        gpu: &Gpu,
        batch: &Batch,
        materials: &Materials,
        probes: bool,
        chosen: &[super::select::Chosen],
        old: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>> {
        let mut used = vec![false; batch.materials.len()];
        for entry in chosen {
            for &i in batch.instances[entry.object].materials.iter().flatten() {
                used[i] = true;
            }
        }
        let state = |i: usize| {
            let kind = materials.bound[i].as_ref()?.kind;
            let state = &materials.kinds[kind].state;
            (used[i] && state.pass == Pass::Opaque).then_some(state)
        };
        if let Some(old) = old
            && old.paints.len() == batch.materials.len()
            && old.paints.iter().enumerate().all(|(i, paint)| match (paint, state(i)) {
                (Some(p), Some(_)) => {
                    p.material.same(&batch.materials[i]) && p.revision == batch.materials[i].revision()
                }
                (None, None) => true,
                _ => false,
            })
        {
            return Ok(old.clone());
        }
        let mut images = Images::new(gpu.device.limits().max_texture_array_layers, old.map(Arc::as_ref));
        let mirrors = batch.environment.rays.is_some_and(|r| r.mirrors);
        let mut paints = Vec::with_capacity(batch.materials.len());
        for (i, material) in batch.materials.iter().enumerate() {
            let mut paint = state(i).map(|s| Paint::new(material, s, &mut images, probes)).transpose()?;
            // A mirror shows a one-sided card only from its front, as the camera does.
            if let Some(paint) = paint.as_mut().filter(|p| mirrors && p.card) {
                paint.row.image[1] |= FRONT_ONLY;
            }
            paints.push(paint);
        }
        let (masks, bytes) = images.upload(gpu)?;
        Ok(Arc::new(Self {
            paints,
            masks,
            bytes,
            samples: images.known,
            texels: images.texels,
            reduced: images.reduced,
        }))
    }

    pub fn painter(&self) -> Painter<'_> {
        Painter { palette: self, last: vec![None; self.paints.len()] }
    }
}

/// Copies of one material mostly look the same, and a colour takes several powers. So keep its last row.
pub(super) struct Painter<'a> {
    palette: &'a Palette,
    last: Vec<Option<(Look, [f32; 4], Row)>>,
}

impl Painter<'_> {
    pub fn row(&mut self, material: Option<usize>, copy: &Look, color: [f32; 4], first: u32) -> Row {
        let paint = material.and_then(|i| Some((self.palette.paints[i].as_ref()?, &mut self.last[i])));
        let mut row = match paint {
            Some((_, Some((look, vertex, row)))) if look == copy && *vertex == color => *row,
            Some((paint, last)) => {
                let row = paint.row(copy, color);
                *last = Some((*copy, color, row));
                row
            }
            None => {
                let mut absent = Row::zeroed();
                if material.is_none() {
                    absent.image[3] = SHADOW_ONLY;
                } else {
                    absent.uv_x[3] = -1.;
                }
                absent
            }
        };
        row.image[3] |= first;
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_are_deduplicated_and_a_small_limit_uses_mean_alpha() -> Result<()> {
        let pixels = Texture::rgba8(2, 1, vec![0, 0, 255, 0, 255, 255, 0, 255])?;
        let mut images = Images::new(1, None);
        let one = images.sample(&pixels, true)?;
        let copy = images.sample(&pixels, true)?;
        assert_eq!(one.mean, [0.5; 4]);
        assert_eq!(one.mask, Some([1, 2, 1]));
        assert_eq!(one.mask, copy.mask);
        assert_eq!(images.alpha()?, [255, 0, 255]);
        let mut small = Images::new(0, None);
        let sample = small.sample(&pixels, true)?;
        assert!(sample.mask.is_none());
        assert_eq!(sample.mean, one.mean);
        assert_eq!(small.reduced, 1);
        Ok(())
    }

    #[cfg(feature = "models")]
    #[test]
    fn cutouts_with_no_mask_space_test_the_mean_at_one_half() -> Result<()> {
        let state = ShaderState::parse(agentengine_gpu::library("model_cut.wgsl").unwrap())?;
        let material = Material::new(crate::models::CutLook {
            alpha_cut: 0.8,
            albedo_texture: Texture::rgba8(2, 1, vec![0, 0, 0, 255, 0, 0, 0, 0])?,
            ..Default::default()
        });
        let mut images = Images::new(0, None);
        let paint = Paint::new(&material, &state, &mut images, false)?;
        let mut copy = Look::default();
        assert!(paint.row(&copy, [1.; 4]).solid());
        copy.color[3] = 0.9;
        assert_eq!(paint.row(&copy, [1.; 4]).uv_x[3], -1.);
        Ok(())
    }

    #[test]
    #[cfg(feature = "models")]
    fn only_one_sided_probe_cards_request_a_candidate_even_with_no_alpha_test() -> Result<()> {
        let state = ShaderState::parse(agentengine_gpu::library("model_cut.wgsl").unwrap())?;
        for double_sided in [false, true] {
            let material = Material::new(crate::models::CutLook { double_sided, ..Default::default() });
            for probes in [false, true] {
                let paint = Paint::new(&material, &state, &mut Images::new(1, None), probes)?;
                let row = paint.row(&Look::default(), [1.; 4]);
                assert_eq!(row.solid(), !probes || double_sided);
                assert_eq!(row.image[1] & !FRONT_ONLY, 1);
            }
        }
        Ok(())
    }

    #[test]
    fn probe_energy_precedes_conversion_and_camera_energy_follows_it() -> Result<()> {
        let state = ShaderState::parse(agentengine_gpu::library("standard.wgsl").unwrap())?;
        let material = Material::new(crate::library::Standard {
            emission: agentengine_core::Color::rgb(0.5, 1., 0.),
            emission_energy: 2.,
            ..Default::default()
        });
        let mut images = Images::new(1, None);
        let camera = Paint::new(&material, &state, &mut images, false)?;
        let probe = Paint::new(&material, &state, &mut images, true)?;
        assert_eq!(camera.row.glow_rough[..3], linear([0.5, 1., 0., 0.], 2.));
        let [r, g, b, _] = probe.row.glow_rough;
        assert!((r - 1.).abs() < 1e-6 && (g - 5.196).abs() < 0.001 && b == 0.);
        Ok(())
    }

    #[test]
    fn an_incomplete_texture_is_an_actionable_fault() {
        let p = Pixels { size: [1, 1, 1], kind: crate::TextureKind::D2, format: Format::Rgba8, bytes: vec![0] };
        assert!(!texels(&p, |_| unreachable!()).unwrap_err().fix.is_empty());
    }
}
