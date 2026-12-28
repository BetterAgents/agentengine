//! The flowing edge shared by two pools. Space and sound use the same trajectory.
use super::contact::{Level, levels, xz};
use super::{Now, Sheet, Water, WaterFlow, WaterView};
use crate::{Sound, SoundSource};
use agentengine_core::{Aabb, Basis, Color, Result, Transform3D, Vec2, Vec3, Vec4, math::real};
use agentengine_land::{Grounds, Waterline};
use agentengine_render::{Material, Mesh, Node, NodeId, Scene, Shadow, Surface, Texture, params};
use agentengine_world::{Entity, World};

#[derive(Clone, Copy, Debug)]
pub(super) struct Lip {
    pub upper: Entity,
    pub lower: Entity,
    place: Transform3D,
    pub width: f32,
    pub height: f32,
    pub speed: f32,
    apron: f32,
}

impl Lip {
    pub fn between(world: &World, upper: Level, lower: Level) -> Option<Self> {
        let height = upper.place.origin.y - lower.place.origin.y;
        if height < 0.12 || !height.is_finite() || lower.round || upper.round {
            return None;
        }
        let sides = |level: Level| {
            [(level.place.basis * Vec3::RIGHT, level.half.x), (level.place.basis * Vec3::BACK, level.half.y)]
        };
        let delta = lower.place.origin - upper.place.origin;
        for (axis, reach) in sides(upper) {
            let ahead = axis * delta.dot(axis).signum();
            let across = Vec3::UP.cross(ahead);
            let radius = |level: Level, along: Vec3| {
                sides(level).into_iter().map(|(axis, half)| axis.dot(along).abs() as f32 * half).sum::<f32>()
            };
            if !sides(lower).iter().any(|(axis, _)| axis.dot(ahead).abs() > 0.9999) {
                continue;
            }
            let depth = radius(lower, ahead);
            let gap = delta.dot(ahead) as f32 - reach - depth;
            if !(-0.22..=0.08).contains(&gap) {
                continue;
            }
            let offset = delta.dot(across) as f32;
            let half = radius(upper, across);
            let from = (-half).max(offset - radius(lower, across));
            let to = half.min(offset + radius(lower, across));
            let width = to - from;
            if width < 0.08 {
                continue;
            }
            let origin = upper.place.origin + ahead * f64::from(reach) + across * f64::from((from + to) * 0.5);
            let flow = world
                .get::<WaterFlow>(upper.entity)
                .map_or(upper.flow, |currents| currents.sample(upper.place, origin, upper.flow));
            let speed = flow.dot(ahead) as f32;
            if speed < 0.06 || speed < flow.length() as f32 * 0.45 || !speed.is_finite() {
                continue;
            }
            let seconds = (2. * height / 9.81).sqrt();
            let speed = speed.max((gap + 0.08) / seconds).min(depth * 1.68 / seconds);
            let place = Transform3D { origin, basis: Basis::from_columns(across, Vec3::UP, ahead) };
            let apron = (0.10 + 0.083 * speed).min(0.34).min(reach * 0.6);
            return Some(Self { upper: upper.entity, lower: lower.entity, place, width, height, speed, apron });
        }
        None
    }

    fn seconds(self) -> f32 {
        (2. * self.height / 9.81).sqrt()
    }

    pub fn landing(self) -> Vec3 {
        self.place * Vec3::new(0., -self.height, self.seconds() * self.speed)
    }

    /// Splash reaches the lower rocks a little further than a wave does.
    pub fn spray(self, bounds: Aabb) -> Option<(Entity, Waterline)> {
        let here = self.landing();
        let distance = (0.27 + self.height * 0.20).min(0.88);
        let span = (self.place.basis * Vec3::RIGHT).abs() * f64::from(self.width);
        let size = xz(span) + Vec2::splat(0.36);
        let delta = xz(here - bounds.get_center()).abs() - (size + xz(bounds.size)) * 0.5;
        if delta.x > distance || delta.y > distance || bounds.position.y > here.y + distance || bounds.end().y < here.y
        {
            return None;
        }
        Some((self.lower, Waterline { level: here.y, damp: distance, center: xz(here), size: Some(size) }))
    }
}

/// The same open outlets drive sound, the headless report, wet rock and the visible fall.
/// Keep the terrain samples and pair search across pictures. Ripples and wakes never move a lip.
#[derive(Default)]
pub(crate) struct Falls {
    key: Option<u64>,
    pub(super) outlets: Vec<Outlet>,
}

