//! Independently loadable geometry for a large, stationary model. A page has one mesh and material,
//! an ordinary set of vertex streams, and several pieces that can each choose an index range.
mod build;

use crate::{Alpha, Asset, Kind, Lod, Model, blob, sources, store};
use agentengine_core::{Aabb, Fault, Result, Vec3};
use serde::{Deserialize, Serialize};

pub use build::cook_pieces;

const VERSION: u32 = 3;
const PER_PAGE: usize = 4;
const TRIANGLES: usize = 2_000;
/// Bisection rounds the number of pieces to the nearest integer. Even with three distinct vertices
/// per triangle the page fits in u16 indices, including when it has a single large piece at the end.
const LARGEST: usize = TRIANGLES + TRIANGLES / 2;
const MAX_VERTICES: u32 = (PER_PAGE * LARGEST * 3) as u32;
const _: () = assert!(MAX_VERTICES <= 1 << 16);
// Each coarser level has fewer triangles and at most one more than half (rounded up).
// Count the longest such chain so a directory alone bounds the space needed for a page.
const MAX_INDICES: u32 = {
    let mut triangles = LARGEST;
    let mut total = 0;
    while triangles > 0 {
        total += triangles;
        let next = triangles.div_ceil(2) + 1;
        triangles = if next < triangles { next } else { triangles - 1 };
    }
    (PER_PAGE * total * 3) as u32
};

/// The directory of a model in pieces. Loading this asset does not load any geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pieces {
    version: u32,
    /// The original nodes, mesh names and boxes, materials, finishes and lights. No surfaces or streams.
    pub model: Model,
    /// In mesh, material and spatial order.
    pub pages: Vec<PageInfo>,
}

/// One independently loadable page, in the local space of its mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageInfo {
    pub mesh: u32,
    pub material: Option<u32>,
    pub bounds: Aabb,
    /// Stored vertices, counting a row shared by several pieces only once.
    pub vertices: u32,
    /// Stored u16 indices across all levels of all pieces.
    pub indices: u32,
    /// Original index count. Bounds the output of selection in one view.
    pub original: u32,
    /// Number of independent level choices on this page.
    pub pieces: u32,
    /// Content identity of the encoded page.
    pub blob: String,
}

/// Geometry of one page. All ranges in all pieces count from the start of these streams.
#[derive(Clone, Debug, PartialEq)]
pub struct PiecePage {
    /// The same layout as a rigid [`Model`], with narrow indices. No nodes, surfaces or materials.
    pub streams: Model,
    pub pieces: Vec<Piece>,
}

/// A spatially compact part of a single material. Its neighbours can choose different levels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Piece {
    pub bounds: Aabb,
    /// First the original triangles (error zero), then coarser versions with increasing measured errors.
    pub levels: Vec<Lod>,
    /// One per level, in mesh units. Square root of the area integral of squared normal change.
    pub normal_errors: Vec<f32>,
    /// Optional enclosing geometry. Absent on independent pieces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<PieceParent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PieceParent {
    pub bounds: Aabb,
    /// Error in the same mesh units as [`Lod::edge`].
    pub edge: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u32,
    vertices: u32,
    indices: u32,
    tangents: bool,
    uv2: bool,
    pieces: Vec<Piece>,
}

fn damaged(what: &str) -> Fault {
    Fault::new(format!("invalid model pieces: {what}")).fix("cook the model again")
}

fn check_counts(vertices: u32, indices: u32) -> Result<()> {
    if !(3..=MAX_VERTICES).contains(&vertices)
        || indices < vertices
        || indices > MAX_INDICES
        || !indices.is_multiple_of(3)
    {
        return Err(damaged(&format!("a page cannot have {vertices} vertices and {indices} indices")));
    }
    Ok(())
}

fn valid(bounds: Aabb) -> bool {
    bounds.position.is_finite()
        && bounds.end().is_finite()
        && (0..3).all(|i| bounds.size[i] >= 0.)
        && bounds.has_surface()
}

fn collapsed([a, b, c]: [Vec3; 3]) -> bool {
    let delta = |point: Vec3| [0, 1, 2].map(|i| f64::from(point[i]) - f64::from(a[i]));
    let (u, v) = (delta(b), delta(c));
    (0..3).all(|i| {
        let j = (i + 1) % 3;
        u[i] * v[j] == v[i] * u[j]
    })
}

fn transparent(model: &Model) -> bool {
    model.attributes().chunks_exact(model.attribute_stride()).any(|a| a[3] != 255)
}

