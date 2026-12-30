//! Terrain, what grows on it and decals, as a scene file asks for them.
use super::*;
use crate::land::{Decal, OnGround, Planted};
use crate::physics::Filter;

const VALE: &str = r##"
[entities.sky]
sky = { mood = "day" }
[entities.eye]
at = [0, 30, 60]
transform.rotation = [-28, 0, 0]
camera = {}
[entities.land]
terrain = { size = [96, 96], height = 14, width = 70, seed = 3, stamps = [
  { flatten = { at = [0, 0], radius = 6, height = 18, soft = 3 } },
  { path = { points = [[-40, 20], [0, 24], [40, 20]], width = 3 } },
] }
[entities.wood]
parent = "land"
scatter = { density = 1.2, seed = 2, limits = { clumps = 0.6, slope = [0, 25] } }
[entities.meadow]
parent = "land"
grass = { flowers = 1, density = 60 }
[entities.hut]
parent = "land"
scatter = { prefabs = ["post"], density = 0.05, seed = 8 }
[entities.player]
at = [0, 0, 24]
on_ground = {}
character = {}
animator = { model = "mannequin", graph = "person" }
[entities.start]
at = [-16, 0, 0]
clearing = { radius = 2 }
[entities.walker]
at = [-16, 0, 0]
on_ground = {}
character = {}
walker = { goal.entity = "flag", speed = 4 }
[entities.flag]
at = [16, 0, 0]
on_ground = {}
"##;

fn vale(more: &str) -> (tempfile::TempDir, Host<Parts>) {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", format!("{VALE}{more}"));
    write(folder.path(), "prefabs/post.toml", "spawned = true\nmesh.box.size = [0.3, 2, 0.3]\nsolid = {}\n");
    let host = host(folder.path());
    (folder, host)
}
fn at(world: &World, name: &str) -> Vec3 {
    world.global(world.find(name).unwrap()).origin
}

#[test]
fn preparing_collisions_never_advances_the_level() {
    let (_one, mut cold) = vale("");
    let (_two, mut ready) = vale("");
    let start = Start::new(7, None, &ready.session.state.base, &Default::default());
    start.prepare_collisions(&ready.session.state.game.world);
    assert_eq!(cold.session.hash(), ready.session.hash());
    for _ in 0..3 {
        step(&mut cold, 1);
        step(&mut ready, 1);
        assert_eq!(cold.session.hash(), ready.session.hash());
    }
    assert_eq!(faults(&ready), Vec::<String>::new());
}

#[test]
fn bodies_and_walkers_meet_the_land_that_is_drawn() {
    let (_folder, mut host) = vale("");
    step(&mut host, 2);
    assert_eq!(faults(&host), Vec::<String>::new());
    let base = host.session.state.base.clone();
    let game = &host.session.state.game;
    let grounds = base.library.land().grounds(&game.world, &base.library);
    let land = game.world.find("land").unwrap();
    let mut most: f32 = 0.;
    for i in 0..400 {
        let from = Vec3::new((i % 20) as f32 * 4.73 - 45., 60., (i / 20) as f32 * 4.61 - 44.);
        let filter = Filter::default();
        let hit = game.physics.ray(from, Vec3::DOWN, 100., &filter).unwrap();
        if hit.entity == land {
            most = most.max((hit.point.y - grounds.at(from).unwrap().at.y).abs());
        }
    }
    assert!(most < 2e-3, "{most} m between the physics and the picture");
    let player = at(&game.world, "player");
    assert!((player.y - grounds.at(player).unwrap().at.y).abs() < 0.05, "{player:?}");
    // The posts are entities that stand on it.
    let posts: Vec<Entity> = game.world.all::<Planted>().map(|(entity, _)| entity).collect();
    assert!(posts.iter().filter(|post| game.world.has::<Mesh>(**post)).count() > 1);

    // It goes around the walls of the plateau and not over them.
    let mut highest = f32::MIN;
    for _ in 0..900 {
        step(&mut host, 1);
        highest = highest.max(at(&host.session.state.game.world, "walker").y);
    }
    let end = at(&host.session.state.game.world, "walker");
    assert!((end - Vec3::new(16., end.y, 0.)).length() < 1.5 && highest < 15., "{end:?}, up to {highest}");

    // The same again, and from a saved moment.
    let replay = host.session.recorded().unwrap();
    assert!(agentengine_sim::check::<State<Parts>>(&replay).unwrap().difference.is_none());
    let saved = host.session.save();
    step(&mut host, 30);
    let hash = host.session.hash();
    host.session.load(&saved).unwrap();
    step(&mut host, 30);
    assert_eq!(host.session.hash(), hash);
}

