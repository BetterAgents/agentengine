//! What the cells of a map can change about its pictures without a new material: the light, the air, the clouds,
//! particles and the flat world. A list of shaders does not tell it, so it is never a part of the exported index.
use super::Brings;
use crate::base::{Base, shown};
use crate::{Air, BlocksLight, Camera, Mesh, MirrorRoom, Probes, Sky};
use agentengine_core::{Result, Vec3};
use agentengine_land::Terrain;
use agentengine_particles::Emitter;
use agentengine_reflect::Component;
use agentengine_render::{self as render, Environment};
use agentengine_scene::{Cell, Map};
use agentengine_sprite::{Ambient2, Camera2, Light2, Shape2, Sprite, Text2, Tilemap};
use agentengine_world::AnyComponent;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Whether something is in a scene that stays, and whether another cell or a prefab can bring it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Comes {
    stays: bool,
    comes: bool,
}

impl Comes {
    fn note(&mut self, always: bool) {
        self.stays |= always;
        self.comes |= !always;
    }
    fn any(self) -> bool {
        self.stays || self.comes
    }
}

/// Of all cells of a map, the prefabs that they plant and those with `spawned = true`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reach {
    /// Different ones, in their style.
    skies: Vec<Sky>,
    sky: Comes,
    rooms: Comes,
    air: Comes,
    /// How many grids of probes stay, and how many there can be. More than two are the same to a shader.
    probes: [usize; 2],
    /// What the light of a sky with `bounce` looks for.
    floors: Comes,
    pub emitters: bool,
    /// Whether something can stand in the light of the probes.
    blockers: bool,
    /// Whether mods can change the lens of a camera.
    lens: bool,
    /// No flat world, one without light or one with it.
    pub flat: Option<bool>,
}

/// Of a picture that is not taken by the game.
#[derive(Clone, Copy)]
pub(crate) struct Own {
    /// Of the camera of the game, if there is one.
    pub lens: Option<Camera>,
    /// From so far away that the air is left out.
    pub far: bool,
}

impl Reach {
    /// `brings` is what comes from mods beside that.
    pub fn of(base: &Base, map: &Map, brings: Option<&Brings>) -> Result<Self> {
        let mut found = Self::default();
        let mut prefabs = BTreeSet::new();
        for cell in map.cells() {
            if let Some(scene) = map.scene(cell) {
                let always = matches!(cell, Cell::Always(_));
                let path = format!("scenes/{scene}.toml");
                let visit = |own: &AnyComponent| found.add(base, own, always, &mut prefabs);
                base.scenes.visit_components(&base.types, &path, visit).map_err(shown)?;
            }
        }
        // Nobody knows how many of these there will be.
        let mut visited = BTreeSet::new();
        let mut next = prefabs.clone();
        let mut program: BTreeSet<_> = base.scenes.spawned().map(str::to_owned).collect();
        program.extend(brings.into_iter().flat_map(|brings| brings.prefabs(&base.scenes)));
        next.extend(program.iter().cloned());
        while let Some(name) = next.pop_first() {
            if !visited.insert(name.clone()) {
                continue;
            }
            let mut planted = BTreeSet::new();
            let mut grids = [0; 2];
            let visit = |own: &AnyComponent| {
                found.add(base, own, false, &mut planted);
                grids[0] += usize::from(own.get::<Probes>().is_some());
            };
            let seen = base.scenes.visit_components(&base.types, &format!("prefabs/{name}.toml"), visit);
            // What the program spawns gets its fault there, and the map is seen without it.
            if !program.contains(&name) {
                seen.map_err(shown)?;
            }
            if grids[0] > 0 {
                found.probes[1] = 2;
            }
            next.extend(planted);
        }
        if let Some(brings) = brings {
            found.open(brings);
        }
        Ok(found)
    }

    /// All that mods can bring, as if it were in a cell. What they can bring they can also take away, and nothing stays
    /// that they can remove as a whole.
    pub fn open(&mut self, brings: &Brings) {
        let goes = |name: &str| brings.has(name) || brings.removes();
        for (own, comes, goes) in [
            (&mut self.sky, brings.has(Sky::NAME), goes(Sky::NAME)),
            (&mut self.rooms, brings.has(MirrorRoom::NAME), goes(MirrorRoom::NAME)),
            (&mut self.air, brings.has(Air::NAME), goes(Air::NAME)),
            (
                &mut self.floors,
                brings.has(Mesh::NAME) || brings.has(Terrain::NAME),
                goes(Mesh::NAME) || goes(Terrain::NAME),
            ),
        ] {
            *own = Comes { stays: own.stays && !goes, comes: comes || own.comes || own.stays && goes };
        }
        if goes(Probes::NAME) {
            self.probes[0] = 0;
        }
        if brings.has(Probes::NAME) {
            self.probes[1] = 2;
        }
        self.emitters |= brings.has(Emitter::NAME);
        self.blockers |= brings.has(BlocksLight::NAME);
        self.lens |= brings.has(Camera::NAME);
        let has = |names: &[&str]| names.iter().any(|name| brings.has(name));
        if has(&[Light2::NAME, Ambient2::NAME]) {
            self.flat = Some(true);
        } else if has(&[Sprite::NAME, Shape2::NAME, Text2::NAME, Tilemap::NAME, Camera2::NAME]) {
            self.flat.get_or_insert(false);
        }
    }

