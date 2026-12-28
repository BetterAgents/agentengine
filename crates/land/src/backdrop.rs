#![doc = include_str!("../Backdrop.md")]
use crate::noise::{crests, layers, mix, step, unit, wave};
use agentengine_core::math::real;
use agentengine_core::{Aabb, Color, Vec3};

/// All distances in metres. Even a small clearing gets room for a valley around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// The middle of the field, at the height from which the hills rise.
    pub center: Vec3,
    /// Radius of a circle enclosing the field, at least 24 metres.
    pub scale: f32,
    /// Typical distances of the three crests from the middle.
    pub ridges: [f32; 3],
    /// Begin and end of the haze, measured from the eye.
    pub fog: [f32; 2],
}

impl Layout {
    pub fn new(area: Aabb, ground: f32) -> Self {
        let center = Vec3 { y: ground, ..area.get_center() };
        let scale = (0.5 * real::hypot(area.size.x(), area.size.z())).max(24.) as f32;
        let ridges = CRESTS.map(|r| scale * r as f32);
        Self { center, scale, ridges, fog: [0.54 * scale, 7.45 * scale] }
    }
}

/// The foot and outline of one fir. `across` is half the width of its crown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tree {
    pub root: Vec3,
    pub across: Vec3,
    pub height: f32,
    pub color: Color,
    pub form: u32,
}

/// A continuous slope around the origin. Multiply by [Layout::scale], then add [Layout::center].
/// The triangle corners go against the clock, seen from above.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hills {
    pub points: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub colors: Vec<Color>,
    pub indices: Vec<u32>,
    pub trees: Vec<Tree>,
}

const CRESTS: [f64; 3] = [1.88, 3.45, 6.15];
const VALLEYS: [f64; 4] = [1.04, 2.58, 4.55, 7.85];
const SIDES: usize = 768;
const CLIMB: usize = 12;
const DOWN: usize = 4;
const ROWS: usize = (CLIMB + DOWN) * 3 + 2;

/// A long shoulder coming down from the skyline. The lower ridges are softer and
/// rounder. Warping the crest carries the gullies down the face at different angles.
fn shoulder(points: &mut Vec<Vec3>, seed: u32, band: usize, x: f64, z: f64) {
    let seed = seed.wrapping_add(4711 * band as u32);
    let [inner, outer] = [VALLEYS[band], VALLEYS[band + 1]];
    let ridge = CRESTS[band];
    let summit = ridge * (1. + 0.23 * layers(seed, [3.5 * x, 3.5 * z], 4, 0.45));
    let soft = [0.073, 0.124, 0.185][band];
    let crags = [0.021, 0.046, 0.072][band];
    let relief = [0.148, 0.171, 0.231][band];
    for j in 1..=CLIMB + DOWN {
        let rise = j as f64 / CLIMB as f64;
        let fall = (j.saturating_sub(CLIMB)) as f64 / DOWN as f64;
        let radius = if j <= CLIMB { mix(inner, summit, rise) } else { mix(summit, outer, fall) };
        let t = rise.min(1.) - fall;
        // Sample in the horizontal plane. Carrying the height at the top all
        // the way down the slope would stretch a crag into a vertical streak.
        let (u, v) = (x * radius / ridge, z * radius / ridge);
        let broad = layers(seed ^ 31, [1.9 * u, 1.9 * v], 4, 0.45);
        let carve = crests(seed ^ 55, [5.2 * u, 5.2 * v], 5, 0.49);
        let foothill = wave(seed ^ 83, radius * x * 2.6, radius * z * 2.6).value;
        let crown = (soft + broad * relief + crags * (carve - 0.38)).max(0.012);
        let slope = mix(step(0., 1.01, t), t * t, crags * 4.);
        let y = mix(-0.038, ridge * crown, slope) + 0.23 * t * (1. - t) * foothill;
        points.push(Vec3::new((radius * x) as f32, y as f32, (radius * z) as f32));
    }
}