impl Falls {
    pub(super) fn resolve(&mut self, world: &World, library: &crate::library::Library, all: &[Level]) -> u64 {
        use agentengine_reflect::{Reflect, StateHash};
        let mut hash = StateHash::new();
        for level in all {
            level.entity.hash_state(&mut hash);
            level.place.hash_state(&mut hash);
            level.half.hash_state(&mut hash);
            level.round.hash_state(&mut hash);
            level.flow.hash_state(&mut hash);
            if let Some(flow) = world.get::<WaterFlow>(level.entity) {
                flow.attached.hash_state(&mut hash);
                flow.currents.hash_state(&mut hash);
            }
        }
        let mut grounds = Grounds::default();
        if all.len() >= 2 {
            grounds = library.land().grounds(world, library);
            grounds.0.retain(|g| !crate::stage::hidden(world, g.entity));
            for ground in &grounds.0 {
                hash.word(ground.hash);
                ground.place.hash_state(&mut hash);
            }
        }
        let key = hash.finish();
        if self.key != Some(key) {
            self.key = Some(key);
            self.outlets.clear();
            for &upper in all {
                for &lower in all {
                    if let Some(lip) = Lip::between(world, upper, lower)
                        && let Some(open) = lip.open(&grounds)
                    {
                        self.outlets.push(open);
                    }
                }
            }
        }
        key
    }

    pub(crate) fn sounds(&mut self, world: &World, library: &crate::library::Library) -> Vec<(Entity, Sound)> {
        let all: Vec<_> = levels(world, super::default_contact(world), |entity| world.global(entity)).collect();
        if all.len() < 2 {
            return Vec::new();
        }
        self.resolve(world, library, &all);
        self.voices(world, &all)
    }

    pub(super) fn voices(&self, world: &World, all: &[Level]) -> Vec<(Entity, Sound)> {
        all.iter()
            .filter(|upper| !world.has::<SoundSource>(upper.entity))
            .filter_map(|upper| {
                self.outlets
                    .iter()
                    .map(|outlet| outlet.lip)
                    .filter(|lip| lip.upper == upper.entity && !world.has::<SoundSource>(lip.lower))
                    .max_by(|a, b| a.width.total_cmp(&b.width))
            })
            .map(|lip| {
                let power = (lip.height * lip.speed * lip.width).sqrt().min(5.);
                let sound = Sound {
                    by: Some(lip.upper),
                    volume: 0.14 + 0.125 * power,
                    pitch: (1.1 - power * 0.105).max(0.65),
                    range: Some(8. + power * 4.),
                    ..Sound::new("water", lip.landing())
                };
                (lip.upper, sound)
            })
            .collect()
    }
}

params! {
    struct Falling("water_fall") {
        waves: [Vec4;5] = [Vec4::ZERO; 5],
        heights: [Vec4;2] = [Vec4::ZERO; 2],
        extent: Vec2 = Vec2::ONE,
        round: bool = false,
        cell: f32 = 0.065,
        color: Color = Color::WHITE,
        ripple_texture: Texture = white,
    }
}

pub(super) struct Fall {
    pub entity: Entity,
    pub node: NodeId,
    lower: Entity,
    water: Water,
    material: Material,
}

impl Fall {
    fn material(water: &Water, texture: Texture) -> Falling {
        let look = super::look(water, Vec2::ONE, texture);
        Falling {
            waves: look.waves,
            heights: look.heights,
            cell: look.cell,
            color: water.shallow,
            ripple_texture: look.ripple_texture,
            ..Falling::default()
        }
    }

    pub fn new(outlet: &Outlet, scene: &mut Scene, now: &Now<'_>, texture: Texture) -> Result<Option<Self>> {
        let lip = outlet.lip;
        let Some(&water) = now.world.get::<Water>(lip.upper) else { return Ok(None) };
        let surface = lip.curtain(&outlet.feed);
        let material = Material::new(Self::material(&water, texture));
        let node = scene.add(Node {
            priority: -898,
            shadow: Shadow::Off,
            transform: lip.place,
            extra_cull_margin: 1.35,
            ..Node::from(Mesh::single(surface)?).material(material.clone())
        });
        Ok(Some(Self { entity: lip.upper, lower: lip.lower, node, material, water }))
    }

