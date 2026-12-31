//! Meshes that a component describes, in a whole game.
use super::*;
use crate::made;
use crate::physics::{Collider, Shape};
use agentengine_world::{MeshBuilder, MeshSource};
use std::sync::atomic::{AtomicU32, Ordering};

/// So many storeys with a roof in a material of its own.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Tower {
    floors: u32,
    width: f32,
    /// What goes wrong.
    trouble: String,
}
impl MeshSource for Tower {
    fn mesh(&self, mesh: &mut MeshBuilder) {
        static CALLS: AtomicU32 = AtomicU32::new(0);
        let top = self.floors as f32 * 3.;
        match self.trouble.as_str() {
            "" => {}
            "empty" => return,
            "panic" => panic!("no such floor"),
            "wide" => {
                for i in 0..self.floors {
                    mesh.cuboid(Vec3::UP * f64::from(i), Vec3::ONE);
                }
                return;
            }
            "clock" => {
                let now = CALLS.fetch_add(1, Ordering::Relaxed) as f32;
                mesh.cuboid(Vec3::ZERO, Vec3::splat(1. + now));
            }
            "inside" => {
                let turned = Transform::default().scaled(Vec3::new(1., 1., 1.));
                let mut points: Vec<Vec3> = Vec::new();
                for x in [-1., 1.] {
                    for y in [-1., 1.] {
                        points.extend([-1., 1.].map(|z| Vec3::new(x, y, z)));
                    }
                }
                let faces = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]];
                mesh.at(turned);
                for [a, b, c, d] in faces {
                    mesh.quad(points[d], points[c], points[b], points[a]);
                }
                return;
            }
            other => {
                mesh.material(other);
            }
        }
        // Without a floor it is `0 / 0`.
        let share = top / (self.floors as f32);
        mesh.cuboid(Vec3::new(0., top / 2., 0.), Vec3::new(self.width, share * self.floors as f32, self.width));
        mesh.material("roof").cuboid(Vec3::new(0., top + 0.25, 0.), Vec3::new(self.width + 1., 0.5, self.width + 1.));
    }
}

/// Another one, for an entity that has two.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Blob {
    size: f32,
}
impl MeshSource for Blob {
    fn mesh(&self, mesh: &mut MeshBuilder) {
        mesh.cuboid(Vec3::ZERO, Vec3::splat(self.size));
    }
}

