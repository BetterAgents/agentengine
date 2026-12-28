//! The tree line. One fixed, gently folded cutout stands for a distant crown.
use super::super::patterns;
use agentengine_core::{Result, Vec2, Vec3};
use agentengine_land::backdrop::Tree;
use agentengine_render::{Format, Material, Pixels, Surface, Texture, TextureKind, models::SoftCutLook};
use agentengine_world::Random;

/// Four species share one sheet. Leave the pigment under the transparent
/// parts too, so smaller versions don't put a black line around each tree.
fn needles() -> Result<Texture> {
    const SIDE: usize = 256;
    let mut bytes = [172, 177, 164, 0].repeat(SIDE * SIDE);
    for form in 0..4 {
        let mut random = Random::new(91 + form as u64);
        let mut mark = |x: f64, y: f64, light: f64| {
            let (x, y) = (x.round() as i32 + 64, y.round() as i32);
            if (2..126).contains(&x) && (2..126).contains(&y) {
                let left = 128 * (form % 2) + x as usize;
                let top = 128 * (form / 2) + y as usize;
                let i = (left + SIDE * top) * 4;
                let grey = (light * 255.) as u8;
                bytes[i..i + 4].copy_from_slice(&[grey, grey, grey, 255]);
            }
        };
        for y in 3..126 {
            let width = y / 55;
            for x in -width..=width {
                mark(f64::from(x), f64::from(y), 0.52);
            }
        }
        // Boughs sweep down from the stem, with a ragged fringe of short upward fans.
        for side in [-1., 1.] {
            for j in (0..45).rev() {
                let height = (f64::from(j) + random.unit()) / 45.;
                let y = 4. + height * [95., 85., 99., 90.][form];
                let width = [height, height.sqrt(), height * height, 1. - (height - 1.) * (height - 1.)][form];
                let reach = (2. + 49. * width) * random.range(0.47, 1.);
                let drop = reach * random.range(-0.1, 0.52);
                let light = random.range(0.68, 1.);
                for i in 0..=reach.ceil() as i32 {
                    let t = f64::from(i) / reach;
                    let x = f64::from(i) * side;
                    let y = y + t * drop + 0.36 * t * (1. - t) * reach;
                    let long = random.range(0., 2. + 0.18 * reach) * (1. - t * t);
                    for k in 0..=long as i32 {
                        let tip = f64::from(k);
                        let shine = light * (0.76 + 0.35 * t) + 0.019 * tip;
                        let end = x + side * tip * 0.48 + random.range(-0.75, 0.75);
                        mark(end, y - tip, shine);
                        mark(end, y + tip * 0.47, shine * 0.81);
                    }
                }
            }
        }
    }
    let (bytes, levels) = patterns::smaller(bytes, SIDE);
    let size = [SIDE as u32, SIDE as u32, 1];
    Texture::mipmapped(Pixels { size, kind: TextureKind::D2, format: Format::Rgba8, bytes }, levels)
}

pub(super) fn branches() -> Result<Material> {
    let leaves = SoftCutLook { alpha_cut: 0.4, albedo_texture: needles()?, ..SoftCutLook::default() };
    Ok(Material::new(leaves))
}

pub(super) fn forest(trees: Vec<Tree>, leaves: Material) -> Surface {
    let mut surface = Surface { material: Some(leaves), ..Surface::default() };
    for tree in trees {
        let base = surface.positions.len() as u32;
        let side = tree.across.normalized();
        let front = side.cross(Vec3::UP);
        let tile = Vec2::new((tree.form % 2) as f32, (tree.form / 2) as f32);
        for x in [-1., 0., 1.] {
            let fold = front * ((1. - x * x) * 0.18 * tree.across.length());
            for y in [0., 1.] {
                let point = tree.root + tree.across * x + fold + Vec3::UP * ((y - 0.066) * f64::from(tree.height));
                let normal = front * 0.58 + side * x + Vec3::UP * (0.37 + y * 0.53);
                let uv = tile + Vec2::new((0.5 + 0.5 * x) as f32, (1. - y) as f32);
                surface.positions.push(point);
                surface.normals.push(normal.normalized());
                surface.colors.push(tree.color.darkened(0.38 - y * 0.55));
                surface.uv.push(uv * 0.5);
            }
        }
        for a in [base, base + 2] {
            surface.indices.extend([a, a + 1, a + 2, a + 2, a + 1, a + 3]);
        }
    }
    surface
}
