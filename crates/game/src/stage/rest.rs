//! Which entities stand still. The stage has looked at them once and need not look again.
use super::{
    Animator, Fades, Flash, Hidden, Light, Look, Material, Mesh, NoReflection, Places, Sway, TerrainLook, Water,
};
#[cfg(feature = "physics")]
use crate::physics::{Body, Character};
use crate::{BlocksLight, LightChannels, Movable, places};
use agentengine_animation::Attached;
use agentengine_core::Vec3;
use agentengine_nav::Walker;
use agentengine_scene::{Map, Owners};
use agentengine_world::{Entity, Seen, Transform, World};

/// What one picture has for all entities together and decides how each of them looks. If one of it is different, the
/// stage looks at everything.
#[derive(Clone, PartialEq)]
pub(super) struct Around {
    /// In any order, but always in the same one.
    pub has: [bool; 7],
    pub water: Option<u64>,
    pub alone: Vec<Entity>,
    pub unseen: Option<[Entity; 2]>,
    pub thin: Option<[Entity; 2]>,
    /// Whom the camera follows, and the camera.
    pub follows: Option<[Entity; 2]>,
}

/// What the stage has to know of an entity that stands still, beside how it looks.
#[derive(Clone, Copy)]
pub(super) struct Resting {
    pub way: Way,
    pub holder: Option<(Entity, Fades)>,
}

/// How a thing fades that is between the eye and whom it follows.
#[derive(Clone, Copy)]
pub(super) enum Way {
    /// The ground, the camera, whom it follows and what they hold.
    Never,
    /// It has bones, or somebody here holds it who has. They go only with the floor below them.
    Somebody(Vec3),
    Thing,
}

/// What has changed since the last picture.
#[derive(Default)]
pub(super) struct Rest {
    seen: Vec<Seen>,
    places: places::Kept,
    owners: Option<Owners>,
    around: Option<Around>,
    camera: Option<Entity>,
    /// A bit for every place where something may be different.
    marks: Vec<u64>,
    /// Nobody knows what is different.
    all: bool,
}

impl Rest {
    /// Before the stage looks at the entities of a picture. `exact` looks at all.
    pub fn begin(&mut self, (world, map): (&World, Option<&Map>), places: &Places, around: Around, exact: bool) {
        let mut asking =
            Asking { world, seen: std::mem::take(&mut self.seen), next: 0, marks: &mut self.marks, all: exact };
        asking.marks.clear();
        asking.seen.resize(21, Seen::default());
        asking.all |= !places.goes_on(world, self.places, asking.seen[0]);
        // Everything that the stage reads of an entity, and what is above it can have most of it too.
        asking.about::<Transform>().about::<Mesh>().about::<Material>().about::<Look>().about::<Sway>();
        asking.about::<TerrainLook>().about::<Hidden>().about::<Flash>().about::<Fades>().about::<Water>();
        asking.about::<Light>().about::<LightChannels>().about::<BlocksLight>().about::<NoReflection>();
        asking.about::<Movable>().about::<Animator>().about::<Walker>().about::<Attached>();
        #[cfg(feature = "physics")]
        asking.about::<Body>().about::<Character>();
        let family = asking.next;
        let changes = world.family_changes(&mut asking.seen[family]);
        asking.take(changes);
        let Asking { seen, mut all, .. } = asking;
        self.seen = seen;
        // The camera knows more of the mouse than the world, and what hangs on it goes with it.
        let camera = places.camera.get().map(|(camera, _)| camera);
        for one in self.camera.into_iter().chain(camera) {
            self.mark(one.index());
        }
        if self.around.as_ref() != Some(&around) {
            (self.around, all) = (Some(around), true);
        }
        if !self.owners.as_ref().map_or(map.is_none(), |owners| map.is_some_and(|map| owners.are_of(map))) {
            (self.owners, all) = (map.map(Map::owners), true);
        }
        (self.places, self.camera, self.all) = (places.kept(), camera, all);
    }

    fn mark(&mut self, place: usize) {
        if self.marks.len() <= place / 64 {
            self.marks.resize(place / 64 + 1, 0);
        }
        self.marks[place / 64] |= 1 << (place % 64);
    }

