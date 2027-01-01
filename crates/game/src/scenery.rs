//! What covers the ground, in the scene of the renderer: terrain, what grows on it, and decals.
pub(crate) mod backdrop;
mod decals;
mod grass;
mod patterns;
mod terrain;
mod things;
use crate::library::Library;
use crate::places::Places;
use crate::stage::{Item, Shell};
use crate::view::Eye;
use agentengine_core::{Aabb, Color, Fault, Transform3D, Vec2, Vec3, Vec4};
use agentengine_land::{Decal, Grass, Grounds, Scatter, Terrain, TerrainLook, Wind};
use agentengine_render::{NodeId, Scene};
use agentengine_world::{Entity, Reading, World};
use decals::Decals;
use grass::{Meadow, Plants};
use std::sync::Arc;
use terrain::{Grains, Land};
pub(crate) use terrain::{Grids, Maps};
use things::Wood;
pub(crate) use things::distant;

/// The state of a world for one picture.
pub struct Now<'a> {
    pub world: &'a World,
    pub map: Option<&'a agentengine_scene::Map>,
    pub sky: &'a crate::Sky,
    /// The sheets and spray resolved for this picture, while placing scenery.
    pub water: Option<&'a crate::water::Waters>,
    pub places: &'a Places,
    pub weight: f64,
    pub library: &'a Library,
    pub hides: bool,
    pub has_land: bool,
    pub selective: bool,
    pub channels: bool,
}
pub(crate) fn cell(cell: &agentengine_scene::Cell) -> agentengine_render::DrawCell {
    agentengine_render::DrawCell {
        name: cell.to_string().into(),
        door: matches!(cell, agentengine_scene::Cell::Place(_)),
    }
}
impl Now<'_> {
    fn cell(&self, entity: Entity) -> Option<agentengine_render::DrawCell> {
        self.map?.owner(entity).map(cell)
    }
    pub(crate) fn place(&self, entity: Entity) -> Transform3D {
        self.places.global(self.world, entity, self.weight)
    }
    /// What a terrain is made of.
    fn look(&self, entity: Entity) -> TerrainLook {
        let own = self.world.get::<TerrainLook>(entity);
        own.map(|own| crate::materials::of_terrain(own, self.library)).unwrap_or_default()
    }
    pub(crate) fn lamp_mask(&self, entity: Entity) -> Option<u32> {
        crate::stage::lamp_mask(self.world, entity, self.channels)
    }
    fn reflects(&self, entity: Entity) -> bool {
        !self.selective || !crate::stage::marked::<crate::NoReflection>(self.world, entity)
    }
    pub(crate) fn shows(&self, entity: Entity) -> bool {
        !(self.hides && crate::stage::hidden(self.world, entity))
    }
}

fn largest(v: Vec3) -> f32 {
    v.x.abs().max(v.y.abs()).max(v.z.abs())
}

/// Where a picture is seen from.
pub struct Sight {
    eye: Eye,
    /// Metres that a pixel covers one metre in front of the eye, and those everywhere without perspective.
    detail: [f64; 2],
    /// Width by height.
    aspect: f64,
}
impl Sight {
    fn new(eye: &Eye, size: [u32; 2]) -> Self {
        let pixels = f64::from(size[1].max(1));
        let detail = match eye.lens.ortho {
            Some(height) => [0., f64::from(height) / pixels],
            None => [2. * eye.lens.half() / pixels, 0.],
        };
        Self { eye: *eye, detail, aspect: f64::from(size[0]) / pixels }
    }
    /// The eye in the space of something, and the size of a pixel there.
    fn within(&self, place: Transform3D) -> (Vec3, Vec2) {
        let scale = f64::from(largest(place.basis.get_scale())).max(1e-9);
        let eye = place.affine_inverse() * self.eye.place.origin;
        (eye, Vec2::new(self.detail[0] as f32, (self.detail[1] / scale) as f32))
    }
}

#[derive(Default)]
pub struct Scenery {
    maps: Vec<(u64, Arc<Maps>)>,
    grains: Grains,
    plants: Option<Plants>,
    lands: Vec<Land>,
    woods: Vec<Wood>,
    meadows: Vec<Meadow>,
    decals: Decals,
    /// Of the picture, also between two ticks, for what fades.
    pub tick: f64,
    /// Its direction on the ground times its strength, and how uneven it is.
    wind: Vec4,
    movers: Vec<(Vec3, f32)>,
    /// Of the last picture.
    pub eye: Vec3,
}