    fn add(&mut self, base: &Base, own: &AnyComponent, always: bool, prefabs: &mut BTreeSet<String>) {
        if let Some(sky) = own.get::<Sky>() {
            self.sky.note(always);
            let sky = sky.styled();
            if !self.skies.contains(&sky) {
                self.skies.push(sky);
            }
        }
        if own.get::<Probes>().is_some() {
            self.probes[0] += usize::from(always);
            self.probes[1] += 1;
        }
        if own.get::<Air>().is_some() {
            self.air.note(always);
        }
        let described = || base.types.mesh_types().iter().any(|kind| kind.name == own.name());
        if own.get::<Mesh>().is_some() || own.get::<Terrain>().is_some() || described() {
            self.floors.note(always);
        }
        if let Some(scatter) = own.get::<agentengine_land::Scatter>() {
            prefabs.extend(scatter.prefabs.iter().cloned());
        }
        if own.get::<MirrorRoom>().is_some() {
            self.rooms.note(always);
        }
        self.emitters |= own.get::<Emitter>().is_some();
        self.blockers |= own.get::<BlocksLight>().is_some();
        // The same as in `plane::has_plane`.
        match own.name() {
            Light2::NAME | Ambient2::NAME => self.flat = Some(true),
            Sprite::NAME | Shape2::NAME | Text2::NAME | Tilemap::NAME | Camera2::NAME => {
                self.flat.get_or_insert(false);
            }
            _ => {}
        }
    }

    /// All the light that this view can have while cells come and go, first the light that it has now under `sky`.
    /// `light` makes that of another sky. Nothing is drawn with them: they only tell the renderer what to load.
    pub fn lights(
        &self,
        now: &Environment,
        sky: &Sky,
        lens: &Camera,
        own: Option<Own>,
        mut light: impl FnMut(&Sky) -> Environment,
    ) -> Vec<Environment> {
        let far = own.is_some_and(|own| own.far);
        let mut all = vec![now.clone()];
        let mut add = |mut env: Environment, sky: &Sky, is_now: bool| {
            if self.blockers {
                env.blockers.get_or_insert_default();
            }
            if self.lens && !far {
                env.focus.get_or_insert_default();
                env.autofocus = true;
            }
            let counts = self.grids(sky, is_now.then_some(&env));
            for air in self.airs(sky, far) {
                for cover in covers(&env) {
                    for &grids in &counts {
                        let mut env = env.clone();
                        env.air = air.then(|| env.air.take().unwrap_or_default());
                        env.cover = cover;
                        set_grids(&mut env, grids);
                        all.push(env);
                    }
                }
            }
        };
        add(now.clone(), sky, true);
        let lens = own.map_or(Some(*lens), |own| own.lens);
        if own.is_some() && !far {
            let mut env = now.clone();
            focused(&mut env, sky, lens.as_ref());
            add(env, sky, true);
        }
        // The world shows its first sky, so one that stays is never replaced by that of a cell. What the game makes of
        // it in `Game::draw` counts, and not the file.
        if !self.sky.stays {
            let studio = Sky::default();
            for other in self.skies.iter().chain([&studio]).filter(|other| self.sky.comes && *other != sky) {
                let mut env = light(other);
                env.coming = now.coming;
                env.guest_shadows = now.guest_shadows;
                env.temporal = now.temporal;
                env.vectors.clone_from(&now.vectors);
                if far {
                    (env.fog, env.cloud_shadows) = (None, false);
                } else {
                    focused(&mut env, other, lens.as_ref());
                }
                add(env, other, false);
            }
        }
        all
    }

    /// What one set of pipelines has to be ready for. The rest gets one for each case, see [`Self::lights`].
    pub fn coming(&self, sky: &Sky) -> render::Coming {
        let others = self.skies.iter().filter(|_| !self.sky.stays);
        let can_change = |sky: &Sky| {
            let is_fixed = self.probes[1] == 0 && !self.floors.comes;
            !is_fixed && self.grids(sky, None).is_superset(&[1, 2].into())
        };
        render::Coming {
            rooms: self.rooms.comes && !self.rooms.stays,
            grids: [sky].into_iter().chain(others).any(can_change),
        }
    }

