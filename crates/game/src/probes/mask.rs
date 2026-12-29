//! A single alpha sample for a short ray. Keep compressed leaf textures in blocks.
use agentengine_core::Vec2;
use agentengine_render::{Format, Material, Pixels, Texture, Uniform};
use std::sync::Arc;

pub(crate) struct Mask {
    picture: Option<Arc<Pixels>>,
    threshold: f32,
    canopy: bool,
    /// Imported models can place the texture and give each vertex an alpha.
    model: Option<[[f32; 4]; 2]>,
}

impl Mask {
    /// Read the resolved surface. A cutout can come from a model file, a named material or the entity.
    pub(crate) fn new(material: &Material) -> Option<Arc<Self>> {
        let canopy = material.shader() == "canopy";
        if !canopy && !crate::functions::is_cutout(material) {
            return None;
        }
        let mut picture = None;
        let (mut cut, mut alpha) = (0., 1.);
        let mut model = None;
        for (name, field) in material.fields() {
            match (name.as_str(), field) {
                ("alpha_cut", Uniform::Float(value)) => cut = value,
                ("albedo", Uniform::Vec4(value)) => alpha = value[3],
                ("albedo_texture", Uniform::Texture(Texture::Image(p) | Texture::Mipmapped(p, _))) => picture = Some(p),
                ("uv_x" | "uv_y", Uniform::Vec4(value)) => {
                    let transform = model.get_or_insert([[1., 0., 0., 0.], [0., 1., 0., 0.]]);
                    transform[usize::from(name == "uv_y")] = value;
                }
                _ => {}
            }
        }
        (cut > 0.).then(|| Arc::new(Self { picture, canopy, threshold: cut * 255. / alpha.max(f32::EPSILON), model }))
    }

    pub(crate) fn covers(&self, uv: Vec2, alpha: f32, uv2: Option<Vec2>) -> bool {
        // Branches share a material with the leaves. Only the leaf cards use its alpha.
        if self.canopy && uv2.is_some_and(|v| v.x <= -0.5) {
            return true;
        }
        let (uv, alpha) = match self.model {
            Some(rows) => (Vec2::from(rows.map(|[x, y, offset, _]| x * uv.x + y * uv.y + offset)), alpha),
            None => (uv, 1.),
        };
        let Some(picture) = &self.picture else { return alpha * 255. >= self.threshold };
        let [wide, high, _] = picture.size;
        let texel = |v: f32, n: u32| ((v.rem_euclid(1.) * n as f32) as usize).min(n as usize - 1);
        let (x, y) = (texel(uv.x, wide), texel(uv.y, high));
        let bytes = &picture.bytes;
        let sample = match (picture.format, picture.format.compressed()) {
            (Format::Rgba8 | Format::Srgb8, _) => bytes[(y * wide as usize + x) * 4 + 3],
            (Format::Bc5, _) => 255,
            (_, Some(kind)) => {
                let side = kind.block() as usize;
                let index = (y / side * (wide as usize).div_ceil(side) + x / side) * 16;
                bytes
                    .get(index..)
                    .and_then(|slice| slice.first_chunk())
                    .and_then(|block| agentengine_assets::block_alpha(kind, block, y % side * side + x % side))
                    .unwrap_or(255)
            }
            _ => 255,
        };
        alpha * f32::from(sample) >= self.threshold
    }
}

#[test]
fn probes_read_the_right_alpha_on_both_sides_of_an_astc_block() {
    for format in [Format::Astc4, Format::Astc6] {
        let side = format.block();
        let block = |a| [0xfc, 0xfd, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, a, a];
        let picture = Texture::new(Pixels {
            kind: agentengine_render::TextureKind::D2,
            size: [side * 2, side * 2, 1],
            format,
            bytes: [block(0), block(128), block(255), block(127)].concat(),
        })
        .unwrap();
        let material = Material::new(agentengine_render::models::SoftCutLook {
            albedo_texture: picture,
            alpha_cut: 0.5,
            ..Default::default()
        });
        let mask = Mask::new(&material).unwrap();
        assert!(!mask.covers(Vec2::new(0.49, 0.49), 1., None));
        assert!(mask.covers(Vec2::new(0.5, 0.49), 1., None));
        assert!(mask.covers(Vec2::new(0.49, 0.5), 1., None));
        assert!(!mask.covers(Vec2::new(0.5, 0.5), 1., None));
    }
}

#[test]
fn model_leaves_place_the_texture_and_multiply_both_alphas() {
    use agentengine_core::{Color, Vec4};
    let material = Material::new(agentengine_render::models::SoftCutLook {
        albedo_texture: Texture::rgba8(2, 1, vec![0, 0, 0, 0, 0, 255, 0, 255]).unwrap(),
        alpha_cut: 0.5,
        albedo: Color::WHITE.with_alpha(0.75),
        uv_x: Vec4::new(1., 0., 0.5, 0.),
        ..Default::default()
    });
    let mask = Mask::new(&material).unwrap();
    assert!(mask.covers(Vec2::new(0.25, 0.), 1., None));
    assert!(!mask.covers(Vec2::new(0.25, 0.), 0.6, None));
    assert!(!mask.covers(Vec2::new(0.75, 0.), 1., None));
}