#[derive(Clone, Reflect)]
struct Town {
    world: World,
    physics: Physics,
    navigation: Navigation,
    /// Grow each tower by a floor in every tick.
    grows: bool,
    /// Take one away and put another one there in every tick.
    swaps: u32,
}
impl Game for Town {
    const NAME: &str = "town";
    type Command = ();
    fn types(types: &mut Types) {
        types.add_mesh::<Tower>().add_mesh::<Blob>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let world = start.load("main")?;
        Ok(Self { world, physics: Physics::new(), navigation: Navigation::default(), grows: false, swaps: 0 })
    }
    fn step(&mut self, step: &mut Step<()>) {
        if self.grows {
            self.world.each::<&mut Tower>(|_, tower| tower.floors = tower.floors % 200 + 1);
        }
        if self.swaps > 0 {
            self.swaps += 1;
            self.world.find("swap").map(|old| self.world.despawn(old));
            if self.swaps.is_multiple_of(2) {
                let one = self.world.spawn("swap");
                self.world.insert(one, Tower { floors: 1, width: 1. + self.swaps as f32 / 64., ..Tower::default() });
            }
        }
        step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

const TOWN: &str = r##"
[entities.sky]
sky = { mood = "day" }
[entities.eye]
at = [0, 14, 34]
transform.rotation = [-12, 0, 0]
camera = {}
[entities.ground]
at = [0, -0.5, 0]
mesh.box = { size = [80, 1, 80] }
solid = {}
[entities.left]
at = [-8, 0, 0]
tower = { floors = 3, width = 6 }
material.color = "#a5533c"
solid = {}
[entities.right]
at = [8, 0, 0]
tower = { floors = 3, width = 6 }
material.color = "#a5533c"
solid = {}
"##;

fn town(more: &str) -> (tempfile::TempDir, Host<Town>) {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", format!("{TOWN}{more}"));
    write(folder.path(), "materials/roof.toml", "color = \"#3355cc\"\n");
    let mut session = Session::new(1, None, folder.path().into()).unwrap();
    session.loud = true;
    (folder, Host::new(session))
}
fn run(host: &mut Host<Town>, ticks: u32) {
    (0..ticks).for_each(|_| host.session.step());
}
fn told(host: &Host<Town>) -> Vec<String> {
    let log = host.session.log(Tick(0)).into_iter();
    log.filter(|(_, event)| event["level"] != "info").map(|(_, event)| event.to_string()).collect()
}
fn game_of(host: &mut Host<Town>) -> &mut Town {
    &mut host.session.state.game
}
fn change(host: &mut Host<Town>, name: &str, edit: impl FnOnce(&mut Tower)) {
    let world = &mut game_of(host).world;
    let one = world.find(name).unwrap();
    edit(world.get_mut::<Tower>(one).unwrap());
}
/// How high something is that falls straight down here.
fn height(host: &Host<Town>, x: f32) -> f64 {
    let from = Vec3::new(x, 90., 0.);
    let hit = host.session.state.game.physics.ray(from, Vec3::new(0., -1., 0.), 100., &Filter::default());
    hit.map_or(f64::NAN, |hit| hit.point.y())
}

#[test]
fn equal_components_are_one_mesh_that_can_be_seen_and_touched() {
    let (_folder, mut host) = town("");
    run(&mut host, 1);
    assert_eq!((height(&host, -8.), height(&host, 8.), height(&host, 0.)), (9.5, 9.5, 0.));
    let picture = host.take(&with(&[])).unwrap();
    keep(&picture, "town");
    assert_eq!(told(&host), Vec::<String>::new());
    // The walls of both are one draw, and so are the roofs, each in its own color.
    let stage = &host.composer.stage;
    let sizes: Vec<usize> =
        stage.copies().into_iter().filter(|(form, _)| form.starts_with("Made")).map(|(_, n)| n).collect();
    assert_eq!(sizes, [2, 2]);
    let seen = host.inspect(&Shot::new([1280, 720]), 40).unwrap();
    let left = seen["entities"].as_array().unwrap().iter().find(|one| one["entity"] == "left").unwrap().clone();
    assert!(left["rect"][3].as_f64().unwrap() > 100., "{left}");
    // Those who ask for a size get that of the mesh.
    let game = &host.session.state.game;
    let library = &host.session.state.base.library;
    let one = made::mesh_of(&game.world, game.world.find("left").unwrap(), library).unwrap();
    let whole = crate::stage::box_of(&one, library);
    assert_eq!((whole.position, whole.size), (Vec3::new(-3.5, 0., -3.5), Vec3::new(7., 9.5, 7.)));
}

#[test]
fn a_changed_field_is_a_new_shape_in_the_same_tick_and_the_old_one_is_gone() {
    let (_folder, mut host) = town("");
    run(&mut host, 1);
    host.take(&with(&[])).unwrap();
    change(&mut host, "left", |tower| tower.floors = 5);
    run(&mut host, 1);
    assert_eq!((height(&host, -8.), height(&host, 8.)), (15.5, 9.5));
    let changed = host.take(&with(&[])).unwrap();
    let (_other, mut fresh) = town("");
    change(&mut fresh, "left", |tower| tower.floors = 5);
    run(&mut fresh, 2);
    assert_eq!(differ(&changed, &fresh.take(&with(&[])).unwrap()), 0, "a picture shows the state alone");

    // One that changes in every tick keeps nothing: neither groups, nor models of the physics, nor names.
    game_of(&mut host).grows = true;
    let mut most = [0; 2];
    for tick in 0..150 {
        run(&mut host, 1);
        if tick % 10 == 0 {
            host.take(&with(&[])).unwrap();
        }
        let stage = &host.composer.stage;
        most = [most[0].max(stage.copies().len()), most[1].max(stage.shapes())];
    }
    assert!(most[0] < 12 && most[1] < 12, "groups and meshes: {most:?}");
    let models = host.session.state.game.physics.model_names().count();
    assert_eq!(models, 2);
    assert_eq!(told(&host), Vec::<String>::new());
}

#[test]
fn a_mistake_is_told_once_and_shows_a_box_that_nobody_can_touch() {
    for (trouble, floors, cause) in
        [("panic", 3, "no such floor"), ("", 0, "cannot be drawn"), ("clock", 3, "another one each time")]
    {
        let (_folder, mut host) = town("");
        run(&mut host, 1);
        change(&mut host, "left", |tower| (tower.trouble, tower.floors) = (trouble.into(), floors));
        run(&mut host, 20);
        host.take(&with(&[])).unwrap();
        run(&mut host, 5);
        let told = told(&host);
        assert!(
            told.len() == 1 && told[0].contains(cause) && told[0].contains("Tower") | told[0].contains("tower"),
            "{told:?}"
        );
        let stands = trouble == "clock";
        assert_eq!(height(&host, -8.) > 0.5, stands, "{trouble}: never the last good one");
        assert_eq!(height(&host, 8.), 9.5);
        if !stands {
            let picture = host.take(&with(&[])).unwrap();
            keep(&picture, &format!("town-{floors}{trouble}"));
            assert!(host.composer.stage.copies().iter().any(|(form, _)| form == "Missing"));
            // It is repaired like anything else.
            change(&mut host, "left", |tower| (tower.trouble, tower.floors) = (String::new(), 2));
            run(&mut host, 1);
            assert_eq!(height(&host, -8.), 6.5);
        }
    }
}

#[test]
fn an_empty_mesh_is_no_mistake() {
    let (_folder, mut host) = town("");
    change(&mut host, "left", |tower| tower.trouble = "empty".into());
    run(&mut host, 2);
    host.take(&with(&[])).unwrap();
    assert_eq!(told(&host), Vec::<String>::new());
    assert_eq!(height(&host, -8.), 0.);
    let world = &host.session.state.game.world;
    assert!(!world.has::<Collider>(world.find("left").unwrap()));
}

#[test]
fn what_cannot_be_meant_is_told_with_a_way_out() {
    let both = "[entities.both]\nat = [0, 0, 9]\ntower = { floors = 1, width = 1 }\nmesh.ball.radius = 1\nsolid = {}\n";
    let two = "[entities.two]\nat = [0, 0, 5]\ntower = { floors = 1, width = 1 }\nblob = { size = 1 }\nsolid = {}\n";
    let room = "[entities.room]\nat = [0, 0, -9]\ntower = { floors = 1, width = 1, trouble = \"inside\" }\n";
    let wrong = "[entities.wrong]\nat = [0, 0, 14]\ntower = { floors = 1, width = 1, trouble = \"rof\" }\n";
    for (scene, cause, fix) in [
        (both, "`both` has two meshes, `mesh` and `tower`", "only `mesh` is used"),
        (two, "`two` has two meshes, `blob` and `tower`", "only `blob` is used"),
        (room, "`room` can only be seen from inside", "against the clock"),
        (wrong, "there is no material `rof`", "roof"),
    ] {
        let (_folder, mut host) = town(scene);
        run(&mut host, 3);
        host.take(&with(&[])).unwrap();
        run(&mut host, 30);
        let told = told(&host);
        assert!(told.len() == 1 && told[0].contains(cause) && told[0].contains(fix), "{told:?}");
    }
    // The own mesh is the one that counts.
    let (_folder, mut host) = town(both);
    run(&mut host, 1);
    let world = &host.session.state.game.world;
    let shape = &world.get::<Collider>(world.find("both").unwrap()).unwrap().shape;
    assert!(matches!(shape, Shape::Ball { .. }));
}

#[test]
fn with_a_body_it_falls_as_its_convex_hull() {
    let (_folder, mut host) =
        town("[entities.toy]\nat = [0, 4, 6]\ntower = { floors = 1, width = 1 }\nsolid = {}\nbody = {}\n");
    run(&mut host, 120);
    let world = &host.session.state.game.world;
    let toy = world.find("toy").unwrap();
    assert!(matches!(&world.get::<Collider>(toy).unwrap().shape, Shape::Model { hull: true, .. }));
    let y = world.global(toy).origin.y();
    assert!((-0.1..0.1).contains(&y), "it lies at {y}");
    assert_eq!(told(&host), Vec::<String>::new());
}

#[test]
fn the_same_state_comes_from_one_thread_and_from_many() {
    let scene: String = (0..40)
        .map(|i| {
            format!(
                "[entities.t{i}]\nat = [{}, 0, {}]\ntower = {{ floors = {}, width = 2 }}\nsolid = {{}}\n",
                i % 8 * 4 - 14,
                10 + i / 8 * 4,
                i + 1
            )
        })
        .collect();
    let play = || {
        let (_folder, mut host) = town(&scene);
        run(&mut host, 5);
        (host.session.hash(), height(&host, -14.))
    };
    let many = play();
    let alone = agentengine_core::jobs::alone(play);
    assert_eq!(many, alone);
}

#[test]
fn what_is_despawned_leaves_nothing() {
    let (_folder, mut host) = town("");
    game_of(&mut host).swaps = 1;
    let mut most = 0;
    for _ in 0..80 {
        run(&mut host, 1);
        host.take(&with(&[])).unwrap();
        most = most.max(host.composer.stage.shapes());
    }
    assert!(most < 12, "{most} meshes or groups");
}

#[test]
fn a_mistake_that_changes_in_every_tick_is_told_once_until_it_is_repaired() {
    let (_folder, mut host) = town("");
    change(&mut host, "left", |tower| tower.trouble = "panic".into());
    game_of(&mut host).grows = true;
    run(&mut host, 50);
    assert_eq!(told(&host).len(), 1);
    change(&mut host, "left", |tower| tower.trouble = String::new());
    run(&mut host, 2);
    change(&mut host, "left", |tower| tower.trouble = "panic".into());
    run(&mut host, 40);
    assert_eq!(told(&host).len(), 2);
}

#[test]
fn the_collider_of_an_earlier_mesh_does_not_stay() {
    for trouble in ["empty", "panic"] {
        let (_folder, mut host) = town("[entities.one]\nat = [0, 0, 0]\nmesh.box.size = [2, 4, 2]\nsolid = {}\n");
        run(&mut host, 2);
        assert_eq!(height(&host, 0.), 2.);
        let world = &mut game_of(&mut host).world;
        let one = world.find("one").unwrap();
        world.remove::<Mesh>(one);
        world.insert(one, Tower { floors: 1, width: 1., trouble: trouble.into() });
        run(&mut host, 1);
        assert_eq!(height(&host, 0.), 0., "{trouble}");
    }
}

#[test]
fn large_ones_that_nobody_has_any_more_are_forgotten_soon() {
    let (_folder, mut host) = town("");
    let mut most = 0;
    for floors in 5000..5020 {
        change(&mut host, "left", |tower| (tower.trouble, tower.floors) = ("wide".into(), floors));
        let game = &host.session.state.game;
        let library = &host.session.state.base.library;
        made::prepare(&game.world, library);
        most = most.max(library.made().triangles());
    }
    assert!((200_000..400_000).contains(&most), "{most} triangles are kept");
}

#[test]
fn a_worker_does_not_give_up_a_cell_because_of_two_meshes() {
    let (_folder, mut host) =
        town("[entities.both]\nat = [0, 0, 9]\ntower.floors = 1\nmesh.ball.radius = 1\nsolid = {}\n");
    let library = crate::library::Library::with(host.session.state.base.library.common());
    let world = &mut game_of(&mut host).world;
    made::fit(world, &library);
    assert_eq!((made::described(world, &library).len(), library.take_faults().len()), (2, 0));
    made::check(world, &library);
    assert_eq!(library.take_faults().len(), 1);
}
