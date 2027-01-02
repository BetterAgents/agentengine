//! Decals in the scene of the renderer: all with the same look are copies of one box.
use super::Now;
use crate::library::Library;
use agentengine_core::{Aabb, Color, Transform3D, Vec2, Vec3, Vec4};
use agentengine_land::{Decal, Mark, Paints};
use agentengine_render::{self as render, Instance, MultiMesh, Node, NodeId, Scene, Shadow, Surface, Texture, params};

/// Before the dark corners, which have -1000, and all else that blends. First come decals on scenery, then once more
/// what must not have them, then the decals on everything.
const FIRST: i32 = -100_000;
const AGAIN: i32 = -50_000;
const LAST: i32 = -49_000;

params! {
    struct Sign("decal") {
        shape: u32 = 0,
        numbers: Vec4 = Vec4::ZERO,
        soft: f32 = 0.,
        roughness: f32 = 1.,
        glow: f32 = 0.,
        angle: f32 = 0.,
        bumpy: bool = false,
        picture: Texture = white,
        bumps: Texture = white,
    }
}

/// The number of a shape in `decal.wgsl`, and its numbers there.
fn numbers(shape: Mark) -> (u32, [f32; 4]) {
    match shape {
        Mark::Dot => (0, [0.; 4]),
        Mark::Circle => (1, [0.; 4]),
        Mark::Ring { width, fill } => (2, [width, fill, 0., 0.]),
        Mark::Sector { angle, inner, width, fill } => (3, [angle.to_radians() / 2., inner, width, fill]),
        Mark::Arrow { head, shaft } => (4, [head, shaft, 0., 0.]),
        Mark::Cross { width } => (5, [width, 0., 0., 0.]),
        Mark::Square { width, fill, gap } => (6, [width, fill, gap, 0.]),
        Mark::Splat { rough } => (7, [rough, 0., 0., 0.]),
        Mark::Scorch => (8, [0.; 4]),
        Mark::Hole => (9, [0.; 4]),
        Mark::Foot { right } => (10, [if right { 1. } else { -1. }, 0., 0., 0.]),
    }
}
const PICTURE: u32 = 11;

/// All that copies of one look share: a decal without its own color, size and time.
fn shared(decal: &Decal) -> Decal {
    let nothing = Decal::default();
    Decal {
        color: Some(Color::WHITE),
        size: Vec2::ONE,
        depth: 1.,
        life: 0.,
        fade: 0.,
        since: None,
        shape: if decal.picture.is_some() { nothing.shape } else { decal.shape },
        ..decal.clone()
    }
}

struct Look {
    own: Decal,
    material: render::Material,
    node: Option<NodeId>,
    /// What the node has.
    now: Vec<Instance>,
    priority: i32,
}

struct Group {
    own: Decal,
    next: Vec<Instance>,
    /// The first entity with it, for an order that follows from the state alone.
    first: usize,
}

#[derive(Default)]
pub struct Decals {
    cube: Option<render::Mesh>,
    looks: Vec<Look>,
    groups: Vec<Group>,
    library: u32,
    /// Around those that not everything takes.
    boxes: Vec<Aabb>,
}

fn cube() -> render::Mesh {
    let positions = (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) - Vec3::splat(0.5));
    let indices = vec![
        0, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1, 2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6, 4, 1, 5, 7, 1, 7, 3,
    ];
    let surface = Surface { positions: positions.collect(), indices, ..Surface::default() };
    render::Mesh::single(surface).expect("a box is a mesh")
}

fn sign(own: &Decal, library: &Library) -> Sign {
    let (shape, numbers) = numbers(own.shape);
    Sign {
        shape: if own.picture.is_some() { PICTURE } else { shape },
        numbers: Vec4::new(numbers[0], numbers[1], numbers[2], numbers[3]),
        soft: own.soft,
        roughness: own.roughness,
        glow: own.glow,
        angle: own.angle.to_radians().cos(),
        bumpy: own.normal.is_some(),
        picture: own.picture.as_ref().map_or(Texture::White, |file| library.texture(file)),
        bumps: own.normal.as_ref().map_or(Texture::White, |file| library.texture(file)),
    }
}

