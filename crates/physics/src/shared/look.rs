//! How agents see the physics, and how it is saved.
use super::crowd::DEFAULT;
use super::dim::*;
use super::events::{Event, Touch};
use super::overlay::Show;
use super::physics::{Link, Physics, State};
use crate::codec;
use crate::common::{BodyKind, Problem};
use agentengine_core::{Color, Fault, Vec3};
use agentengine_reflect::{Cost, Hit, Kind, Part, Reader, Reflect, Shape, Shapes, StateHash, Value, Wall, json, whole};
use agentengine_world::Entity;
use std::collections::BTreeMap;

/// What the packed state is made for. Another version of Rapier has another state.
const FORMAT: &str = "1, rapier 0.36.1";
const PREPARED: &str = "1, rapier 0.36.1, prepared models";
const FIELDS: [&str; 5] = ["gravity", "unit", "iterations", "crowd_limit", "state"];
/// The first one is long, so it is only there for those who ask for it.
const VIEWS: [&str; 6] = ["bodies", "counts", "layers", "contacts", "events", "problems"];

/// Only in space can a save refer to the inputs of a worker.
pub(super) trait Packed: Sized {
    fn prepared(&self) -> Option<(usize, Vec<u8>)> {
        None
    }
    fn resolve(_: usize, _: &[u8], _: &mut Reader) -> agentengine_core::Result<Self> {
        Err(Fault::new("the saved colliders are for space").fix("load them into a 3D Physics"))
    }
    fn hash_models(&self, _: &mut StateHash) {}
}

pub(super) fn damaged() -> Fault {
    Fault::new("the physics save with prepared models is damaged")
        .fix("restore an intact save with the same version of the physics")
}

/// How much there is of everything.
#[derive(Reflect)]
struct Counts {
    colliders: usize,
    bodies: usize,
    moving: usize,
    asleep: usize,
    characters: usize,
    joints: usize,
    contacts: usize,
    /// Colliders that pass through each other, because too many are in one place.
    crowded: usize,
}

/// A [`Touch`] with names, because agents do not know an entity by its number.
#[derive(Reflect)]
struct Contact {
    a: String,
    b: String,
    sensor: bool,
    point: Point,
    normal: Point,
    depth: f32,
    impulse: f32,
}

/// An [`Event`] with names.
#[derive(Reflect)]
enum Told {
    Enter(Contact),
    Leave { a: String, b: String },
    Broke { joint: String },
}

/// One entity, as the physics has it.
#[derive(Reflect)]
struct Seen {
    kind: String,
    asleep: Option<bool>,
    mass: Option<f32>,
    joint_position: Option<f32>,
    joint_force: Option<f32>,
    /// It is `a` in all of them.
    touching: Vec<Contact>,
    problems: Vec<Problem>,
}

impl Physics {
    fn name(&self, entity: Entity) -> String {
        self.link(entity).map_or_else(|| entity.to_string(), |link| link.name.clone())
    }
    fn named(&self, touch: &Touch) -> Contact {
        let Touch { a, b, sensor, point, normal, depth, impulse } = *touch;
        Contact { a: self.name(a), b: self.name(b), sensor, point, normal, depth, impulse }
    }
    fn told(&self, event: &Event) -> Told {
        match event {
            Event::Enter(touch) => Told::Enter(self.named(touch)),
            Event::Leave(touch) => Told::Leave { a: self.name(touch.a), b: self.name(touch.b) },
            Event::Broke { joint } => Told::Broke { joint: self.name(*joint) },
        }
    }

    fn counts(&self) -> Counts {
        let links = || self.state.links.iter().flatten();
        let dynamic = || links().filter(|link| link.body.as_ref().is_some_and(|body| body.kind == BodyKind::Dynamic));
        let asleep = dynamic().filter(|link| self.is_asleep(Entity::from_bits(link.entity))).count();
        Counts {
            colliders: self.state.colliders.len(),
            bodies: links().filter(|link| link.body.is_some()).count(),
            moving: dynamic().count() - asleep,
            asleep,
            characters: links().filter(|link| link.walks).count(),
            joints: links().filter(|link| link.held().is_some()).count(),
            contacts: self.state.touching.len(),
            crowded: self.crowded(),
        }
    }