/// Whether an entity is a figure, moves by itself or says so, or is attached to something that does.
pub fn is_mover(world: &World, entity: Entity) -> bool {
    Movers::of(world).has(entity)
}

/// For [`is_mover`] of many.
#[derive(Clone, Copy)]
pub struct Movers<'w> {
    world: &'w World,
    pub figures: Reading<'w, agentengine_animation::Animator>,
    movable: Reading<'w, crate::Movable>,
    blocks: Reading<'w, crate::BlocksLight>,
    goes: crate::ground::Goes<'w>,
}
impl<'w> Movers<'w> {
    pub fn of(world: &'w World) -> Self {
        let goes = crate::ground::Goes::of(world);
        Self { world, figures: world.reading(), movable: world.reading(), blocks: world.reading(), goes }
    }
    pub fn has(&self, entity: Entity) -> bool {
        std::iter::successors(Some(entity), |one| self.world.parent(*one)).any(|one| {
            self.figures.has(one) || self.movable.has(one) || self.blocks.has(one) || self.goes.goes(one, true)
        })
    }
}

/// Whether anything of a world is drawn from here.
pub fn has_scenery(world: &World) -> bool {
    world.first::<Terrain>().is_some() || grows(world) || world.first::<Decal>().is_some()
}

fn grows(world: &World) -> bool {
    world.first::<Scatter>().is_some() || world.first::<Grass>().is_some()
}

impl Scenery {
    pub(crate) fn opaque_ground(&self, scene: &Scene) -> impl Iterator<Item = NodeId> {
        self.lands.iter().flat_map(|land| land.nodes.iter().copied()).filter(move |&id| {
            scene.get(id).is_some_and(|n| n.layers == 1 && n.transform.basis == agentengine_core::Basis::IDENTITY)
        })
    }

