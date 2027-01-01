use crate::Material;
use agentengine_core::{Aabb, Color, Fault, Result, Vec2, Vec3, Vec4};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureKind {
    #[default]
    D2,
    Array,
    D3,
    Cube,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    R8,
    Rg8,
    Rgba8,
    Srgb8,
    R32Float,
    Rg32Float,
    Rgba16Float,
    Rgba32Float,
    /// These three keep 4 x 4 texels in a block of 16 bytes, see `agentengine_assets::decode`.
    Bc3,
    Bc5,
    Bc7,
    /// LDR UNORM, 16 bytes per 4 x 4 or 6 x 6 texels.
    Astc4,
    Astc6,
}

#[cfg(feature = "models")]
impl From<agentengine_assets::Format> for Format {
    fn from(format: agentengine_assets::Format) -> Self {
        use agentengine_assets::Format as Stored;
        match format {
            Stored::Rgba8 => Self::Rgba8,
            Stored::Bc3 => Self::Bc3,
            Stored::Bc5 => Self::Bc5,
            Stored::Bc7 => Self::Bc7,
            Stored::Astc4 => Self::Astc4,
            Stored::Astc6 => Self::Astc6,
        }
    }
}

impl Format {
    /// Which block decoder to use for an image on the CPU.
    #[cfg(feature = "models")]
    pub fn compressed(self) -> Option<agentengine_assets::Format> {
        use agentengine_assets::Format as Stored;
        Some(match self {
            Self::Bc3 => Stored::Bc3,
            Self::Bc5 => Stored::Bc5,
            Self::Bc7 => Stored::Bc7,
            Self::Astc4 => Stored::Astc4,
            Self::Astc6 => Stored::Astc6,
            _ => return None,
        })
    }

    /// The side of a block of texels.
    pub fn block(self) -> u32 {
        match self {
            Self::Bc3 | Self::Bc5 | Self::Bc7 | Self::Astc4 => 4,
            Self::Astc6 => 6,
            _ => 1,
        }
    }
    /// Of a texel, or of a block of them.
    pub fn bytes(self) -> usize {
        match self {
            Self::Bc3 | Self::Bc5 | Self::Bc7 | Self::Astc4 | Self::Astc6 => 16,
            Self::R8 => 1,
            Self::Rg8 => 2,
            Self::Rgba16Float | Self::Rg32Float => 8,
            Self::Rgba32Float => 16,
            _ => 4,
        }
    }
}
#[derive(Debug)]
pub struct Pixels {
    pub size: [u32; 3],
    pub kind: TextureKind,
    pub format: Format,
    pub bytes: Vec<u8>,
}
impl Pixels {
    pub(crate) fn check(&self, levels: u32) -> Result<()> {
        let [w, h, d] = self.size;
        let side = if self.kind == TextureKind::D3 { w.max(h).max(d) } else { w.max(h) };
        if levels == 0 || levels > 32 - side.leading_zeros() {
            return Err(Fault::new("Invalid mip count").fix("Supply one level or a chain down to at most one texel"));
        }
        let block = self.format.block();
        let bytes = (0..levels).try_fold(0usize, |total, i| {
            let shrink = |x: u32| (x >> i).max(1);
            let size = [
                shrink(w).div_ceil(block),
                shrink(h).div_ceil(block),
                if self.kind == TextureKind::D3 { shrink(d) } else { d },
            ];
            total.checked_add(size.into_iter().try_fold(self.format.bytes(), |n, k| n.checked_mul(k as usize))?)
        });
        if self.size.contains(&0)
            || bytes != Some(self.bytes.len())
            || (self.kind == TextureKind::D2 && d != 1)
            || (self.kind == TextureKind::Cube && (d != 6 || w != h))
            // A graphics card takes no half blocks at the edge of the largest level.
            || block > 1 && (!w.is_multiple_of(block) || !h.is_multiple_of(block) || self.kind == TextureKind::D3)
        {
            return Err(Fault::new(format!(
                "Wrong dimensions or byte count for {:?} texture {:?}",
                self.format, self.size
            ))
            .fix(format!("Supply all mip levels of each layer and sides divisible by {block}")));
        }
        Ok(())
    }

    /// All levels of each layer as RGBA8, for a canvas or a card that cannot read the blocks.
    #[cfg(feature = "models")]
    pub fn rgba8(&self, levels: u32) -> Result<std::borrow::Cow<'_, [u8]>> {
        self.check(levels)?;
        if matches!(self.format, Format::Rgba8 | Format::Srgb8) {
            return Ok(self.bytes.as_slice().into());
        }
        let format = self.format.compressed().ok_or_else(|| {
            Fault::new(format!("Cannot read {:?} as RGBA8", self.format)).fix("Supply RGBA8 or a compressed picture")
        })?;
        let (mut out, mut rest) = (Vec::new(), self.bytes.as_slice());
        for _ in 0..self.size[2] {
            for level in 0..levels {
                let [w, h] = [self.size[0], self.size[1]].map(|side| (side >> level).max(1));
                let (row, rows) = format.rows(w, h);
                // check() verified the product and the complete chain, including partial edge blocks.
                let (one, next) = rest.split_at(row * rows);
                out.extend(agentengine_assets::decode_checked(format, w, h, one)?);
                rest = next;
            }
        }
        Ok(out.into())
    }
}