/// Round outwards if subtracting the low corner rounded the extent down. Keep zero thickness
/// on a flat axis, and make the sign of a zero independent of the order of the points.
fn bounds(mut points: impl Iterator<Item = Vec3>) -> Result<Aabb> {
    let first = points.next().ok_or_else(|| damaged("empty geometry"))?;
    let (mut low, mut high) = (first, first);
    for p in points {
        low = low.min(p);
        high = high.max(p);
    }
    let mut size = high - low;
    for i in 0..3 {
        if low[i] == 0. {
            low[i] = 0.;
        }
        if size[i] == 0. {
            size[i] = 0.;
        } else if low[i] + size[i] < high[i] {
            size[i] = size[i].next_up();
        }
    }
    let bounds = Aabb::new(low, size);
    if !valid(bounds) {
        return Err(damaged("empty or unrepresentable bounds"));
    }
    Ok(bounds)
}

fn rigid(model: &Model) -> bool {
    !model.bends
        && model.skins.is_empty()
        && model.animations.is_empty()
        && model.morphs.is_empty()
        && model.offsets == 0
        && model.keys == 0
}

fn solid(model: &Model, material: Option<u32>) -> bool {
    let Some(index) = material.map(|i| i as usize) else { return true };
    let Some(m) = model.materials.get(index) else { return false };
    m.shader.is_none()
        && m.lens.is_none()
        && m.color.a == 1.
        && model.finishes.get(index).is_none_or(|f| f.alpha == Alpha::Opaque && !f.double_sided)
}

impl Pieces {
    /// Asset path of the directory for a model cooked with `pieces = true`.
    pub fn path(model: &str) -> String {
        format!("{model}#pieces/index")
    }

    /// Encode the directory alone. [`cook_pieces`] gives the page bytes separately.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        blob::pack(self, Vec::new())
    }

    fn check(&self) -> Result<()> {
        if self.version != VERSION {
            return Err(damaged("unknown directory version"));
        }
        let model = &self.model;
        model.check_geometry()?;
        if !rigid(model)
            || model.vertices != 0
            || model.indices != 0
            || model.meshes.iter().any(|m| !m.surfaces.is_empty())
            || self.pages.is_empty()
        {
            return Err(damaged("unexpected data in the directory"));
        }
        let mut previous = None;
        for page in &self.pages {
            check_counts(page.vertices, page.indices)?;
            if !(1..=PER_PAGE as u32).contains(&page.pieces)
                || !(page.vertices..=page.indices).contains(&page.original)
                || !page.original.is_multiple_of(3)
                || page.original > page.pieces * LARGEST as u32 * 3
            {
                return Err(damaged("bad original index or piece count"));
            }
            let order = (page.mesh, page.material);
            if model.meshes.get(page.mesh as usize).is_none_or(|m| !m.bounds.encloses(page.bounds))
                || !solid(model, page.material)
                || !valid(page.bounds)
                || !store::is_blob(&page.blob)
                || previous > Some(order)
            {
                return Err(damaged("bad page reference, order or bounds"));
            }
            previous = Some(order);
        }
        Ok(())
    }
}

impl Asset for Pieces {
    const KIND: Kind = Kind::Pieces;

    fn decode(_: &str, bytes: &[u8]) -> Result<Self> {
        let (index, data): (Self, _) = blob::unpack(bytes)?;
        if !data.is_empty() {
            return Err(damaged("unexpected directory payload"));
        }
        index.check()?;
        Ok(index)
    }
}

impl PageInfo {
    /// Pass this to [`crate::Assets::load`] or [`crate::Assets::get`] for a [`PiecePage`].
    pub fn path(&self, model: &str) -> String {
        format!("{model}#pieces/{}", self.blob)
    }

    /// Load and check this page now, sharing the decoded value with other users of [`crate::Assets`].
    pub fn load(&self, assets: &crate::Assets, model: &str) -> Result<std::sync::Arc<PiecePage>> {
        let path = self.path(model);
        // Assets checks the bytes against the manifest. Check that the path names the expected blob.
        if assets.blob(&path).as_deref() != Some(self.blob.as_str()) {
            return Err(damaged("page does not match the directory").at(path, 0));
        }
        let page = assets.get::<PiecePage>(&path)?;
        self.check_page(&page).map_err(|fault| fault.at(path, 0))?;
        Ok(page)
    }

    /// Read one independent page from a source outside [`crate::Assets`], checking its identity too.
    pub fn read(&self, bytes: &[u8]) -> Result<PiecePage> {
        if sources::hash(bytes) != self.blob {
            return Err(damaged("page does not match the directory"));
        }
        let page = PiecePage::decode("", bytes)?;
        self.check_page(&page)?;
        Ok(page)
    }