impl Decals {
    pub fn sync(&mut self, now: &Now, tick: f64, scene: &mut Scene, others: &[(NodeId, Aabb)]) {
        if self.library != now.library.version() {
            self.clear(scene);
            self.library = now.library.version();
        }
        let mut count = 0;
        self.boxes.clear();
        let mut all: Vec<_> = now.world.all::<Decal>().filter(|(entity, _)| now.shows(*entity)).collect();
        // Within one look the older ones lie below.
        all.sort_by_key(|(entity, decal)| (decal.since.unwrap_or(0), entity.index()));
        for (entity, decal) in all {
            let strength = decal.strength(tick) as f32;
            let place = now.place(entity);
            if strength <= 0. || !place.is_finite() || place.basis.determinant().abs() < 1e-12 {
                continue;
            }
            let own = shared(decal);
            let group = self.groups[..count].iter().position(|g| g.own == own).unwrap_or_else(|| {
                let at = count;
                count += 1;
                let first = entity.index();
                if let Some(group) = self.groups.get_mut(at) {
                    group.own = own;
                    group.first = first;
                    group.next.clear();
                } else {
                    self.groups.push(Group { own, next: Vec::new(), first });
                }
                at
            });
            let sides = Vec3::new(decal.size.x.max(1e-4), decal.depth.max(1e-4) * 2., decal.size.y.max(1e-4));
            let transform = Transform3D { basis: place.basis.scaled_local(sides), origin: place.origin };
            let scale = place.basis.get_scale();
            let mut hash = agentengine_reflect::StateHash::new();
            hash.word(entity.index() as u64);
            let chance = (hash.finish() % 1021) as f32 / 1021.;
            let custom = [sides.x * scale.x.abs(), sides.z * scale.z.abs(), sides.y, chance];
            let color = decal.paint();
            let color = color.with_alpha(f64::from(color.a * strength));
            self.groups[group].next.push(Instance { transform, color, custom });
            if decal.on == Paints::Scenery && !others.is_empty() {
                self.boxes.push(crate::stage::around(transform, Aabb::new(Vec3::splat(-0.5), Vec3::ONE)));
            }
        }
        self.groups.truncate(count);
        self.commit(scene, now.library);
        let touched = others.iter().filter(|(_, around)| self.boxes.iter().any(|own| own.intersects(*around)));
        scene.again.clear();
        scene.again.extend(touched.map(|(node, _)| (*node, AGAIN)));
    }

    fn commit(&mut self, scene: &mut Scene, library: &Library) {
        // A node belongs to a place in the drawing order. Assign the places
        // only after grouping, since the oldest mark need not be first.
        self.groups.sort_by_key(|g| (g.own.on != Paints::Scenery, g.own.priority, g.first));
        for look in self.looks.drain(self.groups.len().min(self.looks.len())..) {
            if let Some(node) = look.node {
                scene.remove(node);
            }
        }
        let cube = self.cube.get_or_insert_with(cube);
        for (i, group) in self.groups.iter_mut().enumerate() {
            let base = if group.own.on == Paints::Scenery { FIRST } else { LAST };
            let priority = base + (i as i32).min(40_000);
            if i == self.looks.len() {
                self.looks.push(Look {
                    own: group.own.clone(),
                    material: render::Material::new(sign(&group.own, library)),
                    node: None,
                    now: Vec::new(),
                    priority,
                });
            }
            let look = &mut self.looks[i];
            if look.own != group.own {
                look.material.set(sign(&group.own, library)).expect("a decal always uses Sign");
                look.own.clone_from(&group.own);
            }
            // The renderer has less to do while their number stays: the rest are boxes without a size.
            let nothing =
                Transform3D { basis: agentengine_core::Basis::from_scale(Vec3::ZERO), ..group.next[0].transform };
            let count = group.next.len().next_multiple_of(16);
            group.next.resize(count, Instance { transform: nothing, ..Instance::default() });
            match look.node {
                Some(node) => {
                    if look.priority != priority {
                        scene[node].priority = priority;
                    }
                    if look.now != group.next
                        && let render::Content::MultiMesh(own) = &mut scene[node].content
                    {
                        own.instances.clone_from(&group.next);
                    }
                }
                None => {
                    let content = MultiMesh::new(cube.clone(), group.next.clone());
                    let node = Node { priority, shadow: Shadow::Off, ..Node::from(content) };
                    look.node = Some(scene.add(node.material(look.material.clone())));
                }
            }
            look.priority = priority;
            look.now.clone_from(&group.next);
        }
    }