#[derive(Clone, Debug)]
pub enum Texture {
    White,
    Black,
    Image(Arc<Pixels>),
    Mipmapped(Arc<Pixels>, u32),
    Target(Arc<[u32; 2]>),
    /// Of this size, drawn by who made it and given to the renderer with `Renderer::adopt`. No view draws on it.
    Page(Arc<[u32; 2]>),
}
impl Texture {
    pub const WHITE: Self = Self::White;
    pub const BLACK: Self = Self::Black;
    pub fn target(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(Fault::new("Empty texture target"));
        }
        Ok(Self::Target(Arc::new([width, height])))
    }
    pub fn page(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(Fault::new("Empty page"));
        }
        Ok(Self::Page(Arc::new([width, height])))
    }
    pub fn rgba8(width: u32, height: u32, bytes: Vec<u8>) -> Result<Self> {
        Self::new(Pixels { size: [width, height, 1], kind: TextureKind::D2, format: Format::Rgba8, bytes })
    }
    pub fn new(p: Pixels) -> Result<Self> {
        Self::mipmapped(p, 1)
    }
    pub fn mipmapped(p: Pixels, levels: u32) -> Result<Self> {
        p.check(levels)?;
        Ok(if levels == 1 { Self::Image(Arc::new(p)) } else { Self::Mipmapped(Arc::new(p), levels) })
    }
    pub fn size(&self) -> [u32; 2] {
        match self {
            Self::Target(size) | Self::Page(size) => **size,
            Self::Image(p) | Self::Mipmapped(p, _) => [p.size[0], p.size[1]],
            _ => [1; 2],
        }
    }
    pub fn kind(&self) -> TextureKind {
        match self {
            Self::Image(p) | Self::Mipmapped(p, _) => p.kind,
            _ => TextureKind::D2,
        }
    }
    pub fn same(&self, rhs: &Self) -> bool {
        match (self, rhs) {
            (Self::Target(a), Self::Target(b)) | (Self::Page(a), Self::Page(b)) => Arc::ptr_eq(a, b),
            (Self::Mipmapped(a, _), Self::Mipmapped(b, _)) | (Self::Image(a), Self::Image(b)) => Arc::ptr_eq(a, b),
            (Self::White, Self::White) | (Self::Black, Self::Black) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Primitive {
    #[default]
    Triangles,
    Lines,
    Points,
    TriangleStrip,
    LineStrip,
}
#[derive(Debug, Clone)]
pub struct Lod {
    /// Switch to these indices below this many pixels per metre.
    pub pixels: f32,
    pub indices: Vec<u32>,
}
/// Empty attribute arrays select defaults. Vertex indices are local to this surface.
#[derive(Debug, Default, Clone)]
pub struct Surface {
    pub primitive: Primitive,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub tangents: Vec<Vec4>,
    pub colors: Vec<Color>,
    pub uv: Vec<Vec2>,
    pub uv2: Vec<Vec2>,
    pub custom: [Vec<Vec4>; 2],
    pub indices: Vec<u32>,
    pub lods: Vec<Lod>,
    pub material: Option<Material>,
}
impl Surface {
    fn check(&self) -> Result<()> {
        let n = self.positions.len();
        if n == 0
            || n > u32::MAX as usize
            || self.positions.iter().any(|v| !v.is_finite())
            || [
                self.normals.len(),
                self.tangents.len(),
                self.colors.len(),
                self.uv.len(),
                self.uv2.len(),
                self.custom[0].len(),
                self.custom[1].len(),
            ]
            .into_iter()
            .any(|k| k != 0 && k != n)
        {
            return Err(Fault::new("Invalid vertex count or short vertex attribute"));
        }
        let check = |indices: &[u32]| {
            let m = if indices.is_empty() { n } else { indices.len() };
            let complete = match self.primitive {
                Primitive::Triangles => m.is_multiple_of(3),
                Primitive::Lines => m.is_multiple_of(2),
                Primitive::TriangleStrip => m >= 3,
                Primitive::LineStrip => m >= 2,
                Primitive::Points => true,
            };
            if !complete || indices.iter().any(|&i| i as usize >= n) {
                return Err(Fault::new("Invalid mesh indices"));
            }
            Ok(())
        };
        check(&self.indices)?;
        let mut limit = f32::INFINITY;
        for level in &self.lods {
            if level.indices.is_empty() || !(level.pixels > 0. && level.pixels < limit) {
                return Err(Fault::new("Expected decreasing positive LOD limits"));
            }
            check(&level.indices)?;
            limit = level.pixels;
        }
        Ok(())
    }
}
#[derive(Debug)]
struct Geometry {
    surfaces: Vec<Surface>,
    bounds: Aabb,
    /// For a mesh that bends. Then the surfaces are those of its skin.
    figure: Option<crate::skin::Bent>,
    #[cfg(feature = "models")]
    pages: Option<Box<PageRange>>,
}

/// Adjacent pages of one mesh and material. Only the directory is needed
/// for culling and resource accounting. Workers open the geometry separately.
#[cfg(feature = "models")]
pub(crate) struct PageRange {
    pub assets: agentengine_assets::Assets,
    pub file: String,
    pub pages: Vec<agentengine_assets::PageInfo>,
    pub vertices: u32,
    pub indices: u32,
    pub join: bool,
}

#[cfg(feature = "models")]
impl std::fmt::Debug for PageRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageRange").field("file", &self.file).field("pages", &self.pages.len()).finish()
    }
}
#[derive(Debug, Clone)]
pub struct Mesh(Arc<Geometry>);
impl Mesh {
    pub fn new(surfaces: Vec<Surface>) -> Result<Self> {
        for surface in &surfaces {
            surface.check()?;
        }
        let start = surfaces.first().ok_or_else(|| Fault::new("Empty mesh"))?.positions[0];
        let bounds = surfaces.iter().flat_map(|s| &s.positions).fold(Aabb::new(start, Vec3::ZERO), |a, &p| a.expand(p));
        Ok(Self(Arc::new(Geometry {
            surfaces,
            bounds,
            figure: None,
            #[cfg(feature = "models")]
            pages: None,
        })))
    }
    pub(crate) fn figure(figure: crate::skin::Bent) -> Self {
        Self(Arc::new(Geometry {
            surfaces: Vec::new(),
            bounds: Aabb::default(),
            figure: Some(figure),
            #[cfg(feature = "models")]
            pages: None,
        }))
    }

