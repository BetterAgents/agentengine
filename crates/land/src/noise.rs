//! Noise from whole numbers and the four operations only, so that every computer makes the same land.

use agentengine_core::{Vec2, Vec3};

/// A number for a place in a grid. Neighbours have nothing in common.
pub fn hash(seed: u32, x: i32, y: i32) -> u32 {
    let mut h = seed ^ 0x9e37_79b9;
    for v in [x as u32, y as u32] {
        h = (h ^ v).wrapping_mul(0xcc9e_2d51);
        h = (h ^ (h >> 15)).wrapping_mul(0x1b87_3593);
        h ^= h >> 13;
    }
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^ (h >> 16)
}

/// From 0 up to 1, without 1. Each `which` is another number of the same place.
pub fn unit(seed: u32, x: i32, y: i32, which: u32) -> f64 {
    f64::from(hash(seed.wrapping_add(which.wrapping_mul(0x5bd1_e995)), x, y)) / 4_294_967_296.
}

/// Sixteen directions, written out because a sine could differ in the last digit.
const TURNS: [[f64; 2]; 16] = {
    const A: f64 = 0.923_879_532_511_286_7;
    const B: f64 = 0.382_683_432_365_089_8;
    const C: f64 = 0.707_106_781_186_547_6;
    [
        [1., 0.],
        [A, B],
        [C, C],
        [B, A],
        [0., 1.],
        [-B, A],
        [-C, C],
        [-A, B],
        [-1., 0.],
        [-A, -B],
        [-C, -C],
        [-B, -A],
        [0., -1.],
        [B, -A],
        [C, -C],
        [A, -B],
    ]
};

/// A value from about -1 to 1 with its slope along x and y. Its hills are one unit apart.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wave {
    pub value: f64,
    pub slope: [f64; 2],
}

pub fn wave(seed: u32, x: f64, y: f64) -> Wave {
    let (left, top) = (x.floor(), y.floor());
    let (fx, fy) = (x - left, y - top);
    let (ix, iy) = (left as i32, top as i32);
    let corner = |dx: i32, dy: i32| {
        let [gx, gy] = TURNS[(hash(seed, ix.wrapping_add(dx), iy.wrapping_add(dy)) >> 28) as usize];
        [gx, gy, gx * (fx - f64::from(dx)) + gy * (fy - f64::from(dy))]
    };
    let (a, b, c, d) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
    let fade = |t: f64| t * t * t * (t * (t * 6. - 15.) + 10.);
    let steep = |t: f64| 30. * t * t * (t * (t - 2.) + 1.);
    let (u, v, du, dv) = (fade(fx), fade(fy), steep(fx), steep(fy));
    let mix = |i: usize| {
        let (low, high) = (a[i] + (b[i] - a[i]) * u, c[i] + (d[i] - c[i]) * u);
        low + (high - low) * v
    };
    const LOUD: f64 = 1.5;
    Wave {
        value: mix(2) * LOUD,
        slope: [
            (mix(0) + du * ((b[2] - a[2]) + (a[2] - b[2] - c[2] + d[2]) * v)) * LOUD,
            (mix(1) + dv * ((c[2] - a[2]) + (a[2] - b[2] - c[2] + d[2]) * u)) * LOUD,
        ],
    }
}

/// Turns the next octave, so that the grids of all do not lie on each other.
fn turned([x, y]: [f64; 2]) -> [f64; 2] {
    [0.8 * x - 0.6 * y, 0.6 * x + 0.8 * y]
}

/// Several waves, each half as wide as the one before and `rough` times as high. About -1 to 1.
pub fn layers(seed: u32, at: [f64; 2], count: u32, rough: f64) -> f64 {
    let (mut place, mut sum, mut high, mut all) = (at, 0., 1., 0.);
    for octave in 0..count {
        sum += wave(seed.wrapping_add(octave), place[0], place[1]).value * high;
        all += high;
        high *= rough;
        place = turned(place).map(|v| v * 2. + 17.3);
    }
    sum / all.max(1e-9)
}

