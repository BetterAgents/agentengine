//! A sheet of four leaf sprays and one seamless bark relief, shared across all species and sizes.
use super::super::patterns::{cells, hash, layers, soft, spots};
use super::Foliage;
use agentengine_core::{Color, Vec2, Vec3, Vec4, jobs};
use agentengine_land::{Field, Palette, Plant, Thing};
use agentengine_render::{Format, Pixels, Texture, TextureKind, params};
use std::sync::{Arc, Mutex, PoisonError, Weak};

params! {
    pub(super) struct Canopy("canopy") {
        eye: Vec3 = Vec3::ZERO,
        distance: f32 = 0.,
        wind: Vec4 = Vec4::ZERO,
        cover: Color = Color::TRANSPARENT,
        through: f32 = 0.35,
        faceted: bool = false,
        alpha_cut: f32 = 0.5,
        albedo_texture: Texture = white,
        heights: Texture = white,
    }
}

// Slope in the axes of the plant, after any deliberate lean. Only the exposed base follows it.
pub(super) fn slope(field: Option<&Field>, thing: &Thing) -> [f32; 2] {
    let Some(hit) = field.and_then(|field| field.spot(thing.at.x(), thing.at.z())) else {
        return [0.; 2];
    };
    let n = thing.rotation.inverse() * hit.normal;
    [-n.x, -n.z].map(|v| v / n.y.max(0.5))
}

pub(super) fn palette(plant: Plant) -> Palette {
    let (shade, tops) = if plant == Plant::Bush { (0x334932ff, 0x9bae50ff) } else { (0x374832ff, 0x99ae55ff) };
    Palette { bark: Color::hex(0x877561ff), shade: Color::hex(shade), tops: Color::hex(tops) }
}

impl Canopy {
    pub(super) fn new(look: &Foliage) -> Self {
        static LEAVES: Mutex<(Weak<Pixels>, u32)> = Mutex::new((Weak::new(), 0));
        static BARK: Mutex<(Weak<Pixels>, u32)> = Mutex::new((Weak::new(), 0));
        Self {
            distance: look.distance,
            cover: look.cover,
            through: look.through,
            faceted: look.faceted,
            albedo_texture: shared(&LEAVES, foliage),
            heights: shared(&BARK, bark),
            ..Self::default()
        }
    }
}

// Let the last standing tree release the maps. Never hold a lock while the jobs run.
fn shared(slot: &Mutex<(Weak<Pixels>, u32)>, make: fn() -> Texture) -> Texture {
    let known = || slot.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let (image, levels) = &*known();
        if let Some(image) = image.upgrade() {
            return Texture::Mipmapped(image, *levels);
        }
    }
    let made = make();
    if let Texture::Mipmapped(image, levels) = &made {
        *known() = (Arc::downgrade(image), *levels);
    }
    made
}

const SIDE: usize = 512;

fn map(mut bytes: Vec<u8>) -> Texture {
    let side = SIDE as u32;
    let levels = agentengine_assets::add_levels(side, side, &mut bytes);
    let pixels = Pixels { size: [side, side, 1], kind: TextureKind::D2, format: Format::Rgba8, bytes };
    Texture::mipmapped(pixels, levels).unwrap_or(Texture::White)
}

fn byte(n: f32) -> u8 {
    (n * 255.).round() as u8
}

// Keep the valleys dark under flat light. The normal also lets each raised edge catch the sun.
fn bark() -> Texture {
    let rows: Vec<_> = (0..SIDE).collect();
    let fields = jobs::map(&rows, |&y| {
        let mut line = Vec::with_capacity(SIDE);
        for x in 0..SIDE {
            let at = [x, y].map(|n| n as f32 / SIDE as f32);
            let fine = layers(at, 47, 4, 11);
            let bend = layers(at, 5, 4, 17) + 0.13 * fine;
            let grain = [4. * at[0] + 0.28 * bend, at[1] + 0.057 * fine];
            let (a, b, patch) = cells(grain, 9, 24);
            let (c, d, _) = cells(grain, 22, 29);
            let split = soft(0.01, 0.24, b - a);
            let ridges = soft(0., 0.26, d - c);
            let grain = spots(grain, 63, 31);
            let lichen = soft(0.71, 0.87, layers(at, 8, 4, 37) + 0.31 * (fine - 0.36));
            let height = 0.34 * split + 0.12 * ridges + 0.16 * patch + 0.2 * fine + 0.08 * grain;
            let bright = 0.32 * height + 0.13 * split + 0.25 * fine + 0.17 + 0.1 * grain;
            line.push([height, bright, lichen]);
        }
        line
    });
    let mut bytes = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let [_, bright, lichen] = fields[y][x];
            let dx = fields[y][(x + SIDE - 1) % SIDE][0] - fields[y][(x + 1) % SIDE][0];
            let dy = fields[(y + SIDE - 1) % SIDE][x][0] - fields[(y + 1) % SIDE][x][0];
            bytes.extend([byte(bright), byte(0.5 + dx), byte(0.5 + dy), byte(lichen)]);
        }
    }
    map(bytes)
}

