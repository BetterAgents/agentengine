//! Water, for the picture and for the rules of a game: both have the same waves.
use crate::scenery::Now;
use crate::stage::Item;
use agentengine_core::math::real;
use agentengine_core::{Aabb, Basis, Color, Transform3D, Vec2, Vec3, Vec4};
use agentengine_reflect::{Component, Reflect};
use agentengine_render::{
    Format, Material, Mesh, Node, NodeId, Pixels, Scene, Shadow, Surface, Texture, TextureKind, params,
};
use agentengine_world::{Entity, World};
use std::f64::consts::TAU;

mod band;
mod below;
mod contact;
mod fall;
mod field;
mod flow;
mod mirror;
mod optics;
#[cfg(test)]
mod pool;
mod soil;
pub(crate) use band::{Band, Wet, Wettable};
#[cfg(not(feature = "packaged"))]
pub(crate) use contact::contacts;
pub(crate) use contact::dry;
pub(crate) use fall::Falls;
#[cfg(not(feature = "packaged"))]
pub(crate) use field::sections;
pub use flow::{WaterCurrent, WaterFlow, WaterWake};
use optics::{Contacted, Optical};
pub use optics::{WaterMirror, WaterOptics, WaterView};
pub(crate) use soil::{Soil, bank};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
pub enum WaterKind {
    /// A pond: hardly any waves.
    #[default]
    Calm,
    /// It flows, with ripples along it.
    Stream,
    /// Wind drives waves with white crests.
    Choppy,
}

/// A level sheet of water at the transform of its entity, such as a pond, a stream or the sea. What is below it shows
/// through, and it has foam where the ground comes close to its surface. [`Step::water`](crate::Step::water) tells
/// the rules of the game how high it is somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Water {
    /// Along x and z. The sea can have thousands of metres.
    pub size: Vec2,
    /// An ellipse within that.
    pub round: bool,
    pub kind: WaterKind,
    /// Where it is deep.
    pub color: Color,
    /// Where it is shallow.
    pub shallow: Color,
    /// After so many metres of water half of what is behind is left.
    #[reflect(min = 0.01)]
    pub clear: f32,
    /// How high the crests are, in metres. `null` follows from the kind.
    #[reflect(min = 0)]
    pub waves: Option<f32>,
    /// Metres a second, and where to: degrees from north (-Z) by east (+X).
    pub flow: [f32; 2],
    /// Up to which depth there is foam, in metres. 0 is none.
    #[reflect(min = 0)]
    pub foam: f32,
    /// How much it bends what is behind it.
    #[reflect(min = 0)]
    pub bend: f32,
    /// Mirrors also what stands near it and is in the picture. This costs about as much as all else of the water.
    pub mirror: bool,
    /// Wet static surfaces, steer ripples around them and join adjoining levels with falls.
    /// Overrides `sky.water_contact`. Leaves the velocity sampled by the game alone.
    #[reflect(added)]
    pub contact: Option<bool>,
    /// How far down it goes, in metres, for those who swim: below that it is dry, as in a tunnel under a lake. `null` has
    /// no end.
    #[reflect(added, min = 0)]
    pub depth: Option<f32>,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            size: Vec2::splat(20.),
            round: false,
            kind: WaterKind::Calm,
            color: Color::rgb(0.07, 0.27, 0.32),
            shallow: Color::rgb(0.33, 0.66, 0.62),
            clear: 1.2,
            waves: None,
            flow: [0.; 2],
            foam: 0.25,
            bend: 1.,
            mirror: false,
            contact: None,
            depth: None,
        }
    }
}

/// The surface of a [`Water`] at one place, see [`Step::water`](crate::Step::water).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterPoint {
    pub entity: Entity,
    /// Its height in the world, with the waves.
    pub height: f64,
    pub normal: Vec3,
    /// Where it carries what floats, in metres a second.
    pub flow: Vec3,
}

/// A wave: 2 pi over its length along x and z, how fast its phase goes on, and where that starts.
#[derive(Clone, Copy)]
struct Wave {
    turn: [f32; 4],
    height: f32,
}

