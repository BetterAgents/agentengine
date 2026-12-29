//! Direct light in the coordinates of the room eye. Neither a passing camera nor
//! a lamp changing colour changes which of the 32 sources reach a wall.
use super::{SIDE, capture::Face};
use crate::{Environment, Light, Pose, RoomMirror, pose::*};
use bytemuck::{Pod, Zeroable};

/// Six tiles in the order of probe_way, or a single tile across the atlas for a sun.
pub(super) const TILE: u32 = 128;
pub(super) const WIDTH: u32 = TILE * 6;
const LIMIT: usize = 32;

#[derive(Clone, Copy, Default, Pod, Zeroable)]
#[repr(C)]
struct Source {
    at: [f32; 3],
    inverse: f32,
    to: [f32; 3],
    attenuation: f32,
    color: [f32; 3],
    specular: f32,
    cone: f32,
    power: f32,
    depth: [f32; 2],
    map: [[f32; 4]; 4],
}

#[derive(Clone, Copy, Default, Pod, Zeroable)]
#[repr(C)]
pub(super) struct Job {
    eye: [f32; 3],
    side: u32,
    ambient: [f32; 3],
    pub count: u32,
    along: [[f32; 4]; 3],
    sources: [Source; LIMIT],
}

impl Job {
    pub fn new(room: &RoomMirror, env: &Environment, lamps: &[(Pose, Light, f64)]) -> Self {
        use super::super::linear;
        let mut job = Self {
            eye: room.eye.map(|v| v as f32),
            side: SIDE,
            ambient: linear(env.ambient.to_array(), env.ambient_energy),
            along: super::super::along(env.ambient_along),
            ..Default::default()
        };
        let [min, max] = room.bounds;
        let bounds = Bounds { min, max };
        let mut row = 0;
        for sun in [env.sun, env.fill].into_iter().flatten() {
            let to = sun.pose.orthonormal().axes[2];
            let (_, map) = Face::sun(room, to, row);
            job.sources[job.count as usize] = Source {
                to: to.map(|v| v as f32),
                color: linear(sun.color.to_array(), sun.energy),
                specular: sun.specular,
                depth: [row as f32, WIDTH as f32],
                map,
                ..Default::default()
            };
            job.count += 1;
            row += WIDTH;
        }
        let mut nearby = lamps
            .iter()
            .filter(|(pose, light, _)| light.range.is_finite() && bounds.distance(pose.origin) < light.range)
            .collect::<Vec<_>>();
        let distance = |p: &Pose| length(sub(p.origin, room.eye));
        nearby.sort_by(|a, b| distance(&a.0).total_cmp(&distance(&b.0)));
        for (pose, lamp, near) in nearby.into_iter().take(LIMIT - job.count as usize) {
            let far = lamp.range;
            let near = if *near > 0. { near.min(far * 0.5) } else { far / 64. };
            let k = near / (far - near);
            let mut source = Source {
                at: sub(pose.origin, room.eye).map(|v| v as f32),
                inverse: (1. / far) as f32,
                attenuation: lamp.attenuation,
                color: linear(lamp.color.to_array(), lamp.energy),
                specular: lamp.specular * 2.,
                cone: -2.,
                depth: [-k as f32, (k * far) as f32],
                ..Default::default()
            };
            if let Some(spot) = lamp.spot {
                source.to = pose.orthonormal().axes[2].map(|v| -v as f32);
                source.cone = agentengine_core::real::cos(f64::from(spot.angle).to_radians()) as f32;
                source.power = 1. / spot.attenuation.max(0.0001);
            }
            source.map[0][0] = row as f32;
            source.map[0][1] = TILE as f32;
            job.sources[job.count as usize] = source;
            job.count += 1;
            row += TILE;
        }
        job
    }

    /// Names of the light and of the maps it needs. Keep dark lamps in place so
    /// switching them on needs no new map.
    pub fn keys(&self) -> (u64, u64) {
        let mut plain = *self;
        plain.ambient = [0.; 3];
        plain.along = [[0.; 4]; 3];
        for source in &mut plain.sources[..self.count as usize] {
            source.color = [0.; 3];
            source.specular = 0.;
            source.attenuation = 0.;
            source.power = 0.;
        }
        let used = size_of::<Self>() - (LIMIT - self.count as usize) * size_of::<Source>();
        let name = |job: &Self| super::super::probes::hash(&bytemuck::bytes_of(job)[..used]);
        (name(&plain), name(self))
    }

    pub fn faces(&self, room: &RoomMirror, origin: V3) -> (Vec<Face>, u32) {
        let mut row = 0;
        let mut faces = vec![];
        for source in &self.sources[..self.count as usize] {
            if source.inverse == 0. {
                let to = source.to.map(f64::from);
                let (mut face, _) = Face::sun(room, to, row);
                face.view.pose.origin = add(face.view.pose.origin, sub(room.eye, origin));
                faces.push(face);
                row += WIDTH;
            } else {
                let position = add(sub(room.eye, origin), source.at.map(f64::from));
                let near = f64::from(source.depth[1] / (1. - source.depth[0]));
                let far = 1. / f64::from(source.inverse);
                faces.extend(Face::cube(position, near, far, TILE, row));
                row += TILE;
            }
        }
        (faces, row)
    }
}
