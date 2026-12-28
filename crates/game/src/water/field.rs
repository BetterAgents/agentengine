//! The section of the solid world at the resting level of one water sheet.
use super::contact::{Level, xz};
use super::fall::Outlet;
use crate::stage::around;
use agentengine_core::{Result, Transform3D, Vec2, Vec3};
use agentengine_land::Field;
use agentengine_render::{Format, Mesh, Pixels, Primitive, Texture, TextureKind};

/// Clip a line to a water sheet. Coordinates are metres from its centre along its own axes.
fn clip(half: Vec2, round: bool, a: Vec2, b: Vec2) -> Option<[Vec2; 2]> {
    let p = a / half;
    let d = (b - a) / half;
    let (mut first, mut last) = (0_f64, 1_f64);
    if round {
        let q = d.dot(d);
        if q <= 1e-16 {
            return None;
        }
        let along = p.dot(d);
        let delta = along * along - q * (p.dot(p) - 1.);
        if delta <= 0. {
            return None;
        }
        first = first.max((-along - delta.sqrt()) / q);
        last = last.min((-along + delta.sqrt()) / q);
    } else {
        for (start, step) in [(p.x(), d.x()), (p.y(), d.y())] {
            if step.abs() < 1e-10 {
                if start.abs() > 1. {
                    return None;
                }
            } else {
                let (from, to) = ((-1. - start) / step, (1. - start) / step);
                first = first.max(from.min(to));
                last = last.min(from.max(to));
            }
        }
    }
    (first < last).then(|| [a.lerp(b, first), a.lerp(b, last)])
}

/// Use a half-open rule for vertices exactly on the plane. Coplanar faces do not make foam.
fn section(half: Vec2, round: bool, [a, b, c]: [Vec3; 3]) -> Option<[Vec2; 2]> {
    let above = [a, b, c].map(|p| p.y >= 0.);
    let [first, second, third] = match above {
        [x, y, z] if x == y && x == z => return None,
        [x, y, _] if x == y => [c, a, b],
        [_, y, z] if y == z => [a, b, c],
        _ => [b, c, a],
    };
    let cross = |end: Vec3| xz(first.lerp(end, first.y() / (first.y() - end.y())));
    let (a, b) = (cross(second), cross(third));
    if a == b || !a.is_finite() || !b.is_finite() {
        return None;
    }
    clip(half, round, a, b)
}

/// A caller looking for a wet line can stop at the first cut. The map takes every segment.
pub(super) fn cut(level: Level, mesh: &Mesh, place: Transform3D, mut take: impl FnMut(Vec2, Vec2) -> bool) -> bool {
    let local = level.place.affine_inverse() * place;
    mesh.surfaces()
        .iter()
        .any(|surface| sections(level.half, level.round, local, surface, &surface.positions, &mut take))
}

/// Also used by the critic, with the positions of the visible shell.
pub(crate) fn sections(
    half: Vec2,
    round: bool,
    local: Transform3D,
    surface: &agentengine_render::Surface,
    points: &[Vec3],
    mut take: impl FnMut(Vec2, Vec2) -> bool,
) -> bool {
    let step = match surface.primitive {
        Primitive::Triangles => 3,
        Primitive::TriangleStrip => 1,
        _ => return false,
    };
    let indices = &surface.indices;
    let count = if indices.is_empty() { points.len() } else { indices.len() };
    (0..count.saturating_sub(2)).step_by(step).any(|first| {
        let vertices = [first, first + 1, first + 2].map(|i| {
            let index = indices.get(i).map_or(i, |index| *index as usize);
            points.get(index).map(|p| local * *p)
        });
        let [Some(a), Some(b), Some(c)] = vertices else { return false };
        section(half, round, [a, b, c]).is_some_and(|[a, b]| take(a, b))
    })
}

#[derive(Clone, Copy)]
struct Closest {
    at: Vec2,
    strength: f32,
}

pub(super) struct Obstacles {
    level: Level,
    width: usize,
    rows: usize,
    step: Vec2,
    closest: Vec<Closest>,
}

