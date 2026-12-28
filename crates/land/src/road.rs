//! One line for shaping terrain, spacing props and making a solid deck.
use crate::Paint;
use crate::field::{curve, distance, steps};
use crate::noise::mix;
use agentengine_core::{Fault, Result, Vec2, Vec3};
use agentengine_reflect::{Reader, Reflect, Value};

// Independent of the size and resolution of any terrain the line crosses.
pub(crate) const SPACING: f64 = 0.25;
const MOST: usize = 8192;
const BLOCK: usize = 16;

/// A curved road or channel. The same line can also guide a boardwalk and its supports.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default, check = Self::check)]
pub struct Road {
    /// X and Z in metres, in order along the road.
    pub points: Vec<Vec2>,
    /// Full width at each point in metres. Between points it changes with distance travelled.
    pub widths: Vec<f32>,
    /// Width of the sloping shoulder on each side.
    #[reflect(min = 0)]
    pub soft: f32,
    /// Metres to cut into the land. A negative value raises the road.
    pub depth: f32,
    /// Use shore for a channel.
    pub paint: Paint,
}

impl Default for Road {
    fn default() -> Self {
        Self { points: Vec::new(), widths: Vec::new(), soft: 1., depth: 0., paint: Paint::Path }
    }
}

impl Road {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if let Err(fault) = self.line() {
            reader.problem(fault.cause, fault.fix);
        }
    }

    /// Prepare this once, then query as often as needed. Distances are local to the stamp.
    pub fn line(&self) -> Result<PathLine> {
        if !self.soft.is_finite() || self.soft < 0. || !self.depth.is_finite() {
            return Err(Fault::new("invalid road shoulder or depth")
                .fix("use a finite `depth` and a finite `soft` of at least 0 metres"));
        }
        PathLine::new(&self.points, &self.widths)
    }
}

fn pair(p: Vec2) -> [f64; 2] {
    [f64::from(p.x), f64::from(p.y)]
}

fn vector([x, z]: [f64; 2]) -> Vec2 {
    Vec2::new(x as f32, z as f32)
}

fn validate(points: &[Vec2], widths: &[f32], spacing: f64, limit: usize, path: bool) -> Result<()> {
    if points.len() < 2 || widths.len() != points.len() {
        return Err(Fault::new(format!("a road has {} points and {} widths", points.len(), widths.len()))
            .fix("give at least two XZ points and one full width per point"));
    }
    let mut count = 0;
    for (i, (&point, &width)) in points.iter().zip(widths).enumerate() {
        if !point.is_finite() || !width.is_finite() || width < 0. || (!path && width == 0.) {
            return Err(Fault::new(format!("invalid road point or width at index {i}"))
                .fix("give finite XZ coordinates and a positive width in metres"));
        }
        if i > 0 {
            let (a, b) = (pair(points[i - 1]), pair(point));
            if distance(a, b) < 0.001 {
                return Err(Fault::new(format!("road points {} and {i} coincide", i - 1))
                    .fix("remove the duplicate point and its width or separate them by at least 1 mm"));
            }
            count += steps(a, b, spacing);
            if count > limit {
                return Err(Fault::new(format!("a road needs more than {limit} segments"))
                    .fix("split the road into shorter reaches"));
            }
        }
    }
    Ok(())
}

/// An XZ position, heading and full width. All distances are in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathPoint {
    pub at: Vec2,
    pub tangent: Vec2,
    pub width: f32,
    /// Distance from the first point along the centreline.
    pub along: f64,
    /// Straight distance to the centreline, including beyond either end.
    pub distance: f32,
    /// Signed offset perpendicular to the tangent. Positive to the right looking along the path.
    pub lateral: f32,
}

impl PathPoint {
    /// To walk along either edge, pass plus or minus half the width.
    pub fn offset(self, right: f64) -> Vec2 {
        self.at - self.tangent.orthogonal() * right
    }

    /// Distance from the centreline less the local half width. Negative inside, with round ends.
    pub fn clearance(self) -> f32 {
        self.distance - 0.5 * self.width
    }
}

