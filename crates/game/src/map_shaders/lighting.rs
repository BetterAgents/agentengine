//! What a cell can change about the view, even when it adds no material.
//! Keep this with the loaded map, never in the exported shader index.
use super::{Base, Map, shown};
use crate::{Air, Camera, Mesh, MirrorRoom, Probes, Sky};
use agentengine_core::Result;
use agentengine_land::Terrain;
use agentengine_particles::Emitter;
use agentengine_reflect::Component;
use agentengine_scene::Cell;
use agentengine_sprite::{Ambient2, Camera2, Light2, Shape2, Sprite, Text2, Tilemap};
use agentengine_world::AnyComponent;
use std::collections::{BTreeMap, BTreeSet};

mod load;
pub(crate) use load::Loaded;
#[cfg(all(test, not(feature = "packaged")))]
mod tests;

/// One sky at a time. In particular, a clear sky with shadowed mist and
/// another with cloud cover do not imply shadowed mist under that cover.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
struct SkyLight {
    air: Option<bool>,
    cover: bool,
    light: bool,
    clear: bool,
    occlusion: bool,
    sides: bool,
    screen: bool,
    bounce: bool,
    bloom: bool,
    exposure: bool,
    autofocus: bool,
    motion: bool,
}

impl SkyLight {
    fn of(sky: &Sky) -> Self {
        let sky = sky.resolved();
        Self {
            air: sky.air.map(|air| air.shadows),
            cover: sky.cover.is_some_and(|c| c.size > 0. && c.height > 0. && (c.shade > 0. || c.draw)),
            light: sky.tone.is_some(),
            clear: sky.color.is_some_and(|c| c.to_array()[3] < 1.),
            occlusion: sky.occlusion > 0. && sky.occlusion_radius.is_none_or(|radius| radius > 0.),
            // Only a picture can supply light or haze that differs by direction.
            sides: sky.picture.is_some()
                && sky.strength > 0.
                && ((sky.ambient_color.is_none() && sky.ambient > 0.) || sky.color.is_none()),
            screen: sky.reflections.is_some_and(|m| m.screen),
            bounce: sky.bounce == Some(true),
            bloom: sky.tone.is_some() && (sky.bloom > 0. || sky.halation > 0.),
            exposure: sky.auto_exposure == Some(true),
            autofocus: sky.autofocus == Some(true),
            motion: sky.shutter() > 0.,
        }
    }
}

/// Keep the cloud writer distinct even if a guest already casts shadows.
/// `None` is no air, `Some(false)` plain air and `Some(true)` shadowed mist.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
struct Target {
    air: Option<bool>,
    cover: bool,
    rooms: bool,
    light: bool,
    clear: bool,
    occlusion: bool,
    sides: bool,
    screen: bool,
    grids: u8,
}

/// These can be prepared together without another material layout.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Lens {
    focus: bool,
    autofocus: bool,
    exposure: bool,
    motion: bool,
    bloom: bool,
}

impl Lens {
    fn include(&mut self, other: Self) {
        self.focus |= other.focus;
        self.autofocus |= other.autofocus;
        self.exposure |= other.exposure;
        self.motion |= other.motion;
        self.bloom |= other.bloom;
    }