impl Obstacles {
    pub fn new(level: Level) -> Self {
        // About three centimetres per sample. Bound the work even for the sea.
        let grid = |half: f32| (half * 64.).ceil().clamp(16., 768.) as usize;
        let (width, rows) = (grid(level.half.x), grid(level.half.y));
        let step = level.half * 2. / Vec2::new(width as f32, rows as f32);
        Self { level, width, rows, step, closest: Vec::new() }
    }

    #[cfg(not(feature = "packaged"))]
    pub fn size(&self) -> [usize; 2] {
        [self.width, self.rows]
    }

    pub fn add(&mut self, mesh: &Mesh, place: Transform3D) {
        if self.level.touches(around(place, mesh.bounds())) {
            cut(self.level, mesh, place, |a, b| {
                self.seed(a, b, 1.);
                false
            });
        }
    }

    /// Limit the walk to cells underneath the sheet. Use the diagonal of the terrain itself.
    pub fn land(&mut self, field: &Field, place: Transform3D) {
        let level = self.level;
        let local = level.place.affine_inverse() * place;
        let back = local.affine_inverse();
        let [dx, dz] = field.cell();
        let corner = |x: f64, z: f64| {
            let p = back * Vec3::new((x * level.half.x()) as f32, 0., (z * level.half.y()) as f32);
            [(p.x() + field.size.x() * 0.5) / dx, (p.z() + field.size.y() * 0.5) / dz]
        };
        let edges = [corner(-1., -1.), corner(1., -1.), corner(-1., 1.), corner(1., 1.)];
        let range = |axis: usize, cells: u32| {
            let min = edges.iter().map(|p| p[axis]).fold(f64::MAX, f64::min).floor() as u32;
            let max = edges.iter().map(|p| p[axis]).fold(f64::MIN, f64::max).ceil() as u32;
            min..max.min(cells)
        };
        let at = |x: u32, z: u32| {
            let y = field.heights[(z * (field.columns + 1) + x) as usize];
            let px = f64::from(x) * dx - field.size.x() * 0.5;
            let pz = f64::from(z) * dz - field.size.y() * 0.5;
            local * Vec3::new(px as f32, y, pz as f32)
        };
        for z in range(1, field.rows) {
            for x in range(0, field.columns) {
                let [a, b, c, d] = [at(x, z), at(x + 1, z), at(x, z + 1), at(x + 1, z + 1)];
                for cell in [[a, b, c], [b, d, c]] {
                    if let Some([a, b]) = section(level.half, level.round, cell) {
                        self.seed(a, b, 0.57);
                    }
                }
            }
        }
    }

    fn position(&self, index: usize) -> Vec2 {
        let p = Vec2::new((index % self.width) as f32, (index / self.width) as f32);
        (p + Vec2::splat(0.5)) * self.step - self.level.half
    }

    /// Seed each touched cell with a point on the actual contour, even for narrow posts.
    fn seed(&mut self, a: Vec2, b: Vec2, strength: f32) {
        if self.closest.is_empty() {
            self.closest.resize(self.width * self.rows, Closest { at: Vec2::splat(f32::INFINITY), strength: 0. });
        }
        let length = ((b - a) / self.step).length();
        let count = (length * 2.).ceil().clamp(1., 4096.) as usize;
        for i in 0..=count {
            let at = a.lerp(b, i as f64 / count as f64);
            let p = (at + self.level.half) / self.step;
            let index = (p.y as usize).min(self.rows - 1) * self.width + (p.x as usize).min(self.width - 1);
            self.nearer(index, Closest { at, strength });
        }
    }

    fn nearer(&mut self, index: usize, other: Closest) {
        let center = self.position(index);
        if (center - other.at).length_squared() < (center - self.closest[index].at).length_squared() {
            self.closest[index] = other;
        }
    }

    /// Sweep both ways, carrying coordinates rather than sums of grid distances.
    fn spread(&mut self) {
        if self.closest.is_empty() {
            return;
        }
        let n = self.closest.len();
        for reverse in [false, true] {
            let at = |i| if reverse { n - 1 - i } else { i };
            for i in 0..n {
                if i >= self.width {
                    self.nearer(at(i), self.closest[at(i - self.width)]);
                    if i % self.width != self.width - 1 {
                        self.nearer(at(i), self.closest[at(i - self.width + 1)]);
                    }
                    if !i.is_multiple_of(self.width) {
                        self.nearer(at(i), self.closest[at(i - self.width - 1)]);
                    }
                }
                if !i.is_multiple_of(self.width) {
                    self.nearer(at(i), self.closest[at(i - 1)]);
                }
            }
        }
    }