#[test]
fn a_landscape_does_not_depend_on_earlier_pictures() {
    agentengine_testkit::at_night!();
    let (_folder, mut host) = vale("");
    step(&mut host, 5);
    let picture = host.take(&with(&[])).unwrap();
    keep(&picture, "land");
    let green = picture.rgba.chunks(4).filter(|p| p[1] > p[2].saturating_add(20) && p[1] >= p[0]).count();
    assert!(green > 30_000, "{green} green pixels");
    // Another land in between, then the first again.
    let set = |host: &mut Host<Parts>, seed: u32| {
        let world = &mut host.session.state.game.world;
        let land = world.find("land").unwrap();
        world.get_mut::<crate::land::Terrain>(land).unwrap().seed = seed;
        host.take(&with(&[])).unwrap()
    };
    assert!(differ(&set(&mut host, 9), &picture) > 10_000);
    assert_eq!(differ(&set(&mut host, 3), &picture), 0);
    assert_eq!(faults(&host), Vec::<String>::new());
    let low = Sight::Free { eye: Vec3::new(20., 0., 20.), target: Vec3::ZERO, fov: 60. };
    host.take(&Shot { sight: low, ..with(&[]) }).unwrap();
    assert!(faults(&host).iter().any(|fault| fault.contains("below the ground of `land`")), "{:?}", faults(&host));
    let hidden = "[entities.no]\nat = [500, 0, 0]\ngrass = { radius = 3 }\nhidden = {}\n";
    let (_other, mut other) = vale(hidden);
    step(&mut other, 5);
    assert_eq!(differ(&other.take(&with(&[])).unwrap(), &picture), 0);
}

const SIGNS: &str = r##"
[entities.sky]
sky = { mood = "day" }
[entities.eye]
at = [0, 6, 3]
transform.rotation = [-65, 0, 0]
camera = {}
[entities.floor]
at = [0, -0.5, 0]
mesh.box.size = [16, 1, 16]
material = { color = "#808080" }
[entities.figure]
at = [0, 0, 0]
animator = { model = "mannequin", graph = "person" }
[entities.sign]
at = [0, 0, 0]
decal = { shape = "circle", size = [4, 4], color = "#ff0000", glow = 1, depth = 3 }
"##;

#[test]
fn the_first_mark_and_puff_use_the_pipelines_of_the_opening_view() {
    let root = tempfile::tempdir().unwrap();
    let floor = SIGNS.split("[entities.figure]").next().unwrap();
    // A mover must separate from the ground when decals start to paint it.
    let scene = format!("{floor}\n[entities.crate]\nat = [2, 0.5, 0]\nmesh.box.size = [1,1,1]\nmovable = {{}}\n");
    write(root.path(), "scenes/main.toml", &scene);
    let shot = with(&[]);
    let mut empty = host(root.path());
    let plain = empty.take(&shot).unwrap();
    assert!(empty.painter().unwrap().effects.particles.is_none());
    write(root.path(), "decals/track.toml", "shape = \"circle\"\ncolor = \"#ff0000\"\nsize = [3, 3]\n");
    write(root.path(), "effects/grit.toml", "[emitters.grit]\nburst = 32\nlifetime = 2\nsize = 0.25\n");
    let mut host = host(root.path());
    host.painter().unwrap().effects.quick = true;
    let opening = host.take(&shot).unwrap();
    assert_eq!(differ(&plain, &opening), 0);
    let gpu = host.painter().unwrap().gpu.clone();
    let before = gpu.pipelines_made();
    let allocated = host.painter().unwrap().drawn()["view_allocations"].as_u64().unwrap();
    let world = &mut host.session.state.game.world;
    let mark = world.spawn("track");
    let decal = crate::ground::look("track", &crate::library::Library::new(root.path().into())).unwrap();
    world.with(mark, Transform::default()).with(mark, decal);
    step(&mut host, 1);
    let marked = host.take(&shot).unwrap();
    assert!(differ(&opening, &marked) > 100);
    assert_eq!(gpu.pipelines_made(), before);
    assert_eq!(host.painter().unwrap().drawn()["view_allocations"], allocated);
    host.session.state.game.world.despawn(mark);
    step(&mut host, 1);
    assert_eq!(differ(&opening, &host.take(&shot).unwrap()), 0);
    assert_eq!(host.painter().unwrap().drawn()["view_allocations"], allocated);
    let world = &mut host.session.state.game.world;
    let grit = world.spawn("grit");
    world.with(grit, Transform::at(Vec3::UP)).with(grit, Emitter::new("grit", 1));
    step(&mut host, 2);
    assert!(differ(&opening, &host.take(&shot).unwrap()) > 20);
    assert_eq!(gpu.pipelines_made(), before);
    assert_eq!(faults(&host), Vec::<String>::new());
}

