//! A coarser picture of the same stamped land and the same scattered things.
use crate::{Field, Ground, LandSample, MOST, Material, PIECE, Spot, Standing, TerrainLook, Thing, noise};
use agentengine_core::math::scalar::single::{lerp, smoothstep};
use agentengine_core::{Color, Fault, Result, Vec2, Vec3};

/// A grid in the local space of the terrain. The surface comes first, in the
/// row order of [Field], with `cells.div_ceil(stride) + 1` vertices along each
/// axis. Four vertical skirts follow, with their own outward normals.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// Opaque sRGB at each vertex.
    pub colors: Vec<[u8; 4]>,
    /// Clockwise triples, seen from above or from outside a side.
    pub indices: Vec<u32>,
    /// Upper bound in local metres on the largest vertical difference from
    /// the original triangles, over the whole surface, excluding the sides.
    pub edge: f32,
}

/// Keep a fraction of an existing scatter, from 0 for none to 1 for all.
/// Lower densities always pick a subset. A change in height, lean or size
/// leaves the choice alone. Non-finite densities keep nothing.
pub fn keep(thing: &Thing, density: f32) -> bool {
    if !density.is_finite() || density <= 0. {
        return false;
    }
    if density >= 1. {
        return true;
    }
    let bits = |v: f32| v.to_bits() as i32;
    let [a, b] = thing.chance.map(bits);
    let seed = noise::hash(thing.kind, a, b);
    noise::unit(seed, bits(thing.at.x), bits(thing.at.z), 0) < f64::from(density)
}

/// Sample corners `stride` cells apart along each axis and always take the last.
/// A stride from 1 to [MOST] need not divide either length. Colors use the five
/// layer tints and the broad pattern, without reading pictures or adding fine grain.
pub fn ground(land: &Ground, look: &TerrainLook, stride: u32) -> Result<Mesh> {
    if !(1..=MOST).contains(&stride) {
        return Err(Fault::new(format!("invalid distant terrain stride {stride}"))
            .fix(format!("choose a stride from 1 to {MOST} cells")));
    }
    let field = &land.field;
    let layers = look.layers();
    let low = validate(land, look, &layers)?;
    let (columns, dx) = axis(field.columns, field.size.x, stride);
    let (rows, dz) = axis(field.rows, field.size.y, stride);
    let (w, h) = (columns.len() as u32, rows.len() as u32);
    // The bounds on the field also bound these counts and every index, even at stride 1.
    let vertices = (w * h + 4 * (w + h)) as usize;
    let quads = (w - 1) * (h - 1) + 2 * (w + h - 2);
    let mut mesh = Mesh {
        positions: Vec::with_capacity(vertices),
        normals: Vec::with_capacity(vertices),
        colors: Vec::with_capacity(vertices),
        indices: Vec::with_capacity(6 * quads as usize),
        edge: 0.,
    };
    for &(row, z) in &rows {
        for &(column, x) in &columns {
            let i = (row * (field.columns + 1) + column) as usize;
            let at = Vec3::new(x, field.heights[i], z);
            let normal = field.corner_normal(column, row);
            let paint = field.paint[i].map(|byte| f32::from(byte) / 255.);
            let mut pattern = field.pattern(column, row);
            let hit = if look.bank.is_some() {
                let mut hit = land.standing(x, z, Spot { height: at.y, normal, paint });
                if field.tile_center().is_some() {
                    // The shared lattice avoids rounding from different tile centres.
                    (hit.at.x, hit.at.z) = (pattern.x, pattern.y);
                } else {
                    pattern = Vec2::new(hit.at.x, hit.at.z);
                }
                hit
            } else {
                Standing { entity: land.entity, at, normal, paint }
            };
            mesh.positions.push(at);
            mesh.normals.push(normal);
            mesh.colors.push(color(&layers, look.sample(hit, 0.), pattern));
        }
    }

    let (mut error, mut rounding) = (0_f64, 0_f64);
    for (j, row) in rows.windows(2).enumerate() {
        for (i, col) in columns.windows(2).enumerate() {
            let a = j as u32 * w + i as u32;
            mesh.quad(a, a + 1, a + w, a + w + 1);
            let (x, z) = (col[0].0, row[0].0);
            let (width, height) = (col[1].0 - x, row[1].0 - z);
            let (difference, shift) = deviation(field, x, z, width, height, dx, dz);
            error = error.max(difference);
            rounding = rounding.max(shift);
        }
    }
    let bound = error + rounding;
    mesh.edge = bound as f32;
    if f64::from(mesh.edge) < bound {
        mesh.edge = mesh.edge.next_up();
    }

    // Every possible neighbouring edge interpolates between heights on this
    // same boundary. Go below all of them, including the corners we skipped.
    let foot = low - 0.5;
    mesh.side((0..w).rev(), Vec3::FORWARD, foot);
    mesh.side((0..h).map(|j| j * w), Vec3::LEFT, foot);
    mesh.side((h - 1) * w..h * w, Vec3::BACK, foot);
    mesh.side((0..h).rev().map(|j| j * w + w - 1), Vec3::RIGHT, foot);
    Ok(mesh)
}

