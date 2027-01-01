//! Components that a mesh is made of.
use crate::{Entity, Transform, World};
use agentengine_core::math::real;
use agentengine_core::{Aabb, Color, Fault, Transform3D, Vec2, Vec3, jobs};
use agentengine_reflect::{Component, Reflect, StateHash, Value};
use std::any::TypeId;
use std::collections::HashMap;

/// More triangles than this are a mistake, such as a number of floors that somebody has mistyped.
const MOST: usize = 1_000_000;
const NUMBERS: &str = "a division by zero or the root of a negative number gives such numbers";
/// The sides of something round are smooth up to this angle, also without [`MeshBuilder::smooth`].
const ROUND: f32 = 50.;

/// A component that a mesh is made of: a tower of its number of floors, a rope of its length.
///
/// The entity needs no `mesh` then. It is drawn, `solid = {}` gives it a collider of the same shape, and everything else that
/// a `mesh` can have works too. Whoever changes a field, by code, in a scene file or from outside, has the new shape in the
/// same tick. Only the fields are saved and sent.
///
/// Add it with [`Types::add_mesh`](crate::Types::add_mesh). The same fields have to give the same mesh at all times, on every
/// computer: so no clock, no `HashMap` that is walked through, and sines from `math::real`, as in a step. A field that no save
/// has, with `#[reflect(transient)]`, is none of them: a change of it alone changes no mesh.
pub trait MeshSource: Component {
    fn mesh(&self, mesh: &mut MeshBuilder);
}

/// Takes the surfaces that a [`MeshSource`] describes, in metres from the entity.
///
/// Corners go against the clock, seen from outside. Normals, the places of textures and their directions come by themselves:
/// a texture covers as many metres as its material says.
#[derive(Clone, Debug)]
pub struct MeshBuilder {
    faces: Vec<Face>,
    /// Of the parts, from the first that was used on. `None` is the material of the entity.
    materials: Vec<Option<String>>,
    now: usize,
    place: Transform3D,
    scale: Vec3,
    color: Color,
    smooth: f32,
    /// What is wrong with what it was given.
    wrong: Option<Fault>,
    /// How many triangles somebody has asked for, also those that are too thin to be seen.
    asked: usize,
    is_full: bool,
}

#[derive(Clone, Debug)]
struct Face {
    at: [Vec3; 3],
    uv: [Vec2; 3],
    normal: Vec3,
    color: Color,
    /// In degrees.
    smooth: f32,
    part: usize,
}

/// What a [`MeshSource`] has made, with one part for each material.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MadeMesh {
    pub parts: Vec<MeshPart>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshPart {
    /// The name of a file in `assets/materials`, or that of the entity.
    pub material: Option<String>,
    pub bounds: Aabb,
    pub points: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// In metres.
    pub uv: Vec<Vec2>,
    pub colors: Vec<Color>,
    /// Against the clock, seen from outside.
    pub triangles: Vec<[u32; 3]>,
}

impl Default for MeshBuilder {
    fn default() -> Self {
        Self {
            faces: Vec::new(),
            materials: vec![None],
            now: 0,
            place: Transform3D::IDENTITY,
            scale: Vec3::ONE,
            color: Color::WHITE,
            smooth: 0.,
            wrong: None,
            asked: 0,
            is_full: false,
        }
    }
}

impl MeshBuilder {
    /// The material of all that follows: a file of `assets/materials`, by its name. Before the first one everything has the
    /// `material` of the entity.
    pub fn material(&mut self, name: &str) -> &mut Self {
        let known = self.materials.iter().position(|own| own.as_deref() == Some(name));
        self.now = known.unwrap_or_else(|| {
            self.materials.push(Some(name.to_owned()));
            self.materials.len() - 1
        });
        self
    }
    /// The material of the entity again, for all that follows.
    pub fn own_material(&mut self) -> &mut Self {
        self.now = 0;
        self
    }
    /// Where all that follows is put, turned and scaled: a plank between two posts. `Transform::default()` ends that.
    pub fn at(&mut self, place: Transform) -> &mut Self {
        (self.place, self.scale) = (place.matrix(), place.scale);
        if !self.place.is_finite() {
            self.is_wrong(|| format!("`at` was given {place:?}"), NUMBERS);
        }
        self
    }
    /// The color of all that follows, multiplied with that of the material.
    pub fn color(&mut self, color: Color) -> &mut Self {
        self.color = color;
        if ![color.r, color.g, color.b, color.a].iter().all(|part| part.is_finite()) {
            self.is_wrong(|| format!("`color` was given {color:?}"), NUMBERS);
        }
        self
    }
    /// Light goes on smoothly over edges with at most so many degrees between their faces, for all that follows. 0 is flat, as
    /// in the beginning. The sides of a cylinder and a tube are always smooth.
    pub fn smooth(&mut self, degrees: f32) -> &mut Self {
        self.smooth = degrees;
        self
    }

