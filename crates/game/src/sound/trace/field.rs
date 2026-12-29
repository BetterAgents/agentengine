//! Sum powers until the last step. Estimate the diffuse decay from the metres that the rays went
//! on each side of the planes that the ear sees, and from how often they crossed over.
use super::{AIR, SPEED};
use agentengine_audio::Energy;
use agentengine_core::{Vec3, math::real};

const DB: f32 = std::f32::consts::LN_10 / 10.;
const SIXTY: f32 = 60. * DB;
const STEP: f32 = 0.01;

pub(super) fn attenuate(power: [f32; 4], metres: f32) -> [f32; 4] {
    std::array::from_fn(|i| power[i] * real::expf(-DB * AIR[i] * metres))
}

#[derive(Default)]
pub(super) struct Field {
    /// Rays from the ear that came down on this side first.
    pub begun: u32,
    landed: u32,
    /// Metres of the whole legs that ended on this side.
    flown: f32,
    /// Metres on this side, and how often a ray left it for the other one, or for the sky.
    pub length: f32,
    pub crossed: u32,
    pub escaped: u32,
    kept: [f32; 4],
    early: [[[f32; 4]; 20]; 4],
    // A distant, isolated reflector can return sound without ever forming
    // a diffuse field. Store those returns until there is a decay to fit.
    late: Vec<[f32; 4]>,
    total: [f32; 4],
    first: Option<f32>,
    direction: Vec3,
}

impl Field {
    /// Take in another pass, one of `n` that count the same.
    pub fn add(&mut self, pass: &Self, n: usize) {
        self.begun += pass.begun;
        self.landed += pass.landed;
        self.flown += pass.flown;
        self.length += pass.length;
        self.crossed += pass.crossed;
        self.escaped += pass.escaped;
        self.direction += pass.direction / n as f64;
        self.first = self.first.into_iter().chain(pass.first).reduce(f32::min);
        self.late.resize(self.late.len().max(pass.late.len()), [0.; 4]);
        let powers = self.late.iter_mut().zip(&pass.late).chain([(&mut self.total, &pass.total)]);
        let powers = powers.chain(self.early.iter_mut().flatten().zip(pass.early.iter().flatten()));
        for (sum, new) in powers {
            for (sum, new) in sum.iter_mut().zip(new) {
                *sum += new / n as f32;
            }
        }
        for (sum, new) in self.kept.iter_mut().zip(pass.kept) {
            *sum += new;
        }
    }

    pub fn land(&mut self, leg: f32, keep: [f32; 4]) {
        self.landed += 1;
        self.flown += leg;
        for (k, fraction) in self.kept.iter_mut().zip(keep) {
            *k += fraction;
        }
    }

    pub fn arrive(&mut self, delay: f32, power: [f32; 4], from: Vec3) {
        let step = (delay / STEP) as usize;
        self.first = Some(delay.min(self.first.unwrap_or(delay)));
        self.direction += from * f64::from(power[1]);
        let horizontal = from.x.abs() + from.z.abs();
        if self.landed == 0 && (0.2..6.).contains(&delay) {
            let k = (real::logf(delay / 0.2) / real::logf(1.0435)) as usize;
            if k >= self.late.len() {
                self.late.resize(k + 1, [0.; 4]);
            }
            for (p, sample) in self.late[k].iter_mut().zip(power) {
                *p += sample;
            }
        }
        for (i, power) in power.into_iter().enumerate() {
            self.total[i] += power;
            if let Some(bin) = self.early[i].get_mut(step) {
                if horizontal > 0.001 {
                    bin[if from.x >= 0. { 0 } else { 2 }] += power * from.x.abs() / horizontal;
                    bin[if from.z >= 0. { 1 } else { 3 }] += power * from.z.abs() / horizontal;
                } else {
                    for v in bin {
                        *v += power * 0.25;
                    }
                }
            }
        }
    }
}

/// How a side sounds on. Two sides that exchange sound have the same two slopes, each in its own mixture.
#[derive(Clone, Copy, Default)]
struct Fit {
    first: f32,
    blend: f32,
    /// Power in 10 ms at the first arrival and loss in a second, for each band.
    slopes: [[(f32, f32); 2]; 4],
    decay: [f32; 4],
    /// How much more of the late sound comes over from the other side than goes back, from 0 to 1.
    one_way: f32,
}