    /// With and without air, as far as either can be.
    fn airs(&self, sky: &Sky, is_far: bool) -> impl Iterator<Item = bool> + use<> {
        let (own, air) = (sky.air.is_some(), self.air);
        [false, true].into_iter().filter(move |on| {
            if is_far {
                !on
            } else if *on {
                own || air.any()
            } else {
                !own && !air.stays
            }
        })
    }

    /// The counts of grids that can be there, `now` being what is.
    fn grids(&self, sky: &Sky, now: Option<&Environment>) -> BTreeSet<usize> {
        let [stay, most] = self.probes.map(|count| count.min(2));
        let mut counts = BTreeSet::from_iter(stay..=most);
        // Without a box of its own a sky with `bounce` puts one around all floors and one more below a roof.
        if sky.bounce == Some(true) && stay == 0 && self.floors.any() {
            if self.floors.stays {
                counts.remove(&0);
            }
            counts.extend([1, 2]);
            if let Some(now) = now.filter(|_| most == 0 && !self.floors.comes) {
                counts = BTreeSet::from([now.probes.as_ref().map_or(0, |all| all.grids.len().min(2))]);
            }
        }
        counts
    }
}

/// A layer of clouds can clear up and come back.
fn covers(env: &Environment) -> Vec<Option<render::Cover>> {
    match env.cover {
        Some(own) if own.size > 0. && own.height > 0. && (own.shade > 0. || own.draw) => {
            [0., 1.].map(|amount| Some(render::Cover { amount, ..own })).into()
        }
        own => vec![own],
    }
}

fn set_grids(env: &mut Environment, count: usize) {
    let grid = render::ProbeGrid { center: Vec3::ZERO, size: Vec3::ONE, spacing: 1. };
    env.probes = (count > 0).then(|| {
        let layers = crate::probes::LAYER;
        Arc::new(render::Probes { grids: vec![grid; count], layers, above: 0., below: 0. })
    });
}

/// What this lens needs under this sky.
fn focused(env: &mut Environment, sky: &Sky, lens: Option<&Camera>) {
    env.auto_exposure |= sky.auto_exposure == Some(true);
    let Some(lens) = lens else { return };
    if let Some(auto) = crate::focus::autofocus(lens, sky.autofocus) {
        (env.focus, env.autofocus) = (Some(auto), true);
    } else if lens.focus.is_some() && lens.ortho.is_none() {
        env.focus.get_or_insert_with(Default::default);
    }
    if let Some(fraction) = sky.motion_blur.filter(|share| *share > 0.) {
        let still = render::Motion { camera: [Default::default(); 2], movers: Vec::new(), fraction, part: 1. };
        env.motion.get_or_insert_with(|| Arc::new(still));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_configured_cloud_layer_comes_and_goes() {
        let layers = |cover| covers(&Environment { cover, ..Default::default() }).len();
        assert_eq!(layers(None), 1);
        assert_eq!(layers(Some(crate::Cover::default().into())), 1);
        let layer = crate::Cover { size: 500., height: 800., draw: true, ..Default::default() };
        assert_eq!(layers(Some(layer.into())), 2);
        assert_eq!(layers(Some(crate::Cover { amount: 0.4, ..layer }.into())), 2);
    }

    #[test]
    fn a_map_without_any_keeps_its_own_light() {
        let (now, lens) = (Environment::default(), Camera::default());
        let mut reach = Reach::default();
        reach.sky.note(true);
        reach.skies.push(Sky::default());
        let lights = |reach: &Reach| {
            let all = reach.lights(&now, &Sky::default(), &lens, None, |_| unreachable!("only one sky"));
            all.iter()
                .map(|env| (env.air.is_some(), env.mirrors.is_some(), env.probes.is_some()))
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(lights(&reach), [(false, false, false)].into());
        reach.air.note(false);
        assert_eq!(lights(&reach), [(false, false, false), (true, false, false)].into());
        reach.air.note(true);
        // It stays. What is there now can still be without it.
        let staying = Reach { air: Comes { stays: true, comes: false }, ..reach.clone() };
        assert_eq!(lights(&staying), [(false, false, false), (true, false, false)].into());

        assert_eq!(reach.coming(&Sky::default()), render::Coming::default());
        reach.rooms.note(false);
        reach.probes = [1, 1];
        assert_eq!(reach.coming(&Sky::default()), render::Coming { rooms: true, grids: false });
        reach.probes = [1, 2];
        assert_eq!(reach.coming(&Sky::default()), render::Coming { rooms: true, grids: true });
        // The box around all floors gets another one below a roof, which only a cell can bring.
        let bright = Sky { bounce: Some(true), ..Sky::default() };
        let mut floors = Reach::default();
        floors.floors.note(true);
        assert_eq!(floors.coming(&bright), render::Coming::default());
        floors.floors.note(false);
        assert_eq!(floors.coming(&bright), render::Coming { rooms: false, grids: true });
        assert_eq!(floors.coming(&Sky::default()), render::Coming::default());
    }
}
