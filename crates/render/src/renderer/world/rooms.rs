//! Visibility through openings of enclosed rooms.
use super::View;
use crate::pose::{Bounds, Plane, V3, add, cross, dot, length, normalize, scale, sub};

/// A shell that stops rays except at its openings. Use the same space as the view's pose and object bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomBox {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// A rectangle in the boxes' space, in either winding. Each side names a room by index, or the exterior with `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub rooms: [Option<usize>; 2],
    pub corners: [[f64; 3]; 4],
    pub open: bool,
}

/// Leave a millimetre on uncertain edges, including objects touching the shell itself.
const MARGIN: f64 = 0.001;

impl RoomBox {
    fn contains(&self, b: &Bounds) -> bool {
        (0..3).all(|i| self.min[i] + MARGIN < b.min[i] && b.min[i] <= b.max[i] && b.max[i] < self.max[i] - MARGIN)
    }
}

impl Opening {
    fn valid(&self, count: usize) -> bool {
        let [a, b, c, d] = self.corners;
        let (u, v) = (sub(b, a), sub(d, a));
        let (w, h) = (length(u), length(v));
        self.rooms[0] != self.rooms[1]
            && self.rooms.iter().flatten().all(|&i| i < count)
            && w > MARGIN
            && h > MARGIN
            && (w * h).is_finite()
            && dot(u, v).abs() < 1e-5 * w * h
            && length(sub(sub(c, b), v)) < MARGIN.min(1e-5 * w.min(h))
    }

    fn narrow(&self, eye: V3, planes: &mut Vec<Plane>) {
        let [a, b, _, d] = self.corners;
        let normal = normalize(cross(sub(b, a), sub(d, a)));
        let distance = dot(normal, sub(eye, a));
        if distance.abs() <= MARGIN {
            // Looking along the opening. Keep the whole incoming volume.
            return;
        }
        // Require the ray to have passed the opening, even if it is on a far wall.
        let face = scale(normal, distance.signum());
        planes.push(Plane { normal: face, d: dot(face, a) + MARGIN });
        for i in 0..4 {
            let p = self.corners[i];
            let edge = sub(self.corners[(i + 1) % 4], p);
            let side = scale(normalize(cross(sub(p, eye), edge)), distance.signum());
            // Expand the cone at the opening too. An error there grows with distance.
            let normal = add(side, scale(face, MARGIN / distance.abs()));
            planes.push(Plane { normal, d: dot(normal, eye) + MARGIN });
        }
    }
}

struct Room {
    shell: RoomBox,
    paths: Vec<Vec<Plane>>,
    missing: bool,
}

/// A single camera's paths into each room. An empty table disables the test.
#[derive(Default)]
pub struct Sight {
    rooms: Vec<Room>,
}

impl Sight {
    #[cfg(test)]
    fn new(view: &View, rooms: &[RoomBox], openings: &[Opening]) -> Self {
        Self::with_missing(view, rooms, openings, &vec![false; rooms.len()])
    }

    pub fn with_missing(view: &View, rooms: &[RoomBox], openings: &[Opening], missing: &[bool]) -> Self {
        Self::trace(view, rooms, openings, missing).unwrap_or_default()
    }

    fn trace(view: &View, rooms: &[RoomBox], openings: &[Opening], missing: &[bool]) -> Option<Self> {
        let axes = view.pose.axes;
        if rooms.is_empty()
            || missing.len() != rooms.len()
            || rooms.len() > 1024
            || openings.len() > 1024
            || view.parallel
            || view.mirror.is_some()
            || view.pose.mirrored()
            || !(view.near > 0. && view.far > view.near && view.width > 0. && view.height > 0.)
            || !(0..3).all(|i| (length(axes[i]) - 1.).abs() < 1e-6 && dot(axes[i], axes[(i + 1) % 3]).abs() < 1e-6)
            || !openings.iter().all(|o| o.valid(rooms.len()))
        {
            return None;
        }
        let eye = view.pose.origin;
        let frustum = view.frustum(view.near, view.far);
        if !frustum.corners.iter().flatten().all(|v| v.is_finite())
            || !frustum.planes.iter().all(|p| p.d.is_finite() && length(p.normal) > 0.99)
        {
            return None;
        }
        // The near clip can remove a wall, even a whole room. Enclose every ray
        // from the eye to the near rectangle, including a shifted lens's corners.
        let mut start = Bounds { min: eye, max: eye };
        for &p in &frustum.corners[..4] {
            start = start.with(&Bounds { min: p, max: p });
        }
        let padded = Bounds { min: sub(start.min, [MARGIN; 3]), max: add(start.max, [MARGIN; 3]) };
        let mut roots = Vec::new();
        for (i, r) in rooms.iter().enumerate() {
            if missing[i] {
                continue;
            }
            if !(0..3).all(|k| r.min[k].is_finite() && r.max[k].is_finite() && r.min[k] < r.max[k]) {
                return None;
            }
            if r.contains(&start) {
                roots.push(Some(i));
            } else if padded.touches(&Bounds { min: r.min, max: r.max }) {
                return None;
            }
        }
        if roots.is_empty() {
            roots.push(None);
        }
        let mut result = Self {
            rooms: rooms
                .iter()
                .cloned()
                .zip(missing)
                .map(|(shell, &missing)| Room { shell, missing, paths: Vec::new() })
                .collect(),
        };
        // Never discard an opening between the eye and the near plane.
        let mut walk =
            Walk { eye, openings, frustum: &frustum.planes[1..], path: Vec::new(), planes: Vec::new(), left: 256 };
        for root in roots {
            walk.visit(root, &mut result.rooms)?;
        }
        Some(result)
    }

    /// Only an object wholly enclosed by its named room can be hidden.
    pub fn allows(&self, room: usize, bounds: &Bounds) -> bool {
        self.rooms.get(room).is_none_or(|r| {
            r.missing || !r.shell.contains(bounds) || r.paths.iter().any(|planes| bounds.inside(planes))
        })
    }
}

struct Walk<'a> {
    eye: V3,
    openings: &'a [Opening],
    frustum: &'a [Plane],
    path: Vec<Option<usize>>,
    planes: Vec<Plane>,
    left: usize,
}

impl Walk<'_> {
    fn visit(&mut self, from: Option<usize>, rooms: &mut [Room]) -> Option<()> {
        // Abandon the entire test on excessive depth or too many distinct paths.
        self.left = self.left.checked_sub(1)?;
        if self.path.len() >= 64 {
            return None;
        }
        self.path.push(from);
        if let Some(i) = from {
            rooms[i].paths.push(self.planes.clone());
        }
        for opening in self.openings {
            // A room whose walls are absent or dissolving is part of the
            // exterior. It cannot block a route into an adjacent room.
            let [a, b] = opening.rooms.map(|index| index.filter(|&i| !rooms[i].missing));
            let next = if a == from {
                b
            } else if b == from {
                a
            } else {
                continue;
            };
            // A cycle can only add planes. The earlier visit on this path already
            // covers all its exits. A different path may see a different doorway.
            if !opening.open || self.path.contains(&next) {
                continue;
            }
            if self
                .frustum
                .iter()
                .chain(&self.planes)
                .any(|p| opening.corners.iter().all(|&c| dot(p.normal, c) > p.d + MARGIN))
            {
                continue;
            }
            let before = self.planes.len();
            opening.narrow(self.eye, &mut self.planes);
            self.visit(next, rooms)?;
            self.planes.truncate(before);
        }
        self.path.pop();
        Some(())
    }
}

#[cfg(test)]
mod tests;