    fn show(&self, link: &Link) -> Seen {
        let entity = Entity::from_bits(link.entity);
        let kind = match (link.walks, &link.body) {
            (true, _) => "character",
            (_, Some(body)) => match body.kind {
                BodyKind::Dynamic => "dynamic",
                BodyKind::Kinematic => "kinematic",
                BodyKind::Fixed => "fixed",
            },
            _ if link.collider.is_some() => "scenery",
            _ => "joint",
        };
        let rigid = self.rigid(entity).filter(|rigid| rigid.is_dynamic());
        Seen {
            kind: kind.into(),
            asleep: rigid.map(RigidBody::is_sleeping),
            mass: rigid.map(RigidBody::mass),
            joint_position: self.joint_at(link),
            joint_force: self.joint_force(entity),
            touching: self.touching(entity).iter().map(|touch| self.named(touch)).collect(),
            problems: link.problems.clone(),
        }
    }

    /// What only shows how things are.
    fn view(&self, key: &str, visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
        match key {
            "counts" => visit(&self.counts()),
            "layers" => visit(&self.state.layers.names),
            "contacts" => visit(&self.contacts().iter().map(|touch| self.named(touch)).collect::<Vec<_>>()),
            "events" => visit(&self.events().iter().map(|event| self.told(event)).collect::<Vec<_>>()),
            "problems" => visit(&self.problems()),
            "bodies" => {
                let links = self.state.links.iter().flatten();
                visit(&links.map(|link| (link.name.clone(), self.show(link))).collect::<BTreeMap<_, _>>());
            }
            _ => return false,
        }
        true
    }

    fn restore(&mut self, value: &Value, reader: &mut Reader) -> Option<()> {
        if reader.is_finite() {
            reader.problem("the state of the physics is only for a save", "write its gravity, unit or iterations");
            return None;
        }
        let again =
            "the bodies start again from their components: joints from where they are now, and nothing touches yet";
        let format = value.get("format").and_then(Value::as_str);
        let read = || {
            let bytes = codec::unpack(value.get("data")?.as_str()?)?;
            let sum = value.get("sum")?.as_str()?;
            (sum == checksum(&bytes)).then_some(bytes)
        };
        *self.state = if format == Some(PREPARED) || value.get("sources").is_some() {
            // Rebuilding from components without the named models would lose the ground.
            let mut restore = || {
                if format != Some(PREPARED) {
                    return Err(damaged());
                }
                let count = value
                    .get("sources")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(damaged)?;
                State::resolve(count, &read().ok_or_else(damaged)?, reader)
            };
            restore().map_err(|fault| reader.problem(fault.cause, fault.fix)).ok()?
        } else {
            let old = format != Some(FORMAT);
            let state = if old { None } else { read().and_then(|bytes| codec::decode::<State>(&bytes).ok()) };
            if state.is_none() {
                let why = if old { "was saved by another version" } else { "is damaged" };
                reader.note(format!("the state of the physics {why}, so {again}"));
            }
            state.unwrap_or_default()
        };
        // The solver kept there which walls are near something fast.
        self.forget_work();
        Some(())
    }
}

fn checksum(bytes: &[u8]) -> String {
    let mut hash = StateHash::new();
    hash.bytes(bytes);
    format!("{:016x}", hash.finish())
}