    /// Three corners, against the clock seen from outside.
    pub fn triangle(&mut self, a: Vec3, b: Vec3, c: Vec3) -> &mut Self {
        let uv = flat(self.scale, [a, b, c]);
        self.face([a, b, c], uv, self.smooth);
        self
    }
    /// Four corners, against the clock seen from outside.
    pub fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> &mut Self {
        self.triangle(a, b, c).triangle(a, c, d)
    }
    /// Any triangles: points, and which three of them belong together.
    pub fn points(&mut self, points: &[Vec3], triangles: &[[u32; 3]]) -> &mut Self {
        self.ask();
        for corners in triangles {
            match corners.map(|i| points.get(i as usize).copied()) {
                [Some(a), Some(b), Some(c)] => {
                    self.triangle(a, b, c);
                }
                _ => {
                    let count = points.len();
                    let cause =
                        || format!("the triangle {corners:?} needs more than the {count} points that there are");
                    self.is_wrong(cause, "count the points from 0, anew for each call of `points`");
                }
            }
        }
        self
    }
    /// A box by its middle and its size.
    pub fn cuboid(&mut self, middle: Vec3, size: Vec3) -> &mut Self {
        let half = size.abs() * 0.5;
        let back = Vec3::new(0., 0., 1.);
        let sides = [
            (Vec3::RIGHT, Vec3::UP),
            (-Vec3::RIGHT, Vec3::UP),
            (back, Vec3::UP),
            (-back, Vec3::UP),
            (Vec3::RIGHT, -back),
            (Vec3::RIGHT, back),
        ];
        for (right, up) in sides {
            let out = right.cross(up);
            let [a, b, c, d] =
                [-right - up, right - up, right + up, up - right].map(|corner| middle + (corner + out) * half);
            self.quad(a, b, c, d);
        }
        self
    }
    /// A round bar from one point to another, closed at both ends.
    pub fn cylinder(&mut self, from: Vec3, to: Vec3, radius: f32) -> &mut Self {
        self.tube(&[from, to], radius)
    }
    /// A rope, a pipe or a rail along these points, closed at both ends.
    pub fn tube(&mut self, points: &[Vec3], radius: f32) -> &mut Self {
        self.ask();
        let mut way: Vec<Vec3> = Vec::with_capacity(points.len());
        for point in points {
            if !point.is_finite() {
                self.is_wrong(|| format!("a tube goes through {point:?}"), NUMBERS);
                return self;
            }
            if way.last().is_none_or(|last| (*point - *last).length() > 1e-6) {
                way.push(*point);
            }
        }
        let count = way.len();
        if count < 2 || radius <= 0. {
            return self;
        }
        let round = if radius < 0.05 { 8 } else { 16 << u32::from(radius >= 0.5) };
        let along: Vec<Vec3> = way.windows(2).map(|two| (two[1] - two[0]).normalized()).collect();
        // Any direction to the side. It is carried along, so that the tube does not twist.
        let mut side = if along[0].y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT }.cross(along[0]).normalized();
        let (mut rings, mut passed) = (Vec::with_capacity(count), 0.);
        for (i, at) in way.iter().enumerate() {
            let (before, after) = (along[i.saturating_sub(1)], along[i.min(count - 2)]);
            let middle = before + after;
            // One that turns back on itself has no direction in the middle.
            let ahead = if middle.length() < 1e-3 { after } else { middle.normalized() };
            // As wide in the bend as on both sides of it, but never a long spike.
            let wide = f64::from(radius) / ahead.dot(after).max(0.5);
            let straight = side - ahead * side.dot(ahead);
            side = if straight.length() < 1e-6 { ahead.cross(Vec3::new(0.3, 0.5, 0.8)) } else { straight }.normalized();
            let up = ahead.cross(side);
            // The bend is wider only across the edge.
            let edge = before.cross(after);
            let edge = (edge.length() > 1e-6).then(|| edge.normalized());
            let ring: Vec<Vec3> = (0..round)
                .map(|n| {
                    let angle = std::f64::consts::TAU * f64::from(n) / f64::from(round);
                    let way = side * real::cos(angle) + up * real::sin(angle);
                    let out = match edge {
                        Some(edge) => {
                            let level = edge * way.dot(edge);
                            level * f64::from(radius) + (way - level) * wide
                        }
                        None => way * f64::from(radius),
                    };
                    *at + out
                })
                .collect();
            if i > 0 {
                passed += (*at - way[i - 1]).length();
            }
            rings.push((ring, passed));
        }
        let smooth = self.smooth.max(ROUND);
        let part = std::f64::consts::TAU * f64::from(radius) / f64::from(round);
        for two in rings.windows(2) {
            let ((from, v), (to, w)) = (&two[0], &two[1]);
            for n in 0..round as usize {
                let next = (n + 1) % round as usize;
                let (left, right) = ((n as f64 * part) as f32, ((n + 1) as f64 * part) as f32);
                let (low, high) = (*v as f32, *w as f32);
                let [a, b, c, d] = [from[n], from[next], to[next], to[n]];
                let [e, f, g, h] =
                    [[left, low], [right, low], [right, high], [left, high]].map(|[u, v]| Vec2::new(u, v));
                self.face([a, b, c], [e, f, g], smooth);
                self.face([a, c, d], [e, g, h], smooth);
            }
        }
        for (ring, turned) in [(&rings[0].0, true), (&rings[count - 1].0, false)] {
            for n in 1..round as usize - 1 {
                let (b, c) = if turned { (n + 1, n) } else { (n, n + 1) };
                self.triangle(ring[0], ring[b], ring[c]);
            }
        }
        self
    }
    /// A ground plan that is pulled up: the corners as `x` and `z`, all around in any direction, from the height 0 to `height`.
    pub fn extrude(&mut self, outline: &[Vec2], height: f32) -> &mut Self {
        self.ask();
        let mut plan: Vec<Vec2> = Vec::with_capacity(outline.len());
        for corner in outline {
            if !corner.is_finite() {
                self.is_wrong(|| format!("a ground plan has the corner {corner:?}"), NUMBERS);
                return self;
            }
            if plan.last().is_none_or(|last| last != corner) {
                plan.push(*corner);
            }
        }
        if plan.len() > 1 && plan.first() == plan.last() {
            plan.pop();
        }
        if plan.len() < 3 || height == 0. {
            return self;
        }
        // Seen from above x goes right and z down.
        let area: f64 = (0..plan.len()).map(|i| plan[i].cross(plan[(i + 1) % plan.len()])).sum();
        if (area > 0.) == (height > 0.) {
            plan.reverse();
        }
        let (low, high) = (|at: Vec2| Vec3::new(at.x, 0., at.y), |at: Vec2| Vec3::new(at.x, height, at.y));
        for i in 0..plan.len() {
            let (a, b) = (plan[i], plan[(i + 1) % plan.len()]);
            self.quad(low(a), low(b), high(b), high(a));
        }
        for [a, b, c] in ears(&plan) {
            self.triangle(high(a), high(b), high(c)).triangle(low(a), low(c), low(b));
        }
        self
    }

    fn is_wrong(&mut self, cause: impl FnOnce() -> String, fix: &str) {
        self.wrong.get_or_insert_with(|| Fault::new(cause()).fix(fix));
    }
    /// Nobody waits until a loop over four billion floors has ended, also if none of them can be seen.
    fn ask(&mut self) {
        self.asked += 1;
        if self.asked > MOST {
            self.is_full = true;
            std::panic::resume_unwind(Box::new("too many triangles"));
        }
    }
    fn face(&mut self, local: [Vec3; 3], uv: [Vec2; 3], smooth: f32) {
        self.ask();
        let mut at = local.map(|point| self.place * point);
        let mut uv = uv;
        if let Some(bad) = local.iter().zip(&at).find(|(own, at)| !own.is_finite() || !at.is_finite()) {
            let bad = *bad.0;
            return self.is_wrong(|| format!("it has a corner at {bad:?}"), NUMBERS);
        }
        if self.place.basis.determinant() < 0. {
            at.swap(1, 2);
            uv.swap(1, 2);
        }
        let normal = (at[1] - at[0]).cross(at[2] - at[0]);
        if normal.length() < 1e-12 {
            return;
        }
        let normal = normal.normalized();
        if !(normal.is_finite() && uv.iter().all(|at| at.is_finite())) {
            let cause = || format!("the triangle {at:?} is too large");
            return self.is_wrong(cause, "a mesh is in metres: make it smaller");
        }
        let (color, part) = (self.color, self.now);
        self.faces.push(Face { at, uv, normal, color, smooth, part });
    }

    /// What has been made.
    pub fn finish(self) -> Result<MadeMesh, Fault> {
        if let Some(wrong) = self.wrong {
            return Err(wrong);
        }
        let place = |at: Vec3| at.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() });
        // The smooth faces around each point.
        let mut around: HashMap<[u32; 3], Vec<u32>> = HashMap::new();
        for (i, face) in self.faces.iter().enumerate().filter(|(_, face)| face.smooth > 0.) {
            for at in face.at {
                around.entry(place(at)).or_default().push(i as u32);
            }
        }
        let mut parts: Vec<MeshPart> = Vec::new();
        let mut number: Vec<Option<usize>> = vec![None; self.materials.len()];
        let mut known: HashMap<(usize, [u32; 12]), u32> = HashMap::with_capacity(self.faces.len() * 2);
        for face in &self.faces {
            let nth = *number[face.part].get_or_insert_with(|| {
                let bounds = Aabb::new(face.at[0], Vec3::ZERO);
                let material = self.materials[face.part].clone();
                parts.push(MeshPart { material, bounds, ..MeshPart::default() });
                parts.len() - 1
            });
            let part = &mut parts[nth];
            let edge = real::cos(f64::from(face.smooth.min(180.)).to_radians()) - 1e-6;
            let triangle = std::array::from_fn(|i| {
                let (at, uv) = (face.at[i], face.uv[i]);
                let normal = if face.smooth > 0. {
                    let mut sum = Vec3::ZERO;
                    for other in &around[&place(at)] {
                        let other = &self.faces[*other as usize];
                        if other.normal.dot(face.normal) >= edge {
                            sum += other.normal * angle(other, at);
                        }
                    }
                    if sum.length() < 1e-9 { face.normal } else { sum.normalized() }
                } else {
                    face.normal
                };
                let [x, y, z] = place(at);
                let [a, b, c] = place(normal);
                let [r, g, blue, alpha] = [face.color.r, face.color.g, face.color.b, face.color.a].map(f32::to_bits);
                let key = [x, y, z, a, b, c, uv.x.to_bits(), uv.y.to_bits(), r, g, blue, alpha];
                *known.entry((nth, key)).or_insert_with(|| {
                    part.bounds = part.bounds.expand(at);
                    part.points.push(at);
                    part.normals.push(normal);
                    part.uv.push(uv);
                    part.colors.push(face.color);
                    part.points.len() as u32 - 1
                })
            });
            part.triangles.push(triangle);
        }
        for part in &mut parts {
            part.points.shrink_to_fit();
            part.normals.shrink_to_fit();
            part.uv.shrink_to_fit();
            part.colors.shrink_to_fit();
            part.triangles.shrink_to_fit();
        }
        Ok(MadeMesh { parts })
    }
}

