//! Static pieces of shore. The renderer owns this cache. Nothing here is a component.
use super::fall::{Fall, Falls};
use super::{Contacted, Now, Water, Waters, field, sheet};
use crate::look::{Material, MaterialField};
use crate::places::Places;
use crate::stage::{around, hidden};
use agentengine_core::{Aabb, Fault, Transform3D, Vec2, Vec3};
use agentengine_land::Waterline;
use agentengine_reflect::{Reflect, StateHash};
use agentengine_render::{Content, Mesh, NodeId, Scene};
use agentengine_world::{Entity, World};

pub(crate) fn dry(look: Option<&Material>, library: &crate::library::Library) -> bool {
    look.is_some_and(|m| library.materials().resets(m, MaterialField::Waterline))
}

pub(super) fn xz(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Level {
    pub entity: Entity,
    pub place: Transform3D,
    pub half: Vec2,
    pub round: bool,
    pub flow: Vec3,
}

pub(super) fn levels<'a>(
    world: &'a World,
    automatic: bool,
    place: impl Fn(Entity) -> Transform3D + 'a,
) -> impl Iterator<Item = Level> + 'a {
    world.all::<Water>().filter_map(move |(entity, water)| {
        if !water.contact.unwrap_or(automatic) || hidden(world, entity) {
            return None;
        }
        let (place, half) = sheet(water, place(entity));
        if !place.is_finite() || !half.is_finite() || half.x < 0.001 || half.y < 0.001 {
            return None;
        }
        let [x, z] = water.towards();
        let flow = Vec3::new(x as f32, 0., z as f32) * f64::from(water.flow[0]);
        flow.is_finite().then_some(Level { entity, place, half, round: water.round, flow })
    })
}

impl Level {
    pub fn line(self) -> Waterline {
        let width = (self.place.basis * Vec3::RIGHT).abs() * self.half.x();
        let length = (self.place.basis * Vec3::BACK).abs() * self.half.y();
        Waterline {
            center: xz(self.place.origin),
            level: self.place.origin.y,
            size: Some(xz(width + length) * 2.),
            damp: 0.12 + (self.flow.length() as f32 * 0.06).min(0.14),
        }
    }

    pub fn touches(self, bounds: Aabb) -> bool {
        let origin = self.place.origin;
        if bounds.position.y >= origin.y || bounds.end().y <= origin.y {
            return false;
        }
        let half = self.line().size.unwrap_or_default() * 0.5;
        let delta = xz(bounds.get_center() - origin).abs() - xz(bounds.size) * 0.5;
        delta.x <= half.x && delta.y <= half.y
    }

    pub fn world(self, p: Vec2) -> Vec3 {
        self.place * Vec3::new(p.x, 0., p.y)
    }
}

struct Obstacle {
    mesh: Mesh,
    place: Transform3D,
}

#[derive(Default)]
pub(super) struct Contacts {
    pub(super) levels: Vec<Level>,
    paths: Falls,
    falls: Vec<Fall>,
    // A cheap comparison of immutable mesh handles avoids reading vertices each picture.
    next: Vec<Obstacle>,
    known: Vec<Obstacle>,
    assemblies: Vec<(NodeId, Transform3D, u64)>,
    pending: Vec<(NodeId, Transform3D, u64)>,
    sheet_key: u64,
    key: Option<u64>,
}

impl Contacts {
    pub fn contains(&self, entity: Entity) -> bool {
        self.levels.iter().any(|level| level.entity == entity)
    }

    pub fn empty(&self) -> bool {
        self.levels.is_empty()
    }

    pub fn forget(&mut self) {
        self.falls.clear();
        self.key = None;
    }

    pub fn clear(&mut self, scene: &mut Scene) {
        for fall in self.falls.drain(..) {
            scene.remove(fall.node);
        }
        self.key = None;
    }

    #[cfg(not(feature = "packaged"))]
    pub fn nodes_of(&self, entity: Entity) -> impl Iterator<Item = NodeId> {
        self.falls.iter().filter(move |one| one.entity == entity).map(|one| one.node)
    }
}

impl Waters {
    /// Resolve once, before staging any surfaces. The same sheets drive the optical field and the wet line.
    pub(crate) fn resolve(
        &mut self,
        world: &World,
        places: &Places,
        weight: f64,
        library: &crate::library::Library,
        automatic: bool,
    ) -> Option<u64> {
        self.wet = false;
        let mut levels = levels(world, automatic, |entity| places.global(world, entity, weight)).peekable();
        if levels.peek().is_none() {
            if let Some(c) = &mut self.contact {
                c.levels.clear();
            }
            return None;
        }
        let c = self.contact.get_or_insert_with(Box::default);
        c.next.clear();
        c.levels.clear();
        c.levels.extend(levels);
        c.sheet_key = c.paths.resolve(world, library, &c.levels);
        Some(c.sheet_key)
    }

    pub(crate) fn sheet_key(&self) -> Option<u64> {
        self.contact.as_ref().filter(|c| !c.empty()).map(|c| c.sheet_key)
    }

