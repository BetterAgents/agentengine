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
        // Moving clouds change the colour of sunlight, never which walls it reaches.
        let through = env.sun_for_box(bounds.center(), sub(max, min));
        let fill = if through < 1. && env.fill_is_sun() { through } else { 1. };
        let mut row = 0;
        for (source, factor) in [(env.sun, through), (env.fill, fill)] {
            let Some(sun) = source else { continue };
            let to = sun.pose.orthonormal().axes[2];
            let (_, map) = Face::sun(room, to, row);
            job.sources[job.count as usize] = Source {
                to: to.map(|v| v as f32),
                color: linear(sun.color.to_array(), sun.energy * factor),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cover, Directional};
    use agentengine_core::Color;

    #[test]
    fn cloud_shade_uses_the_whole_room_and_changes_only_its_sun_colour() {
        // Three quarters of the room are below the cloud. Its eye is above.
        let room = RoomMirror {
            bounds: [[100_000., -1., -12.], [100_008., 3., -4.]],
            eye: [100_001., 2.5, -10.],
            ..Default::default()
        };
        let pose = Pose { axes: [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]], ..Default::default() };
        let sun = Directional { pose, ..Default::default() };
        let fill = Directional { layers: 0, ..sun };
        let off = Directional { energy: 0., ..sun };
        let cover = Cover { amount: 1., shade: 0.75, height: 2., size: 100., ..Default::default() };
        let lamp = [(Pose { origin: room.eye, ..Default::default() }, Light::default(), 0.)];
        let cases = [
            (sun, fill, [0.4375, 1.]),
            (off, fill, [0., 0.4375]),
            (off, sun, [0., 1.]),
            (off, Directional { color: Color::RED, ..fill }, [0., 1.]),
            (off, Directional { pose: Pose::default(), ..fill }, [0., 1.]),
        ];
        for (sun, fill, [direct, other]) in cases {
            let mut sky = Environment { sun: Some(sun), fill: Some(fill), ..Default::default() };
            let clear = Job::new(&room, &sky, &lamp);
            sky.cover = Some(cover);
            let dim = Job::new(&room, &sky, &lamp);
            assert_eq!(dim.count, 3);
            assert_eq!(dim.sources[0].color, [direct; 3]);
            assert_eq!(dim.sources[1].color, clear.sources[1].color.map(|v| v * other));
            assert_eq!(dim.sources[2].color, clear.sources[2].color);
            assert_eq!(clear.keys().0, dim.keys().0);
            assert_eq!(clear.keys().1 == dim.keys().1, direct == 0. && other == 1.);
        }
        let mut sky = Environment { fill: Some(fill), ..Default::default() };
        let alone = Job::new(&room, &sky, &lamp);
        sky.cover = Some(cover);
        assert_eq!(alone.keys(), Job::new(&room, &sky, &lamp).keys());
    }
}
