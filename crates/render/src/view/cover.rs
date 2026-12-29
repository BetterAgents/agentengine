//! The same periodic noise for a question about one place and for the whole picture.
use super::{Environment, Fault, ProbeGrid, Result};

/// Two layers of cloud on one horizontal plane. A zero amount leaves the sky clear.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cover {
    /// Fraction of the sky covered, from 0 for a clear one to 1 for overcast. Every `seed` covers it to within 0.05
    /// on average while the layers move, and to within about 0.1 at any moment. Both ends are exact.
    pub amount: f32,
    /// Width of the repeating tile in metres.
    pub size: f32,
    /// Height above zero in the world.
    pub height: f32,
    /// Fraction of direct sunlight a full cloud takes away, from 0 to 1.
    pub shade: f32,
    pub seed: u32,
    /// Show the clouds in the sky too.
    pub draw: bool,
    /// Metres each layer has moved along X and Z.
    pub offset: [[f64; 2]; 2],
}

impl Cover {
    pub(crate) const SIDE: u32 = 512;
    pub(crate) const SOFT: f32 = 0.065;
    /// The noise that a share of n / 32 of the sky exceeds, as the mean of 128 seeds and all positions of the layers.
    /// Above a half it is the same from the other side. Beyond both ends lies no value of the noise.
    const LIMITS: [f32; 17] = [
        0.98, 0.6595, 0.6328, 0.6149, 0.6006, 0.5887, 0.5781, 0.5686, 0.5597, 0.5512, 0.5433, 0.5357, 0.5283, 0.5211,
        0.514, 0.507, 0.5,
    ];
    /// The height of a sun two degrees above the horizon. Below that the shadows of the clouds fade.
    const DUSK: f64 = 0.034_899_496_702_500_97;

    pub fn check(&self) -> Result<()> {
        if !(0. ..=1.).contains(&self.amount) || !(0. ..=1.).contains(&self.shade) {
            return Err(Fault::new(format!("sky.cover has amount {} and shade {}", self.amount, self.shade))
                .fix("Give amount and shade from 0 to 1"));
        }
        if self.amount > 0. && !(self.size > 0. && self.size.is_normal() && self.height > 0. && self.height.is_normal())
        {
            return Err(Fault::new(format!("sky.cover has size {} m and height {} m", self.size, self.height))
                .fix("Give both a positive size and height in metres, for example size = 600 and height = 1500"));
        }
        if !self.offset.iter().flatten().all(|n| n.is_finite()) {
            return Err(
                Fault::new("sky.cover has a non-finite displacement").fix("Give finite X and Z offsets in metres")
            );
        }
        Ok(())
    }

    /// One texel of both layers. Interpolate whole numbers in 256ths, wrapping the lattice at every octave.
    /// Each half of a word holds one byte and has eight spare bits for the weights.
    pub(crate) fn texel(seed: u32, x: u32, z: u32) -> [u8; 2] {
        const MASK: u32 = 0x00ff_00ff;
        let fade = |t: u32| (t * t * (768 - 2 * t) + 32768) >> 16;
        let blend = |a: u32, b: u32, t: u32| ((a * (256 - t) + b * t + 0x0080_0080) >> 8) & MASK;
        let hash = |key: u32| {
            let mut h = seed.wrapping_add(key.wrapping_mul(0x9e37_79b9));
            h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
            h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
            h ^ (h >> 16)
        };
        let cell = |p: u32, shift: u32| (p >> shift, fade(((p << 8) >> shift) & 255));
        let mut sum = 0;
        // The two strongest octaves have only 16 and 64 values. Random ones would give every seed its own mean, and so
        // its own amount of cloud. Shuffle even steps instead, each used once, for both layers in one word.
        for (shift, weight) in [(7, 32), (6, 20)] {
            let side = Self::SIDE.ilog2() - shift;
            let edge = (1 << side) - 1;
            let lanes = ((1 << (2 * side)) - 1) * 0x0001_0001;
            let key = hash((1 << 24) | (shift << 16));
            let corner = |a: u32, b: u32| {
                let mut v = ((a & edge) | ((b & edge) << side)) * 0x0001_0001;
                for key in [key, key.rotate_left(13)] {
                    v = (v * ((key & 62) | 1) + ((key >> 6) & 0x003f_003f)) & lanes;
                    v ^= (v >> side) & lanes;
                }
                // The top bits again below them reach from 0 to 255.
                (v << (8 - 2 * side)) | ((v >> (4 * side - 8)) & lanes)
            };
            let ((i, u), (j, v)) = (cell(x, shift), cell(z, shift));
            let row = |b| blend(corner(i, b), corner(i + 1, b), u);
            sum += weight * blend(row(j), row(j + 1), v);
        }
        for (shift, weight) in [(5, 13), (4, 8), (3, 5), (2, 3), (1, 2)] {
            let edge = (Self::SIDE >> shift) - 1;
            let corner = |a: u32, b: u32| hash((a & edge) | ((b & edge) << 8) | (shift << 16)) & MASK;
            let ((i, u), (j, v)) = (cell(x, shift), cell(z, shift));
            let row = |b| blend(corner(i, b), corner(i + 1, b), u);
            sum += weight * blend(row(j), row(j + 1), v);
        }
        [sum & 65535, sum >> 16].map(|n| ((n + 41) / 83) as u8)
    }