    pub fn sync(&mut self, scene: &mut Scene, now: &Now<'_>, sheets: &[Sheet]) {
        let visible = !sheets.iter().any(|s| {
            (s.entity == self.entity || s.entity == self.lower)
                && s.optics.is_some_and(|m| m.view != WaterView::Surface)
        });
        if scene[self.node].visible != visible {
            scene[self.node].visible = visible;
        }
        scene.set_lamp_mask(self.node, now.lamp_mask(self.entity));
        if let Some(&water) = now.world.get::<Water>(self.entity)
            && self.water != water
        {
            self.water = water;
            let _ = self.material.edit(|m: &mut Falling| {
                *m = Self::material(&water, m.ripple_texture.clone());
            });
        }
    }
}

/// How much of the common edge is open. Use it for the falling water and for the churn below.
pub(super) struct Outlet {
    pub lip: Lip,
    feed: Vec<f32>,
}

fn ripple(across: f32) -> f32 {
    0.105 * real::sinf(across * 9.7) + 0.061 * real::cosf(across * 21.3 + 0.7)
}

impl Outlet {
    /// A short white boil following the main strands. Its sides spread away from the centre.
    pub fn impact(&self, at: Vec3) -> (Vec3, f32) {
        let lip = self.lip;
        let offset = lip.place.basis.transposed() * (at - lip.landing());
        let spread = (0.20 + 0.16 * lip.height + 0.12 * lip.speed).min(1.);
        let across = ((offset.x.abs() - lip.width * 0.37).max(0.) / spread).min(1.);
        let travel = lip.speed * lip.seconds();
        if across >= 1. || offset.z.abs() > 2.6 * spread + 0.20 * travel {
            return (Vec3::ZERO, 0.);
        }
        let x = offset.x / 0.91;
        let sample = |x: f32| {
            let last = self.feed.len() - 1;
            let index = ((x / lip.width + 0.5) * last as f32).round() as usize;
            self.feed[index.min(last)]
        };
        let amount = 0.58 * sample(x) + 0.21 * (sample(x + 0.33 * spread) + sample(x - 0.33 * spread));
        let strand = ripple(x);
        let z = offset.z - travel * (0.05 + strand * 0.66);
        let ahead = z / (spread * if z < 0. { 0.78 } else { 2.12 + 2.4 * strand });
        let distance = across * across + ahead * ahead;
        if amount <= 0. || distance >= 1. {
            return (Vec3::ZERO, 0.);
        }
        let weight = (1. - distance).powi(2) * amount;
        let power = (0.4 + 0.3 * lip.height + 0.25 * lip.speed).min(1.);
        let direction = Vec3::new(offset.x.clamp(-0.4, 0.4), 0., ahead * 0.72);
        (lip.place.basis * direction * f64::from(weight * power), weight * power)
    }
}

impl Lip {
    pub fn open(self, grounds: &Grounds) -> Option<Outlet> {
        let columns = (self.width * 34.).ceil().clamp(8., 384.) as usize;
        let x = |i: usize| self.width * (i as f32 / columns as f32 - 0.5);
        let feed: Vec<_> = (0..=columns)
            .map(|i| {
                let upstream = self.place * Vec3::new(x(i), 0., -self.apron * 1.5);
                let depth = grounds.at(upstream).map_or(1., |bed| upstream.y - bed.at.y);
                let open = (depth / 0.16).clamp(0., 1.);
                let edge = (self.width * 0.5 - x(i).abs()) / (self.width * 0.13).min(0.17);
                open * edge.clamp(0., 1.)
            })
            .collect();
        feed.iter().any(|&v| v > 0.).then_some(Outlet { lip: self, feed })
    }