/// The angle of a face at one of its corners, so that a side of two triangles counts no more than one of four.
fn angle(face: &Face, at: Vec3) -> f64 {
    let i = face.at.iter().position(|corner| *corner == at).unwrap_or(0);
    let (a, b) = (face.at[(i + 1) % 3] - at, face.at[(i + 2) % 3] - at);
    real::atan2(a.cross(b).length(), a.dot(b))
}

/// Where a texture lies on a flat face: upright on walls, and to the north on floors, in metres.
fn flat(scale: Vec3, corners: [Vec3; 3]) -> [Vec2; 3] {
    let at = corners.map(|corner| corner * scale);
    let normal = (at[1] - at[0]).cross(at[2] - at[0]);
    if normal.length() < 1e-12 {
        return [Vec2::ZERO; 3];
    }
    let normal = normal.normalized();
    let right =
        if normal.y.abs() > 0.7 { Vec3::RIGHT - normal * normal.dot(Vec3::RIGHT) } else { Vec3::UP.cross(normal) };
    let right = right.normalized();
    let up = normal.cross(right);
    at.map(|at| Vec2::new(at.dot(right) as f32, -at.dot(up) as f32))
}

/// Cut a plan without holes into triangles that turn like the plan.
fn ears(plan: &[Vec2]) -> Vec<[Vec2; 3]> {
    let mut left: Vec<Vec2> = plan.to_vec();
    let turn = |a: Vec2, b: Vec2, c: Vec2| (b - a).cross(c - b);
    let area: f64 = (0..left.len()).map(|i| left[i].cross(left[(i + 1) % left.len()])).sum();
    let way = area.signum();
    let mut all = Vec::with_capacity(plan.len());
    while left.len() > 3 {
        let count = left.len();
        let corner = |i: usize| [left[(i + count - 1) % count], left[i], left[(i + 1) % count]];
        let is_ear = |i: &usize| {
            let [a, b, c] = corner(*i);
            turn(a, b, c) * way > 0.
                && left
                    .iter()
                    .filter(|at| ![a, b, c].contains(at))
                    .all(|at| [(a, b), (b, c), (c, a)].iter().any(|(from, to)| turn(*from, *to, *at) * way < 0.))
        };
        // A plan that crosses itself has none at some time. It still ends.
        let next = (0..count).find(is_ear).unwrap_or(0);
        all.push(corner(next));
        left.remove(next);
    }
    all.push([left[0], left[1], left[2]]);
    all
}