impl Mesh {
    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.indices.extend([a, b, c, b, d, c]);
    }

    fn side(&mut self, rim: impl Iterator<Item = u32>, normal: Vec3, foot: f32) {
        let first = self.positions.len() as u32;
        for i in rim {
            let n = self.positions.len() as u32;
            let top = self.positions[i as usize];
            self.positions.extend([top, Vec3 { y: foot, ..top }]);
            self.normals.extend([normal; 2]);
            self.colors.extend([self.colors[i as usize]; 2]);
            if n != first {
                self.quad(n - 2, n, n - 1, n + 1);
            }
        }
    }
}

fn validate(land: &Ground, look: &TerrainLook, layers: &[Material; 5]) -> Result<f32> {
    let field = &land.field;
    let (w, h) = (field.columns, field.rows);
    let bad_grid = || {
        Fault::new(format!("invalid {w} by {h} terrain grid on {}", land.entity))
            .fix(format!("rebuild the field with 1 to {MOST} cells and 1 to 20000 metres along each axis"))
    };
    if !(1..=MOST).contains(&w)
        || !(1..=MOST).contains(&h)
        || field.size.to_array().iter().any(|v| !(1. ..=20_000.).contains(v))
    {
        return Err(bad_grid());
    }
    let count = ((w + 1) * (h + 1)) as usize;
    if field.heights.len() != count || field.paint.len() != count {
        return Err(Fault::new(format!("incomplete terrain on {}", land.entity))
            .fix(format!("supply {count} corner heights and paint values for {w} by {h} cells")));
    }
    if let Some(center) = field.tile_center() {
        // The extra row and column belong to the original tile grid. Changing
        // a side by one piece moves its midpoint by half a piece. Check that
        // the original centre is closer before indexing that fixed border.
        if !w.is_multiple_of(PIECE) || !h.is_multiple_of(PIECE) {
            return Err(bad_grid());
        }
        let before = field.pattern(w / 2 - PIECE / 4, h / 2 - PIECE / 4);
        let after = field.pattern(w / 2 + PIECE / 4, h / 2 + PIECE / 4);
        if !(before.x < center.x && center.x < after.x && before.y < center.y && center.y < after.y) {
            return Err(bad_grid());
        }
    }
    let mut low = f32::MAX;
    for (i, &y) in field.heights.iter().enumerate() {
        if !(-1e5..=1e5).contains(&y) {
            return Err(Fault::new(format!("terrain corner {i} on {} has height {y}", land.entity))
                .fix("keep every height finite and within 100000 metres of the terrain"));
        }
        low = low.min(y);
    }
    let invalid = |what: &str| Fault::new(format!("invalid {what} on terrain {}", land.entity));
    if !land.place.is_finite() || !land.back.is_finite() {
        return Err(invalid("transform").fix("use a finite position, rotation and scale"));
    }
    if look.steep.iter().any(|v| !(0. ..=90.).contains(v)) {
        return Err(invalid("terrain_look.steep").fix("give two angles from 0 to 90 degrees"));
    }
    if [look.peaks_from, look.shore_to].into_iter().flatten().any(|v| !v.is_finite()) {
        return Err(invalid("terrain_look height").fix("use finite heights for peaks_from and shore_to"));
    }
    if layers
        .iter()
        .any(|layer| !layer.color.is_finite() || !layer.second.is_finite() || !(0. ..=1.).contains(&layer.wet))
    {
        return Err(invalid("terrain layer").fix("use finite colors and a wetness from 0 to 1"));
    }
    if look.bank.is_some_and(|bank| {
        !bank.level.is_finite()
            || !bank.center.is_finite()
            || [bank.damp, bank.shore].iter().any(|v| !v.is_finite() || *v <= 0.)
            || bank.size.is_some_and(|s| !s.is_finite() || s.x <= 0. || s.y <= 0.)
    }) {
        return Err(invalid("terrain_look.bank").fix("use finite coordinates and positive, finite distances"));
    }
    Ok(low)
}