    fn covers(mut self, other: Self) -> bool {
        let before = self;
        self.include(other);
        self == before
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Lighting {
    targets: BTreeMap<Target, Lens>,
    // With one sky, keep the look set by Game::draw on the actual view.
    one_sky: bool,
    fixed_grids: bool,
    emitters: bool,
    /// No flat view, an unlit one or a lit one.
    flat: Option<bool>,
}

impl Lighting {
    pub(super) fn covers(&self, next: &Self) -> bool {
        (self.emitters || !next.emitters)
            && (!self.one_sky || next.one_sky)
            && (!self.fixed_grids || next.fixed_grids)
            && next.targets.iter().all(|(key, &lens)| self.targets.get(key).is_some_and(|had| had.covers(lens)))
    }
}

#[derive(Default)]
pub(super) struct Survey {
    skies: BTreeSet<SkyLight>,
    fixed_sky: bool,
    rooms: bool,
    local_air: bool,
    emitters: bool,
    /// No flat view, an unlit one or a lit one.
    flat: Option<bool>,
    fixed_grids: u8,
    grids: u8,
    floors: bool,
    changing_floors: bool,
    camera: bool,
    manual: bool,
    auto: bool,
    inherit: bool,
}

fn states(available: bool) -> impl Iterator<Item = bool> {
    std::iter::once(false).chain(available.then_some(true))
}

impl Survey {
    /// Stock packs have already checked the names of all planted and declared
    /// prefabs. Use that list and the same resolved templates as the map.
    pub(super) fn read(base: &Base, map: &Map, prefabs: &[String]) -> Result<Lighting> {
        let mut survey = Self::default();
        let mut visit = |path: &str, cell: Option<&Cell>| {
            base.scenes.visit_components(&base.types, path, |own| survey.visit(own, cell)).map_err(shown)
        };
        for cell in map.cells() {
            if let Some(name) = map.scene(cell) {
                visit(&format!("scenes/{name}.toml"), Some(cell))?;
            }
        }
        for name in prefabs {
            visit(&format!("prefabs/{name}.toml"), None)?;
        }
        Ok(survey.finish())
    }

    /// A separate prefab can be planted or spawned more than once. Ordinary
    /// instances are already part of their cell, with all overrides applied.
    pub(super) fn visit(&mut self, own: &AnyComponent, cell: Option<&Cell>) {
        let always = matches!(cell, Some(Cell::Always(_)));
        if let Some(sky) = own.get::<Sky>() {
            self.skies.insert(SkyLight::of(sky));
            self.fixed_sky |= always;
        } else if let Some(camera) = own.get::<Camera>() {
            self.camera = true;
            if camera.ortho.is_none() {
                self.manual |= camera.focus.is_some();
                self.auto |= camera.focus.is_none() && camera.autofocus == Some(true);
                self.inherit |= camera.focus.is_none() && camera.autofocus.is_none();
            }
        } else if own.get::<Probes>().is_some() {
            self.grids = if cell.is_none() { 2 } else { (self.grids + 1).min(2) };
            if always {
                self.fixed_grids = (self.fixed_grids + 1).min(2);
            }
        } else {
            if own.get::<Terrain>().is_some() || own.get::<Mesh>().is_some() {
                self.floors = true;
                self.changing_floors |= !always;
            }
            self.local_air |= own.get::<Air>().is_some();
            self.rooms |= own.get::<MirrorRoom>().is_some();
            self.emitters |= own.get::<Emitter>().is_some();
            // Keep the same visible components as plane::has_plane.
            match own.name() {
                Light2::NAME | Ambient2::NAME => self.flat = Some(true),
                Sprite::NAME | Shape2::NAME | Text2::NAME | Tilemap::NAME | Camera2::NAME => {
                    self.flat.get_or_insert(false);
                }
                _ => {}
            }
        }
    }

    pub(super) fn finish(mut self) -> Lighting {
        // A streamed sky can leave the map with the ordinary studio light.
        if !self.fixed_sky {
            self.skies.insert(SkyLight::of(&Sky::default()));
        }
        let one_sky = self.skies.len() == 1;
        let mut fixed_grids = self.fixed_grids == self.grids;
        let mut targets = BTreeMap::<Target, Lens>::new();
        for sky in self.skies {
            let autofocus = self.auto || (self.inherit && sky.autofocus);
            let lens = Lens {
                focus: self.manual || autofocus,
                autofocus,
                exposure: sky.exposure,
                motion: sky.motion && self.camera,
                bloom: sky.bloom,
            };
            // An unchanged automatic bake already has its actual grid count in
            // the first picture. A new floor or sky may change the whole plan.
            let automatic = self.fixed_grids == 0
                && sky.bounce
                && self.floors
                && (self.changing_floors || !one_sky || !fixed_grids);
            fixed_grids &= !automatic;
            let grids = if automatic { 2 } else { self.grids };
            // Far views strip all air. Local air fills only an absent setting,
            // so even a late local caster cannot turn shadowed mist into plain air.
            let air = sky.air.or(self.local_air.then_some(false));
            for air in [None].into_iter().chain(air.map(Some)) {
                for grids in self.fixed_grids..=grids {
                    for sides in states(sky.sides && !one_sky) {
                        for rooms in states(self.rooms) {
                            for cover in states(sky.cover) {
                                let key = Target {
                                    air,
                                    rooms,
                                    cover,
                                    grids,
                                    sides,
                                    light: sky.light,
                                    clear: sky.clear,
                                    occlusion: sky.occlusion,
                                    screen: sky.screen,
                                };
                                targets.entry(key).or_default().include(lens);
                            }
                        }
                    }
                }
            }
        }
        Lighting { targets, one_sky, fixed_grids, emitters: self.emitters, flat: self.flat }
    }
}