/// To agents it shows its settings, `counts`, `layers`, `contacts`, `events` and `problems`. The path
/// `physics/bodies/<entity>` tells how the physics sees one entity.
impl Reflect for Physics {
    fn visit_mut(&mut self, visit: &mut dyn FnMut(&mut dyn std::any::Any)) {
        visit(self);
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn part_kind(&self) -> Kind {
        Kind::Object
    }
    fn to_value(&self) -> Value {
        whole(self, false)
    }
    fn to_save(&self) -> Value {
        let state = if let Some((sources, bytes)) = self.state.prepared() {
            json!({ "format": PREPARED, "sources": sources, "sum": checksum(&bytes), "data": codec::pack(&bytes) })
        } else {
            let bytes = codec::encode(&*self.state);
            json!({ "format": FORMAT, "sum": checksum(&bytes), "data": codec::pack(&bytes) })
        };
        let mut save = json!({
            "gravity": self.gravity.to_save(),
            "unit": self.unit.to_save(),
            "iterations": self.iterations,
            "state": state,
        });
        // Only what a game has changed, so that all others keep their saves and hashes.
        if self.crowd_limit != DEFAULT {
            save["crowd_limit"] = self.crowd_limit.into();
        }
        save
    }
    fn hash_state(&self, hash: &mut StateHash) {
        self.gravity.hash_state(hash);
        self.unit.hash_state(hash);
        self.iterations.hash_state(hash);
        if self.crowd_limit != DEFAULT {
            self.crowd_limit.hash_state(hash);
        }
        codec::hash(&*self.state, hash);
        self.state.hash_models(hash);
    }
    /// All bodies are looked at to show it, and each contact gets names.
    fn more_bytes(&self, _: Cost) -> usize {
        64 * (self.state.links.len() + self.state.touching.len() + self.events().len())
    }
    fn is_cheap(&self, key: &str) -> bool {
        FIELDS.contains(&key)
    }
    /// No save has them by these names.
    fn is_transient(&self, key: &str) -> bool {
        VIEWS.contains(&key)
    }
    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        let mut part = |key, item: &dyn Reflect, saved| visit(Part { key, item, saved });
        part("gravity", &self.gravity, true);
        part("unit", &self.unit, true);
        part("iterations", &self.iterations, true);
        part("crowd_limit", &self.crowd_limit, true);
        for key in &VIEWS[1..] {
            self.view(key, &mut |item| part(key, item, false));
        }
    }
    fn with_part(&self, key: &str, visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
        match key {
            "gravity" => visit(&self.gravity),
            "unit" => visit(&self.unit),
            "iterations" => visit(&self.iterations),
            "crowd_limit" => visit(&self.crowd_limit),
            _ => return self.view(key, visit),
        }
        true
    }
    fn overlay_lines(&self, overlay: &str, draw: &mut dyn FnMut(Vec3, Vec3, Color)) {
        if overlay == "physics" {
            for line in self.overlay(&Show::default()) {
                draw(in_space(line.from), in_space(line.to), line.color);
            }
        }
    }
    fn wall_between(&self, from: Vec3, to: Vec3, flat: bool) -> Option<Wall> {
        if flat == FLAT { self.wall(from_space(from), from_space(to)) } else { None }
    }
    fn first_hit(&self, from: Vec3, way: Vec3, most: f32, flat: bool) -> Option<Hit> {
        if flat != FLAT || !from.is_finite() || !way.is_finite() || !most.is_finite() || most <= 0. {
            return None;
        }
        let ray = Ray::new(inward(from_space(from)), inward(from_space(way)).try_normalize()?);
        // The same surfaces as wall(), and none that the ray begins in. With the normal for a reflection.
        let state = &self.state;
        let mut around = [None; 8];
        for turn in 0..around.len() {
            let stands = |handle: ColliderHandle, solid: &rapier::geometry::Collider| {
                !around.contains(&Some(handle)) && self.obstructs(solid)
            };
            let filter = QueryFilter::new().exclude_sensors().predicate(&stands);
            let ask =
                state.broad.as_query_pipeline(state.narrow.query_dispatcher(), &state.bodies, &state.colliders, filter);
            let (handle, hit) = ask.cast_ray_and_get_normal(&ray, most, true)?;
            if hit.time_of_impact > 0. {
                let entity = state.colliders.get(handle)?.user_data as u64;
                return Some(Hit { entity, distance: hit.time_of_impact, normal: in_space(outward(hit.normal)) });
            }
            around[turn] = Some(handle);
        }
        None
    }
    fn set_at(&mut self, path: &[&str], value: &Value, reader: &mut Reader) {
        reader.fields(NAME, &FIELDS, false, path, value, &mut |key, rest, value, reader| {
            reader.within(key, |reader| match key {
                "gravity" => self.gravity.set_at(rest, value, reader),
                "unit" => {
                    self.unit.set_at(rest, value, reader);
                    reader.range(&self.unit, Some(1e-3), Some(1e6));
                }
                "iterations" => self.iterations.set_at(rest, value, reader),
                "crowd_limit" => self.crowd_limit.set_at(rest, value, reader),
                "state" => {
                    self.restore(value, reader);
                }
                key if VIEWS.contains(&key) => {
                    let fix = "change the components in the world instead; only gravity, unit, iterations and \
                               crowd_limit can be set";
                    reader.problem("this only shows how things are", fix);
                }
                _ => {}
            });
            FIELDS.contains(&key) || VIEWS.contains(&key)
        });
    }
    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        let map = reader.map(NAME, &FIELDS, false, value)?;
        let mut new = Self::new();
        new.unit = reader.field(&map, "unit", &[], || Some(new.unit))?;
        if !(new.unit.is_finite() && new.unit > 0.) {
            reader.range(&new.unit, Some(1e-3), Some(1e6));
            new.unit = 1.;
        }
        let gravity = Self::with_unit(new.unit).gravity;
        new.gravity = reader.field(&map, "gravity", &[], || Some(gravity))?;
        new.iterations = reader.field(&map, "iterations", &[], || Some(new.iterations))?;
        new.crowd_limit = reader.field(&map, "crowd_limit", &[], || Some(new.crowd_limit))?;
        if let Some(state) = map.get("state") {
            reader.within("state", |reader| new.restore(state, reader))?;
        }
        Some(new)
    }
    /// It shares the shapes.
    fn copy_state(&self, _: &mut Reader) -> Option<Self> {
        Some(self.clone())
    }
    /// A scene does not have to mention the physics.
    fn when_absent(_: bool) -> Option<Self> {
        Some(Self::new())
    }
    fn describe(shapes: &mut Shapes) -> Shape {
        settings(shapes)
    }
}