/// Corner indices, local metres and the largest rounding shift in cells.
fn axis(count: u32, size: f32, stride: u32) -> (Vec<(u32, f32)>, f64) {
    let mut shift = 0_f64;
    let samples = (0..count).step_by(stride as usize).chain([count]).map(|i| {
        let n = f64::from(count);
        let scaled = (f64::from(i) - n * 0.5) * f64::from(size);
        let metres = (scaled / n) as f32;
        shift = shift.max((f64::from(metres) * n - scaled).abs() / f64::from(size));
        (i, metres)
    });
    (samples.collect(), shift)
}

/// The difference is linear on each overlap of a fine and coarse triangle.
/// Its extrema occur at fine corners or where a fine edge cuts the coarse
/// diagonal. Work in whole cell units and divide the weights only at the end.
fn deviation(field: &Field, x: u32, z: u32, w: u32, h: u32, dx: f64, dz: f64) -> (f64, f64) {
    let at = |i, j| f64::from(field.heights[((z + j) * (field.columns + 1) + x + i) as usize]);
    let [a, b, c, d] = [at(0, 0), at(w, 0), at(0, h), at(w, h)];
    let area = w * h;
    let mut error = 0_f64;
    for j in 0..=h {
        for i in 0..=w {
            let (u, v) = (i * h, j * w);
            let coarse = if u + v <= area {
                a * f64::from(area - u - v) + b * f64::from(u) + c * f64::from(v)
            } else {
                d * f64::from(u + v - area) + c * f64::from(area - u) + b * f64::from(area - v)
            };
            error = error.max((coarse - at(i, j) * f64::from(area)).abs());
        }
    }
    error /= f64::from(area);
    if w != h {
        // Along (w*t, h*(1-t)), a fine edge has integral X, Z or X+Z.
        // In each case the point lies on the first triangle of its fine cell.
        for n in [w, h, w.abs_diff(h)] {
            for k in 1..n {
                let (p, q) = (w * k, h * (n - k));
                let (i, j, u, v) = (p / n, q / n, p % n, q % n);
                let fine = at(i, j) * f64::from(n - u - v) + at(i + 1, j) * f64::from(u) + at(i, j + 1) * f64::from(v);
                let coarse = b * f64::from(k) + c * f64::from(n - k);
                error = error.max((fine - coarse).abs() / f64::from(n));
            }
        }
    }
    // Rounding the XZ positions moves any point by at most the largest
    // vertex shift. Bound the resulting change with the coarse slopes.
    let rounding =
        dx * (b - a).abs().max((d - c).abs()) / f64::from(w) + dz * (c - a).abs().max((d - b).abs()) / f64::from(h);
    (error, rounding)
}

// The broad spots in the terrain and bank patterns. A tiled corner has the
// same pattern metres even when its neighbour was prepared independently.
fn spots(at: Vec2) -> f32 {
    let cell = at.floor();
    let [u, v] = (at - cell).to_array().map(|t| smoothstep(0., 1., t));
    let sample = |x, z| {
        let x = (cell.x as i32).wrapping_add(x) as u32;
        let z = (cell.y as i32).wrapping_add(z) as u32;
        let mut h = x.wrapping_mul(0x8da6_b343) ^ z.wrapping_mul(0xd816_3841);
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        ((h ^ (h >> 15)) >> 8) as f32 / 16_777_216.
    };
    lerp(lerp(sample(0, 0), sample(1, 0), u), lerp(sample(0, 1), sample(1, 1), u), v)
}

fn color(layers: &[Material; 5], sample: LandSample, at: Vec2) -> [u8; 4] {
    let wide = 0.6 * spots(at * 0.05 + Vec2::splat(7.3)) + 0.4 * spots(at * 0.19);
    let tint = f64::from(smoothstep(0.3, 0.7, wide));
    let mut color = Color::ZERO;
    for (layer, weight) in layers.iter().zip(sample.weights) {
        if weight == 0. {
            continue;
        }
        let mut pigment = layer.color.lerp(layer.second, tint);
        if sample.distance.is_some() {
            // A bank mixes its layers and darkens wet ground in linear light.
            let wet = sample.moisture.max(layer.wet);
            pigment = pigment.srgb_to_linear() * f64::from(1. - 0.36 * wet);
        }
        color += pigment * f64::from(weight);
    }
    if sample.distance.is_some() {
        color = color.linear_to_srgb();
    }
    [color.r8() as u8, color.g8() as u8, color.b8() as u8, 255]
}

#[cfg(test)]
mod tests;
