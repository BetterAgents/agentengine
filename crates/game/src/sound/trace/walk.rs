//! Sample the boundary first, then follow each path. This makes the distinction
//! between this side of a wall and the space beyond a gap independent of ray order.
use super::field::{Field, attenuate, encode};
use super::{FAR, Materials, Rays, SPEED, Survey, TAPS};
use agentengine_audio::Bounce;
use agentengine_core::{Vec3, math::real};
use agentengine_reflect::Hit;

pub(super) const LEGS: u32 = 8;
const OFFSET: f32 = 0.002;
const AXES: [Vec3; 6] = [Vec3::RIGHT, Vec3::LEFT, Vec3::UP, Vec3::DOWN, Vec3::BACK, Vec3::FORWARD];

pub(super) struct Round {
    ear: Vec3,
    /// Otherwise the echo has no direction. That of the next room comes from its door.
    directed: bool,
    rays: u32,
    count: u32,
    first: u32,
    landed: u32,
    spans: [f32; 6],
    /// The ear is in something solid, and has heard nothing of the place.
    pub inside: bool,
    panels: Vec<Panel>,
    checked: usize,
    early: Vec<Bounce>,
    starts: Vec<(Vec3, Hit)>,
    path: Option<Path>,
    fields: [Field; 2],
    seed: u32,
}

struct Panel {
    from: Vec3,
    metres: f32,
    hits: u32,
}

struct Path {
    origin: Vec3,
    way: Vec3,
    // Some while the visibility query for this hit is still due.
    hit: Option<Hit>,
    power: [f32; 4],
    length: f32,
    legs: u32,
    far: bool,
    through: Vec3,
}

impl Round {
    /// The same directions each time, so an unchanged scene gives the very same answer.
    pub fn new(ear: Vec3, count: u32, directed: bool) -> Self {
        Self {
            ear,
            directed,
            rays: 0,
            count,
            first: 0,
            landed: 0,
            spans: [0.; 6],
            inside: false,
            panels: Vec::with_capacity(TAPS),
            checked: 0,
            early: Vec::with_capacity(TAPS),
            starts: Vec::with_capacity(count as usize),
            path: None,
            fields: Default::default(),
            seed: 1729,
        }
    }

    fn launch(&mut self, ask: &Rays) {
        let i = self.first;
        let way = direction(i, self.count, ask.flat);
        self.first += 1;
        let Some(hit) = ask.first_hit(self.ear, way, FAR * ask.metre) else { return };
        if hit.distance <= 0. || hit.normal == Vec3::ZERO {
            self.inside = true;
            return;
        }
        self.landed += 1;
        let length = hit.distance / ask.metre;
        if (!ask.flat || i < 4)
            && let Some(span) = self.spans.get_mut(i as usize)
        {
            *span = length;
        }
        let from = -hit.normal.normalized();
        let metres = length * way.dot(from) as f32;
        if let Some(plane) =
            self.panels.iter_mut().find(|p| (p.metres - metres).abs() < 0.02 && p.from.dot(from) > 0.9999)
        {
            plane.hits += 1;
        } else if self.panels.len() < TAPS && metres > OFFSET {
            self.panels.push(Panel { from, metres, hits: 1 });
        }
        self.starts.push((way, hit));
    }

    // An image of a co-located source returns along the normal. The projection
    // must meet that same plane: a door, an edge or another wall can hide it.
    fn image(&mut self, ask: &Rays, surfaces: &Materials) {
        let panel = &self.panels[self.checked];
        self.checked += 1;
        let distance = panel.metres * 2.;
        if distance > SPEED * 0.2 {
            return;
        }
        let Some(hit) = ask.first_hit(self.ear, panel.from, (panel.metres + 0.02) * ask.metre) else {
            return;
        };
        if (hit.distance / ask.metre - panel.metres).abs() > 0.01 || panel.from.dot(hit.normal) > -0.9999 {
            return;
        }
        // Three quarters of the first reflection is specular. Only the
        // remaining quarter goes into the diffuse first-order bins.
        let keep = surfaces.keep(ask.around.world, hit.entity);
        let gain = attenuate(keep, distance).map(|p| (0.75 * p).sqrt() * 0.5 / distance.max(0.5));
        if gain.iter().any(|&g| g > 0.) {
            let from = if self.directed { panel.from } else { Vec3::ZERO };
            self.early.push(Bounce { delay: distance / SPEED, gain, from });
        }
    }

    /// Spend what is left of the allowance. True at the end of the pass.
    pub fn advance(&mut self, ask: &Rays, surfaces: &Materials) -> bool {
        let before = ask.spent.get();
        let done = self.walk(ask, surfaces);
        self.rays += ask.spent.get() - before;
        done
    }