#[test]
fn a_decal_paints_the_ground_and_not_the_figure_on_it() {
    agentengine_testkit::at_night!();
    let red = |picture: &Pixels| picture.rgba.chunks(4).filter(|p| p[0] > 180 && p[1] < 60 && p[2] < 60).count();
    let take = |scene: &str, name: &str| {
        let (_folder, mut host) = game(scene);
        step(&mut host, 5);
        let picture = host.take(&with(&[])).unwrap();
        keep(&picture, name);
        assert_eq!(faults(&host), Vec::<String>::new());
        red(&picture)
    };
    let alone = take(&SIGNS.replace("[entities.figure]\nat = [0, 0, 0]", "[entities.figure]\nat = [0, 0, 40]"), "sign");
    let below = take(SIGNS, "sign-figure");
    let over = take(&SIGNS.replace("depth = 3", "depth = 3, on = \"everything\", angle = 90"), "sign-everything");
    assert!(alone > 3000 && below < alone - 300, "{alone} alone, {below} around the figure");
    assert!(over > below + 200, "{over} with the figure");
}

#[test]
fn the_models_of_a_scatter_wear_other_colors() {
    let red = |look: &str| {
        let (_folder, mut host) = game(&format!(
            "[entities.eye]\nat = [0, 9, 0]\ntransform.rotation = [-90, 0, 0]\ncamera = {{}}\n\
             [entities.floor]\nmesh.plane.size = [12, 12]\n\
             [entities.crowd]\nparent = \"floor\"\n{look}\n\
             scatter = {{ models = [\"mannequin\"], density = 40, spacing = 1, solid = false }}\n"
        ));
        step(&mut host, 2);
        let picture = host.take(&with(&[])).unwrap();
        assert_eq!(faults(&host), Vec::<String>::new());
        picture.rgba.chunks(4).filter(|p| p[0] > 70 && u32::from(p[1]) * 3 < p[0].into()).count()
    };
    let (own, worn) = (red(""), red("look.tint = \"#ff0000\""));
    assert!(worn > own + 300, "{worn} red points, {own} without a look");
}

#[test]
fn what_is_wrong_with_the_land_is_told_with_a_way_out() {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "prefabs/post.toml", "mesh.box.size = [0.3, 2, 0.3]\n");
    write(folder.path(), "decals/paint.toml", "colr = \"red\"\n");
    write(
        folder.path(),
        "scenes/main.toml",
        "[entities.land]\nterrain = { size = [5000, 10], cell = 1 }\nscatter = {}\n\
         [entities.posts]\nparent = \"land\"\nscatter = { prefabs = [\"pots\"] }\n\
         [entities.lost]\nat = [0, 0, 900]\non_ground = {}\n\
         [entities.nowhere]\non_ground = {}\n\
         [entities.bare]\nat = [0, 0, 900]\ngrass = {}\n\
         [entities.wood]\nparent = \"land\"\nscatter = { density = 300, spacing = 0 }\n\
         [entities.hero]\nat = [0, 0, 0]\non_ground = {}\ncharacter = {}\nclearing = { of = [\"posts\"] }\n",
    );
    let mut host = host(folder.path());
    let told: Vec<String> =
        host.reload().iter().map(|fault| format!("{} {} {}", fault.file, fault.cause, fault.fix)).collect();
    for (what, fix) in [
        ("2048 cells", "cell = 2.44"),
        ("solid itself", "`parent`"),
        ("`pots`", "post"),
        ("`lost`", "terrain"),
        ("`nowhere`", "at = "),
        ("`bare`", "radius"),
        ("`hero` begins inside", "clearing"),
        ("`hero` moves", "stands still"),
        ("decals/paint.toml", "color"),
    ] {
        assert!(told.iter().any(|text| text.contains(what) && text.contains(fix)), "{what}: {told:#?}");
    }
    let about = |about: &str| crate::describe::describe::<Parts>(&host.session.state.base, about).unwrap();
    assert!(about("assets").contains("scorch") && about("scorch").contains("life = 20"));
    assert!(about("scatter").contains("clumps") && about("Step").contains("fn decal"));
    // The example of `describe land` is a scene that works.
    let text = about("land");
    let lines = text.lines().filter_map(|line| line.strip_prefix("    ")).collect::<Vec<_>>().join("\n");
    write(folder.path(), "scenes/main.toml", lines);
    let mut host = super::host(folder.path());
    let problems = host.reload();
    assert!(problems.iter().all(|fault| fault.file.contains("paint")), "{problems:?}");
    let world = host.session.world().unwrap();
    assert!(world.get::<OnGround>(world.find("player").unwrap()).is_some_and(|own| !own.done));
    let decal = about("decals");
    let own = &decal[..decal.find("Decal {").unwrap()];
    let own: String =
        own.lines().filter_map(|line| line.strip_prefix("    ")).map(|line| format!("{line}\n")).collect();
    let value: Value = agentengine_core::table::parse("paint.toml", &own).unwrap();
    let mut reader = agentengine_reflect::Reader::strict();
    assert!(Decal::from_value(&value, &mut reader).is_some() && reader.take_problems().is_empty());
}