    /// Stationary opaque geometry from part of a cooked model. Choose a
    /// nonempty range within one mesh and material. Its single surface is a
    /// material slot. Vertex streams stay in the pages until the upload.
    /// Use an ordinary node, set its material and call `Renderer::load_pieces`
    /// during loading. A range can contain just one independently streamed page.
    #[cfg(feature = "models")]
    pub fn from_pages(
        assets: &agentengine_assets::Assets,
        file: &str,
        index: &agentengine_assets::Pieces,
        range: std::ops::Range<usize>,
    ) -> Result<Self> {
        let invalid = || {
            Fault::new(format!("Invalid geometry page range for `{file}`"))
                .fix("Choose adjacent pages of one mesh and material in the model directory")
        };
        let pages = index.pages.get(range).ok_or_else(invalid)?;
        let first = pages.first().ok_or_else(invalid)?;
        let mut bounds = first.bounds;
        let mut vertices = 0u32;
        let mut indices = 0u32;
        for page in pages {
            if (page.mesh, page.material) != (first.mesh, first.material)
                || page.original > page.indices
                || !(1..=page.original / 3).contains(&page.pieces)
            {
                return Err(invalid());
            }
            vertices = vertices.checked_add(page.vertices).ok_or_else(invalid)?;
            indices = indices.checked_add(page.indices).ok_or_else(invalid)?;
            bounds = bounds.merge(page.bounds);
        }
        if vertices == 0
            || vertices > i32::MAX as u32
            || indices == 0
            || !bounds.is_finite()
            || !bounds.end().is_finite()
        {
            return Err(invalid());
        }
        // A long list of indirect draws can cost more than packing one
        // index list per view. Small meshes keep the shorter selector.
        let start = index.pages.partition_point(|p| p.mesh < first.mesh);
        let join = index.pages[start..]
            .iter()
            .take_while(|p| p.mesh == first.mesh)
            .take(1024)
            .map(|p| u64::from(p.pieces))
            .sum::<u64>()
            >= 1024;
        let pages =
            PageRange { assets: assets.clone(), file: file.into(), pages: pages.to_vec(), vertices, indices, join };
        Ok(Self(Arc::new(Geometry {
            surfaces: vec![Surface::default()],
            bounds,
            figure: None,
            pages: Some(Box::new(pages)),
        })))
    }
    #[cfg(feature = "models")]
    pub(crate) fn pages(&self) -> Option<&PageRange> {
        self.0.pages.as_deref()
    }
    /// Whether the vertex streams live in independently cooked pages.
    pub fn is_paged(&self) -> bool {
        #[cfg(feature = "models")]
        {
            self.pages().is_some()
        }
        #[cfg(not(feature = "models"))]
        {
            false
        }
    }
    pub(crate) fn bent(&self) -> Option<&crate::skin::Bent> {
        self.0.figure.as_ref()
    }
    pub fn single(surface: Surface) -> Result<Self> {
        Self::new(vec![surface])
    }
    pub(crate) fn key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    pub(crate) fn shared(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
    pub fn surfaces(&self) -> &[Surface] {
        self.bent().map_or(&self.0.surfaces, |bent| bent.rest.mesh.surfaces())
    }
    pub fn bounds(&self) -> Aabb {
        self.bent().map_or(self.0.bounds, |bent| bent.now().bounds)
    }
    pub fn same(&self, rhs: &Self) -> bool {
        Arc::ptr_eq(&self.0, &rhs.0)
    }
}