/// Sound and inspection have no drawn frame, so they use the scene's sky.
fn default_contact(world: &World) -> bool {
    world.first::<crate::Sky>().is_some_and(|(_, sky)| sky.water_contact.unwrap_or_else(|| sky.naturalistic()))
}

impl Water {
    fn optics(&self) -> WaterOptics {
        let moving = self.kind == WaterKind::Stream;
        WaterOptics { caustics: if moving { 0.32 } else { 0. }, ..WaterOptics::default() }
    }

    fn towards(&self) -> [f64; 2] {
        let around = f64::from(self.flow[1]).to_radians();
        [real::sin(around), -real::cos(around)]
    }

    /// The vertices of the picture and the rules of the game take these. Nothing here may depend on the computer.
    fn table(&self) -> [Wave; 5] {
        let usual = match self.kind {
            WaterKind::Calm => 0.012,
            WaterKind::Stream => 0.025,
            WaterKind::Choppy => 0.22,
        };
        let crest = f64::from(self.waves.unwrap_or(usual));
        // High waves are long ones.
        let longest = (crest * 30.).max(3.);
        let speed = f64::from(self.flow[0]);
        let ahead = self.towards();
        // Length, height and direction of each, and where it starts.
        let list = [
            (1., 0.42, 0., 0.),
            (0.67, 0.26, 0.61, 1.7),
            (0.43, 0.16, -0.49, 4.1),
            (0.29, 0.1, 1.08, 2.9),
            (0.19, 0.06, -0.96, 5.3),
        ];
        list.map(|(length, height, aside, start)| {
            let turn = TAU / (longest * length);
            let (sin, cos) = (real::sin(aside), real::cos(aside));
            let to = [ahead[0] * cos - ahead[1] * sin, ahead[0] * sin + ahead[1] * cos];
            // Short waves are slower, as in deep water, and all of them go with the stream.
            let pace = real::sqrt(9.81 * turn) + turn * speed * cos;
            let numbers = [to[0] * turn, to[1] * turn, pace, start].map(|v| v as f32);
            // A crest is 0.625 above the middle of its wave.
            Wave { turn: numbers, height: (crest * height / 0.625) as f32 }
        })
    }

    /// The height above the sheet at a place in the world, and how it rises towards +X and +Z. `time` is
    /// [`Step::time`](crate::Step::time).
    pub fn wave(&self, at: Vec3, time: f64) -> (f64, [f64; 2]) {
        let (mut height, mut slope) = (0., [0.; 2]);
        for wave in self.table() {
            let [x, z, pace, start] = wave.turn.map(f64::from);
            let phase = f64::from(at.x) * x + f64::from(at.z) * z - pace * time + start;
            let up = 0.5 + 0.5 * real::sin(phase);
            height += f64::from(wave.height) * (up * up - 0.375);
            let rise = f64::from(wave.height) * up * real::cos(phase);
            slope = [slope[0] + rise * x, slope[1] + rise * z];
        }
        (height, slope)
    }
}

/// Where the sheet lies: a turn around the vertical, and half its sides with the scale of the entity.
pub(crate) fn sheet(water: &Water, place: Transform3D) -> (Transform3D, Vec2) {
    let level = |v: Vec3| Vec3::new(v.x, 0., v.z);
    let (east, south) = (level(place.basis * Vec3::RIGHT), level(place.basis * Vec3::BACK));
    let ahead = if east.length() > 1e-6 { east.normalized() } else { Vec3::RIGHT };
    let basis = Basis::from_columns(ahead, Vec3::UP, ahead.cross(Vec3::UP));
    let half = Vec2::new(water.size.x * east.length() as f32, water.size.y * south.length() as f32) * 0.5;
    (Transform3D { basis, origin: place.origin }, half)
}

/// The water at a place, of several the one whose surface is closest.
pub fn point(world: &World, at: Vec3, time: f64) -> Option<WaterPoint> {
    let mut best: Option<WaterPoint> = None;
    let away = |point: &WaterPoint| (point.height - f64::from(at.y)).abs();
    each(world, at, time, |_, found| {
        if best.as_ref().is_none_or(|best| away(&found) < away(best)) {
            best = Some(found);
        }
    });
    best
}