    /// Where a cloud is half as thick as it gets. The end points are exact.
    pub(crate) fn threshold(&self) -> f32 {
        if self.amount >= 1. {
            return -Self::SOFT;
        }
        if self.amount <= 0. {
            return 1. + Self::SOFT;
        }
        let at = self.amount.min(1. - self.amount) * 32.;
        let i = (at as usize).min(15);
        let limit = Self::LIMITS[i] + (Self::LIMITS[i + 1] - Self::LIMITS[i]) * (at - i as f32);
        if self.amount > 0.5 { 1. - limit } else { limit }
    }

    /// How much a full cloud takes from a sun at this height, as the Y of the direction to it. At dusk its shadow would
    /// come from beyond the horizon. So it fades, and the sun can set without a jump.
    pub(crate) fn shade_from(&self, rise: f64) -> f32 {
        let t = (rise / Self::DUSK).clamp(0., 1.);
        self.shade * (t * t * (3. - 2. * t)) as f32
    }

    /// At the origin of a picture, or at a single point, in tiles. Subtract the wind so a positive
    /// displacement carries the cloud in the positive direction. Reduce before narrowing to floats.
    pub(crate) fn phase(&self, at: [f64; 2]) -> [[f64; 2]; 2] {
        let size = f64::from(self.size);
        self.offset.map(|layer| {
            std::array::from_fn(|i| (at[i].rem_euclid(size) - layer[i].rem_euclid(size)).rem_euclid(size) / size)
        })
    }

    /// Cloud amount overhead at world X and Z, before shade. No picture or tile allocation is needed.
    pub fn at(&self, xz: [f64; 2]) -> f32 {
        if self.amount <= 0. || self.size <= 0. || !self.size.is_finite() {
            return 0.;
        }
        if self.amount >= 1. {
            return 1.;
        }
        self.sample(xz, |x, z| Self::texel(self.seed, x, z))
    }

    /// Sunlight reaching this world point through the clouds alone. `sun` is the direction to the light.
    /// The shadows fade while it is less than two degrees above the horizon.
    pub fn sunlight(&self, [x, y, z]: [f64; 3], sun: [f64; 3]) -> f32 {
        let rise = f64::from(self.height) - y;
        let shade = self.shade_from(sun[1]);
        if rise <= 0. || shade <= 0. {
            return 1.;
        }
        let distance = rise / sun[1].max(0.001);
        1. - shade * self.at([x + sun[0] * distance, z + sun[2] * distance])
    }

    pub(crate) fn sample(&self, xz: [f64; 2], texel: impl Fn(u32, u32) -> [u8; 2]) -> f32 {
        // As in cover.wgsl, bilinear from texel centres, even on either side of zero.
        let phases = self.phase(xz);
        let layer = |i: usize| {
            let [x, z] = phases[i].map(|v| v * f64::from(Self::SIDE) - 0.5);
            let [left, top] = [x, z].map(|v| (v.floor() as i32) as u32);
            let [u, v] = [x, z].map(|v| (v - v.floor()) as f32);
            let get = |a: u32, b: u32| f32::from(texel(a % Self::SIDE, b % Self::SIDE)[i]) / 255.;
            let row = |b| get(left, b) * (1. - u) + get(left.wrapping_add(1), b) * u;
            row(top) * (1. - v) + row(top.wrapping_add(1)) * v
        };
        self.share(layer(0) * 0.65 + layer(1) * 0.35)
    }

    /// How much cloud there is where both layers together have this value.
    fn share(&self, noise: f32) -> f32 {
        let t = ((noise - self.threshold() + Self::SOFT) / (2. * Self::SOFT)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

impl Environment {
    /// Whether this view uses the cloud tile and its shader layout.
    pub fn has_cover(&self) -> bool {
        self.cover.is_some_and(|c| c.amount > 0. && (c.shade > 0. || c.draw))
    }

    /// The soft shaders use the sun's maps with a matching fill for the light itself.
    pub(crate) fn fill_is_sun(&self) -> bool {
        let (Some(sun), Some(fill)) = (self.sun, self.fill) else { return false };
        sun.energy == 0.
            && fill.layers == 0
            && fill.color == sun.color
            && crate::pose::dot(sun.pose.orthonormal().axes[2], fill.pose.orthonormal().axes[2]) >= 0.999
    }

    pub(crate) fn sun_for_grid(&self, grid: &ProbeGrid) -> f32 {
        self.sun_for_box(grid.center.to_array().map(f64::from), grid.size.to_array().map(f64::from))
    }

    /// Relight a box with the mean direct sun across it. Sample each of 8 by 8 columns at a different
    /// height. Stagger the points so a whole number of tiles per column does not repeat one sample.
    /// In steps of 1/256, which nobody sees, so that a slow cloud does not light the box again at every tick.
    pub(crate) fn sun_for_box(&self, center: [f64; 3], size: [f64; 3]) -> f32 {
        let (Some(cover), Some(sun)) = (self.cover, self.sun) else { return 1. };
        if cover.amount <= 0. || cover.shade <= 0. || center[1] - size[1] * 0.5 >= f64::from(cover.height) {
            return 1.;
        }
        let way = sun.pose.orthonormal().axes[2];
        if way[1] <= 0. {
            return 1.;
        }
        let mut sum = 0.;
        for i in 0..64 {
            let (x, z) = (i % 8, i / 8);
            let cell = [8 * x + (3 * z + x) % 8, (37 * i) % 64, 8 * z + (5 * x + z) % 8];
            let at = std::array::from_fn(|j| center[j] + ((f64::from(cell[j]) + 0.5) / 64. - 0.5) * size[j]);
            sum += cover.sunlight(at, way);
        }
        (sum * 4.).round() / 256.
    }
}

#[cfg(test)]
mod tests;