/// The same, but what is steep stays smooth. It looks as if water had carved it: soft tops and clear valleys.
pub fn worn(seed: u32, at: [f64; 2], count: u32, rough: f64) -> f64 {
    let (mut place, mut sum, mut high, mut all) = (at, 0., 1., 0.);
    let mut steep = [0.; 2];
    for octave in 0..count {
        let one = wave(seed.wrapping_add(octave), place[0], place[1]);
        steep = [steep[0] + one.slope[0] * high, steep[1] + one.slope[1] * high];
        sum += one.value * high / (1. + 0.55 * (steep[0] * steep[0] + steep[1] * steep[1]));
        all += high;
        high *= rough;
        place = turned(place).map(|v| v * 2. + 17.3);
        steep = turned(steep);
    }
    sum / all.max(1e-9)
}

/// Sharp crests with smaller ones on their sides, from 0 to 1.
pub fn crests(seed: u32, at: [f64; 2], count: u32, rough: f64) -> f64 {
    let (mut place, mut sum, mut high, mut all, mut above) = (at, 0., 1., 0., 1.);
    for octave in 0..count {
        let one = 1. - wave(seed.wrapping_add(octave), place[0], place[1]).value.abs().min(1.);
        // Between a tent, which looks like a roof, and a spike.
        let one = one * (0.45 + 0.55 * one);
        sum += one * high * above;
        all += high;
        // Only what is high already gets crests of its own.
        above = one.clamp(0., 1.);
        high *= rough;
        place = turned(place).map(|v| v * 2. + 17.3);
    }
    sum / all.max(1e-9)
}