impl MadeMesh {
    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|part| part.triangles.len()).sum()
    }
    /// The box around all parts.
    pub fn bounds(&self) -> Aabb {
        self.parts.iter().map(|part| part.bounds).reduce(Aabb::merge).unwrap_or_default()
    }
    /// Whether it is closed all around, and its faces look to the inside. A sheet with two sides is closed too, and has
    /// no inside: what its volume differs from nothing comes from rounding.
    pub fn is_inside_out(&self) -> bool {
        let mut names: HashMap<[u32; 3], u32> = HashMap::new();
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        let (mut volume, mut area) = (0., 0.);
        // Far from its own middle the rounding would grow with the distance.
        let bounds = self.bounds();
        let (middle, reach) = (bounds.get_center(), bounds.size.length());
        for part in &self.parts {
            for triangle in &part.triangles {
                let at = triangle.map(|i| part.points[i as usize]);
                let [a, b, c] = at.map(|at| at - middle);
                volume += a.dot(b.cross(c));
                area += (b - a).cross(c - a).length();
                let ids = at.map(|at| {
                    let next = names.len() as u32;
                    *names.entry(at.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() })).or_insert(next)
                });
                for (a, b) in [(ids[0], ids[1]), (ids[1], ids[2]), (ids[2], ids[0])] {
                    *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
                }
            }
        }
        volume < -1e-5 * area * reach && edges.values().all(|sum| *sum == 0)
    }
}

