use super::*;
use agentengine_core::{Color, Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_scene::{Origin, Scenes};
use agentengine_world::{Entity, Transform, Types, World};
use fixture::{Action, Fixture, Model};
use std::collections::BTreeSet;
use std::fs;

// Scene cannot depend on game or land. Register just the fields used here to check the actual scene
// reader, names, placement patterns, overrides and prefab expansion without a renderer.
#[derive(Clone, Reflect, Component)]
enum Mesh {
    Box { size: Vec3 },
    RoundedBox { size: Vec3, radius: f32 },
    Model { file: String },
    Plane { size: Vec2 },
    Ball { radius: f32 },
    Cylinder { radius: f32, height: f32 },
    Torus { radius: f32, thickness: f32 },
}
#[derive(Clone, Reflect, Component)]
struct Material {
    color: Color,
}
#[derive(Clone, Reflect, Component)]
struct Collider {
    shape: Shape,
}
#[derive(Clone, Reflect)]
enum Shape {
    Box { size: Vec3 },
}
#[derive(Clone, Reflect, Component)]
struct Solid {}
#[derive(Clone, Reflect, Component)]
struct Camera {
    fov: f32,
}
#[derive(Clone, Reflect, Component)]
struct Sky {
    mood: String,
}
#[derive(Clone, Reflect, Component)]
struct Terrain {
    kind: String,
    size: Vec2,
    cell: f32,
    height: f32,
    seed: u32,
    stamps: Vec<Stamp>,
}
#[derive(Clone, Reflect, Component)]
enum Stamp {
    Flatten { at: Option<Vec2>, size: Vec2, height: f32, soft: f32 },
    Path { points: Vec<Vec2>, width: f32 },
}
#[derive(Clone, Reflect, Component)]
struct Clearing {
    size: Vec2,
    soft: f32,
}
#[derive(Clone, Reflect)]
struct Limits {
    clumps: f32,
}
#[derive(Clone, Reflect, Component)]
struct Scatter {
    plant: String,
    seed: u32,
    density: f32,
    spacing: f32,
    limits: Limits,
}

fn types(map: bool) -> Types {
    let mut types = Types::new();
    agentengine_scene::types(&mut types);
    types.add::<Mesh>().add::<Material>().add::<Solid>().add::<Collider>().add::<Camera>().add::<Sky>();
    types.add::<Terrain>().add::<Stamp>().add::<Clearing>().add::<Scatter>();
    if map {
        agentengine_scene::map::types(&mut types);
    }
    types
}

#[test]
fn the_first_step_and_the_teleport_request_their_actual_cells() {
    use agentengine_core::Tick;
    for kind in [Kind::Plain, Kind::Town] {
        let fixture = generate(kind, 7, false);
        let scenes = Scenes::from_texts(&fixture.assets);
        let mut map = scenes.map(&types(true), kind.name()).unwrap();
        let player = map.world.find("player").unwrap();
        let jump = fixture.walk.iter().find(|leg| leg.action == Action::Teleport).unwrap();
        let mut tick = 0;
        for pose in [fixture.walk[0].pose(0), jump.pose(0), jump.pose(1)] {
            let cell = map.at(pose.position).unwrap();
            assert!(!map.is_live(&cell));
            *map.world.get_mut::<Transform>(player).unwrap() = pose;
            map.step(Tick(tick)).unwrap();
            let due = map.arrival(&cell).unwrap();
            assert!(due.0 >= tick + 45);
            while tick < due.0 {
                assert!(!map.is_live(&cell));
                tick += 1;
                map.step(Tick(tick)).unwrap();
            }
            assert!(map.is_live(&cell));
            assert!(map.live().count() < map.cells().count());
            tick += 1;
        }
    }
}

#[test]
fn same_seed_same_files_and_walk() {
    for kind in [Kind::Plain, Kind::Town] {
        let first = generate(kind, u64::MAX, false);
        let again = generate(kind, u64::MAX, false);
        let other = generate(kind, 0, false);
        assert!(first.assets == again.assets);
        let cells = format!("scenes/{}/", kind.name());
        assert!(first.assets.iter().any(|(path, text)| path.starts_with(&cells) && *text != other.assets[path]));
        assert_eq!(first.models, again.models);
        assert_eq!(first.walk, again.walk);
        assert_eq!(first.walk, other.walk);
    }
}

#[test]
fn plain_has_a_forest_in_each_cell_and_a_walk_across_four_kilometres() {
    let world = check_world(Kind::Plain, 40, 256);
    assert_eq!(world.all::<Terrain>().count(), 256);
    assert_eq!(world.all::<Scatter>().count(), 256);
    for (wood, _) in world.all::<Scatter>() {
        assert!(!world.has::<Terrain>(wood));
        assert!(world.has::<Terrain>(world.parent(wood).unwrap()));
    }
    for (entity, land) in world.all::<Terrain>() {
        let at = world.global(entity).origin;
        assert_eq!(land.size, Vec2::splat(250.));
        assert_eq!(land.kind, "hills");
        for v in [at.x, at.z] {
            assert_eq!(v.rem_euclid(250.), 125.);
            assert!(v.abs() <= 1875.);
        }
    }
}

#[test]
fn town_has_furnished_houses_and_two_static_models() {
    let world = check_world(Kind::Town, 60, 12);
    let models: BTreeSet<_> = world
        .all::<Mesh>()
        .filter_map(|(e, mesh)| {
            let Mesh::Model { file } = mesh else { return None };
            Some((world.name(e).unwrap(), file.as_str()))
        })
        .collect();
    assert_eq!(models, BTreeSet::from([("hall", Model::Hall.file()), ("scan", Model::Scan(7).file())]));
}

fn load(scenes: &Scenes, world: &mut World, scene: &str) -> Vec<Entity> {
    let loaded = scenes.load(world, scene).unwrap();
    assert!(loaded.renamed.is_empty(), "{scene}");
    loaded.entities
}

fn check_world(kind: Kind, houses: usize, cells: usize) -> World {
    let name = kind.name();
    let fixture = generate(kind, 7, false);
    let baseline = generate(kind, 7, true);
    assert_eq!(fixture.models, baseline.models);
    if kind == Kind::Town {
        assert_eq!(fixture.models, [Model::Hall, Model::Scan(7)]);
    } else {
        assert!(fixture.models.is_empty());
    }
    let map: toml::Table = fixture.assets[&format!("maps/{name}.toml")].parse().unwrap();
    let width = map["cell"].as_integer().unwrap() as f32;
    let always = map["always"][0].as_str().unwrap();
    let always_file = format!("scenes/{always}.toml");
    assert_eq!(map["cells"].as_str().unwrap(), format!("{name}/*"));
    assert_eq!(map["ahead"].as_integer(), Some(45));
    let near = map["near"].as_integer().unwrap() as f64;
    let jump = fixture.walk.iter().find(|leg| leg.action == Action::Teleport).unwrap();
    // The destination cell is beyond even the retention margin and a whole cell diagonal.
    assert!((jump.to - jump.from).length() > near + 64. + 1.5 * f64::from(width));
    assert_eq!(fixture.assets[&always_file], baseline.assets[&always_file].clone() + "anchor = {}\n");
    assert_eq!(fixture.assets.len(), baseline.assets.len() + 1);
    for (path, text) in &baseline.assets {
        if path != &always_file {
            assert_eq!(text, &fixture.assets[path], "{path}");
        }
    }
    let scenes = Scenes::from_texts(&fixture.assets);
    let mut streamed = World::with_types(types(true));
    assert_eq!(scenes.check(streamed.types()), []);
    let mut total = load(&scenes, &mut streamed, always).len();
    let prefix = format!("{name}/");
    let grid: Vec<_> = scenes.scenes().filter(|s| s.starts_with(&prefix)).collect();
    assert_eq!(grid.len(), cells);
    for scene in grid {
        let (x, z) = scene[prefix.len()..].split_once('_').unwrap();
        let cell = [x.parse::<i32>().unwrap(), z.parse::<i32>().unwrap()];
        let entities = load(&scenes, &mut streamed, scene);
        total += entities.len();
        for entity in entities {
            let p = streamed.global(entity).origin;
            let actual = [p.x, p.z].map(|v| (v / width).floor() as i32);
            assert_eq!(actual, cell, "{}", streamed.label(entity));
        }
    }
    let places = map["places"].as_table().unwrap();
    assert_eq!(places.len(), houses);
    for (room, place) in places {
        let door = streamed.find(place["doors"][0].as_str().unwrap()).unwrap();
        let threshold = streamed.global(door);
        let entities = load(&scenes, &mut streamed, place["scene"].as_str().unwrap());
        total += entities.len();
        assert_eq!(threshold, streamed.global(streamed.find(room).unwrap()));
        let mut furniture = [0, 0];
        for entity in entities.into_iter().filter(|&e| streamed.has::<Mesh>(e)) {
            let depth = threshold.origin.z - streamed.global(entity).origin.z;
            assert!((0.0..14.0).contains(&depth));
            furniture[usize::from(depth > 7.)] += 1;
        }
        assert!(furniture.into_iter().all(|n| n >= 40), "{room} {furniture:?}");
    }

    let mut all = World::with_types(types(false));
    let entities = load(&Scenes::from_texts(&baseline.assets), &mut all, &format!("{name}-all"));
    assert_eq!(entities.len(), total);
    for entity in entities {
        let label = all.name(entity).unwrap();
        let other = streamed.find(label).unwrap();
        assert_eq!(all.global(entity), streamed.global(other), "{label}");
    }
    let prefabs = |name| all.all::<Origin>().filter(|(_, o)| o.prefab.as_deref() == Some(name)).count();
    assert_eq!(prefabs("house"), houses);
    assert_eq!(prefabs("rooms"), houses);
    assert_eq!(all.all::<Camera>().count(), 1);
    if kind == Kind::Town {
        for (model, z) in [("hall", -28.), ("scan", 2.)] {
            let at = all.global(all.find(model).unwrap()).origin;
            let eye = at + Vec3::new(0., 1.6, z);
            assert!(fixture.walk.iter().any(|leg| leg.action == Action::Slow && leg.to == eye && leg.yaw == 0));
        }
    } else {
        assert!(fixture.walk.iter().any(|leg| leg.from.x > 1950. && leg.to.x < -1950.));
    }
    check_walk(&fixture, &all, name);
    all
}

fn check_walk(fixture: &Fixture, world: &World, name: &str) {
    let file: toml::Table = fixture.assets[&format!("walks/{name}.toml")].parse().unwrap();
    assert_eq!(file["hz"].as_integer(), Some(60));
    let legs = file["legs"].as_array().unwrap();
    assert_eq!(legs.len(), fixture.walk.len());
    let start_pose = fixture.walk[0].pose(0);
    let player = world.get::<Transform>(world.find("player").unwrap()).unwrap();
    let start = player.position;
    assert_eq!(file["start"][0].as_integer(), Some(start.x as i64));
    assert_eq!(file["start"][1].as_float().unwrap() as f32, start.y);
    assert_eq!(file["start"][2].as_integer(), Some(start.z as i64));
    assert!((start_pose.forward() - player.forward()).length() < 0.0001);
    assert!(fixture.walk.iter().any(|leg| leg.action == Action::Slow));
    assert!(fixture.walk.iter().any(|leg| leg.action == Action::Sprint));
    let mut at = start;
    let mut visited = BTreeSet::new();
    let mut exits = BTreeSet::new();
    let mut jumps = 0;
    // A continuous sweep along each axis-aligned leg, including the trip through the second room.
    let obstacles: Vec<_> = world
        .all::<Mesh>()
        .filter_map(|(e, mesh)| {
            let p = world.global(e).origin;
            let half = match *mesh {
                Mesh::Box { size } | Mesh::RoundedBox { size, .. } => size * 0.5,
                Mesh::Cylinder { radius, height } => Vec3::new(radius, height / 2., radius),
                Mesh::Ball { radius } => Vec3::splat(radius),
                Mesh::Torus { radius, thickness } => Vec3::splat(radius + thickness),
                Mesh::Plane { .. } | Mesh::Model { .. } => return None,
            };
            Some((e, p, half))
        })
        .chain(world.all::<Collider>().map(|(e, c)| {
            let Shape::Box { size } = c.shape;
            (e, world.global(e).origin, size * 0.5)
        }))
        .filter(|(_, p, half)| p.y + half.y > 0.05 && p.y - half.y < 1.85)
        .collect();
    for (leg, text) in fixture.walk.iter().zip(legs) {
        assert_eq!(leg.pose(0).position, at);
        assert_eq!(leg.pose(leg.ticks).position, leg.to);
        assert_eq!(text["action"].as_str(), Some(leg.action.name()));
        assert_eq!(text["ticks"].as_integer(), Some(i64::from(leg.ticks)));
        assert_eq!(text["yaw"].as_integer(), Some(i64::from(leg.yaw)));
        assert_eq!(text["to"][0].as_integer(), Some(leg.to.x as i64));
        assert_eq!(text["to"][1].as_float().unwrap() as f32, leg.to.y);
        assert_eq!(text["to"][2].as_integer(), Some(leg.to.z as i64));
        at = leg.to;
        let distance = (leg.to - leg.from).length();
        if leg.action == Action::Teleport {
            jumps += 1;
            assert_eq!(leg.ticks, 1);
            continue;
        }
        let speed = if leg.action == Action::Sprint { 12. } else { 2. };
        assert_eq!(distance * 60., speed * f64::from(leg.ticks));
        let forward = (leg.to - leg.from).normalized();
        assert!((leg.pose(1).forward() - forward).length() < 0.0001);
        for &(e, p, half) in &obstacles {
            let within = |a: f32, b: f32, v: f32, r: f32| v >= a.min(b) - r - 0.3 && v <= a.max(b) + r + 0.3;
            let hit = within(leg.from.x, at.x, p.x, half.x) && within(leg.from.z, at.z, p.z, half.z);
            assert!(!hit, "{leg:?} runs through {}", world.label(e));
        }
        if let Action::Enter(id) | Action::Exit(id) = leg.action {
            let door = text["door"].as_str().unwrap();
            assert_eq!(door, format!("house-{id}.door"));
            let p = world.global(world.find(door).unwrap()).origin;
            let (street, inside) = if leg.action == Action::Enter(id) {
                assert!(visited.insert(id));
                (leg.from, leg.to)
            } else {
                assert!(visited.contains(&id) && exits.insert(id));
                (leg.to, leg.from)
            };
            assert_eq!((street.x, inside.x), (p.x, p.x));
            assert!(street.z > p.z && inside.z < p.z - 7.);
        }
    }
    assert_eq!(jumps, 1);
    assert_eq!(visited.len(), 20);
    assert_eq!(visited, exits);
    assert_eq!(at, start);
    let last = fixture.walk.last().unwrap();
    assert_eq!(last.pose(last.ticks), start_pose);
}

#[test]
fn files_are_written_only_into_a_new_assets_folder() -> Result {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("assets");
    let fixture = generate(Kind::Plain, 1, false);
    fixture.write(&root)?;
    assert!(generate(Kind::Town, 2, true).write(&root).is_err());
    for (path, text) in fixture.assets {
        assert_eq!(fs::read_to_string(root.join(path))?, text);
    }
    Ok(())
}