/// From 0 at `low` to 1 at `high`, softly.
pub fn step(low: f64, high: f64, v: f64) -> f64 {
    if high <= low {
        return if v < low { 0. } else { 1. };
    }
    let t = ((v - low) / (high - low)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Smooth random numbers for a land that the game makes itself: hills, caves, ores, clouds. The same seed gives the same
/// numbers on every computer, so they may decide what is in the state.
///
/// ```
/// use agentengine_core::{Vec2, Vec3};
/// use agentengine_land::Noise;
/// let (hills, caves) = (Noise::new(7).layers(4), Noise::new(8));
/// // Hills that are about 40 wide and up to 9 high, and holes that are about 12 wide.
/// let height = 20. + 9. * hills.flat(Vec2::new(3., 8.) / 40.);
/// let is_cave = caves.at(Vec3::new(3., 5., 8.) / 12.) > 0.35;
/// # assert!((11. ..29.).contains(&height) && !is_cave);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Noise {
    seed: u32,
    layers: u32,
}

impl Noise {
    /// Soft hills about one unit apart: divide a place by how far apart they shall be.
    pub fn new(seed: u64) -> Self {
        Self { seed: hash(seed as u32, (seed >> 32) as i32, 0), layers: 1 }
    }
    /// So many waves on each other, each half as wide and half as high as the one before. 4 or 5 look like nature.
    pub fn layers(self, layers: u32) -> Self {
        Self { layers: layers.clamp(1, 16), ..self }
    }
    /// From -1 to 1 for a place on a map. Most of it is between -0.5 and 0.5.
    pub fn flat(self, at: Vec2) -> f64 {
        layers(self.seed, [f64::from(at.x), f64::from(at.y)], self.layers, 0.5).clamp(-1., 1.)
    }
    /// From -1 to 1 for a place in space. Most of it is between -0.5 and 0.5.
    pub fn at(self, at: Vec3) -> f64 {
        let (mut place, mut sum, mut high, mut all) = (at.to_array().map(f64::from), 0., 1., 0.);
        for octave in 0..self.layers {
            sum += solid(self.seed.wrapping_add(octave), place) * high;
            all += high;
            high *= 0.5;
            let [x, y, z] = place;
            // Turned around two axes, so that the grids of all do not lie on each other.
            let [x, y] = turned([x, y]);
            let [y, z] = turned([y, z]);
            place = [x, y, z].map(|v| v * 2. + 17.3);
        }
        (sum / all).clamp(-1., 1.)
    }
    /// A number from 0 up to 1 for each cell. Neighbours have nothing in common: for an ore here and a flower there.
    pub fn cell(self, [x, y, z]: [i32; 3]) -> f64 {
        f64::from(hash(hash(self.seed, x, y), z, 0)) / 4_294_967_296.
    }
}

/// A wave in space, from about -1 to 1. At each corner of its grid it rises along one of the twelve edges of a cube.
fn solid(seed: u32, at: [f64; 3]) -> f64 {
    let low = at.map(f64::floor);
    let inside = [0, 1, 2].map(|i| at[i] - low[i]);
    let [u, v, w] = inside.map(|t| t * t * t * (t * (t * 6. - 15.) + 10.));
    let cell = low.map(|n| n as i32);
    let corner = |dx: i32, dy: i32, dz: i32| {
        let own = hash(hash(seed, cell[0].wrapping_add(dx), cell[1].wrapping_add(dy)), cell[2].wrapping_add(dz), 1);
        let to = [inside[0] - f64::from(dx), inside[1] - f64::from(dy), inside[2] - f64::from(dz)];
        let way = ((u64::from(own) * 12) >> 32) as usize;
        let (a, b) = ([0, 0, 1][way / 4], [1, 2, 2][way / 4]);
        (if way & 1 == 0 { to[a] } else { -to[a] }) + (if way & 2 == 0 { to[b] } else { -to[b] })
    };
    let row = |dy, dz| mix(corner(0, dy, dz), corner(1, dy, dz), u);
    let side = |dz| mix(row(0, dz), row(1, dz), v);
    mix(side(0), side(1), w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slopes_are_those_of_the_values() {
        let near = 1e-5;
        for i in 0..200 {
            let (x, y) = (f64::from(i) * 0.37 - 20., f64::from(i) * 0.61 - 50.);
            let one = wave(7, x, y);
            let along =
                |dx: f64, dy: f64| (wave(7, x + dx, y + dy).value - wave(7, x - dx, y - dy).value) / (2. * near);
            assert!((along(near, 0.) - one.slope[0]).abs() < 1e-4, "{x} {y}");
            assert!((along(0., near) - one.slope[1]).abs() < 1e-4, "{x} {y}");
            assert!(one.value.abs() < 1.2);
        }
    }

    #[test]
    fn noise_for_games_is_smooth_even_and_the_same_everywhere() {
        let noise = Noise::new(3).layers(3);
        let places = || (0..8000).map(|i| Vec3::new((i % 20) as f32, (i / 20 % 20) as f32, (i / 400) as f32) * 0.37);
        let all: Vec<f64> = places().map(|at| noise.at(at)).collect();
        let middle = all.iter().sum::<f64>() / all.len() as f64;
        assert!(middle.abs() < 0.05, "{middle}");
        assert!(all.iter().any(|v| *v > 0.5) && all.iter().any(|v| *v < -0.5));
        // No step at the borders of the grid, and another seed or a place far away is another land.
        for at in places() {
            assert!((noise.at(at) - noise.at(at + Vec3::splat(1e-3))).abs() < 0.03, "{at:?}");
        }
        assert!(places().filter(|at| (noise.at(*at) - Noise::new(4).layers(3).at(*at)).abs() < 0.01).count() < 800);
        let cells = (0..1000).map(|i| noise.cell([i % 10, i / 10 % 10, i / 100])).sum::<f64>() / 1000.;
        assert!((cells - 0.5).abs() < 0.04, "{cells}");
        let bits = [noise.at(Vec3::new(1.25, -7.5, 3.)), noise.flat(Vec2::new(1.25, -7.5)), noise.cell([1, -2, 3])];
        assert_eq!(bits.map(f64::to_bits), [0x3fd4a421ad2c6c1f, 0xbfc368ea6d73ccde, 0x3f8af56950000000]);
    }

    /// A last digit that differs moves hills in a saved game, so these are the bits of the first computer.
    #[test]
    fn every_computer_makes_the_same_noise() {
        assert_eq!(hash(1, -5, 9), 0xa4503de8);
        assert_eq!(worn(3, [1.25, -7.5], 6, 0.5).to_bits(), 0xbfc1d4d612571597);
    }
}