/// The water that a place is in, for the physics.
#[cfg(feature = "physics")]
pub(crate) fn pool(world: &World, at: Vec3, time: f64) -> Option<agentengine_physics::Pool> {
    let mut best: Option<WaterPoint> = None;
    each(world, at, time, |water, found| {
        let below = found.height - f64::from(at.y);
        let is_in = below >= 0. && water.depth.is_none_or(|depth| below <= f64::from(depth));
        if is_in && best.as_ref().is_none_or(|best| found.height < best.height) {
            best = Some(found);
        }
    });
    best.map(|found| agentengine_physics::Pool { height: found.height as f32, flow: found.flow })
}

/// What all the sheets have at a place, above or below it.
fn each(world: &World, at: Vec3, time: f64, mut look: impl FnMut(&Water, WaterPoint)) {
    for (entity, water) in world.all::<Water>() {
        let (place, half) = sheet(water, world.global(entity));
        let from = at - place.origin;
        let own = [from.dot(place.basis * Vec3::RIGHT) / half.x(), from.dot(place.basis * Vec3::BACK) / half.y()];
        let inside =
            if water.round { own[0] * own[0] + own[1] * own[1] <= 1. } else { own.iter().all(|v| v.abs() <= 1.) };
        if !inside {
            continue;
        }
        let (up, [x, z]) = water.wave(at, time);
        let height = f64::from(place.origin.y) + up;
        let normal = Vec3::new(-x as f32, 1., -z as f32).normalized();
        let [east, south] = water.towards();
        let flow = Vec3::new(east as f32, 0., south as f32) * f64::from(water.flow[0]);
        let flow = world.get::<WaterFlow>(entity).map_or(flow, |local| local.sample(place, at, flow));
        look(water, WaterPoint { entity, height, normal, flow });
    }
}

params! {
    /// Of the shader `water`.
    struct Look("water") {
        waves: [Vec4; 5] = [Vec4::ZERO; 5],
        heights: [Vec4; 2] = [Vec4::ZERO; 2],
        color: Color = Color::WHITE,
        shallow: Color = Color::WHITE,
        extent: Vec2 = Vec2::ONE,
        flow: Vec2 = Vec2::ZERO,
        clear: f32 = 1.,
        foam: f32 = 0.,
        bend: f32 = 1.,
        ripples: f32 = 0.,
        cell: f32 = 0.25,
        crest: f32 = 0.,
        white: f32 = 0.,
        round: bool = false,
        mirror: bool = false,
        ripple_texture: Texture = white,
    }
}

/// Cells along a side of a grid, and how many grids lie within each other, as in the shader.
const CELLS: i32 = 48;
const GRIDS: i32 = 9;

/// Grids around the eye, each twice as coarse as the one within it. A vertex is its place in one of them, and the
/// number of that as its height. The shader does the rest.
fn grids() -> Surface {
    let mut surface = Surface::default();
    let half = CELLS / 2;
    for grid in 0..GRIDS {
        let first = surface.positions.len() as u32;
        for z in -half..=half {
            surface.positions.extend((-half..=half).map(|x| Vec3::new(x as f32, grid as f32, z as f32)));
        }
        // The one within reaches a little further than its hole, because each goes its own steps.
        let hole = if grid == 0 { 0 } else { half / 2 - 2 };
        for z in -half..half {
            for x in -half..half {
                if (-hole..hole).contains(&x) && (-hole..hole).contains(&z) {
                    continue;
                }
                let at = |x: i32, z: i32| first + ((z + half) * (CELLS + 1) + x + half) as u32;
                let [a, b, c, d] = [at(x, z), at(x + 1, z), at(x, z + 1), at(x + 1, z + 1)];
                surface.indices.extend([a, b, d, a, d, c]);
            }
        }
    }
    surface
}