/// Shared vertices for drawing and for a triangle collider. Faces point up.
#[derive(Clone, Debug, PartialEq)]
pub struct PathStrip {
    /// Left then right at each section.
    pub positions: Vec<Vec3>,
    /// Metres across and along the road. Divide by the width and length of a texture tile.
    pub uv: Vec<Vec2>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Clone, Debug)]
struct Bounds {
    low: [f64; 2],
    high: [f64; 2],
}

/// A sampled curve through control points. Queries allocate nothing.
#[derive(Clone, Debug)]
pub struct PathLine {
    pub(crate) points: Vec<[f64; 2]>,
    along: Vec<f64>,
    widths: Vec<f64>,
    tangents: Vec<Vec2>,
    blocks: Vec<Bounds>,
}

pub(crate) struct Projection {
    pub segment: usize,
    pub t: f64,
    pub distance: f64,
    pub width: f64,
}

impl PathLine {
    /// Pass an XZ centreline and one positive full width for each control point.
    pub fn new(points: &[Vec2], widths: &[f32]) -> Result<Self> {
        validate(points, widths, SPACING, MOST, false)?;
        Self::sampled(points, widths, SPACING)
    }

    /// A constant-width path follows the resolution of the terrain.
    pub(crate) fn path(points: &[Vec2], width: f32, spacing: f64) -> Result<Self> {
        let widths = vec![width; points.len()];
        validate(points, &widths, spacing, 65_536, true)?;
        Self::sampled(points, &widths, spacing)
    }

    fn sampled(points: &[Vec2], widths: &[f32], spacing: f64) -> Result<Self> {
        let controls: Vec<_> = points.iter().copied().map(pair).collect();
        let points = curve(&controls, spacing);
        let mut along = Vec::with_capacity(points.len());
        along.push(0.);
        for (i, pair) in points.windows(2).enumerate() {
            let span = distance(pair[0], pair[1]);
            if span < 1e-6 {
                return Err(Fault::new(format!("the road doubles back at segment {i}"))
                    .fix("space out the control points on that bend"));
            }
            along.push(along[i] + span);
        }
        let direction = |a: [f64; 2], b: [f64; 2]| vector([b[0] - a[0], b[1] - a[1]]).normalized();
        let mut tangents = Vec::with_capacity(points.len());
        tangents.push(direction(controls[0], controls[1]));
        let mut sizes = Vec::with_capacity(points.len());
        sizes.push(f64::from(widths[0]));
        for (i, pair) in controls.windows(2).enumerate() {
            let first = sizes.len() - 1;
            let last = first + steps(pair[0], pair[1], spacing);
            for j in first + 1..=last {
                let t = (along[j] - along[first]) / (along[last] - along[first]);
                sizes.push(mix(widths[i].into(), widths[i + 1].into(), t));
                // At a control point the Catmull–Rom tangent runs exactly from the previous
                // control to the next one, even if their spans have different sample counts.
                tangents.push(if j == last {
                    direction(controls[i], controls[(i + 2).min(controls.len() - 1)])
                } else {
                    direction(points[j - 1], points[j + 1])
                });
            }
        }
        let mut blocks = Vec::new();
        for start in (0..points.len() - 1).step_by(BLOCK) {
            let (mut low, mut high) = (points[start], points[start]);
            for point in &points[start + 1..=(start + BLOCK).min(points.len() - 1)] {
                for axis in 0..2 {
                    low[axis] = low[axis].min(point[axis]);
                    high[axis] = high[axis].max(point[axis]);
                }
            }
            blocks.push(Bounds { low, high });
        }
        Ok(Self { points, along, widths: sizes, tangents, blocks })
    }

    pub fn length(&self) -> f64 {
        self.along[self.along.len() - 1]
    }

    fn point(&self, i: usize, t: f64) -> PathPoint {
        let mut direction = self.tangents[i].lerp(self.tangents[i + 1], t).normalized();
        let (a, b) = (self.points[i], self.points[i + 1]);
        if direction == Vec2::ZERO {
            direction = vector([b[0] - a[0], b[1] - a[1]]).normalized();
        }
        PathPoint {
            at: vector([mix(a[0], b[0], t), mix(a[1], b[1], t)]),
            tangent: direction,
            width: mix(self.widths[i], self.widths[i + 1], t) as f32,
            along: mix(self.along[i], self.along[i + 1], t),
            distance: 0.,
            lateral: 0.,
        }
    }

