//! AFM1, the measured error and two lengths in little endian, the ordinary cooked model and texture,
//! then a hash of all the preceding bytes. The blobs are already compressed.
use super::{FarModel, MAX_COLORS, center, check_edge, check_image};
use crate::{Asset, Format, Model, Texture, blob};
use agentengine_core::{Aabb, Color, Fault, Result, Transform3D, Vec2i};
use std::collections::BTreeSet;

const MAGIC: &[u8; 4] = b"AFM1";
const MODEL_LIMIT: usize = 128 << 20;
// At most 256 x 256 RGBA8 texels and the descriptions of 4096 swatches.
const ATLAS_LIMIT: usize = 1 << 20;

fn damaged(what: impl std::fmt::Display) -> Fault {
    Fault::new(format!("invalid far model: {what}")).fix("make the far model again from the original surfaces")
}

impl FarModel {
    /// Save the result of [`crate::far_model`] with its atlas and measured error.
    /// The model including its metadata can take up to 128 MiB before compression.
    pub fn encode(&self) -> Result<Vec<u8>> {
        check_edge(self.edge)?;
        check_size(&self.model, MODEL_LIMIT)?;
        check_model(&self.model)?;
        check_atlas(&self.atlas, &self.model)?;
        let model = self.model.clone().encode()?;
        let atlas = self.atlas.clone().encode()?;
        check_blob(&model, MODEL_LIMIT, "model")?;
        check_blob(&atlas, ATLAS_LIMIT, "atlas")?;
        Ok(pack(self.edge, &model, &atlas))
    }

    /// Read and check one complete result of [`Self::encode`] without simplifying it again.
    /// Supply the atlas under the image path shared by all materials, as for [`crate::far_model`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let short = || damaged("truncated header or payload");
        let (body, hash) = bytes.split_last_chunk::<32>().ok_or_else(short)?;
        let (header, payload) = body.split_first_chunk::<16>().ok_or_else(short)?;
        let [magic, edge, model, atlas]: [[u8; 4]; 4] = bytemuck::cast(*header);
        if &magic != MAGIC {
            return Err(damaged("unknown file type or version"));
        }
        let edge = f32::from_le_bytes(edge);
        check_edge(edge)?;
        let (model, texture) = payload.split_at_checked(u32::from_le_bytes(model) as usize).ok_or_else(short)?;
        if texture.len() != u32::from_le_bytes(atlas) as usize {
            return Err(damaged("truncated atlas or extra bytes"));
        }
        check_blob(model, MODEL_LIMIT, "model")?;
        check_blob(texture, ATLAS_LIMIT, "atlas")?;
        if hash != blake3::hash(body).as_bytes() {
            return Err(damaged("the model, atlas or error has changed"));
        }
        // Reject non-rigid data and overlapping surface ranges before checking the streams.
        let (mut model, data): (Model, _) = blob::unpack_with_limit(model, MODEL_LIMIT)?;
        model.data = data;
        let image = check_model(&model)?;
        let atlas = Texture::decode(image, texture)?;
        check_atlas(&atlas, &model)?;
        Ok(Self { model, atlas, edge })
    }
}

/// Names and paths are caller-supplied. Bound their total before cloning the model or serializing its header.
/// The completed frame is checked separately, including JSON punctuation and escaped characters.
fn check_size(model: &Model, limit: usize) -> Result {
    let nodes = model.nodes.iter().map(|n| n.name.len());
    let meshes = model.meshes.iter().map(|m| m.name.len());
    let materials = model.materials.iter().map(|m| m.name.len() + m.image.as_ref().map_or(0, String::len));
    let names = nodes.chain(meshes).chain(materials).sum::<usize>();
    if model.data.len() + names > limit {
        return Err(Fault::new("the far model is too large to encode").fix("join fewer surfaces or use shorter names"));
    }
    Ok(())
}

fn pack(edge: f32, model: &[u8], atlas: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(16 + model.len() + atlas.len() + 32);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&edge.to_le_bytes());
    for part in [model, atlas] {
        bytes.extend_from_slice(&(part.len() as u32).to_le_bytes());
    }
    bytes.extend_from_slice(model);
    bytes.extend_from_slice(atlas);
    bytes.extend_from_slice(blake3::hash(&bytes).as_bytes());
    bytes
}

/// Each cooked blob has four magic bytes and exactly one frame. Bound both sizes before allocating.
fn check_blob(bytes: &[u8], limit: usize, part: &str) -> Result {
    let bad = || damaged(format!("expected one complete frame in the {part} blob"));
    let frame = bytes.get(4..).ok_or_else(bad)?;
    let size = zstd::zstd_safe::get_frame_content_size(frame).ok().flatten().ok_or_else(bad)?;
    if frame.len() > zstd::compress_bound(limit) || size > limit as u64 {
        return Err(Fault::new(format!("oversized far model {part} blob (limit {} MiB)", limit >> 20))
            .fix("make the far model again, joining fewer surfaces at once"));
    }
    if zstd::zstd_safe::find_frame_compressed_size(frame) != Ok(frame.len()) {
        return Err(bad());
    }
    Ok(())
}