    pub fn nodes(&self, visit: &mut dyn FnMut(NodeId)) {
        self.looks.iter().filter_map(|look| look.node).for_each(visit);
    }
    pub fn forget_nodes(&mut self) {
        self.looks.iter_mut().for_each(|look| look.node = None);
    }
    pub fn clear(&mut self, scene: &mut Scene) {
        self.nodes(&mut |node| _ = scene.remove(node));
        self.looks.clear();
        self.groups.clear();
        scene.again.clear();
    }
}

#[test]
fn changing_the_shape_keeps_the_decal_and_its_place_in_the_picture() {
    use agentengine_world::World;
    let mut world = World::new();
    let a = world.spawn("left");
    let b = world.spawn("right");
    let library = Library::new(Default::default());
    let mut decals = Decals::default();
    let mut scene = Scene::new();
    let mut update = |world: &World, scene: &mut Scene| {
        let now = Now {
            world,
            map: None,
            sky: &crate::Sky::new(crate::Mood::Day),
            water: None,
            places: &Default::default(),
            weight: 1.,
            library: &library,
            hides: false,
            has_land: false,
            selective: false,
            channels: false,
        };
        decals.sync(&now, 0., scene, &[]);
    };
    let mut first = vec![];
    for (i, widths) in [[0.1, 0.2], [0.2, 0.3], [0.3, 0.2], [0.2, 0.2]].into_iter().enumerate() {
        for (entity, width) in [a, b].into_iter().zip(widths) {
            world.with(entity, Decal { shape: Mark::Cross { width }, ..Default::default() });
        }
        update(&world, &mut scene);
        let n = if i == 3 { 1 } else { 2 };
        assert_eq!(scene.roots().len(), n);
        if i == 0 {
            first = scene.roots().to_vec();
        }
        assert_eq!(scene.roots(), &first[..n]);
        for (j, id) in scene.roots().iter().enumerate() {
            let material = scene[*id].material_override.as_ref().unwrap();
            assert_eq!(material.get::<Sign>().unwrap().numbers.x, widths[j]);
            assert_eq!(scene[*id].priority, FIRST + j as i32);
        }
    }
    // The older mark expires while the remaining mark changes shape.
    // A new member then takes the earlier index during the next change.
    assert!(world.despawn(a));
    for (width, join) in [(0.4, false), (0.5, true)] {
        let decal = Decal { shape: Mark::Cross { width }, ..Default::default() };
        world.with(b, decal.clone());
        if join {
            let c = world.spawn("new");
            assert_eq!(c.index(), a.index());
            world.with(c, decal);
        }
        update(&world, &mut scene);
        assert_eq!(scene.roots(), &first[..1]);
        assert_eq!(scene[first[0]].material_override.as_ref().unwrap().get::<Sign>().unwrap().numbers.x, width);
    }
}

#[test]
fn a_change_to_an_older_decal_does_not_take_a_neighbours_material() {
    let mut world = agentengine_world::World::new();
    let mut decals = Decals::default();
    let mut scene = Scene::new();
    let library = Library::new(Default::default());
    let mut sync = |world: &agentengine_world::World, scene: &mut Scene| {
        let now = Now {
            world,
            map: None,
            sky: &crate::Sky::new(crate::Mood::Day),
            water: None,
            places: &Default::default(),
            weight: 1.,
            library: &library,
            hides: false,
            has_land: false,
            selective: false,
            channels: false,
        };
        decals.sync(&now, 30., scene, &[]);
    };
    let mark = |width, since| Decal { shape: Mark::Cross { width }, since, ..Default::default() };
    let b = world.spawn("static");
    let a = world.spawn("old");
    let c = world.spawn("younger");
    world.with(b, mark(0.5, Some(3))).with(a, mark(0.1, Some(1))).with(c, mark(0.1, Some(2)));
    sync(&world, &mut scene);
    let node = |scene: &Scene| scene.roots().iter().copied().find(|id| scene[*id].priority == FIRST).unwrap();
    let kept = node(&scene);
    let revision = |scene: &Scene| scene[kept].material_override.as_ref().unwrap().revision();
    let before = revision(&scene);
    world.despawn(a);
    world.with(c, mark(0.2, Some(2)));
    sync(&world, &mut scene);
    assert_eq!(node(&scene), kept);
    assert_eq!(revision(&scene), before);
    let x = world.spawn("new");
    world.with(x, mark(0.3, None));
    sync(&world, &mut scene);
    assert_eq!(node(&scene), kept);
    assert_eq!(revision(&scene), before);
}
