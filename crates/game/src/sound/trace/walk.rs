//! Sample the boundary first, then follow each path. This makes the distinction
//! between this side of all planes and the space beyond one independent of ray order.
use super::field::{Field, attenuate};
use super::{FAR, Materials, Rays, SPEED, TAPS};
use agentengine_audio::Bounce;
use agentengine_core::{Vec3, math::real};
use agentengine_reflect::Hit;

pub(super) const LEGS: u32 = 8;
const OFFSET: f32 = 0.002;
const AXES: [Vec3; 6] = [Vec3::RIGHT, Vec3::LEFT, Vec3::UP, Vec3::DOWN, Vec3::BACK, Vec3::FORWARD];

pub(super) struct Round {
    pub ear: Vec3,
    /// Otherwise the echo has no direction. That of the next room comes from its door.
    directed: bool,
    pub rays: u32,
    /// Which part of the directions, and of how many.
    part: (u32, u32),
    pub count: u32,
    first: u32,
    pub landed: u32,
    pub spans: [f32; 6],
    panels: Vec<Panel>,
    checked: usize,
    pub early: Vec<Bounce>,
    starts: Vec<(Vec3, Hit)>,
    path: Option<Path>,
    pub fields: [Field; 2],
    seed: u32,
}

struct Panel {
    from: Vec3,
    metres: f32,
    hits: u32,
}

struct Path {
    origin: Vec3,
    /// Where it left the last surface, without the small step off it. So every crossing counts both ways, also
    /// where a floor is just behind the plane.
    left: Vec3,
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
    /// The same part has the same directions each time, so an unchanged scene gives the very same answer.
    pub fn new(ear: Vec3, count: u32, part: (u32, u32), directed: bool) -> Self {
        Self {
            ear,
            directed,
            rays: 0,
            part,
            count,
            first: 0,
            landed: 0,
            spans: [0.; 6],
            panels: Vec::with_capacity(TAPS),
            checked: 0,
            early: Vec::with_capacity(TAPS),
            starts: Vec::with_capacity(count as usize),
            path: None,
            fields: Default::default(),
            seed: 1729 + part.0,
        }
    }

    fn launch(&mut self, ask: &Rays) {
        let i = self.first;
        let way = direction(i, self.count, self.part, ask.flat);
        self.first += 1;
        let Some(hit) = ask.first_hit(self.ear, way, FAR * ask.metre) else { return };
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

    /// The part of a line on this side of all planes, from 0 to 1, or an end before its start. This side is
    /// convex, so a line comes in and goes out only once.
    fn near(&self, from: Vec3, to: Vec3, metre: f32) -> (f32, f32) {
        let large = self.panels.iter().filter(|p| p.hits >= (self.count / 32).max(2));
        large.fold((0., 1.), |(start, end), p| {
            let [a, b] = [from, to].map(|at| p.from.dot(at - self.ear) as f32 / metre - p.metres - 0.15);
            let there = a / (a - b);
            match (a > 0., b > 0.) {
                (true, true) => (1., 0.),
                (true, false) => (there.max(start), end),
                (false, true) => (start, there.min(end)),
                (false, false) => (start, end),
            }
        })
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
                    left: self.ear,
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
            let point = path.origin + path.way * f64::from(hit.distance);
            let normal = hit.normal.normalized();
            let origin = point + normal * f64::from(OFFSET * ask.metre);
            // From the ear, because then what it is in, such as its own car, is not in the way.
            let back = origin - self.ear;
            let visible = ask.first_hit(self.ear, back, back.length() as f32).is_none();
            let relative = (point - self.ear) / f64::from(ask.metre);
            let from = relative.normalized();
            let distance = relative.length() as f32;
            let leg = hit.distance / ask.metre;
            let keep = surfaces.keep(ask.around.world, hit.entity);
            let (start, end) = self.near(path.left, point, ask.metre);
            let far = end < 1.;
            // A ray must pass the plane, not just approach it. The first
            // crossing gives the bearing even if the ray then turns many times.
            if far && !path.far {
                path.through = from;
            }
            if path.legs == 0 {
                self.fields[usize::from(far)].begun += 1;
            } else {
                let within = (end - start).max(0.);
                for (field, part) in self.fields.iter_mut().zip([within, 1. - within]) {
                    field.length += leg * part;
                }
                self.fields[0].crossed += u32::from(within > 0. && far);
                self.fields[1].crossed += u32::from(within > 0. && start > 0.);
                self.fields[usize::from(far)].land(leg, keep);
            }
            let field = &mut self.fields[usize::from(far)];
            path.length += leg;
            for (p, k) in path.power.iter_mut().zip(keep) {
                *p *= k;
            }
            let cosine = (-from.dot(normal) as f32).max(0.);
            if visible && cosine > 0. {
                let scattering = if path.legs == 0 { 0.25 } else { 1. };
                // On the scale of the images: a source of this power is heard with 0.25 / r^2 at r metres.
                let factor = scattering * cosine / distance.powi(2).max(0.25);
                let total = path.length + distance;
                let power = attenuate(path.power, total).map(|p| p * factor);
                let from = if far { path.through } else { from };
                field.arrive(total / SPEED, power, if self.directed { from } else { Vec3::ZERO });
            }
            path.legs += 1;
            if path.legs < LEGS && path.power.iter().any(|p| *p > 1e-8 / self.count as f32) {
                (path.origin, path.left) = (origin, point);
                path.far = far;
                path.way = bounce(&mut self.seed, path.way, normal, ask.flat);
                self.path = Some(path);
            }
        }
    }
}

/// The six spans are actual probes. Equal-area strips and the golden angle
/// distribute the other directions over the sphere independently of heading.
fn direction(i: u32, count: u32, (own, of): (u32, u32), flat: bool) -> Vec3 {
    let axes = if flat { 4 } else { 6 };
    if i < axes {
        return AXES[i as usize];
    }
    // Each part lies between the directions of the others.
    let j = (i - axes) as f32 + own as f32 / of as f32;
    let part = (j + 0.5 / of as f32) / (count - axes) as f32;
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