    /// The terrain alone when grass and trees grow on the same entity.
    pub(crate) fn terrain_items(&self) -> impl Iterator<Item = usize> + '_ {
        self.lands.iter().map(|land| land.shell().owner)
    }

    /// Each visible scatter adds one item in order. The same entity may also have a ground mesh.
    pub(crate) fn scatter_items(&self) -> std::ops::Range<usize> {
        let start = self.woods.first().map_or(0, |wood| wood.owner);
        start..start + self.woods.len()
    }

    /// Instance groups and their owners, for a still copy of the canopy in the probe bake.
    pub(crate) fn scattered(&mut self) -> impl Iterator<Item = (Entity, NodeId)> + '_ {
        self.woods.iter_mut().filter_map(|wood| Some((wood.entity, (*wood.node())?)))
    }

    /// Share the terrain textures with ordinary meshes that request a bank.
    pub fn bank(
        &mut self,
        look: &TerrainLook,
        library: &Library,
        known: Option<&agentengine_render::Material>,
    ) -> agentengine_render::Material {
        self.grains.mesh(look, library, known)
    }

    /// Take over what has changed, see [`Stage::sync`](crate::stage::Stage::sync). `others` are nodes that decals on
    /// scenery leave out, with the boxes around them.
    pub fn sync(
        &mut self,
        now: &Now,
        scene: &mut Scene,
        items: &mut Vec<Item>,
        faults: &mut Vec<Fault>,
        others: &[(NodeId, Aabb)],
        exact: bool,
    ) {
        if !has_scenery(now.world) {
            self.clear(scene, now.has_land);
            return;
        }
        if now.world.first::<Terrain>().is_some() || grows(now.world) || !self.is_bare() {
            self.land(now, scene, items, faults, exact);
        }
        self.decals.sync(now, self.tick, scene, others);
        if exact && now.map.is_some() {
            // A tile coming into range can precede existing grass and trees. Preserve
            // their handles so that the next exact view reuses their resident data.
            let mut roots = Vec::new();
            self.every_node(|id| roots.push(id));
            if let Err(fault) = scene.order(&roots) {
                faults.push(fault);
            }
        } else if exact && !self.in_order(scene) {
            self.decals.nodes(&mut |node| _ = scene.remove(node));
            self.decals.forget_nodes();
            self.decals.sync(now, self.tick, scene, others);
        }
    }

    fn is_bare(&self) -> bool {
        self.lands.is_empty() && self.woods.is_empty() && self.meadows.is_empty()
    }

    fn land(&mut self, now: &Now, scene: &mut Scene, items: &mut Vec<Item>, faults: &mut Vec<Fault>, exact: bool) {
        let wind = now.world.first::<Wind>().map_or_else(Wind::default, |(_, wind)| *wind);
        let (side, ahead) = f64::from(wind.toward).to_radians().sin_cos();
        let strength = f64::from(wind.strength);
        self.wind = Vec4::new((side * strength) as f32, (-ahead * strength) as f32, wind.gusts, 0.);
        let grounds = now.library.land().grounds(now.world, now.library);
        let start = items.len();
        self.all(now, &grounds, scene, items, faults);
        if exact && now.map.is_none() && !self.in_order(scene) {
            self.every_node(|node| _ = scene.remove(node));
            self.forget_nodes();
            // Terrain, grass and trees keep their indices into the complete list for later queries.
            items.truncate(start);
            self.all(now, &grounds, scene, items, faults);
        }
    }

    fn all(&mut self, now: &Now, grounds: &Grounds, scene: &mut Scene, items: &mut Vec<Item>, faults: &mut Vec<Fault>) {
        self.lands(now, grounds, scene, items);
        self.woods(now, grounds, scene, items, faults);
        self.meadows(now, grounds, scene, items);
    }

    fn lands(&mut self, now: &Now, grounds: &Grounds, scene: &mut Scene, items: &mut Vec<Item>) {
        let mut old = std::mem::take(&mut self.lands);
        self.maps.retain(|(hash, _)| grounds.0.iter().any(|ground| ground.hash == *hash));
        for ground in &grounds.0 {
            let maps = match self.maps.iter().find(|(hash, _)| *hash == ground.hash) {
                Some((_, known)) => known.clone(),
                None => {
                    let made = now
                        .map
                        .and_then(|map| crate::cell_jobs::terrain(map, ground.hash))
                        .unwrap_or_else(|| Arc::new(Maps::new(&ground.field)));
                    self.maps.push((ground.hash, made.clone()));
                    made
                }
            };
            if !now.shows(ground.entity) {
                continue;
            }
            // The bank selects the richer terrain shader and its height and surface maps.
            let mut look = now.world.get::<TerrainLook>(ground.entity).cloned().unwrap_or_default();
            crate::water::bank(now, ground, &mut look);
            let look = crate::materials::terrain_layers(look, now.library);
            let mut land = match old.iter().position(|land| land.fits(ground, &look, now)) {
                Some(known) => old.remove(known),
                None => Land::new(ground, look, maps, &mut self.grains, now),
            };
            land.sync(now, &ground.field, scene, items);
            let reflected = now.reflects(ground.entity);
            let mask = now.lamp_mask(ground.entity);
            let cell = now.cell(ground.entity);
            for &id in &land.nodes {
                scene.set_cell(id, cell.clone());
                scene.set_reflected(id, reflected);
                scene.set_lamp_mask(id, mask);
            }
            self.lands.push(land);
        }
        for land in old {
            land.nodes.iter().for_each(|node| _ = scene.remove(*node));
        }
    }

    fn woods(
        &mut self,
        now: &Now,
        grounds: &Grounds,
        scene: &mut Scene,
        items: &mut Vec<Item>,
        faults: &mut Vec<Fault>,
    ) {
        let mut old = std::mem::take(&mut self.woods);
        for (entity, scatter) in now.world.all::<Scatter>() {
            if !scatter.prefabs.is_empty() || !now.shows(entity) {
                continue;
            }
            // `problems` tells if there is no ground.
            let Some(grown) = now.library.land().things(now.world, entity, grounds, now.library) else { continue };
            let mut wood = match old.iter().position(|wood| wood.fits(entity, scatter, &grown, now)) {
                Some(known) => old.remove(known),
                None => Wood::new(entity, scatter, &grown, &old, now, faults),
            };
            wood.sync(now, scene, items, faults);
            if let Some(id) = *wood.node() {
                scene.set_cell(id, now.cell(entity));
                scene.set_reflected(id, now.reflects(entity));
                scene.set_lamp_mask(id, now.lamp_mask(entity));
            }
            self.woods.push(wood);
        }
        for mut wood in old {
            wood.node().take().into_iter().for_each(|node| _ = scene.remove(node));
        }
    }

    fn meadows(&mut self, now: &Now, grounds: &Grounds, scene: &mut Scene, items: &mut Vec<Item>) {
        let mut old = std::mem::take(&mut self.meadows);
        for (entity, grass) in now.world.all::<Grass>() {
            if !now.shows(entity) {
                continue;
            }
            let Some(grown) = now.library.land().cover(now.world, entity, grounds, now.library) else { continue };
            let ground = grown.terrain.and_then(|entity| grounds.of(entity));
            let colors = ground.map(|ground| {
                let named = now.world.get::<TerrainLook>(ground.entity).is_some_and(|look| look.ground.like.is_some());
                let [ground, ..] = now.look(ground.entity).layers();
                let picture = ground.texture.as_ref().filter(|_| named);
                let mean = picture.map_or(Color::WHITE, |file| now.library.mean(file));
                [ground.color, ground.second].map(|own| own * mean)
            });
            let mut meadow = match old.iter().position(|meadow| meadow.fits(entity, grass, &grown, colors)) {
                Some(known) => old.remove(known),
                None => {
                    let hash = ground.map(|ground| ground.hash);
                    let maps = self.maps.iter().find(|(own, _)| Some(*own) == hash).map(|(_, maps)| &**maps);
                    let plants = self.plants.get_or_insert_with(Plants::default);
                    Meadow::new(entity, grass, &grown, maps, colors, plants)
                }
            };
            let place = ground.map_or(grown.place, |ground| now.place(ground.entity));
            meadow.sync(place, scene);
            let reflected = now.reflects(entity);
            let mask = now.lamp_mask(entity);
            let cell = now.cell(entity);
            meadow.nodes(&mut |node| {
                scene.set_cell(node, cell.clone());
                scene.set_reflected(node, reflected);
                scene.set_lamp_mask(node, mask);
            });
            // Its ground tells more about where it is than the grass does.
            meadow.owner = items.len();
            items.push(Item::new(entity, place, meadow.bounds(), true));
            self.meadows.push(meadow);
        }
        for meadow in old {
            meadow.nodes(&mut |node| _ = scene.remove(node));
        }
        self.movers = if self.meadows.is_empty() { Vec::new() } else { grass::movers(now) };
    }

    #[cfg(not(feature = "packaged"))]
    pub(crate) fn nodes_of(&self, entity: Entity, visit: &mut dyn FnMut(NodeId)) {
        for land in self.lands.iter().filter(|land| land.entity == entity) {
            land.nodes.iter().copied().for_each(&mut *visit);
        }
        for wood in self.woods.iter().filter(|wood| wood.entity == entity) {
            if let Some(node) = wood.drawn() {
                visit(node);
            }
        }
        for meadow in self.meadows.iter().filter(|meadow| meadow.entity == entity) {
            meadow.nodes(visit);
        }
    }

    pub(crate) fn stones(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.woods.iter().filter(|wood| wood.soil.is_some()).filter_map(Wood::drawn)
    }

    fn every_node(&mut self, mut visit: impl FnMut(NodeId)) {
        self.lands.iter().flat_map(|land| &land.nodes).for_each(|node| visit(*node));
        self.woods.iter_mut().filter_map(|wood| *wood.node()).for_each(&mut visit);
        self.meadows.iter().for_each(|meadow| meadow.nodes(&mut visit));
        self.decals.nodes(&mut visit);
    }
    /// Whether the nodes lie in the scene as they would if all of them were new.
    fn in_order(&mut self, scene: &Scene) -> bool {
        let mut wanted = Vec::new();
        self.every_node(|node| wanted.push(node));
        let mut roots = scene.roots().iter();
        wanted.iter().all(|node| roots.any(|root| root == node))
    }
    /// The scene is a new one.
    pub fn forget_nodes(&mut self) {
        self.lands.iter_mut().for_each(|land| land.nodes.clear());
        self.woods.iter_mut().for_each(|wood| *wood.node() = None);
        self.meadows.iter_mut().for_each(Meadow::forget_nodes);
        self.decals.forget_nodes();
    }
    fn clear(&mut self, scene: &mut Scene, has_land: bool) {
        self.every_node(|node| _ = scene.remove(node));
        scene.again.clear();
        // A model can still use the bank's packed textures in a scene without a height field.
        let grains = if has_land { std::mem::take(&mut self.grains) } else { Grains::default() };
        *self = Self { grains, ..Self::default() };
    }

    /// Before each picture: how fine everything has to be for this eye.
    pub fn look(&mut self, eye: &Eye, size: [u32; 2], scene: &mut Scene) {
        let sight = Sight::new(eye, size);
        self.eye = eye.place.origin;
        self.lands.iter().for_each(|land| land.look(&sight));
        self.woods.iter().for_each(|wood| wood.look(self.eye, self.wind));
        self.meadows.iter_mut().for_each(|meadow| meadow.look(&sight, self.wind, &self.movers, scene));
    }

    pub fn shells<'a>(&'a self, near: Vec3, all: &mut Vec<Shell<'a>>) {
        all.extend(self.lands.iter().map(Land::shell));
        self.woods.iter().for_each(|wood| wood.shells(near, all));
    }
}
