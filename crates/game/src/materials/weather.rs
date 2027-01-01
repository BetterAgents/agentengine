//! Weathering is a property of a drawn surface. A shared model can be in the water, high and dry, or
//! completely clean on different entities. None of these choices change its asset, physics or saved state.
use super::masks::Masks;
use crate::library::Library;
use crate::look::{Finish, Material, MaterialField, Weathering};
use crate::places::Places;
use crate::surface::Sway;
use crate::{scenery, water};
use agentengine_core::{Result, Vec2, Vec3};
use agentengine_land::Waterline;
use agentengine_render::{Mesh, Primitive};
use agentengine_world::{Entity, World};
use std::cell::OnceCell;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(crate) struct Weather {
    masks: Masks,
    pub current: Option<Treatment>,
}

pub(crate) struct Climate<'a> {
    world: &'a World,
    places: &'a Places,
    weight: f64,
    pub automatic: bool,
    sheets: OnceCell<(u64, Vec<Sheet>)>,
}

impl Weather {
    pub fn climate<'a>(&self, world: &'a World, places: &'a Places, weight: f64, automatic: bool) -> Climate<'a> {
        Climate { world, places, weight, automatic, sheets: OnceCell::new() }
    }

    pub fn forget(&mut self, mesh: &Mesh) {
        self.masks.forget(mesh);
    }
    pub fn masked(&mut self, mesh: &Mesh) -> Result<Mesh> {
        self.masks.on(mesh)
    }
}

/// A resting water surface. No waves, currents, camera or time enter the choice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub line: Waterline,
    pub east: Vec2,
    pub round: bool,
}