    pub(crate) fn line(&self, mesh: &Mesh, place: Transform3D) -> Option<Waterline> {
        let c = self.contact.as_ref()?;
        let bounds = around(place, mesh.bounds());
        let closest = c
            .levels
            .iter()
            .filter(|level| level.touches(bounds))
            .filter(|level| field::cut(**level, mesh, place, |_, _| true))
            .min_by(|a, b| {
                let away = |level: &Level| (level.place.origin.y - bounds.get_center().y).abs();
                away(a).total_cmp(&away(b))
            });
        let spray = c.paths.outlets.iter().find_map(|outlet| outlet.lip.spray(bounds));
        match (closest, spray) {
            (Some(level), Some(damp)) if level.entity == damp.0 => {
                Some(Waterline { damp: damp.1.damp, ..level.line() })
            }
            (Some(level), _) => Some(level.line()),
            (_, Some((_, dew))) => Some(dew),
            _ => None,
        }
    }

    pub(crate) fn obstacle(&mut self, mesh: &Mesh, place: Transform3D) {
        if let Some(c) = &mut self.contact {
            let bounds = around(place, mesh.bounds());
            if c.levels.iter().any(|level| level.touches(bounds)) {
                c.next.push(Obstacle { mesh: mesh.clone(), place });
            }
        }
    }

    /// Static scatter is available only after scenery has made the assemblies.
    pub(crate) fn shore(
        &mut self,
        now: &Now<'_>,
        scene: &mut Scene,
        stones: impl Iterator<Item = NodeId>,
        faults: &mut Vec<Fault>,
    ) {
        let Some(c) = &mut self.contact else { return };
        let mut grounds = now.library.land().grounds(now.world, now.library);
        grounds.0.retain(|ground| now.shows(ground.entity));
        let mut hash = StateHash::new();
        hash.word(c.sheet_key);
        for ground in &grounds.0 {
            hash.word(ground.hash);
            now.place(ground.entity).hash_state(&mut hash);
        }
        c.pending.clear();
        c.pending.extend(stones.filter_map(|id| {
            let node = scene.get(id)?;
            let Content::Assembly(parts) = &node.content else { return None };
            Some((id, node.transform, parts.revision()))
        }));
        let same = c.key == Some(hash.finish())
            && c.assemblies == c.pending
            && c.next.len() == c.known.len()
            && c.next.iter().zip(&c.known).all(|(a, b)| a.place == b.place && a.mesh.same(&b.mesh));
        if !same {
            c.clear(scene);
            std::mem::swap(&mut c.pending, &mut c.assemblies);
            c.key = Some(hash.finish());
            std::mem::swap(&mut c.next, &mut c.known);
            let outlets = &c.paths.outlets;
            for &level in &c.levels {
                let Some(sheet) = self.sheets.iter().find(|s| s.entity == level.entity) else { continue };
                let mut field = field::Obstacles::new(level);
                for one in &c.known {
                    field.add(&one.mesh, one.place);
                }
                for &(id, place, _) in &c.assemblies {
                    let Content::Assembly(parts) = &scene[id].content else { continue };
                    for part in parts.slots().iter().flatten() {
                        field.add(&part.mesh, place * part.instance.transform);
                    }
                }
                for ground in &grounds.0 {
                    field.land(&ground.field, now.place(ground.entity));
                }
                let texture = field.finish(outlets);
                let result = texture.and_then(|field| sheet.material.edit(|m: &mut Contacted| m.field = field));
                if let Err(fault) = result {
                    faults.push(fault.fix("check the water contact map and the sheet dimensions"));
                }
            }
            let Some((_, texture)) = &self.made else { return };
            for outlet in outlets {
                match Fall::new(outlet, scene, now, texture.clone()) {
                    Ok(Some(fall)) => c.falls.push(fall),
                    Ok(None) => (),
                    Err(fault) => faults.push(fault.fix("check the position and size of both water sheets")),
                }
            }
        }
        for fall in &mut c.falls {
            fall.sync(scene, now, &self.sheets);
        }
    }
}

/// Also available to a headless inspection. Reading the settings creates no textures.
#[cfg(not(feature = "packaged"))]
pub(crate) fn contacts(world: &World, library: &crate::library::Library) -> Vec<agentengine_reflect::Value> {
    use agentengine_reflect::{Value, json};
    let all: Vec<_> = levels(world, super::default_contact(world), |entity| world.global(entity)).collect();
    let mut paths = Falls::default();
    paths.resolve(world, library, &all);
    let sounds = paths.voices(world, &all);
    all.iter()
        .filter_map(|&level| {
            let water = world.get::<Water>(level.entity)?;
            let optics = world.get::<super::WaterOptics>(level.entity).copied().unwrap_or_else(|| water.optics());
            let falls: Vec<Value> = paths
                .outlets
                .iter()
                .map(|outlet| outlet.lip)
                .filter(|lip| lip.upper == level.entity)
                .map(|lip| {
                    let sound = sounds
                        .iter()
                        .find(|(entity, sound)| *entity == lip.upper && sound.place == crate::Place::At(lip.landing()))
                        .map(|(_, sound)| &sound.name);
                    json!({
                        "into": world.label(lip.lower),
                        "height": lip.height,
                        "width": lip.width,
                        "impact": lip.landing().to_array(),
                        "sound": sound,
                    })
                })
                .collect();
            Some(json!({
                "water": world.label(level.entity),
                "level": level.place.origin.y,
                "damp": level.line().damp,
                "foam": water.foam,
                "caustics": optics.caustics,
                "map": field::Obstacles::new(level).size(),
                "falls": falls,
            }))
        })
        .collect()
}