    /// V is flight time from the lip. It keeps the same clump of water together as it accelerates.
    fn curtain(self, feed: &[f32]) -> Surface {
        let columns = feed.len() - 1;
        let rows = (self.height * 14.).ceil().clamp(12., 72.) as usize;
        let seconds = self.seconds();
        let x = |i: usize| self.width * (i as f32 / columns as f32 - 0.5);
        let mut out = Surface::default();
        for layer in 0..2 {
            let base = out.positions.len() as u32;
            // Two extra rows lie just over the upper pool and ease the film into its waves.
            for j in 0..=rows + 2 {
                let lead = ((j as f32 - 2.) * 0.5).min(0.);
                let t = j.saturating_sub(2) as f32 / rows as f32 * 1.045;
                let time = t * seconds;
                for (i, &amount) in feed.iter().enumerate() {
                    let across = x(i);
                    let ripple = ripple(across);
                    let variation = if layer == 0 { ripple } else { 0.14 - ripple * 0.71 };
                    let speed = self.speed * (1. + variation * t);
                    let right = across * (1. - 0.09 * t * t) + 0.12 * ripple * t;
                    let along = speed * time + lead * self.apron;
                    out.positions.push(Vec3::new(right, -4.905 * time * time, along));
                    out.normals.push(Vec3::new(0., speed, 9.81 * time).normalized());
                    out.uv.push(Vec2::new(across, time + lead * self.apron / speed.max(0.1)));
                    out.uv2.push(Vec2::new(layer as f32, t + lead));
                    out.colors.push(Color::new(amount, 0., 0., 1.));
                    if i > 0 && j > 0 {
                        let d = base + (j * (columns + 1) + i) as u32;
                        let b = d - (columns as u32 + 1);
                        out.indices.extend([b - 1, b, d - 1, b, d, d - 1]);
                    }
                }
            }
        }
        // A moving cloud at the foot and tiny ballistic drops further out share the same draw.
        let mut seed = 317u32;
        let mut draw = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 16_777_216.
        };
        for (kind, count) in [(2., columns * 2), (3., columns * 5), (4., columns * 8)] {
            for _ in 0..count {
                let i = (draw() * columns as f32) as usize;
                if feed[i] <= 0.04 {
                    continue;
                }
                let along = self.speed * seconds * (1. + ripple(x(i)) + 0.24 * (draw() - 0.26));
                let center = Vec3::new(x(i) * 0.91, -self.height, along);
                let first = out.positions.len() as u32;
                let param = Vec2::new(kind, draw());
                let strength = feed[i] * (self.height * 0.7 + self.speed * 0.3).clamp(0.3, 1.);
                let color = Color::new(draw(), draw(), draw(), strength);
                for [x, y] in [[-1., -1.], [1., -1.], [-1., 1.], [1., 1.]] {
                    out.positions.push(center);
                    out.normals.push(Vec3::UP);
                    out.uv.push(Vec2::new(x, y));
                    out.uv2.push(param);
                    out.colors.push(color);
                }
                out.indices.extend([0, 1, 2, 1, 3, 2].map(|i| first + i));
            }
        }
        out
    }
}

#[test]
fn only_flow_across_a_shared_edge_makes_a_fall_and_an_unclaimed_sound() {
    use agentengine_world::Transform;
    let mut world = World::new();
    let upper = world.spawn("upper");
    let lower = world.spawn("lower");
    let water = Water { size: Vec2::splat(2.), contact: Some(true), flow: [1., 90.], ..Water::default() };
    world.with(upper, water).with(upper, Transform::at(Vec3::UP));
    world.with(lower, water).with(lower, Transform::at(Vec3::RIGHT * 2.));
    let folder = tempfile::tempdir().unwrap();
    let library = crate::library::Library::new(folder.path().into());
    let mut falls = Falls::default();
    let sound = falls.sounds(&world, &library);
    assert_eq!(sound.len(), 1);
    let crate::Place::At(at) = sound[0].1.place else { panic!("expected a spatial sound") };
    assert_eq!(sound[0].0, upper);
    assert!((at.x - 1.4515).abs() < 0.001 && at.y.abs() < 0.001 && at.z.abs() < 0.001);
    // A bank across the full outlet stops both spray and sound.
    let ridge = world.spawn("ridge");
    world
        .with(
            ridge,
            agentengine_land::Terrain {
                kind: agentengine_land::Landform::Flat,
                height: 0.,
                rough: 0.,
                size: Vec2::splat(6.),
                ..Default::default()
            },
        )
        .with(ridge, Transform::at(Vec3::UP * 2.));
    assert!(falls.sounds(&world, &library).is_empty());
    world.with(ridge, crate::Hidden);
    assert_eq!(falls.sounds(&world, &library), sound);
    world.with(upper, SoundSource::default());
    assert!(falls.sounds(&world, &library).is_empty());
    world.remove::<SoundSource>(upper);
    world.with(lower, Transform::at(Vec3::RIGHT * 3.));
    assert!(falls.sounds(&world, &library).is_empty());
    world.with(lower, Transform::at(Vec3::RIGHT * 2.));
    world.get_mut::<Water>(upper).unwrap().flow = [1., 270.];
    assert!(falls.sounds(&world, &library).is_empty());
    world.with(upper, water);
    world.get_mut::<Water>(lower).unwrap().contact = Some(false);
    assert!(falls.sounds(&world, &library).is_empty());
}