/// Small waves in all directions that repeat without a seam. The first three channels give the two slopes and
/// the height, the last gives the divergence of the slopes per texel. Eight bits would show steps near the eye.
fn ripples() -> Texture {
    const SIDE: usize = 256;
    let sine: Vec<f32> = (0..SIDE).map(|i| (i as f64 / SIDE as f64 * TAU).sin() as f32).collect();
    let mut random = 7u32;
    let mut next = |most: u32| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 12) % most
    };
    // Whole waves along each side, so that they fit.
    let mut waves = Vec::new();
    while waves.len() < 56 {
        let [x, y] = [next(49) as i32 - 24, next(49) as i32 - 24];
        let length = f64::from(x * x + y * y).sqrt();
        if (3. ..24.).contains(&length) {
            waves.push((x, y, next(SIDE as u32) as i32, (1. / length.powf(1.35)) as f32));
        }
    }
    let point = |i: usize| {
        let (x, y) = ((i % SIDE) as i32, (i / SIDE) as i32);
        let mut sum = [0f32; 4];
        for (across, down, start, height) in &waves {
            let phase = (across * x + down * y + start) as usize & (SIDE - 1);
            let up = 0.5 + 0.5 * sine[phase];
            let rise = height * up * sine[(phase + SIDE / 4) & (SIDE - 1)];
            sum[0] += rise * *across as f32;
            sum[1] += rise * *down as f32;
            sum[2] += height * (up * up - 0.375);
            // The derivative of (0.5 + sin(t) / 2) * cos(t) in each direction.
            let square = (across * across + down * down) as f32;
            sum[3] += height * square * (0.5 - sine[phase] * (sine[phase] + 0.5));
        }
        sum
    };
    let mut level: Vec<[f32; 4]> = (0..SIDE * SIDE).map(point).collect();
    let most = |i: usize| level.iter().map(|p| p[i].abs()).fold(1e-6, f32::max);
    let steep = most(0).max(most(1));
    let scale = [steep, steep, most(2), steep * SIDE as f32 / std::f32::consts::TAU];
    level.iter_mut().for_each(|p| *p = std::array::from_fn(|i| p[i] / scale[i]));
    let (mut bytes, mut side, mut levels) = (Vec::new(), SIDE, 1);
    loop {
        bytes.extend(level.iter().flatten().flat_map(|&v| half(v).to_le_bytes()));
        if side == 1 {
            break;
        }
        let small = side / 2;
        let mean = |i: usize| {
            let first = i / small * 2 * side + i % small * 2;
            let four = [first, first + 1, first + side, first + side + 1].map(|at| level[at]);
            std::array::from_fn(|c| four.iter().map(|p| p[c]).sum::<f32>() * 0.25)
        };
        level = (0..small * small).map(mean).collect();
        (side, levels) = (small, levels + 1);
    }
    let size = [SIDE as u32, SIDE as u32, 1];
    let pixels = Pixels { size, kind: TextureKind::D2, format: Format::Rgba16Float, bytes };
    Texture::mipmapped(pixels, levels).expect("ripples are a picture")
}

/// A number between -2 and 2 with 16 bits.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let power = (bits >> 23 & 255) as i32 - 112;
    let sign = (bits >> 16 & 0x8000) as u16;
    if power <= 0 { sign } else { sign | (power as u16) << 10 | (bits >> 13 & 1023) as u16 }
}

/// One that is in the picture.
struct Sheet {
    entity: Entity,
    water: Water,
    optics: Option<WaterOptics>,
    flow: Option<WaterFlow>,
    half: Vec2,
    node: NodeId,
    below: Option<below::Below>,
    material: Material,
    contact: bool,
    capture: Option<Texture>,
    active: bool,
    /// Its corners, for somebody who asks what is there.
    corners: Surface,
    owner: usize,
}

/// The waters of the scene. Nothing is made before there is one.
#[derive(Default)]
pub struct Waters {
    sheets: Vec<Sheet>,
    made: Option<(Mesh, Texture)>,
    contact: Option<Box<contact::Contacts>>,
    /// The current static mesh can use a derived line. Explicit banks and resets take precedence.
    pub(crate) wet: bool,
}

impl Waters {
    pub(crate) fn motion_nodes(&self) -> impl Iterator<Item = (usize, NodeId)> {
        self.sheets.iter().flat_map(|sheet| {
            std::iter::once((sheet.owner, sheet.node)).chain(sheet.below.as_ref().map(|b| (sheet.owner, b.node)))
        })
    }