// A spray runs from the bottom centre to the opposite edge. Offset the leaf pairs and vary
// the direction of the midrib, the width of each leaf and which way it folds towards the light.
fn foliage() -> Texture {
    // The unused area has the mean colour of a leaf. Minification then filters the silhouette
    // without darkening the edge.
    let mut sheet = vec![[165, 128, 128, 0]; SIDE * SIDE];
    for tile in 0..4 {
        let offset = Vec2::new((tile & 1) as f32, (tile >> 1) as f32);
        let random = |i, j| f64::from(hash(tile, i, j));
        let mut stem = Vec2::new(0.5, 0.);
        for i in 0..11 {
            let height = 0.065 + f64::from(i) * 0.076 + 0.048 * random(i, 7);
            let drift = (0.12 * hash(tile, 0, 100) - 0.06) * height as f32;
            let tip = Vec2::new(0.48 + 0.053 * hash(tile, i, 9) + drift, height as f32);
            stroke(&mut sheet, offset + stem, offset + tip, 0.010 - height * 0.005, None);
            let sign = if (i + tile) % 2 == 0 { -1. } else { 1. };
            let width = (0.28 + 0.132 * random(i, 5) - 0.29 * height * height) * sign;
            let end = tip + Vec2::new(width as f32, (0.008 + hash(tile, i, 2) * 0.21).min(0.91 - tip.y));
            stroke(&mut sheet, offset + tip, offset + end, 0.0056, None);
            let pairs = if i > 8 { 2 } else { 4 };
            for j in 0..=2 * pairs {
                // Stop the last leaf at the end of the twig. Overlap its base with the stalk
                // so the cutout stays connected when the first mip levels blend together.
                let position = (f64::from(j) + random(i, 57 + j) * 0.5) / f64::from(2 * pairs);
                let at = tip.lerp(end, position.min(1.));
                let roll = 0.32 + random(i, 12 + j) * 1.08;
                let angle = if j == 2 * pairs {
                    0.
                } else if j % 2 == 0 {
                    roll
                } else {
                    -roll
                };
                let along = (end - tip).normalized().rotated(angle);
                let reach = 0.078 + random(i, 23 + j) * 0.107;
                let edge = if i > 8 || j == 2 * pairs { 0.68 } else { 1. };
                let w = reach * edge * (0.145 + 0.16 * random(i, 32 + j));
                let margin = Vec2::splat(w as f32 + 0.012);
                let to = (at + along * reach).clamp(margin, Vec2::ONE - margin);
                let value = 0.423 + 0.33 * hash(tile, i, 41 + j) + 0.14 * at.y;
                stroke(&mut sheet, offset + at - along * 0.008, offset + to, w, Some(value));
            }
            stem = tip;
        }
    }
    map(sheet.into_flattened())
}

// Red holds brightness, green and blue the two slopes of the blade, alpha the silhouette.
// The same brush draws the twig, then the leaf, with its teeth, veins and central fold.
fn stroke(sheet: &mut [[u8; 4]], from: Vec2, to: Vec2, half: f64, leaf: Option<f32>) {
    let scale = (SIDE / 2) as f64;
    let (a, b) = (from * scale, to * scale);
    let dir = (b - a).normalized();
    let across = dir.orthogonal();
    let length = (b - a).length() as f32;
    if length < 0.1 {
        return;
    }
    let radius = (half * scale) as f32;
    let tilt = hash(a.x as i32, a.y as i32, 31) * 0.85 - 0.42;
    let nod = hash(a.x as i32, a.y as i32, 37) * 0.73 - 0.37;
    let arch = if leaf.is_some() { radius * (hash(a.x as i32, a.y as i32, 41) - 0.5) } else { 0. };
    let pad = radius + arch.abs() + 1.;
    let range = |u: f32, v: f32| (u.min(v) - pad) as usize..((u.max(v) + pad) as usize).min(SIDE);
    for y in range(a.y, b.y) {
        for x in range(a.x, b.x) {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a;
            let t = p.dot(dir) as f32 / length;
            if !(0. ..=1.).contains(&t) {
                continue;
            }
            let bulge = 4. * t * (1. - t);
            let cross = p.dot(across) as f32 - arch * bulge;
            let (width, slope, light) = if let Some(bright) = leaf {
                let teeth = (t * 8.).fract() * 0.1;
                let profile = (0.5 * bulge.sqrt() + 0.5 * bulge) * (1.36 - 0.7 * t);
                let fold = cross / radius;
                let vein = (t * 6. - fold.abs() * 1.15).rem_euclid(1.);
                let rib = 1. - soft(0., 1.1, cross.abs());
                let value =
                    bright + 0.12 * t + 0.145 * rib + 0.072 * soft(0.68, 1., vein) + 0.08 * hash(x as i32, y as i32, 4)
                        - 0.13;
                let slope = across * f64::from(0.27 * fold + 0.1 * fold.signum() + tilt)
                    + dir * f64::from(0.29 * (t - 0.4) + nod);
                (radius * profile * (1. - teeth), slope, value)
            } else {
                (radius, Vec2::ZERO, 0.24)
            };
            let alpha = byte(width + 0.5 - cross.abs());
            let texel = &mut sheet[y * SIDE + x];
            if alpha > 0 && alpha >= texel[3] {
                *texel = [byte(light), byte(0.5 + 0.5 * slope.x), byte(0.5 + 0.5 * slope.y), alpha];
            }
        }
    }
}