    /// Place an object by distance from the start. Clamp beyond the ends.
    pub fn at(&self, metres: f64) -> PathPoint {
        let m = metres.max(0.).min(self.length());
        let i = self.along.partition_point(|&v| v < m).saturating_sub(1);
        let (a, b) = (self.along[i], self.along[i + 1]);
        // Adding many chord lengths can put a symmetrical station a few ulps off
        // the exact corner, even on the other side of a height-field boundary.
        let error = f64::EPSILON * self.length() * self.along.len() as f64;
        let t = if m - a <= error {
            0.
        } else if b - m <= error {
            1.
        } else {
            (m - a) / (b - a)
        };
        self.point(i, t)
    }

    /// The closest place on the line. An exact tie takes the earliest segment.
    pub fn nearest(&self, at: Vec2) -> PathPoint {
        let near = self.project(pair(at));
        let mut p = self.point(near.segment, near.t);
        p.distance = near.distance as f32;
        p.lateral = p.tangent.cross(at - p.at) as f32;
        p
    }

    pub(crate) fn project(&self, at: [f64; 2]) -> Projection {
        // The closest block endpoint bounds the search from above. Otherwise a query at the
        // end of a straight road would improve at every segment and skip none of them.
        let limit = self.points.iter().step_by(BLOCK).map(|&p| distance(at, p)).fold(f64::INFINITY, f64::min);
        let (mut best, mut segment, mut t) = (f64::INFINITY, 0, 0.);
        for (block, bounds) in self.blocks.iter().enumerate() {
            let closest = std::array::from_fn(|i| at[i].clamp(bounds.low[i], bounds.high[i]));
            let lower = distance(at, closest);
            if lower > limit || lower >= best {
                continue;
            }
            let start = block * BLOCK;
            for i in start..(start + BLOCK).min(self.points.len() - 1) {
                let (u, d) = project(self.points[i], self.points[i + 1], at);
                if d < best {
                    (best, segment, t) = (d, i, u);
                }
            }
        }
        let width = mix(self.widths[segment], self.widths[segment + 1], t);
        Projection { segment, t, distance: best, width }
    }

    /// Make a deck that is level across its width. Supply the height at each section.
    /// Reject folded faces where the width cannot fit around a bend.
    pub fn strip(&self, mut height: impl FnMut(PathPoint) -> f32) -> Result<PathStrip> {
        let count = self.points.len();
        let mut positions = Vec::with_capacity(count * 2);
        let mut uv = Vec::with_capacity(count * 2);
        let mut triangles = Vec::with_capacity((count - 1) * 2);
        for i in 0..count {
            let p = self.point(i.saturating_sub(1), if i == 0 { 0. } else { 1. });
            let y = height(p);
            if !y.is_finite() {
                return Err(Fault::new(format!("invalid deck height at {} m", p.along))
                    .fix("supply a finite height for every section, including the ends"));
            }
            for across in [-p.width * 0.5, p.width * 0.5] {
                let edge = p.offset(across.into());
                positions.push(Vec3::new(edge.x, y, edge.y));
                uv.push(Vec2::new(across, p.along as f32));
            }
            if i > 0 {
                let n = (i as u32 - 1) * 2;
                for triangle in [[n, n + 1, n + 2], [n + 1, n + 3, n + 2]] {
                    let [a, b, c] = triangle.map(|n| positions[n as usize]);
                    let up = (b - a).cross(c - a).y;
                    if !up.is_finite() || up <= 0. {
                        return Err(Fault::new(format!("the deck folds over at {:.2} m", p.along))
                            .fix("narrow the deck or open up this bend"));
                    }
                    triangles.push(triangle);
                }
            }
        }
        Ok(PathStrip { positions, uv, triangles })
    }
}

pub(crate) fn project(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> (f64, f64) {
    let along = [b[0] - a[0], b[1] - a[1]];
    let length = (along[0] * along[0] + along[1] * along[1]).max(1e-12);
    let t = (((p[0] - a[0]) * along[0] + (p[1] - a[1]) * along[1]) / length).clamp(0., 1.);
    let away = distance([a[0] + along[0] * t, a[1] + along[1] * t], p);
    (t, away)
}