    #[cfg(not(feature = "packaged"))]
    pub(crate) fn nodes_of(&self, entity: Entity) -> impl Iterator<Item = NodeId> {
        self.sheets
            .iter()
            .filter(move |sheet| sheet.entity == entity)
            .flat_map(|sheet| std::iter::once(sheet.node).chain(sheet.below.as_ref().map(|b| b.node)))
            .chain(self.contact.iter().flat_map(move |c| c.nodes_of(entity)))
    }

    /// The scene was made again.
    pub fn forget(&mut self) {
        self.sheets.clear();
        if let Some(contact) = &mut self.contact {
            contact.forget();
        }
    }

    fn clear(&mut self, scene: &mut Scene) {
        if let Some(contact) = &mut self.contact {
            contact.clear(scene);
        }
        for one in self.sheets.drain(..) {
            scene.remove(one.node);
            if let Some(below) = one.below {
                scene.remove(below.node);
            }
        }
    }

    pub fn sync(&mut self, now: &Now<'_>, scene: &mut Scene, items: &mut Vec<Item>) {
        let world = now.world;
        let all: Vec<_> = world
            .all::<Water>()
            .filter(|(entity, _)| now.shows(*entity))
            .map(|(entity, water)| {
                let contact = self.contact.as_ref().is_some_and(|c| c.contains(entity));
                let optics = world.get::<WaterOptics>(entity).copied().or_else(|| contact.then(|| water.optics()));
                (entity, water, optics, contact)
            })
            .collect();
        // Each choice has a different material or a different number of nodes.
        let kind = |optics: Option<WaterOptics>| optics.map(|settings| settings.depth > 0.);
        if !self
            .sheets
            .iter()
            .map(|one| (one.entity, kind(one.optics), one.contact))
            .eq(all.iter().map(|(entity, _, optics, contact)| (*entity, kind(*optics), *contact)))
        {
            self.clear(scene);
        }
        if self.contact.as_ref().is_some_and(|c| c.empty()) {
            self.contact = None;
        }
        let fresh = self.sheets.is_empty();
        for (i, (entity, water, optics, contact)) in all.into_iter().enumerate() {
            let flow = optics.and_then(|_| world.get::<WaterFlow>(entity));
            let place = now.place(entity);
            if !place.is_finite() {
                self.clear(scene);
                return;
            }
            let (place, half) = sheet(water, place);
            let optical = |surface, optics| Optical {
                surface,
                optics,
                place,
                flow: flow.cloned().unwrap_or_default(),
                ..Optical::default()
            };
            if fresh {
                let (mesh, ripples) =
                    self.made.get_or_insert_with(|| (Mesh::single(grids()).expect("a grid is a mesh"), ripples()));
                let surface = look(water, half, ripples.clone());
                let below = optics
                    .filter(|settings| settings.depth > 0.)
                    .map(|settings| below::Below::add(scene, place, &surface, settings));
                let material = match optics {
                    Some(settings) if contact => Material::new(Contacted::new(optical(surface, settings))),
                    Some(settings) => Material::new(optical(surface, settings)),
                    None => Material::new(surface),
                };
                let node = scene.add(Node {
                    // After the darkening of corners, before all else that blends.
                    priority: -900,
                    shadow: Shadow::Off,
                    bounds: Some(bounds(water, half)),
                    transform: place,
                    ..Node::from(mesh.clone()).material(material.clone())
                });
                let corners = corners(half);
                self.sheets.push(Sheet {
                    entity,
                    water: *water,
                    optics,
                    flow: flow.cloned(),
                    half,
                    node,
                    below,
                    material,
                    contact,
                    capture: None,
                    active: false,
                    corners,
                    owner: 0,
                });
            }
            let one = &mut self.sheets[i];
            // A channel can change on a parent without a change to the sheet or its material.
            let mask = now.lamp_mask(entity);
            scene.set_lamp_mask(one.node, mask);
            if let Some(below) = &one.below {
                scene.set_lamp_mask(below.node, mask);
            }
            let moved = scene[one.node].transform != place;
            if one.water != *water
                || one.half != half
                || one.optics != optics
                || one.flow.as_ref() != flow
                || (moved && flow.is_some_and(|f| f.attached))
            {
                if one.half != half {
                    one.corners = corners(half);
                }
                (one.water, one.half, one.optics, one.flow) = (*water, half, optics, flow.cloned());
                let ripples = self.made.as_ref().map_or(Texture::White, |(_, ripples)| ripples.clone());
                // It has the type that it was made with.
                let surface = look(water, half, ripples);
                if let (Some(below), Some(settings)) = (&one.below, optics) {
                    below.update(scene, &surface, settings);
                }
                if let Some(settings) = optics {
                    let _ = one.edit_optical(|look| {
                        *look =
                            Optical { capture: one.capture.clone(), active: one.active, ..optical(surface, settings) }
                    });
                } else {
                    let _ = one.material.set(surface);
                }
                scene[one.node].bounds = Some(bounds(water, half));
            }
            if moved {
                scene[one.node].transform = place;
                if let Some(below) = &one.below {
                    scene[below.node].transform = place;
                }
            }
            one.owner = items.len();
            items.push(Item::new(entity, place, bounds(water, half), true));
        }
    }