fn check_model(model: &Model) -> Result<&str> {
    let ([node], [mesh], [first, ..]) = (model.nodes.as_slice(), model.meshes.as_slice(), model.materials.as_slice())
    else {
        return Err(damaged("expected one node, one mesh and at least one material"));
    };
    if node.mesh != Some(0)
        || !node.visible
        || node.transform != Transform3D::IDENTITY
        || model.bends
        || model.uv2
        || model.tangents
        || model.keys != 0
        || model.offsets != 0
        || !model.skins.is_empty()
        || !model.animations.is_empty()
        || !model.morphs.is_empty()
        || !model.finishes.is_empty()
        || !model.lights.is_empty()
        || !model.notes.is_empty()
        || mesh.surfaces.len() != model.materials.len()
    {
        return Err(damaged("expected a stationary mesh with one surface per material"));
    }
    let image = first.image.as_deref().ok_or_else(|| damaged("missing atlas path"))?;
    check_image(image)?;
    let mut next = (0, 0);
    for (i, (s, m)) in mesh.surfaces.iter().zip(&model.materials).enumerate() {
        if s.material != Some(i as u32)
            || s.vertices < 3
            || s.vertices > s.indices
            || !s.lods.is_empty()
            || (u64::from(s.first_vertex), u64::from(s.first_index)) != next
        {
            return Err(damaged(format!("bad surface range or material on surface {i}")));
        }
        next.0 += u64::from(s.vertices);
        next.1 += u64::from(s.indices);
        if m.name.trim().is_empty()
            || (i > 0 && model.materials[i - 1].name >= m.name)
            || m.image.as_deref() != Some(image)
            || m.normal_map.is_some()
            || m.shader.is_some()
            || m.lens.is_some()
            || m.color != Color::WHITE
            || m.metallic != 0.
            || m.roughness != 1.
            || m.glow != 0.
        {
            return Err(damaged(format!("expected a plain material using the atlas on surface {i}")));
        }
    }
    if next != (u64::from(model.vertices), u64::from(model.indices))
        || model.wide != mesh.surfaces.iter().any(|s| s.vertices > 1 << 16)
        || mesh.surfaces.iter().map(|s| s.bounds).reduce(Aabb::merge) != Some(mesh.bounds)
    {
        return Err(damaged("mesh bounds or counts disagree with the surfaces"));
    }
    model.check_geometry()?;
    Ok(image)
}

fn check_atlas(atlas: &Texture, model: &Model) -> Result {
    if atlas.format != Format::Rgba8
        || atlas.layers != 1
        || atlas.levels != 1
        || !(3..=256).contains(&atlas.width)
        || !(3..=256).contains(&atlas.height)
        || atlas.data().len() != (4 * atlas.width * atlas.height) as usize
        || !(1..=MAX_COLORS).contains(&atlas.regions.len())
    {
        return Err(damaged("expected a single RGBA8 color atlas"));
    }
    let pixels = atlas.data().as_chunks::<4>().0;
    let width = atlas.width as usize;
    let mut centers = BTreeSet::new();
    for (name, region) in &atlas.regions {
        let p = region.rect.position;
        if region.layer != 0
            || region.rect.size != Vec2i::ONE
            || !(1..atlas.width as i32 - 1).contains(&p.x)
            || !(1..atlas.height as i32 - 1).contains(&p.y)
        {
            return Err(damaged("expected a one-texel swatch with a border"));
        }
        let at = p.y as usize * width + p.x as usize;
        let color = pixels[at];
        if *name != format!("{:08x}", u32::from_be_bytes(color))
            || [at - width, at, at + width].iter().any(|i| pixels[i - 1..=i + 1] != [color; 3])
        {
            return Err(damaged("atlas swatch disagrees with its name or border"));
        }
        centers.insert(center(atlas, p).map(f32::to_le_bytes));
    }
    // A simplified surface can lose a whole swatch. Every remaining vertex must still sample one.
    let rows = model.attributes().as_chunks::<4>().0.as_chunks::<3>().0;
    if rows.iter().any(|[_, u, v]| !centers.contains(&[*u, *v])) {
        return Err(damaged("a vertex misses the atlas swatches"));
    }
    // Interpolating between different swatches would sample unrelated colors. The ranges and local
    // indices have already passed check_geometry, so read each triangle directly from the streams.
    let indices = model.index_data();
    let face = |i: usize| {
        if model.wide {
            indices.as_chunks::<4>().0.as_chunks::<3>().0[i].map(u32::from_le_bytes)
        } else {
            indices.as_chunks::<2>().0.as_chunks::<3>().0[i].map(|v| u32::from(u16::from_le_bytes(v)))
        }
    };
    for s in &model.meshes[0].surfaces {
        let uv = |v: u32| &rows[(s.first_vertex + v) as usize][1..];
        for i in s.first_index / 3..(s.first_index + s.indices) / 3 {
            let [a, b, c] = face(i as usize);
            if a == b || b == c || a == c || uv(a) != uv(b) || uv(a) != uv(c) {
                return Err(damaged(format!("triangle {i} needs three distinct vertices on one atlas swatch")));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