/// A type of component that is a [`MeshSource`], for whoever only knows its name.
#[derive(Clone, Copy)]
pub struct MeshType {
    pub name: &'static str,
    pub(crate) id: TypeId,
    version: fn(&World) -> u64,
    any: fn(&World) -> bool,
    each: fn(&World, &mut dyn FnMut(Entity, u64)),
    entities: fn(&World, &mut dyn FnMut(Entity)),
    of: fn(&World, Entity) -> Option<&dyn Reflect>,
    make: fn(&World, Entity, &mut MeshBuilder),
}

fn content(item: &dyn Reflect) -> u64 {
    let mut hash = StateHash::new();
    item.hash_state(&mut hash);
    hash.finish()
}

impl MeshType {
    pub(crate) fn new<T: MeshSource>() -> Self {
        Self {
            name: T::NAME,
            id: TypeId::of::<T>(),
            version: World::version::<T>,
            any: |world| world.first::<T>().is_some(),
            each: |world, visit| world.all::<T>().for_each(|(entity, item)| visit(entity, content(item))),
            entities: |world, visit| world.all::<T>().for_each(|(entity, _)| visit(entity)),
            of: |world, entity| world.get::<T>(entity).map(|item| item as &dyn Reflect),
            make: |world, entity, mesh| world.get::<T>(entity).into_iter().for_each(|source| source.mesh(mesh)),
        }
    }
    /// Whether it is this component. Another with the same name is not.
    pub fn is<T: 'static>(&self) -> bool {
        self.id == TypeId::of::<T>()
    }
    /// See [`World::version`].
    pub fn version(&self, world: &World) -> u64 {
        (self.version)(world)
    }
    /// Whether an entity has it.
    pub fn any(&self, world: &World) -> bool {
        (self.any)(world)
    }
    /// All entities that have it, by index, with a hash of its fields.
    pub fn each(&self, world: &World, visit: &mut dyn FnMut(Entity, u64)) {
        (self.each)(world, visit);
    }
    /// The same without the hash, which takes time.
    pub fn entities(&self, world: &World, visit: &mut dyn FnMut(Entity)) {
        (self.entities)(world, visit);
    }
    pub fn is_on(&self, world: &World, entity: Entity) -> bool {
        (self.of)(world, entity).is_some()
    }
    /// The hash of its fields on one entity.
    pub fn hash(&self, world: &World, entity: Entity) -> Option<u64> {
        (self.of)(world, entity).map(content)
    }
    /// Its fields as a save has them.
    pub fn save(&self, world: &World, entity: Entity) -> Option<Value> {
        (self.of)(world, entity).map(Reflect::to_save)
    }
    /// Make the mesh of an entity. A panic in the function of the game ends here.
    pub fn make(&self, world: &World, entity: Entity) -> Result<MadeMesh, Fault> {
        let mut builder = MeshBuilder::default();
        let made = jobs::watched(|| (self.make)(world, entity, &mut builder));
        // Not before something is wrong: the fields can be large.
        let who = || {
            let mut fields = (self.of)(world, entity).map(|item| item.to_value().to_string()).unwrap_or_default();
            if let Some((end, _)) = fields.char_indices().nth(200) {
                fields.truncate(end);
                fields.push('…');
            }
            format!("the mesh of `{}` with `{} = {fields}`", world.label(entity), self.name)
        };
        let wrong = |fault: Fault| {
            let fix = format!("look at `fn mesh` of `{}`: {}", self.name, fault.fix);
            Fault::new(format!("{} cannot be drawn: {}", who(), fault.cause)).fix(fix)
        };
        if let Some(fault) = builder.wrong.take() {
            return Err(wrong(fault));
        }
        if builder.is_full {
            let cause = format!("{} has more than {MOST} triangles", who());
            return Err(Fault::new(cause).fix("make the numbers smaller, or divide it into several entities"));
        }
        match made {
            Ok(()) => builder.finish().map_err(wrong),
            Err(told) => {
                let told = told.unwrap_or_else(|| Fault::new("it panicked"));
                let cause = told.cause.strip_prefix("the game panicked: ").unwrap_or(&told.cause).to_owned();
                let fix = format!(
                    "look at `fn mesh` of `{}`. It has to work for all numbers that the fields can have",
                    self.name
                );
                Err(Fault::new(format!("{} could not be made: {cause}", who())).at(told.file, told.line).fix(fix))
            }
        }
    }
}