/// What can be written about the physics.
fn settings(shapes: &mut Shapes) -> Shape {
    #[derive(Reflect)]
    #[allow(dead_code)]
    struct Physics {
        #[reflect(default)]
        gravity: Point,
        #[reflect(default)]
        unit: f32,
        #[reflect(default)]
        iterations: u32,
        #[reflect(added)]
        crowd_limit: u32,
    }
    <Physics as Reflect>::describe(shapes)
}

#[test]
fn first_hit_finds_the_same_wall_and_its_normal() {
    use super::Collider;
    use agentengine_world::World;

    for unit in [1., 100.] {
        let mut world = World::new();
        let mut physics = Physics::with_unit(unit);
        let mut put = |name: &str, x: f32, collider: Collider| {
            let entity = world.spawn(name);
            world.with(entity, Place::at(from_space(Vec3::new(x * unit, 0., 0.)))).with(entity, collider);
            entity
        };
        put("small", -3., Collider::ball(0.25 * unit));
        put("sensor", -2., Collider::ball(unit).sensor());
        let wall = put("wall", 0., Collider::ball(unit));
        let walker = put("walker", 2., Collider::ball(unit));
        world.with(walker, super::Character::default());
        physics.sync(&mut world);
        let at = Vec3::new(5. * unit, 0., 0.);
        for from in [at, -at] {
            let found = physics.wall_between(from, -from, FLAT).unwrap();
            let hit = physics.first_hit(from, -from, 10. * unit, FLAT).unwrap();
            assert_eq!(hit.entity, wall.to_bits());
            assert_eq!((hit.entity, hit.distance), (found.entity, found.near));
            assert_eq!(hit.normal, Vec3::new(from.x.signum(), 0., 0.));
            assert!(physics.first_hit(from, -from, 3. * unit, FLAT).is_none());
            assert!(physics.first_hit(from, -from, 10. * unit, !FLAT).is_none());
        }
        let above = Vec3::new(0., 5. * unit, 0.);
        let top = physics.first_hit(above, Vec3::DOWN, 10. * unit, FLAT).unwrap();
        assert_eq!(top.normal, Vec3::UP);
        assert_eq!(top.distance, physics.wall_between(above, -above, FLAT).unwrap().near);
        // A ray from inside of the wall goes out of it, to the next one.
        assert!(physics.first_hit(Vec3::ZERO, at, 10. * unit, FLAT).is_none());
        let beyond = world.spawn("beyond");
        world.with(beyond, Place::at(from_space(Vec3::new(8. * unit, 0., 0.)))).with(beyond, Collider::ball(unit));
        physics.sync(&mut world);
        let out = physics.first_hit(Vec3::ZERO, at, 10. * unit, FLAT).unwrap();
        assert_eq!((out.entity, out.distance), (beyond.to_bits(), 7. * unit));
        assert!(physics.first_hit(at, Vec3::ZERO, unit, FLAT).is_none());
        assert!(physics.first_hit(at, -at, f32::NAN, FLAT).is_none());
    }
}