    /// Neither it nor what it is attached to is different from the last picture.
    #[inline]
    pub fn is_same(&self, world: &World, entity: Entity) -> bool {
        let mut above = Some(entity);
        while let Some(one) = above {
            if self.all || self.marks.get(one.index() / 64).is_some_and(|bits| bits >> (one.index() % 64) & 1 > 0) {
                return false;
            }
            above = world.parent(one);
        }
        true
    }
}

struct Asking<'a> {
    world: &'a World,
    seen: Vec<Seen>,
    next: usize,
    marks: &'a mut Vec<u64>,
    all: bool,
}

impl Asking<'_> {
    fn about<T: agentengine_world::Component>(&mut self) -> &mut Self {
        let changes = self.world.changes::<T>(&mut self.seen[self.next]);
        self.next += 1;
        self.take(changes);
        self
    }
    fn take(&mut self, changes: Option<impl Iterator<Item = (usize, u64)>>) {
        let Some(changes) = changes else { return self.all = true };
        for (word, bits) in changes {
            if self.marks.len() <= word {
                self.marks.resize(word + 1, 0);
            }
            self.marks[word] |= bits;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Left, Stage};
    use super::*;
    use crate::library::Library;
    use crate::look::Weathering;
    use crate::probes::Probes;
    use crate::veil::Line;
    use agentengine_core::{Color, Quat, Transform3D, Vec2};
    use agentengine_land::Decal;
    use agentengine_reflect::Reflect;
    use agentengine_scene::{Cell, Scenes};
    use agentengine_world::{Component, MeshBuilder, MeshSource, Random, Types};

    #[derive(Clone, Debug, PartialEq, Reflect, Component)]
    struct Tower(f32);
    impl MeshSource for Tower {
        fn mesh(&self, mesh: &mut MeshBuilder) {
            mesh.cuboid(Vec3::ZERO, Vec3::new(1., self.0, 1.));
        }
    }

    /// Everything that the loop over the entities decides, and nothing that depends on the pictures before.
    fn told(stage: &mut Stage) -> String {
        let mut text = String::new();
        for item in &stage.items {
            text += &format!("{item:?}");
            let Some(Some(seen)) = stage.seen.get(item.entity.index()) else { continue };
            let flags = [seen.stationary, seen.weathering, seen.unseen, seen.fades, seen.stands, seen.moving];
            text += &format!(" {:?} {flags:?}", seen.cell);
            text += &format!(" {:?} {:?} {}", seen.contact, seen.lamp_mask, seen.apart);
            text += &format!(" {:?} {:?} {:?} {:?}\n", seen.look, seen.sway, seen.bank, seen.weather);
        }
        let mut groups: Vec<_> = stage.groups.iter().filter(|group| !group.owners.is_empty()).collect();
        groups.sort_by_key(|group| group.first);
        for group in groups {
            text += &format!("{:?} {:?} {:?} {:?}\n", group.first, group.key, group.owners, group.next);
        }
        for (key, veil) in &stage.veils {
            let Left { part, sieve } = veil.left;
            text += &format!("{key:?} {part} {sieve} {} {:?}\n", veil.owner, veil.place);
        }
        for (entity, node, light) in &stage.lights {
            text += &format!("{entity} {light:?} {}\n", stage.scene[*node].layers);
        }
        text + &format!("{:?} {:?} {:?}", stage.over, stage.gone, std::mem::take(&mut stage.mirrored))
    }

    /// Give it to one, or take it away.
    fn toggle<T: Component>(world: &mut World, one: Entity, component: T) {
        if world.remove::<T>(one).is_none() {
            world.insert(one, component);
        }
    }

    fn place(random: &mut Random) -> Transform {
        let mut any = |low, high| random.range(low, high) as f32;
        let position = Vec3::new(any(0., 32.), any(-1., 3.), any(0., 16.));
        // Without a scale, and no size is near a power of two: how round a thing is made follows from its size when the
        // stage has met it first.
        let rotation = Quat::from_axis_angle(Vec3::UP, any(-3., 3.).into());
        Transform { position, rotation, ..Transform::default() }
    }

    fn mesh(random: &mut Random) -> Mesh {
        let file = |name: &str| Mesh::Model { file: name.into(), part: String::new() };
        let all = [Mesh::cube(0.8), Mesh::cube(3.), Mesh::ball(0.3), file("gone.glb"), file("away.glb")];
        random.pick(&all).cloned().unwrap()
    }

    fn material(number: f32) -> Material {
        let weather = (number > 0.5).then_some(Weathering::Moss);
        Material { color: Color::rgb(number.into(), 0.5, 0.2), weather, ..Material::default() }
    }

    /// One change of one of everything that the stage reads.
    fn change(world: &mut World, random: &mut Random, what: i64) {
        let all: Vec<_> = world.entities().collect();
        let (one, two) = (*random.pick(&all).unwrap(), *random.pick(&all).unwrap());
        let number = random.unit() as f32;
        // What stands in water takes long to work out, so it does not stay.
        if let Some((water, _)) = world.first::<Water>() {
            world.remove::<Water>(water);
        }
        match what {
            0..=3 => _ = world.insert(one, place(random)),
            4 => _ = world.get_mut::<Transform>(one).map(|place| place.position.x += number),
            5 => _ = world.attach(one, Some(two)),
            6 => _ = world.attach(one, None),
            7 if all.len() > 30 => _ = world.despawn(one),
            8 | 9 => {
                let new = world.spawn_unnamed();
                world.with(new, place(random)).with(new, mesh(random));
            }
            10 => _ = world.insert(one, mesh(random)),
            11 => _ = world.remove::<Mesh>(one),
            12 => toggle(world, one, material(number)),
            13 => _ = world.get_mut::<Material>(one).map(|material| material.roughness = number),
            14 => toggle(world, one, Look { tint: Color::RED, ..Look::default() }),
            15 => toggle(world, one, Sway { amount: number, ..Sway::default() }),
            16 => toggle(world, one, TerrainLook::default()),
            17 => toggle(world, one, Hidden),
            18 => toggle(world, one, Flash { ticks: 9, ..Flash::default() }),
            19 => _ = world.get_mut::<Flash>(one).map(|flash| flash.passed += 1),
            20 => toggle(world, one, Fades { above: number > 0.3, crown: number > 0.7, ..Fades::default() }),
            21 => toggle(world, one, Light::lamp(Color::WHITE, number, 3.)),
            22 => toggle(world, one, LightChannels { mask: 3 }),
            23 => toggle(world, one, BlocksLight::default()),
            24 => toggle(world, one, NoReflection),
            25 => toggle(world, one, Movable),
            26 => toggle(world, one, Animator::playing("nobody", "run")),
            27 => toggle(world, one, Walker::default()),
            28 => toggle(world, one, Attached::default()),
            29 if number < 0.3 => _ = world.insert(one, Water { size: Vec2::ONE, ..Water::default() }),
            30 => toggle(world, one, Decal::default()),
            31 => toggle(world, one, Probes::default()),
            34 => toggle(world, one, Tower(3. * number + 0.1)),
            35 => _ = world.remove::<Mesh>(one).map(|_| world.insert(one, Tower(1.7))),
            36 => _ = world.get_mut::<Tower>(one).map(|tower| tower.0 += 0.3),
            #[cfg(feature = "physics")]
            32 => toggle(world, one, Body::default()),
            #[cfg(feature = "physics")]
            33 => toggle(world, one, Character::default()),
            _ => {}
        }
    }

    /// A picture from one side, with all that a game can ask for in it.
    fn view(stage: &mut Stage, world: &World, random: &mut Random) {
        let all: Vec<_> = world.entities().collect();
        let mut two = || [*random.pick(&all).unwrap(), *random.pick(&all).unwrap()];
        let (ends, others, alone) = (two(), two(), two());
        match random.whole(0, 12) {
            0 | 10 => stage.fading = None,
            // Mostly the camera and whom it follows are the same as before, and only the way between them is another.
            1..=3 | 7..=9 => {
                let feet = Vec3::new(random.range(4., 28.) as f32, 0., random.range(2., 14.) as f32);
                let line = Line { eye: feet + Vec3::new(3., 4., 6.), feet, radius: 0.4 };
                let same = stage.fading.map(|(_, ends)| ends).filter(|_| random.chance(0.8));
                stage.fading = Some((line, same.unwrap_or(ends)));
            }
            4 => stage.unseen = random.chance(0.3).then_some(others),
            5 => stage.thin = random.chance(0.5).then_some((others, random.unit() as f32)),
            6 => stage.alone = alone[..random.whole(0, 2) as usize].to_vec(),
            _ => {}
        }
    }

    /// A kept stage and a new one tell the same after each step, also if two look at the same world from two sides.
    #[test]
    fn what_rests_is_as_if_the_stage_had_looked() {
        let mut scene = String::new();
        (0..40).for_each(|i| scene += &format!("[entities.thing-{i}]\n"));
        let scenes = Scenes::from_texts([
            ("maps/test.toml".to_owned(), "cell = 16\nnear = 0\nahead = 0\ncells = \"row/*\"".to_owned()),
            ("scenes/row/0_0.toml".to_owned(), scene),
            ("scenes/row/1_0.toml".to_owned(), "[entities.far]\n".to_owned()),
        ]);
        let mut types = Types::new();
        agentengine_scene::map::types(&mut types);
        types.add_mesh::<Tower>();
        let library = Library::new(std::env::temp_dir().join("no such folder"));
        let (mut looked, mut rested) = (0, 0);
        for seed in 0..6 {
            let mut random = Random::new(seed);
            let mut map = scenes.map(&types, "test").unwrap();
            let owns = |map: &mut agentengine_scene::Map, step: u64| {
                (0..2).for_each(|x| _ = map.hold(Cell::Grid(x, 0)).unwrap());
                map.step(agentengine_core::Tick(step)).unwrap();
            };
            owns(&mut map, 0);
            let all: Vec<_> = map.world.entities().collect();
            for one in all {
                map.world.with(one, place(&mut random)).with(one, mesh(&mut random));
            }
            let (mut places, mut stages) = (Places::default(), [Stage::default(), Stage::default()]);
            let (mut sky, mut old, mut sample) = (crate::Sky::default(), map.world.clone(), None);
            for step in 0..100 {
                places.keep(Some(&map.world));
                let mut said = Vec::new();
                for _ in 0..random.whole(0, 3) {
                    let what = random.whole(0, 36);
                    said.push(what);
                    change(&mut map.world, &mut random, what);
                }
                let other = random.whole(0, 40);
                match other {
                    0 => old = map.world.clone(),
                    1 => map.world = old.clone(),
                    2 => places.forget(),
                    3 => places.cut(&map.world.entities().filter(|_| random.chance(0.5)).collect::<Vec<_>>()),
                    4 => sky.weathering = Some(random.chance(0.5)),
                    5 => sky.water_contact = Some(random.chance(0.5)),
                    6 => places = places.for_copy(),
                    #[cfg(not(feature = "packaged"))]
                    7 => {
                        places.shutter = map.world.entities().take(1).collect();
                        sample = places.sample(&[]);
                    }
                    #[cfg(not(feature = "packaged"))]
                    8 => _ = sample.as_ref().map(|sample| places.restore(sample, &mut Vec::new())),
                    9 => {
                        let camera = map.world.entities().nth(random.whole(0, 20) as usize);
                        let at = Transform3D { origin: Vec3::splat(random.unit() as f32), ..Transform3D::IDENTITY };
                        places.camera.set(camera.map(|camera| (camera, at)));
                    }
                    10 => places.camera.set(None),
                    // Whoever went into another cell belongs to that one.
                    11..=14 => owns(&mut map, step + 1),
                    _ => {}
                }
                let with = random.chance(0.97);
                for picture in 0..random.whole(0, 2) {
                    let weight = if random.chance(0.3) { 1. } else { random.unit() };
                    for stage in &mut stages {
                        if random.chance(0.3) {
                            view(stage, &map.world, &mut random);
                        }
                        let mut new = Stage::default();
                        (new.fading, new.unseen, new.thin) = (stage.fading, stage.unseen, stage.thin);
                        new.alone = stage.alone.clone();
                        let sync = |stage: &mut Stage| {
                            let around = (&map.world, &sky, with.then_some(&map), [true; 2]);
                            stage.sync_map(around, &places, weight, &[], &library, false);
                            told(stage)
                        };
                        let (kept, new) = (sync(stage), sync(&mut new));
                        looked += stage.looked;
                        rested += stage.items.len().saturating_sub(stage.looked);
                        if kept != new {
                            let differs = kept.lines().zip(new.lines()).find(|(kept, new)| kept != new);
                            panic!("seed {seed}, step {step}.{picture}, {said:?} and {other}: {differs:#?}");
                        }
                    }
                }
            }
        }
        assert!(rested * 2 > looked, "{rested} rested, and {looked} were looked at");
    }

    /// What the walk meets too seldom.
    #[test]
    fn the_rare_ways_to_look_different_are_noticed_too() {
        let mut types = Types::new();
        types.add_mesh::<Tower>();
        let mut world = World::with_types(types);
        let (one, pond) = (world.spawn("one"), world.spawn("pond"));
        world.with(one, Mesh::cube(0.8)).with(one, material(1.)).with(one, Transform::at(Vec3::UP));
        let library = Library::new(std::env::temp_dir().join("no such folder"));
        let sky = crate::Sky { water_contact: Some(false), ..crate::Sky::default() };
        let (mut kept, mut places) = (Stage::default(), Places::default());
        let mut same = |world: &World, places: &Places, note: &str| {
            let sync = |stage: &mut Stage| {
                stage.sync((world, &sky), places, 0.5, &[], &library, false);
                told(stage)
            };
            assert_eq!(sync(&mut kept), sync(&mut Stage::default()), "{note}");
            kept.looked
        };
        same(&world, &places, "new");
        assert_eq!(same(&world, &places, "at rest"), 0);
        // Moss grows near water.
        world.with(pond, Water::default());
        assert_eq!(same(&world, &places, "a pond"), 1);
        world.with(pond, Transform::at(Vec3::UP * 0.1));
        assert_eq!(same(&world, &places, "a higher pond"), 1);
        assert_eq!(same(&world, &places, "at rest again"), 0);
        // A tick that nobody sees moves it, and in the next one the game goes back to an older copy.
        let old = world.clone();
        world.get_mut::<Transform>(one).unwrap().position.x = 4.;
        places.keep(Some(&world));
        world = old;
        same(&world, &places, "an older copy");
        places.keep(Some(&world));
        same(&world, &places, "as it was");
        same(&world, &places, "at rest for the third time");
        // A component describes it in place of its mesh, but not in the same picture.
        world.remove::<Mesh>(one);
        same(&world, &places, "without a mesh");
        world.with(one, Tower(5.));
        same(&world, &places, "a tower");
    }

    #[test]
    fn only_what_changes_and_what_is_below_it_is_looked_at() {
        let library = Library::new(std::env::temp_dir().join("no such folder"));
        let mut world = World::new();
        let all: Vec<_> = (0..300).map(|_| world.spawn_unnamed()).collect();
        for (i, one) in all.iter().enumerate() {
            world.with(*one, Transform::at(Vec3::new(i as f32, 0., 0.))).with(*one, Mesh::cube(1.));
        }
        world.attach(all[9], Some(all[200])).unwrap();
        world.insert(all[299], TerrainLook::default());
        let (mut stage, mut places) = (Stage::default(), Places::default());
        let mut looks = |world: &World, places: &Places| {
            stage.sync((world, &crate::Sky::default()), places, 0.5, &[], &library, false);
            assert_eq!(stage.items.len(), 300);
            stage.looked
        };
        assert_eq!([looks(&world, &places), looks(&world, &places)], [300, 0]);
        places.keep(Some(&world));
        world.get_mut::<Transform>(all[200]).unwrap().position.y = 1.;
        assert_eq!(looks(&world, &places), 2);
        // It is still on its way in each picture before the next tick.
        assert_eq!(looks(&world, &places), 2);
        places.keep(Some(&world));
        // In the first picture it arrives, and in the second it is where it was before.
        assert_eq!([(); 3].map(|()| looks(&world, &places)), [2, 2, 0]);
        places.camera.set(Some((all[5], Transform3D::IDENTITY)));
        assert_eq!([looks(&world, &places), looks(&world, &places)], [1, 1]);
        // The walk above has none with a bank, which takes long to paint.
        places.camera.set(None);
        world.insert(all[0], TerrainLook::default());
        assert_eq!([(); 3].map(|()| looks(&world, &places)), [2, 1, 0]);
        // It is told in every picture that a thing is inside out.
        world.get_mut::<Transform>(all[7]).unwrap().scale.x = -1.;
        assert_eq!([looks(&world, &places), looks(&world, &places)], [1, 1]);
    }
}