impl Fit {
    /// Eyring in terms of mean free path (4V/S in an enclosure), with what crosses from side to side in each
    /// second. So a crate leaves the decay of its hall, because half of all rays cross its plane and come back,
    /// while a door that few rays find joins two slopes.
    fn both(fields: &[Field; 2]) -> [Self; 2] {
        let mut fits = <[Self; 2]>::default();
        let known = fields.each_ref().map(|field| field.landed > 0 && field.first.is_some());
        // Behind a low step the rays stay for a millimetre, and there only the proportions matter.
        let lengths = fields.each_ref().map(|field| field.length.max(1e-3));
        let cross = [0, 1].map(|i| if known[i] { SPEED * fields[i].crossed as f32 / lengths[i] } else { 0. });
        let begun = fields.each_ref().map(|field| field.begun.max(1) as f32);
        for band in 0..4 {
            let own: [f32; 2] = std::array::from_fn(|i| {
                let field = &fields[i];
                // A ray lost to the sky carries no power back.
                let keep = field.kept[band] / (field.landed + field.escaped).max(1) as f32;
                let walls = -real::logf(keep.clamp(1e-6, 1.)) * field.landed as f32 / lengths[i];
                SPEED * (walls + DB * AIR[band])
            });
            // The power on each side changes by what goes out and what the other sends. One side can lose it a
            // million times as fast as the other, so no small loss may come from the difference of two large ones.
            let out = [0, 1].map(|i| own[i] + cross[i]);
            let root = ((out[0] - out[1]).powi(2) * 0.25 + cross[0] * cross[1]).sqrt();
            let fast = (out[0] + out[1]) * 0.5 + root;
            let losses = [((own[0] * out[1] + cross[0] * own[1]) / fast).max(1e-3), fast];
            // What the fast loss is more than that of each side.
            let more = [0, 1].map(|i| {
                let wide = fast - out[0].min(out[1]);
                if out[i] <= out[1 - i] { wide } else { cross[0] * cross[1] / wide.max(1e-6) }
            });
            if band == 1 && known[1] {
                let back = cross[0] / more[1].max(1e-6);
                fits[1].one_way = ((1. - back) / (1. + back)).max(0.);
            }
            for i in 0..2 {
                let (field, fit) = (&fields[i], &mut fits[i]);
                if !known[i] || field.total[band] <= 0. {
                    continue;
                }
                let slow = more[i] * begun[i] + cross[1 - i] * begun[1 - i];
                let slow = if root > 1e-6 { slow / (2. * root) } else { begun[i] };
                let shares = [slow, begun[i] - slow];
                let sum = |of: &dyn Fn(usize) -> f32| of(0) + of(1);
                fit.first = field.first.unwrap_or(0.);
                let interval = field.flown / field.landed as f32 / SPEED;
                fit.blend = (interval * 3.).clamp(0.01, 0.08);
                // The mean of the slopes, weighed by all the power that each will have brought.
                let mean = sum(&|k| shares[k] / losses[k].powi(2)) / sum(&|k| shares[k] / losses[k]);
                fit.decay[band] = SIXTY * mean;
                // Normalize by the expected power in the sampled interval.
                // Levels refer to 10 ms even where the time steps grow longer.
                let span = interval * super::walk::LEGS as f32;
                let at_first = [0, 1].map(|k| shares[k] * real::expf(-losses[k] * fit.first));
                let covered = sum(&|k| at_first[k] * (1. - real::expf(-losses[k] * span)) / losses[k]);
                if covered > 0. {
                    let scale = field.total[band] * STEP / covered;
                    fit.slopes[band] = [0, 1].map(|k| (at_first[k] * scale, losses[k]));
                }
            }
        }
        fits
    }

    fn sounds(&self, band: usize) -> bool {
        self.slopes[band] != [(0., 0.); 2]
    }

    fn power(&self, band: usize, time: f32) -> f32 {
        if time < self.first {
            return 0.;
        }
        let sum: f32 = self.slopes[band].iter().map(|(at, loss)| at * real::expf((self.first - time) * loss)).sum();
        sum.max(0.)
    }
}

fn byte(power: f32) -> u8 {
    if power <= 0. {
        return 0;
    }
    ((96. + real::logf(power) / DB) / 0.376).round().clamp(0., 255.) as u8
}

pub(super) fn encode(fields: &[Field; 2]) -> (Energy, [f32; 4], f32) {
    let fits = Fit::both(fields);
    let mut energy = Energy { early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0; 3] };
    let mut seconds = 0.2_f32;
    for i in 0..4 {
        for (k, bin) in energy.early[i].iter_mut().enumerate() {
            let time = (k as f32 + 0.5) * STEP;
            let mut power = [0.; 4];
            for (field, fit) in fields.iter().zip(&fits) {
                let blend = if fit.sounds(i) { ((time - fit.first) / fit.blend - 1.).clamp(0., 1.) } else { 0. };
                let diffuse = 0.25 * fit.power(i, time);
                for (p, sample) in power.iter_mut().zip(field.early[i][k]) {
                    *p += (1. - blend) * sample + blend * diffuse;
                }
            }
            *bin = power.map(byte);
        }
        let mut start = 0.2;
        for (k, bin) in energy.late[i].iter_mut().enumerate() {
            let end = start * 1.0435;
            let middle = (start + end) * 0.5;
            *bin = byte(
                fields
                    .iter()
                    .zip(&fits)
                    .map(|(field, fit)| {
                        if fit.sounds(i) {
                            fit.power(i, middle)
                        } else {
                            field.late.get(k).map_or(0., |bin| bin[i] * STEP / (end - start))
                        }
                    })
                    .sum(),
            );
            if *bin != 0 {
                seconds = seconds.max(end.min(6.));
            }
            start = end;
        }
    }
    // Direction of the late energy, not of the nearest wall. Local diffuse returns cancel, and so does
    // what comes and goes alike behind a crate. A longer-lived space points through its opening.
    let direction = fields[1].direction * f64::from(fits[1].one_way / fields[1].total[1].max(1e-16));
    energy.from = direction.to_array().map(|v| (v * 127.).round() as i8);
    (energy, fits[0].decay, seconds)
}

/// All the power that a steady sound gets back in the band of 500 Hz, without the separate first reflections.
pub(super) fn steady(energy: &Energy) -> f32 {
    let power = |byte: u8| if byte == 0 { 0. } else { real::expf((f32::from(byte) * 0.376 - 96.) * DB) };
    let mut width = 0.2 * 0.0435 / STEP;
    let late = energy.late[1].iter().map(|&byte| {
        let own = power(byte) * width;
        width *= 1.0435;
        own
    });
    energy.early[1].iter().flatten().map(|&byte| power(byte)).chain(late).sum()
}