    fn sample(&self, index: usize, outlets: &[Outlet]) -> [f32; 4] {
        let point = self.position(index);
        let mut change = Vec2::ZERO;
        let mut foam: f32 = 0.;
        let mut splash: f32 = 0.;
        if let Some(nearest) = self.closest.get(index) {
            let from = point - nearest.at;
            let distance = from.length() as f32;
            let flow = xz(self.level.flow);
            let speed = flow.length() as f32;
            let reach = (0.16 + speed * 0.24).min(0.65);
            if distance < reach {
                let outward = xz(self.level.place.basis * Vec3::new(from.x, 0., from.y)).normalized();
                let along = flow.dot(outward);
                let fade = 1. - distance / reach;
                let weight = f64::from(fade * fade * (3. - 2. * fade));
                // Stagnation on the nose, faster along the sides, quiet water in the lee.
                change = (flow * 0.31 - outward * (1.3 * along)) * weight;
                let incoming = (-along as f32 / speed.max(0.01)).max(0.);
                let edge = (1. - distance / 0.12).max(0.);
                foam = nearest.strength * (0.17 * edge + speed.min(1.45) * fade * fade * (0.46 + 0.54 * incoming));
            }
        }
        for outlet in outlets {
            if outlet.lip.lower == self.level.entity {
                let (push, churn) = outlet.impact(self.level.world(point));
                change += xz(push);
                splash = splash.max(churn);
            }
        }
        [change.x.clamp(-2., 2.), change.y.clamp(-2., 2.), foam.min(1.), splash]
    }

    pub fn finish(mut self, outlets: &[Outlet]) -> Result<Texture> {
        if self.closest.is_empty() && !outlets.iter().any(|outlet| outlet.lip.lower == self.level.entity) {
            return Ok(Texture::Black);
        }
        self.spread();
        let mut bytes = Vec::with_capacity(self.width * self.rows * 8);
        for index in 0..self.width * self.rows {
            bytes.extend(self.sample(index, outlets).into_iter().flat_map(|v| super::half(v).to_le_bytes()));
        }
        let size = [self.width as u32, self.rows as u32, 1];
        Texture::new(Pixels { size, kind: TextureKind::D2, format: Format::Rgba16Float, bytes })
    }
}

#[test]
fn a_bridge_can_span_the_waterline_without_a_cut() {
    use super::contact::levels;
    use crate::Water;
    use agentengine_render::Surface;
    use agentengine_world::World;
    let mut world = World::new();
    let pool = world.spawn("pool");
    world.with(
        pool,
        Water { size: Vec2::splat(2.), round: true, contact: Some(true), flow: [1., 90.], ..Water::default() },
    );
    let level = levels(&world, false, |_| Transform3D::IDENTITY).next().unwrap();
    let corner = |x, y, z| Vec3::new(x, y, z);
    let mesh = Mesh::single(Surface {
        positions: vec![
            corner(-1., 1., 1.),
            corner(1., 1., 1.),
            corner(0., 1., -1.),
            // A leg crosses the plane but misses the round pool, inside its bounding rectangle.
            corner(0.9, 1., 0.9),
            corner(0.85, -1., 0.95),
            corner(0.95, -1., 0.85),
        ],
        ..Surface::default()
    })
    .unwrap();
    let mut field = Obstacles::new(level);
    field.add(&mesh, Transform3D::IDENTITY);
    assert!(field.closest.is_empty());
    let place = Transform3D { origin: Vec3::new(-0.9, 0., -0.9), ..Transform3D::IDENTITY };
    field.add(&mesh, place);
    field.spread();
    // The current is steered in opposite directions on the two sides of the leg.
    let sample = |x, z| field.sample(z * field.width + x, &[]);
    assert!(sample(29, 29)[1] < 0. && sample(29, 34)[1] > 0.);
    assert!(sample(29, 29)[2] > 0.25);
    assert_eq!(sample(0, 0), [0.; 4]);
}