    /// Each with its place in `items` and its corners.
    pub fn surfaces(&self) -> impl Iterator<Item = (usize, &Surface)> {
        self.sheets.iter().map(|one| (one.owner, &one.corners))
    }
}

fn bounds(water: &Water, half: Vec2) -> Aabb {
    let high = water.table().iter().map(|wave| wave.height).sum::<f32>().max(0.02);
    Aabb::new(Vec3::new(-half.x, -high, -half.y), Vec3::new(half.x * 2., high * 2., half.y * 2.))
}

fn corners(half: Vec2) -> Surface {
    let corner = |x: f32, z: f32| Vec3::new(half.x * x, 0., half.y * z);
    Surface {
        positions: vec![corner(-1., -1.), corner(1., -1.), corner(-1., 1.), corner(1., 1.)],
        normals: vec![Vec3::UP; 4],
        indices: vec![0, 1, 3, 0, 3, 2],
        ..Surface::default()
    }
}

fn look(water: &Water, half: Vec2, ripple_texture: Texture) -> Look {
    let table = water.table();
    let height = |i: usize| table.get(i).map_or(0., |wave| wave.height);
    let four = |i: usize| Vec4::new(height(i), height(i + 1), height(i + 2), height(i + 3));
    let shortest = TAU as f32 / f64::from(table[4].turn[0]).hypot(table[4].turn[1].into()) as f32;
    let [east, south] = water.towards();
    let speed = f64::from(water.flow[0]);
    Look {
        waves: table.map(|wave| {
            let [x, z, pace, start] = wave.turn;
            Vec4::new(x, z, pace, start)
        }),
        heights: [four(0), four(4)],
        color: water.color,
        shallow: water.shallow,
        extent: half,
        flow: Vec2::new((east * speed) as f32, (south * speed) as f32),
        clear: water.clear.max(0.01),
        foam: water.foam,
        bend: water.bend,
        ripples: match water.kind {
            WaterKind::Calm => 0.1,
            WaterKind::Stream => 0.28,
            WaterKind::Choppy => 0.32,
        },
        // Less than an eighth of it, so that near the eye all waves are as the rules have them.
        cell: (shortest / 8.4).clamp(0.065, 2.),
        crest: table.iter().map(|wave| wave.height).sum::<f32>() * 0.625,
        white: if water.kind == WaterKind::Choppy { 1. } else { 0. },
        round: water.round,
        mirror: water.mirror,
        ripple_texture,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_world::Transform;

    fn world(water: Water, at: Transform) -> (World, Entity) {
        let mut world = World::new();
        let one = world.spawn("water");
        world.with(one, water).with(one, at);
        (world, one)
    }

    #[test]
    #[cfg(feature = "physics")]
    fn only_the_water_around_a_place_carries_somebody() {
        let mut world = World::new();
        for (name, height, depth) in [("lake", 0., Some(4.)), ("tank", 6., Some(1.)), ("well", -10., None)] {
            let water = Water { depth, waves: Some(0.), ..Water::default() };
            let sheet = world.spawn(name);
            world.with(sheet, Transform::at(Vec3::new(0., height, 0.))).with(sheet, water);
        }
        let height = |y: f32| pool(&world, Vec3::new(1., y, 1.), 0.).map(|pool| pool.height);
        // `point` takes the nearest surface, also that of a tank above the head.
        assert_eq!([-3.9, -4.5, 0.5, 5.5, 6.1].map(height), [Some(0.), None, None, Some(6.), None]);
        assert_eq!(height(-500.), Some(-10.));
        assert_eq!(pool(&world, Vec3::new(11., -1., 0.), 0.), None);
    }
    #[test]
    fn the_rules_find_the_surface_that_is_closest() {
        let small = Water { size: Vec2::new(8., 2.), ..Water::default() };
        let (mut world, low) = world(small, Transform::at(Vec3::new(100., 1., 0.)).turned(Vec3::UP, 90.));
        let at = |world: &World, x: f32, y: f32, z: f32| point(world, Vec3::new(x, y, z), 2.).map(|p| p.entity);
        // It is turned, so that its long side leads along z.
        assert_eq!(at(&world, 100., 0., 3.5), Some(low));
        assert_eq!(at(&world, 103.5, 0., 0.), None);
        let high = world.spawn("high");
        let round = Water { round: true, size: Vec2::splat(4.), ..Water::default() };
        world.with(high, round).with(high, Transform::at(Vec3::new(100., 5., 0.)));
        assert_eq!(at(&world, 100., 2., 0.), Some(low));
        assert_eq!(at(&world, 100., 4., 0.), Some(high));
        // The corner of a pond is dry.
        assert_eq!(at(&world, 101.8, 5., 1.8), None);
    }

    #[test]
    fn a_bend_changes_the_current_but_neither_the_waves_nor_another_sheet() {
        let water = Water { flow: [2., 0.], ..Water::default() };
        let (mut world, sheet) = world(water, Transform::at(Vec3::new(100., 0., -60.)));
        let at = Vec3::new(99., 0., -57.);
        let before = point(&world, at, 1.).unwrap();
        let bend = WaterCurrent { at: Vec2::new(at.x, at.z), radius: 2., flow: [1., 90.], turbulence: 0. };
        world.with(sheet, WaterFlow { currents: vec![bend], ..WaterFlow::default() });
        let here = point(&world, at, 1.).unwrap();
        assert_eq!((before.height, before.normal), (here.height, here.normal));
        assert!(here.flow.distance_to(Vec3::RIGHT) < 1e-6);
        let half = point(&world, at + Vec3::RIGHT, 1.).unwrap();
        assert!(half.flow.distance_to(Vec3::new(0.5, 0., -1.)) < 1e-6);
        assert_eq!(point(&world, at + Vec3::RIGHT * 2., 1.).unwrap().flow, before.flow);
        let next = world.spawn("upper");
        world.with(next, water).with(next, Transform::at(at + Vec3::UP * 3.));
        assert_eq!(point(&world, at + Vec3::UP * 3., 1.).unwrap().flow, before.flow);
    }

    #[test]
    fn current_centres_and_headings_can_follow_a_prefab_but_not_move_its_wakes() {
        let middle = Vec3::new(12., 0., -8.);
        let (mut world, sheet) =
            world(Water { flow: [0.2, 0.], ..Water::default() }, Transform::at(middle).turned(Vec3::UP, 90.));
        let bend = WaterCurrent { at: Vec2::new(2., 0.), radius: 1., flow: [1., 180.], turbulence: 0.6 };
        let mut settings = WaterFlow { attached: true, currents: vec![bend], ..WaterFlow::default() };
        settings.splash(middle, 0.1, 0.4);
        world.with(sheet, settings);
        let flow = |w: &World, p| point(w, p, 0.2).unwrap().flow;
        let at = middle - Vec3::BACK * 2.;
        assert!(flow(&world, at).distance_to(Vec3::RIGHT) < 1e-6);
        world.with(sheet, Transform::at(middle));
        assert!(flow(&world, at).distance_to(-Vec3::BACK * 0.2) < 1e-6);
        assert!(flow(&world, middle + Vec3::RIGHT * 2.).distance_to(Vec3::BACK) < 1e-6);
        assert_eq!(world.get::<WaterFlow>(sheet).unwrap().wakes[0].at, Vec2::new(middle.x, middle.z));
    }

    #[test]
    fn settings_are_checked_and_only_four_impacts_are_kept_for_replay() {
        use agentengine_reflect::{json, load, parse, save};

        let wrong = parse::<WaterOptics>(&json!({"half_distance": [0.5, 0, 2]})).unwrap_err();
        assert!(wrong.cause.contains("half_distance") && !wrong.fix.is_empty());
        let tint = parse::<WaterOptics>(&json!({"scatter":"#142f29", "view":"confidence"})).unwrap();
        assert_eq!(tint.view, WaterView::Confidence);
        assert_eq!(tint.half_distance, None);
        let currents = vec![json!({"at":[1,2], "flow":[0.4, 90]}); 9];
        assert!(parse::<WaterFlow>(&json!({"currents":currents})).unwrap_err().cause.contains("currents"));
        assert!(parse::<WaterFlow>(&json!({"currents":[{"flow":["nan", 0]}]})).is_err());
        assert!(parse::<WaterFlow>(&json!({"wakes":[{"time":"inf"}]})).is_err());
        let mut flow = WaterFlow::default();
        for i in 0..6 {
            flow.splash(Vec3::ZERO, f64::from(i), 3.);
        }
        flow.splash(Vec3::ZERO, f64::NAN, 0.5);
        flow.splash(Vec3::ZERO, 7., f32::NAN);
        assert_eq!(flow.wakes.len(), 4);
        assert_eq!((flow.wakes[0].time, flow.wakes[3].strength), (2., 1.));
        assert_eq!(load::<WaterFlow>(&save(&flow)).unwrap().0, flow);
    }

    #[test]
    fn the_water_example_loads_as_a_scene() {
        let text = include_str!("../Water.md")
            .split("```toml\n")
            .skip(1)
            .map(|block| block.split("```").next().unwrap())
            .collect::<String>();
        let mut types = agentengine_world::Types::new();
        crate::types(&mut types);
        let scenes = agentengine_scene::Scenes::from_texts([("scenes/pool.toml", text)]);
        let mut world = World::with_types(types);
        scenes.load(&mut world, "pool").unwrap();
        let basin = world.find("basin").unwrap();
        let mirror = world.get::<WaterOptics>(basin).unwrap().planar.unwrap();
        assert_eq!((mirror.size, mirror.distance), (384, 60.));
        let sheet = world.find("pool").unwrap();
        assert_eq!(world.get::<WaterOptics>(sheet).unwrap().view, WaterView::Surface);
        assert_eq!(world.get::<WaterFlow>(sheet).unwrap().currents.len(), 2);
        let still = point(&world, Vec3::new(0.8, 0., 1.), 0.).unwrap();
        assert_eq!(still.flow, Vec3::ZERO);
    }

    /// The same bits on every computer, or a recording would go another way.
    #[test]
    fn waves_never_change_and_stay_within_their_height() {
        let water = Water { kind: WaterKind::Choppy, flow: [1., 45.], ..Water::default() };
        let places = (0..400).map(|i| (Vec3::new(i as f32 * 0.7 - 90., 0., i as f32 * -1.3), f64::from(i) * 0.31));
        let waves: Vec<_> = places.map(|(at, time)| water.wave(at, time)).collect();
        assert!(waves.iter().all(|(height, _)| height.abs() < 0.23), "0.22 is the highest");
        assert!(waves.iter().any(|(height, _)| *height > 0.1));
        let hash = waves
            .iter()
            .flat_map(|(h, [x, z])| [h, x, z])
            .fold(0u64, |hash, v| (hash.rotate_left(5) ^ v.to_bits()).wrapping_mul(0x517c_c1b7_2722_0a95));
        assert_eq!(hash, 0x2398_c2ee_37d6_d814, "{hash:#x}");
        // The slope is that of the height.
        let (at, step) = (Vec3::new(3., 0., 4.), Vec3::new(0.01, 0., 0.));
        let rise = (water.wave(at + step, 7.).0 - water.wave(at - step, 7.).0) / 0.02;
        assert!((rise - water.wave(at, 7.).1[0]).abs() < 1e-3);
    }
}