impl World {
    /// The types of [`Types::add_mesh`](crate::Types::add_mesh).
    pub fn mesh_types(&self) -> &[MeshType] {
        self.types.mesh_types()
    }
    /// The [`MeshSource`] of an entity. If it has several, the first by its name counts.
    pub fn mesh_source(&self, entity: Entity) -> Option<&MeshType> {
        self.mesh_types().iter().find(|kind| kind.is_on(self, entity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Types;

    fn made(make: impl FnOnce(&mut MeshBuilder)) -> MadeMesh {
        let mut mesh = MeshBuilder::default();
        make(&mut mesh);
        mesh.finish().unwrap()
    }
    /// Twice the volume of a closed mesh times three.
    fn volume(mesh: &MadeMesh) -> f64 {
        let six = |part: &MeshPart| -> f64 {
            let at = |i: u32| part.points[i as usize];
            part.triangles.iter().map(|[a, b, c]| at(*a).dot(at(*b).cross(at(*c)))).sum()
        };
        mesh.parts.iter().map(six).sum::<f64>() / 6.
    }

    #[test]
    fn solids_are_closed_and_look_outwards() {
        let l = [[0., 0.], [3., 0.], [3., 1.], [1., 1.], [1., 2.], [0., 2.]].map(|[x, z]| Vec2::new(x, z));
        let turned: Vec<Vec2> = l.iter().rev().copied().collect();
        let bend = [Vec3::ZERO, Vec3::new(0., 2., 0.), Vec3::new(2., 2., 0.), Vec3::new(2., 2., 3.)];
        for (what, mesh, wanted) in [
            (
                "box",
                made(|m| {
                    m.cuboid(Vec3::ONE, Vec3::new(1., 2., 3.));
                }),
                6.,
            ),
            (
                "bar",
                made(|m| {
                    m.cylinder(Vec3::ZERO, Vec3::new(0., 0., 2.), 0.5);
                }),
                1.57,
            ),
            (
                "pipe",
                made(|m| {
                    m.tube(&bend, 0.1);
                }),
                0.219,
            ),
            (
                "plan",
                made(|m| {
                    m.extrude(&l, 2.);
                }),
                8.,
            ),
            (
                "plan the other way around",
                made(|m| {
                    m.extrude(&turned, 2.);
                }),
                8.,
            ),
            (
                "plan downwards",
                made(|m| {
                    m.extrude(&l, -2.);
                }),
                8.,
            ),
        ] {
            let volume = volume(&mesh);
            assert!((volume / wanted - 1.).abs() < 0.03, "{what}: {volume} instead of {wanted}");
            assert!(!mesh.is_inside_out(), "{what}");
            for part in &mesh.parts {
                for [a, b, c] in &part.triangles {
                    let [a, b, c] = [a, b, c].map(|i| *i as usize);
                    let out = (part.points[b] - part.points[a]).cross(part.points[c] - part.points[a]);
                    assert!(out.dot(part.normals[a]) > 0., "{what}: the light comes from the other side");
                }
            }
        }
    }

    #[test]
    fn a_mirrored_part_still_looks_outwards_and_one_that_is_turned_is_found() {
        let mirror = Transform { scale: Vec3::new(-1., 1., 1.), ..Transform::at(Vec3::new(5., 0., 0.)) };
        let mesh = made(|m| {
            m.at(mirror).cuboid(Vec3::ZERO, Vec3::ONE);
        });
        assert!((volume(&mesh) - 1.).abs() < 1e-3);
        assert!((mesh.bounds().position - Vec3::new(4.5, -0.5, -0.5)).length() < 1e-6);
        let mut turned = mesh;
        turned.parts[0].triangles.iter_mut().for_each(|t| t.swap(1, 2));
        assert!(turned.is_inside_out());
        turned.parts[0].triangles.pop();
        assert!(!turned.is_inside_out(), "one that is open has no inside");
    }

    /// A wing with two sides was said to be seen only from inside, and a thin plate the wrong way round has to be.
    #[test]
    fn a_sheet_with_two_sides_has_no_inside() {
        for far in [0., 0.3, 700.] {
            let wing = [Vec3::new(far, 0., -0.16), Vec3::new(far, 0., 0.16), Vec3::new(far - 0.75, 0.42, 0.05)];
            for [a, b, c] in [[0, 1, 2], [1, 2, 0], [2, 1, 0], [0, 2, 1]] {
                let mesh = made(|m| {
                    m.points(&wing, &[[a, b, c], [c, b, a]]);
                });
                assert!(!mesh.is_inside_out(), "{far} {a}{b}{c}");
            }
            let mut plate = made(|m| {
                m.cuboid(Vec3::new(far, 0., 0.), Vec3::new(2., 0.002, 2.));
            });
            assert!(!plate.is_inside_out());
            plate.parts[0].triangles.iter_mut().for_each(|t| t.swap(1, 2));
            assert!(plate.is_inside_out(), "{far}");
        }
    }

    #[test]
    fn edges_are_flat_until_somebody_wants_them_smooth() {
        let roof = |m: &mut MeshBuilder| {
            let [a, b, c, d] = [[0., 0., 1.], [1., 0., 1.], [1., 0.2, 0.], [0., 0.2, 0.]].map(Vec3::from);
            let [e, f] = [[1., 0., -1.], [0., 0., -1.]].map(Vec3::from);
            m.quad(a, b, c, d).quad(d, c, e, f);
        };
        let (hard, soft) = (made(roof), made(|m| roof(m.smooth(30.))));
        assert_eq!(hard.parts[0].points.len(), 8);
        let ridge = soft.parts[0].points.iter().position(|at| at.y > 0.1).unwrap();
        assert!(soft.parts[0].normals[ridge].dot(Vec3::UP) > 0.9999);
        let still_hard = made(|m| roof(m.smooth(5.)));
        assert!(still_hard.parts[0].normals.iter().all(|normal| normal.y < 0.99), "steeper than that is an edge");
    }

    #[test]
    fn each_material_is_one_part_and_textures_are_in_metres() {
        let mesh = made(|m| {
            m.cuboid(Vec3::ZERO, Vec3::ONE).material("roof").cuboid(Vec3::UP, Vec3::ONE);
            m.own_material().color(Color::rgb(1., 0., 0.)).cuboid(Vec3::UP * 2., Vec3::new(4., 1., 1.));
        });
        let names: Vec<_> = mesh.parts.iter().map(|part| part.material.as_deref()).collect();
        assert_eq!(names, [None, Some("roof")]);
        let part = &mesh.parts[0];
        let front = (0..part.points.len()).filter(|i| part.normals[*i].z > 0.9 && part.points[*i].y > 1.);
        let across: Vec<f32> = front.map(|i| part.uv[i].x).collect();
        let wide = across.iter().fold(f32::MIN, |a, b| a.max(*b)) - across.iter().fold(f32::MAX, |a, b| a.min(*b));
        assert!((wide - 4.).abs() < 1e-5, "{wide}");
    }

    #[derive(Clone, Reflect, Component)]
    struct Fence {
        posts: u32,
        gap: f32,
    }
    impl MeshSource for Fence {
        fn mesh(&self, mesh: &mut MeshBuilder) {
            assert!(self.posts != 13, "nobody wants thirteen posts");
            for i in 0..self.posts {
                mesh.cuboid(Vec3::new(1. / self.gap * i as f32, 0.5, 0.), Vec3::new(0.1, 1., 0.1));
            }
        }
    }

    #[test]
    fn what_cannot_be_made_is_told_with_its_fields() {
        let mut types = Types::new();
        types.add_mesh::<Fence>();
        let mut world = World::with_types(types);
        let fence = world.spawn("fence");
        world.with(fence, Fence { posts: 3, gap: 1. });
        let kind = *world.mesh_source(fence).unwrap();
        assert_eq!(kind.make(&world, fence).unwrap().triangles(), 36);
        let before = kind.hash(&world, fence);
        let told = |world: &mut World, posts, gap| {
            world.with(fence, Fence { posts, gap });
            let fault = kind.make(world, fence).unwrap_err();
            assert!(
                fault.cause.contains("`fence`") && fault.cause.contains(&format!("\"posts\":{posts}")),
                "{fault:?}"
            );
            fault.cause
        };
        assert!(told(&mut world, 13, 1.).contains("could not be made"));
        assert!(told(&mut world, 3, 0.).contains("cannot be drawn"));
        assert!(told(&mut world, u32::MAX, 1.).contains("more than 1000000 triangles"));
        assert_ne!(kind.hash(&world, fence), before);
        world.with(fence, Fence { posts: 0, gap: 1. });
        assert_eq!(kind.make(&world, fence), Ok(MadeMesh::default()), "nothing is allowed");
    }

    #[test]
    fn what_a_mesh_is_given_has_to_be_numbers() {
        type Make = fn(&mut MeshBuilder) -> &mut MeshBuilder;
        const NO: f32 = f32::NAN;
        let all: [(Make, &str, &str); 4] = [
            (|m| m.color(Color::rgb(f64::NAN, 0., 0.)).cuboid(Vec3::ZERO, Vec3::ONE), "`color`", "zero"),
            (|m| m.at(Transform::at(Vec3::new(NO, 0., 0.))).cuboid(Vec3::ZERO, Vec3::ONE), "NaN", "zero"),
            (|m| m.points(&[Vec3::ZERO, Vec3::UP], &[[0, 1, 2]]), "the 2 points", "from 0"),
            (|m| m.cuboid(Vec3::ZERO, Vec3::splat(1e25)), "too large", "smaller"),
        ];
        for (make, cause, fix) in all {
            let mut mesh = MeshBuilder::default();
            make(&mut mesh);
            let fault = mesh.finish().unwrap_err();
            assert!(fault.cause.contains(cause) && fault.fix.contains(fix), "{fault:?}");
        }
        // A loop ends, whether anything can be seen of it or not.
        for size in [0., NO] {
            let mut mesh = MeshBuilder::default();
            let ended = jobs::watched(|| {
                for _ in 0..u32::MAX {
                    mesh.cuboid(Vec3::ZERO, Vec3::splat(size));
                }
            });
            assert!(ended.is_err() && mesh.is_full);
        }
    }

    #[test]
    fn a_type_stays_a_source_when_a_world_adds_it_again() {
        let mut types = Types::new();
        types.add_mesh::<Fence>().add::<Fence>();
        assert_eq!(types.mesh_types().len(), 1);
        assert!(!types.same(Types::new().add::<Fence>()));
        assert!(World::new().mesh_types().is_empty());
    }
}