    fn check_page(&self, page: &PiecePage) -> Result<()> {
        let (vertices, indices) = (page.streams.vertices, page.streams.indices);
        if self.vertices != vertices || self.indices != indices {
            return Err(damaged(&format!(
                "page has {vertices} vertices and {indices} indices, the directory lists {} and {}",
                self.vertices, self.indices
            )));
        }
        if self.bounds != page.bounds()? {
            return Err(damaged("page bounds do not match the directory"));
        }
        if self.pieces as usize != page.pieces.len()
            || self.original != page.pieces.iter().map(|p| p.levels[0].indices).sum::<u32>()
        {
            return Err(damaged("original index or piece count does not match the directory"));
        }
        Ok(())
    }
}

impl Piece {
    /// Check before drawing a piece supplied directly, without decoding a page.
    pub fn valid_normal_errors(&self) -> bool {
        self.normal_errors.len() == self.levels.len()
            && self.normal_errors.first() == Some(&0.)
            && self.normal_errors.windows(2).all(|w| w[1].is_finite() && w[1] >= w[0])
    }
}

impl PiecePage {
    fn encode(self) -> Result<Vec<u8>> {
        self.check()?;
        let Model { vertices, indices, tangents, uv2, data, .. } = self.streams;
        let header = Header { version: VERSION, vertices, indices, tangents, uv2, pieces: self.pieces };
        blob::pack(&header, data)
    }

    fn bounds(&self) -> Result<Aabb> {
        bounds(self.pieces.iter().flat_map(|p| [p.bounds.position, p.bounds.end()]))
    }

    fn check(&self) -> Result<()> {
        let streams = &self.streams;
        check_counts(streams.vertices, streams.indices)?;
        streams.check_geometry()?;
        if transparent(streams) {
            return Err(damaged("transparent vertex on a solid page"));
        }
        let points = streams.positions().as_chunks::<12>().0;
        let point = |v: &u32| Vec3::from(bytemuck::pod_read_unaligned::<[f32; 3]>(&points[*v as usize]));
        // A vertex can belong to several pieces. Once the full level has marked it, each
        // following range may use it until we reach the next full level.
        let mut used = vec![0u8; streams.vertices as usize];
        let mut next = 0;
        for (id, piece) in (1u8..).zip(&self.pieces) {
            let Some(full) = piece.levels.first() else { return Err(damaged("missing full level")) };
            if full.indices as usize > LARGEST * 3 || full.edge != 0. {
                return Err(damaged("bad full level"));
            }
            if !piece.valid_normal_errors() {
                return Err(damaged("invalid normal errors"));
            }
            let mut previous: Option<&Lod> = None;
            for level in &piece.levels {
                let end = level.first_index.checked_add(level.indices);
                if level.first_index != next
                    || level.indices == 0
                    || !level.indices.is_multiple_of(3)
                    || end.is_none_or(|n| n > streams.indices)
                    || !level.edge.is_finite()
                {
                    return Err(damaged("level range or error"));
                }
                let corners = streams.corners(next, level.indices);
                if let Some(before) = previous {
                    if level.edge <= before.edge
                        || level.indices >= before.indices
                        || (level.indices / 3).abs_diff((before.indices / 3).div_ceil(2)) > 1
                        || corners.iter().any(|v| used.get(*v as usize) != Some(&id))
                    {
                        return Err(damaged("coarser level outside its piece or out of order"));
                    }
                } else {
                    for v in &corners {
                        *used.get_mut(*v as usize).ok_or_else(|| damaged("corner outside its page"))? = id;
                    }
                    if piece.bounds != bounds(corners.iter().map(point))? {
                        return Err(damaged("incorrect piece bounds"));
                    }
                }
                if corners.as_chunks::<3>().0.iter().any(|face| collapsed(face.map(|v| point(&v)))) {
                    return Err(damaged("triangle without area"));
                }
                previous = Some(level);
                next += level.indices;
            }
            if let Some(parent) = piece.parent
                && (!valid(parent.bounds)
                    || !parent.bounds.encloses(piece.bounds)
                    || !parent.edge.is_finite()
                    || previous.is_some_and(|level| parent.edge < level.edge))
            {
                return Err(damaged("invalid parent bounds or error"));
            }
        }
        if next != streams.indices || used.contains(&0) {
            return Err(damaged("unused corners or vertices"));
        }
        Ok(())
    }
}

impl Asset for PiecePage {
    const KIND: Kind = Kind::PiecePage;

    fn decode(_: &str, bytes: &[u8]) -> Result<Self> {
        // At most 36,000 vertices at 40 bytes each, their u16 indices and metadata.
        let (header, data): (Header, _) = blob::unpack_with_limit(bytes, 2 << 20)?;
        let Header { version, vertices, indices, tangents, uv2, pieces } = header;
        if version != VERSION || !(1..=PER_PAGE).contains(&pieces.len()) {
            return Err(damaged("unknown version or invalid page size"));
        }
        let streams = Model { vertices, indices, tangents, uv2, data, ..Model::default() };
        let page = Self { streams, pieces };
        page.check()?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests;
