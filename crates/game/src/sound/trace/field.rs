//! Sum powers until the last step. Estimate a diffuse decay independently on
//! each side of the opening, from the chords that actually stayed on that side.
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
    chords: u32,
    length: f32,
    kept: [f32; 4],
    pub escaped: u32,
    early: [[[f32; 4]; 20]; 4],
    // A distant, isolated reflector can return sound without ever forming
    // a diffuse field. Store those returns until there is a decay to fit.
    late: Vec<[f32; 4]>,
    total: [f32; 4],
    first: Option<f32>,
    direction: Vec3,
}

impl Field {
    pub fn include(&mut self, next: Self, n: u32) {
        self.chords += next.chords;
        self.length += next.length;
        self.escaped += next.escaped;
        self.direction += next.direction;
        if let Some(time) = next.first {
            self.first = Some(time.min(self.first.unwrap_or(time)));
        }
        let mean = |a: &mut f32, b| *a += (b - *a) / n as f32;
        self.late.resize(self.late.len().max(next.late.len()), [0.; 4]);
        for (k, bin) in self.late.iter_mut().enumerate() {
            for (a, b) in bin.iter_mut().zip(next.late.get(k).copied().unwrap_or_default()) {
                mean(a, b);
            }
        }
        for i in 0..4 {
            self.kept[i] += next.kept[i];
            mean(&mut self.total[i], next.total[i]);
            for (a, b) in self.early[i].iter_mut().flatten().zip(next.early[i].iter().flatten()) {
                mean(a, *b);
            }
        }
    }

    pub fn chord(&mut self, length: f32, keep: [f32; 4]) {
        self.chords += 1;
        self.length += length;
        for (k, fraction) in self.kept.iter_mut().zip(keep) {
            *k += fraction;
        }
    }

    pub fn arrive(&mut self, delay: f32, power: [f32; 4], from: Vec3) {
        let step = (delay / STEP) as usize;
        self.first = Some(delay.min(self.first.unwrap_or(delay)));
        self.direction += from * f64::from(power[1]);
        let horizontal = from.x.abs() + from.z.abs();
        if self.chords == 0 && (0.2..6.).contains(&delay) {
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

    fn fit(&self) -> Fit {
        let mut fit = Fit::default();
        let Some(first) = self.first else { return fit };
        if self.chords == 0 {
            return fit;
        }
        let chord = self.length / self.chords as f32;
        let interval = chord / SPEED;
        fit.first = first;
        fit.blend = (interval * 3.).clamp(0.01, 0.08);
        for i in 0..4 {
            // Eyring in terms of mean free path (4V/S in an enclosure).
            // A ray lost to the sky or another room carries no power back.
            let keep = self.kept[i] / (self.chords + self.escaped) as f32;
            if keep <= 0. || self.total[i] <= 0. {
                continue;
            }
            let loss = SPEED * (-real::logf(keep.min(1.)) / chord + DB * AIR[i]);
            fit.decay[i] = SIXTY / loss;
            // Normalize by the expected power in the sampled interval.
            // Levels refer to 10 ms even where the time steps grow longer.
            let span = interval * super::walk::LEGS as f32;
            let covered = (1. - real::expf(-loss * span)).max(1e-6);
            fit.start[i] = self.total[i] * loss * STEP / covered;
        }
        fit
    }
}

#[derive(Default)]
struct Fit {
    first: f32,
    blend: f32,
    decay: [f32; 4],
    start: [f32; 4],
}

impl Fit {
    fn power(&self, i: usize, time: f32) -> f32 {
        if self.start[i] <= 0. || time < self.first {
            return 0.;
        }
        self.start[i] * real::expf((self.first - time) * SIXTY / self.decay[i])
    }
}

fn byte(power: f32) -> u8 {
    if power <= 0. {
        return 0;
    }
    ((96. + real::logf(power) / DB) / 0.376).round().clamp(0., 255.) as u8
}

pub(super) fn encode(fields: &[Field; 2]) -> (Energy, [f32; 4], f32) {
    let fits = fields.each_ref().map(Field::fit);
    let mut energy = Energy { early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0; 3] };
    let mut seconds = 0.2_f32;
    for i in 0..4 {
        for (k, bin) in energy.early[i].iter_mut().enumerate() {
            let time = (k as f32 + 0.5) * STEP;
            let mut power = [0.; 4];
            for (field, fit) in fields.iter().zip(&fits) {
                let blend = if fit.start[i] > 0. { ((time - fit.first) / fit.blend - 1.).clamp(0., 1.) } else { 0. };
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
                        if fit.start[i] > 0. {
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
    // Direction of the late energy, not of the nearest wall. Local diffuse
    // returns cancel. A longer-lived secondary field points through its opening.
    let [local, far] = fits.each_ref().map(|f| f.power(1, 0.3_f32.max(f.first)));
    let share = far / (far + local).max(1e-16);
    let direction = fields[1].direction.normalized() * f64::from(share);
    energy.from = direction.to_array().map(|v| (v * 127.).round() as i8);
    (energy, fits[0].decay, seconds)
}