impl Sheet {
    fn distance(self, at: Vec3) -> f64 {
        let delta = Vec2::new(at.x, at.z) - self.line.center;
        let side = Vec2::new(delta.dot(self.east) as f32, -delta.cross(self.east) as f32).abs();
        let half = self.line.size.unwrap_or_default() * 0.5;
        let away = if self.round {
            let radius = (side / half).length().max(1.);
            side.length() * (1. - 1. / radius)
        } else {
            (side - half).max(Vec2::ZERO).length()
        };
        away * away + f64::from(at.y - self.line.level).powi(2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Treatment {
    pub kind: Weathering,
    pub inferred: bool,
    pub stone: bool,
    pub near: Option<Sheet>,
    manual_line: bool,
    footprint: u64,
    moving: bool,
}

impl Treatment {
    // Only reached for an explicit material or its named file. The embedded finish (and its
    // second UV set) still uses the untouched model. Rich can reuse UV2 on its private copy.
    pub fn applies(self, mesh: Option<&Mesh>) -> bool {
        !self.moving
            && mesh.is_some_and(|mesh| {
                mesh.surfaces().iter().all(|s| matches!(s.primitive, Primitive::Triangles | Primitive::TriangleStrip))
            })
    }
}

impl Climate<'_> {
    /// Check the visible footprints once per picture. A stationary mesh only has to
    /// search for a neighbour again if one of the sheets came, went or moved.
    fn sheets(&self) -> &(u64, Vec<Sheet>) {
        self.sheets.get_or_init(|| {
            let mut footprint = DefaultHasher::new();
            let sheets = self
                .world
                .all::<water::Water>()
                .filter_map(|(entity, water)| {
                    if crate::stage::hidden(self.world, entity) {
                        return None;
                    }
                    let (place, half) = water::sheet(water, self.places.global(self.world, entity, self.weight));
                    if !place.is_finite() || !half.is_finite() || half.x <= 0. || half.y <= 0. {
                        return None;
                    }
                    let east = place.basis * Vec3::RIGHT;
                    let line = Waterline {
                        level: place.origin.y,
                        center: Vec2::new(place.origin.x, place.origin.z),
                        size: Some(half * 2.),
                        ..Waterline::default()
                    };
                    place.origin.to_array().map(f32::to_bits).hash(&mut footprint);
                    [east.x, east.z, half.x, half.y].map(f32::to_bits).hash(&mut footprint);
                    water.round.hash(&mut footprint);
                    Some(Sheet { line, east: Vec2::new(east.x, east.z), round: water.round })
                })
                .collect();
            (footprint.finish(), sheets)
        })
    }

    fn nearest(&self, at: Vec3) -> Option<Sheet> {
        self.sheets().1.iter().copied().min_by(|a, b| a.distance(at).total_cmp(&b.distance(at)))
    }

    /// Only a previously eligible surface needs to recheck its water or mobility.
    pub fn unchanged(&self, old: Option<&mut Treatment>, entity: Entity, from: Vec3, at: Vec3) -> bool {
        let Some(old) = old else { return true };
        if old.moving != scenery::is_mover(self.world, entity) {
            return false;
        }
        if old.moving || old.manual_line {
            return true;
        }
        let footprint = self.sheets().0;
        if from == at && old.footprint == footprint {
            return true;
        }
        old.footprint = footprint;
        old.near == self.nearest(at)
    }

    /// The same for what stands still and is the same otherwise.
    pub fn rests(&self, old: Option<&Treatment>) -> bool {
        old.is_none_or(|old| old.moving || old.manual_line || old.footprint == self.sheets().0)
    }

    pub fn on(
        &self,
        entity: Entity,
        at: Vec3,
        own: Option<&Material>,
        wind: Option<&Sway>,
        library: &Library,
    ) -> Option<Treatment> {
        let own = own?;
        if wind.is_some() || own.weather == Some(Weathering::Off) {
            return None;
        }
        // Avoid resolving a named material twice when there is no request in the scene or its file.
        if !self.automatic && own.weather.is_none() {
            let name = own.like.as_ref()?;
            library.materials().known.get(name)?.weather?;
        }
        let files = library.materials();
        let look = files.whole(own);
        let kind = super::weathering(own, &look, self.automatic)?;
        let moving = scenery::is_mover(self.world, entity);
        let manual_line = look.waterline.is_some();
        let (near, footprint) = if moving || manual_line { (None, 0) } else { (self.nearest(at), self.sheets().0) };
        // Break up repeating rock maps even under dust, damp or wear. Never turn planks or brickwork.
        let stone = if files.resets(own, MaterialField::Vary) {
            false
        } else if look.weather.is_none() {
            kind == Weathering::Moss
        } else {
            inferred(own.like.as_deref(), &look) == Some(Weathering::Moss)
        };
        Some(Treatment { kind, inferred: look.weather.is_none(), stone, near, moving, manual_line, footprint })
    }
}

/// The treatment a still, lit mesh receives. `own` keeps the name. `look` includes inherited settings.
pub(crate) fn weathering(own: &Material, look: &Material, automatic: bool) -> Option<Weathering> {
    if look.finish != Finish::Lit || look.shader.is_some() {
        return None;
    }
    match look.weather {
        Some(Weathering::Off) => None,
        Some(kind) => Some(kind),
        None if automatic => inferred(own.like.as_deref(), look),
        None => None,
    }
}

/// Choose by material or map name, never by the name of a game object. Keep hand-painted details,
/// glowing, flowing and cut-out surfaces intact unless specifically asked.
fn inferred(name: Option<&str>, look: &Material) -> Option<Weathering> {
    if look.cut > 0.
        || look.over.is_some()
        || look.flow != Vec2::ZERO
        || look.emission_texture.is_some()
        || look.emission.with_alpha(1.) != agentengine_core::Color::BLACK
    {
        return None;
    }
    let words = name.into_iter().chain(look.texture.as_deref()).flat_map(|s| s.split(|c: char| !c.is_alphanumeric()));
    for word in words {
        match word.to_ascii_lowercase().as_str() {
            "stone" | "rock" | "boulder" | "slate" | "granite" | "sandstone" | "limestone" | "masonry" => {
                return Some(Weathering::Moss);
            }
            "iron" | "steel" | "brass" | "bronze" | "copper" => return Some(Weathering::Wear),
            "bark" | "timber" | "wood" => return Some(Weathering::Damp),
            "brick" | "concrete" => return Some(Weathering::Dust),
            _ => {}
        }
    }
    None
}