    fn walk(&mut self, ask: &Rays, surfaces: &Materials) -> bool {
        while self.first < self.count {
            if ask.remaining() == 0 {
                return false;
            }
            self.launch(ask);
        }
        while self.checked < self.panels.len() {
            if ask.remaining() == 0 {
                return false;
            }
            self.image(ask, surfaces);
        }
        loop {
            let Some(mut path) = self.path.take().or_else(|| {
                let (way, hit) = self.starts.pop()?;
                Some(Path {
                    origin: self.ear,
                    way,
                    hit: Some(hit),
                    power: [1. / self.count as f32; 4],
                    length: 0.,
                    legs: 0,
                    far: false,
                    through: Vec3::ZERO,
                })
            }) else {
                return true;
            };
            if ask.remaining() == 0 {
                self.path = Some(path);
                return false;
            }
            let Some(hit) = path.hit.take() else {
                path.hit = ask.first_hit(path.origin, path.way, FAR * ask.metre);
                if path.hit.is_some() {
                    self.path = Some(path);
                } else {
                    self.fields[usize::from(path.far)].escaped += 1;
                }
                continue;
            };
            if hit.distance <= 0. || hit.normal == Vec3::ZERO {
                continue;
            }
            let point = path.origin + path.way * f64::from(hit.distance);
            let normal = hit.normal.normalized();
            let origin = point + normal * f64::from(OFFSET * ask.metre);
            let back = self.ear - origin;
            let visible = ask.first_hit(origin, back, back.length() as f32).is_none();
            let relative = (point - self.ear) / f64::from(ask.metre);
            let from = relative.normalized();
            let distance = relative.length() as f32;
            let leg = hit.distance / ask.metre;
            let keep = surfaces.keep(ask.around.world, hit.entity);
            let far = self
                .panels
                .iter()
                .any(|p| p.hits >= (self.count / 32).max(2) && p.from.dot(relative) as f32 > p.metres + 0.15);
            // A ray must pass the near wall, not just approach it. The first
            // crossing gives the bearing even if the ray then turns many times.
            if far && !path.far {
                path.through = from;
            }
            if path.legs > 0 && path.far != far {
                self.fields[usize::from(path.far)].escaped += 1;
            }
            let field = &mut self.fields[usize::from(far)];
            if path.legs > 0 && path.far == far {
                field.chord(leg, keep);
            }
            path.length += leg;
            for (p, k) in path.power.iter_mut().zip(keep) {
                *p *= k;
            }
            let cosine = (-from.dot(normal) as f32).max(0.);
            if visible && cosine > 0. {
                let scattering = if path.legs == 0 { 0.25 } else { 1. };
                let factor = scattering * cosine / (std::f32::consts::PI * distance.powi(2).max(0.25));
                let total = path.length + distance;
                let power = attenuate(path.power, total).map(|p| p * factor);
                let from = if far { path.through } else { from };
                field.arrive(total / SPEED, power, if self.directed { from } else { Vec3::ZERO });
            }
            path.legs += 1;
            if path.legs < LEGS && path.power.iter().any(|p| *p > 1e-8 / self.count as f32) {
                path.origin = origin;
                path.far = far;
                path.way = bounce(&mut self.seed, path.way, normal, ask.flat);
                self.path = Some(path);
            }
        }
    }

    pub fn finish(mut self) -> Survey {
        self.early.sort_by(|a, b| a.delay.total_cmp(&b.delay));
        let (energy, decay, seconds) = encode(&self.fields);
        Survey {
            energy,
            early: self.early,
            size: std::array::from_fn(|i| self.spans[2 * i] + self.spans[2 * i + 1]),
            decay,
            open: 1. - self.landed as f32 / self.count as f32,
            rays: self.rays,
            seconds,
        }
    }
}

/// The six spans are actual probes. Equal-area strips and the golden angle
/// distribute the other directions over the sphere independently of heading.
fn direction(i: u32, count: u32, flat: bool) -> Vec3 {
    let axes = if flat { 4 } else { 6 };
    if i < axes {
        return AXES[i as usize];
    }
    let j = (i - axes) as f32;
    let part = (j + 0.5) / (count - axes) as f32;
    if flat {
        let (s, c) = real::sincosf(std::f32::consts::TAU * part);
        return Vec3::new(c, s, 0.);
    }
    let (s, c) = real::sincosf(2.3999631 * j);
    let y = 1. - 2. * part;
    let r = (1. - y * y).sqrt();
    Vec3::new(c * r, y, s * r)
}

fn random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 8) as f32 / 16777216.
}

/// Mix mirror reflections and Lambertian scattering. Adding a uniform unit
/// vector to the normal and normalizing samples a cosine hemisphere.
fn bounce(seed: &mut u32, way: Vec3, normal: Vec3, flat: bool) -> Vec3 {
    if random(seed) < 0.4 {
        return (way - normal * (2. * way.dot(normal))).normalized();
    }
    let x = random(seed) * 2. - 1.;
    if flat {
        return normal * f64::from((1. - x * x).sqrt()) + Vec3::new(-normal.y, normal.x, 0.) * f64::from(x);
    }
    let r = (1. - x * x).sqrt();
    let (s, c) = real::sincosf(std::f32::consts::TAU * random(seed));
    let out = normal + Vec3::new(r * c, x, r * s);
    if out.length_squared() < 1e-8 { normal } else { out.normalized() }
}