/// Build at unit scale so a change of the ground's size, the light or the eye needs no new geometry.
pub fn hills(seed: u32) -> Hills {
    let mut points = Vec::with_capacity(ROWS * SIDES);
    for i in 0..SIDES {
        let a = i as f64 * std::f64::consts::TAU / SIDES as f64;
        let (x, z) = (real::sin(a), -real::cos(a));
        // An inward facing skirt keeps sky out of the gap beyond a steep drop.
        let lip = -0.042 + 0.049 * layers(seed ^ 91, [4.7 * x, 4.7 * z], 3, 0.51);
        for (r, y) in [(1.03, -2.), (VALLEYS[0], lip)] {
            points.push(Vec3::new((r * x) as f32, y as f32, (r * z) as f32));
        }
        for band in 0..3 {
            shoulder(&mut points, seed, band, x, z);
        }
    }
    let mut normals = Vec::with_capacity(points.len());
    let mut colors = Vec::with_capacity(points.len());
    let mut indices = Vec::with_capacity((ROWS - 1) * SIDES * 6);
    let mut trees = Vec::new();
    let mut cover = vec![0_f64; points.len()];
    for i in 0..SIDES {
        let next = (i + 1) % SIDES;
        let last = (i + SIDES - 1) % SIDES;
        for j in 0..ROWS {
            let k = i * ROWS + j;
            let right = next * ROWS + j;
            let p = points[k];
            let along = points[right] - points[last * ROWS + j];
            let up = points[i * ROWS + (j + 1).min(ROWS - 1)] - points[i * ROWS + j.saturating_sub(1)];
            let normal = along.cross(up).normalized();
            normals.push(normal);
            let grove = layers(seed ^ 77, [p.x() * 3.2, p.z() * 3.2], 3, 0.57);
            let rock = step(0.15, 0.44, 1. - normal.y() + p.y() * 0.24 + grove * 0.22);
            let green = Color::hex(0x273328ff).lerp(Color::hex(0x777943ff), (0.5 + grove).clamp(0., 1.));
            let stone = Color::hex(0x454a49ff).lerp(Color::hex(0x928975ff), (grove + 0.38).clamp(0., 1.));
            let grain = unit(seed, i as i32, j as i32, 0);
            colors.push(green.lerp(stone, rock).darkened(0.15 - grain * 0.26));
            if j == ROWS - 1 {
                continue;
            }
            let (a, b) = (k as u32, right as u32);
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            // Leave the highest range bare. Keep the closest trees up the slope from the lip.
            if !(3..=CLIMB + DOWN + CLIMB + 1).contains(&j) {
                continue;
            }
            let chance = (0.42 + 0.75 * grove) * (1. - rock) * (1. - step(0.38, 0.79, p.y()));
            let random = |which| unit(seed, i as i32, j as i32, which);
            if random(1) < chance {
                // The root lies on an actual triangle including the last one across the seam.
                let (s, t) = (random(2), random(3));
                let root = if s + t <= 1. {
                    p + (points[right] - p) * s + (points[k + 1] - p) * t
                } else {
                    let q = points[right + 1];
                    q + (points[k + 1] - q) * (1. - s) + (points[right] - q) * (1. - t)
                };
                let height = (0.06 + 0.089 * random(4)) * (1. - 0.42 * step(0.21, 0.74, p.y()));
                // Less open sky reaches the ground under a clump of trees.
                let shade = 4.6 * height;
                cover[k] += shade * (1. - s) * (1. - t);
                cover[right] += shade * s * (1. - t);
                cover[k + 1] += shade * (1. - s) * t;
                cover[right + 1] += shade * s * t;
                let across = root.cross(Vec3::UP).normalized() * (height * (0.164 + 0.127 * random(5)));
                let color = Color::hex(0x314937ff).lerp(Color::hex(0x7b833dff), 0.72 * random(6));
                trees.push(Tree { root, across, height: height as f32, color, form: (4. * random(7)) as u32 });
            }
        }
    }
    for (color, shade) in colors.iter_mut().zip(cover) {
        *color = color.darkened(shade.min(0.47));
    }
    Hills { points, normals, colors, indices, trees }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seed_closes_the_circle_outside_the_field() {
        let made = hills(37);
        assert!(made == hills(37));
        assert!(made.points != hills(u32::MAX).points);
        let outside = |p: Vec3| p.is_finite() && p.x * p.x + p.z * p.z > 1.;
        assert!(made.points.iter().copied().all(outside));
        assert!(made.normals.iter().all(|n| n.is_normalized()));
        assert!(
            made.indices.chunks_exact(3).any(|face| face.contains(&0) && face.contains(&(((SIDES - 1) * ROWS) as u32)))
        );
        assert!(made.trees.len() > SIDES);
        assert!(made.trees.iter().all(|tree| outside(tree.root + tree.across) && outside(tree.root - tree.across)));
    }
}
