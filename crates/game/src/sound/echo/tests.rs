use super::*;
use crate::prelude::*;
use std::path::Path;

/// As in the example, whose scenes these tests use.
#[derive(Clone, Reflect)]
struct Chamber {
    world: World,
    physics: Physics,
}
impl Game for Chamber {
    const NAME: &str = "chamber";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("chamber")?, physics: Physics::new() })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.physics(&mut self.world, &mut self.physics);
    }
}

/// A game without the physics that the rays ask.
#[derive(Clone, Reflect)]
struct Words;
impl Game for Words {
    const NAME: &str = "words";
    type Command = ();
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self)
    }
    fn step(&mut self, _: &mut Step<()>) {}
}

fn example() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/echo/assets");
    for name in ["scenes/chamber.toml", "scenes/listen.toml", "echo/stone-room.echo"] {
        let to = folder.path().join("assets").join(name);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(from.join(name), to).unwrap();
    }
    folder
}

const AT: Vec3 = Vec3::new(0., 1.5, 3.);

fn ask(folder: &Path, scene: &str, at: Vec3, bake: Option<&str>) -> Result<Value> {
    ask_with(folder, scene, at, bake, |_| ())
}

fn ask_with(folder: &Path, scene: &str, at: Vec3, bake: Option<&str>, change: impl Fn(&mut World)) -> Result<Value> {
    let mut session = Session::<Chamber>::new(1, Some(scene), folder.to_owned())?;
    change(&mut session.state.game.world);
    measure(&mut session, at, bake, None)
}

/// It has physics once the square of the player has come, as a start with a streamed map.
#[derive(Clone, Reflect)]
struct Valley {
    map: Map,
    physics: Physics,
}
impl Game for Valley {
    const NAME: &str = "valley";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("valley")?, physics: Physics::new() })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, step: &mut Step<()>) {
        let world = &self.map.world;
        let feet = world.global(world.find("player").unwrap()).origin;
        if self.map.at(feet).is_none_or(|cell| self.map.is_live(&cell)) {
            step.physics(&mut self.map.world, &mut self.physics);
        }
    }
}

/// A flat world in pixels.
#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    physics: Physics2,
}
impl Game for Yard {
    const NAME: &str = "yard";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let camera = world.spawn("camera");
        world.with(camera, Transform2::default()).with(camera, Camera2 { height: 900., ..Camera2::default() });
        world.with(camera, Hearing::default());
        for (x, y) in [(-450., 0.), (450., 0.), (0., -450.), (0., 450.)] {
            let size = if x == 0. { Vec2::new(1000., 100.) } else { Vec2::new(100., 1000.) };
            let wall = world.spawn("wall");
            world.with(wall, Transform2::at(Vec2::new(x, y))).with(wall, Collider2::rect(size));
        }
        Ok(Self { world, physics: Physics2::with_unit(100.) })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.physics2(&mut self.world, &mut self.physics);
    }
}

#[test]
fn the_example_tells_its_echo_and_bakes_the_same_file_twice() -> Result<()> {
    let folder = example();
    let told = ask(folder.path(), "chamber", AT, None)?;
    assert_eq!((&told["size"], &told["open"]), (&json!([8., 4., 10.]), &json!(0.)));
    assert_eq!(told["tail"], "all around");
    // The floor is 1.5 m below, and its image 3 m.
    let first = &told["early"][0];
    assert_eq!((&first["ms"], &first["from"]), (&json!(8.7), &json!("below")));
    assert!(first["by"].as_str().unwrap().starts_with("slabs"), "{first}");
    assert!((-12. ..-9.5).contains(&first["db"].as_f64().unwrap()), "{first}");
    let hears = &told["hears"][0];
    assert_eq!((&hears["plays"], &hears["why"]), (&json!("scene"), &json!("`hearing.echo` is \"scene\"")));

    let files = ["one", "two"].map(|name| {
        let baked = ask(folder.path(), "chamber", AT, Some(name)).unwrap();
        assert!(baked["rays"].as_u64() > Some(20 * told["rays"].as_u64().unwrap()));
        let bytes = std::fs::read(folder.path().join(baked["file"].as_str().unwrap())).unwrap();
        assert_eq!(baked["bytes"], bytes.len());
        bytes
    });
    assert_eq!(files[0], files[1]);
    // The file of the example is of this scene, and a room there plays it.
    let library = Library::new(folder.path().to_owned());
    let [kept, new] = ["stone-room", "one"].map(|name| library.echo(name).unwrap().fit.decay[1]);
    assert!((kept / new - 1.).abs() < 0.05, "{kept} {new}");
    let hears = &ask(folder.path(), "listen", AT, None)?["hears"][0];
    assert_eq!((&hears["plays"], &hears["response"]), (&json!("baked"), &json!("stone-room")));
    assert_eq!(hears["why"], "the room `camera` names the response `stone-room`");
    Ok(())
}

#[test]
fn what_cannot_be_measured_or_written_says_what_to_do() -> Result<()> {
    let folder = example();
    let refused = |scene: &str, at: Vec3, bake: Option<&str>, parts: [&str; 2]| {
        let fault = ask(folder.path(), scene, at, bake).unwrap_err();
        assert!(fault.to_string().contains(parts[0]) && fault.fix.contains(parts[1]), "{fault}");
    };
    refused("chamber", Vec3::new(0., -0.1, 0.), None, ["inside `slabs", "above the floor"]);
    refused("chamber", Vec3::new(0., 1.5, 900.), None, ["nothing solid is within 120 m", "`solid = {}`"]);
    refused("chambr", AT, None, ["chambr", "`chamber`"]);
    std::fs::write(folder.path().join("assets/scenes/bare.toml"), "[entities.lamp]\nat = [0, 2, 0]\n")?;
    refused("bare", AT, None, ["nothing solid", "--scene"]);
    // A room asks for the name of the file alone, wherever below `echo` it lies.
    let echoes = folder.path().join("assets/echo");
    std::fs::create_dir(echoes.join("old"))?;
    for (file, name) in [("hall.wav", "hall"), ("old/church.wav", "church")] {
        std::fs::write(echoes.join(file), crate::sound::wav(48000, &[20000, 0, 900]))?;
        refused("chamber", AT, Some(name), [file, "another name"]);
        assert!(!echoes.join(name).with_extension("echo").exists());
    }
    refused("chamber", AT, Some("Stone-Room"), ["stone-room.echo", "--bake stone-room"]);
    assert_eq!(std::fs::read_dir(&echoes)?.count(), 3);

    std::fs::create_dir(folder.path().join("assets/acoustics"))?;
    std::fs::write(folder.path().join("assets/acoustics/absorption.toml"), "stone = [1, 1, 1, 1]")?;
    refused("chamber", AT, Some("silence"), ["swallow everything", "absorption.toml"]);
    assert!(!echoes.join("silence.echo").exists());

    let mut words = Session::<Words>::new(1, None, folder.path().to_owned())?;
    let fault = measure(&mut words, AT, None, None).unwrap_err();
    assert!(fault.cause.contains("no physics") && fault.fix.contains("Physics"), "{fault}");
    Ok(())
}

#[test]
fn a_map_is_measured_once_its_cells_have_come_and_never_without_them() -> Result<()> {
    let folder = example();
    let put = |path: &str, text: &str| {
        let path = folder.path().join("assets").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    put(
        "maps/valley.toml",
        "cell = 100\nnear = 1\nahead = 18\nalways = ['base']\ncells = 'row/*'\nbudget.entities = 2",
    );
    // The same chamber, in the middle of its square.
    let chamber = std::fs::read_to_string(folder.path().join("assets/scenes/chamber.toml"))?;
    let (_, walls) = chamber.split_once("[entities.slabs]").unwrap();
    let walls = walls.split("[entities.knocker]").next().unwrap();
    let walls = walls.replace("[[0, -0.1, 0], [0, 4.1, 0]]", "[[50, -0.1, 50], [50, 4.1, 50]]");
    let walls = walls.replace("[[-4.1, 2, 0], [4.1, 2, 0]]", "[[45.9, 2, 50], [54.1, 2, 50]]");
    let walls = walls.replace("[[0, 2, -5.1], [0, 2, 5.1]]", "[[50, 2, 44.9], [50, 2, 55.1]]");
    put("scenes/row/0_0.toml", &format!("[entities.slabs]{walls}"));
    // The square beside it, with a wall. Nobody asks for it, and a closed chamber does not need it.
    let ground =
        |x: f32| format!("[entities.ground{x}]\nat = [{x}, -0.5, 50]\nmesh.box.size = [100, 1, 100]\nsolid = {{}}\n");
    let wall = "[entities.wall]\nat = [120, 5, 50]\nmesh.box.size = [1, 10, 100]\nsolid = {}\n";
    put("scenes/row/1_0.toml", &(ground(150.) + wall));
    let ask = |player: f32, ticks| {
        put("scenes/base.toml", &format!("[entities.player]\nat = [{player}, 0, 50]\nanchor = {{}}"));
        let mut session = Session::<Valley>::new(1, None, folder.path().to_owned())?;
        measure(&mut session, Vec3::new(50., 1.5, 53.), Some("room"), ticks).map(|told| (told, session.tick.0))
    };
    let (told, ticks) = ask(40., None)?;
    assert_eq!((&told["size"], &told["missing"]), (&json!([8., 4., 10.]), &Value::Null));
    assert!((18..60).contains(&ticks), "{ticks}");
    assert_eq!(ask(40., Some(90))?.1, 90);
    let fault = ask(600., None).unwrap_err();
    assert!(fault.cause.contains("the cell `0_0`") && fault.fix.contains("--ticks"), "{fault}");

    // On open ground its wall is 25 m away. The other sides end the map.
    put("scenes/row/0_0.toml", &ground(50.));
    let ask = |player: f32, bake| {
        put("scenes/base.toml", &format!("[entities.player]\nat = [{player}, 0, 50]\nanchor = {{}}"));
        let mut session = Session::<Valley>::new(1, None, folder.path().to_owned())?;
        measure(&mut session, Vec3::new(95., 1.5, 50.), bake, None)
    };
    let told = ask(10., None)?;
    assert_eq!(told["missing"], json!(["1_0"]));
    let fault = ask(10., Some("gap")).unwrap_err();
    assert!(fault.cause.contains("1_0") && fault.fix.contains("assets/maps/valley.toml"), "{fault}");
    assert!(!folder.path().join("assets/echo/gap.echo").exists());
    let whole = ask(99.5, Some("whole"))?;
    assert_eq!(whole["missing"], Value::Null);
    assert!(whole["open"].as_f64() < told["open"].as_f64(), "{whole} {told}");
    std::fs::remove_file(folder.path().join("assets/scenes/row/1_0.toml"))?;
    assert_eq!(ask(10., Some("alone"))?["missing"], Value::Null);
    Ok(())
}

#[test]
fn a_flat_world_in_pixels_is_heard_as_in_a_picture_of_it() -> Result<()> {
    let folder = tempfile::tempdir().unwrap();
    let mut session = Session::<Yard>::new(1, None, folder.path().to_owned())?;
    let told = measure(&mut session, Vec3::new(20., 10., 0.), None, None)?;
    assert_eq!(told["size"], json!([8., 8., 0.]));
    let session: &Session<dyn AnyGame> = &session;
    let ear = Ear::Flat { center: Vec2::new(20., 10.), height: 900. };
    let heard = session.heard_from(ear, |around| Now::echo(around, &session.base().library));
    let hears = &told["hears"][0];
    assert_eq!(hears["plays"], "network", "{hears}");
    assert_eq!((&hears["size"], &hears["seconds"]), (&heard[0]["size"], &heard[0]["seconds"]));
    Ok(())
}

#[test]
fn a_place_under_ground_is_refused_and_one_in_a_car_is_not() -> Result<()> {
    use crate::physics::Shape;
    let folder = example();
    let heights = Shape::Heights { size: Vec2::splat(40.), columns: 3, heights: vec![20.; 9] };
    let hill = |world: &mut World| {
        let hill = world.spawn("hill");
        world.with(hill, Transform::default()).with(hill, Collider::from(heights.clone()));
    };
    let fault = ask_with(folder.path(), "chamber", Vec3::new(0., 18., 0.), None, hill).unwrap_err();
    assert!(fault.cause.contains("`hill`") && fault.fix.contains("A cave needs a ceiling of its own"), "{fault}");
    // The chamber below it has a roof of its own.
    assert_eq!(ask_with(folder.path(), "chamber", AT, None, hill)?["size"], json!([8., 4., 10.]));

    let car = |world: &mut World| {
        let car = world.spawn("car");
        world.with(car, Transform::at(AT)).with(car, Collider::cuboid(Vec3::new(2., 1.5, 4.)));
        world.with(car, Body::default());
    };
    let [without, within] =
        [ask(folder.path(), "chamber", AT, None)?, ask_with(folder.path(), "chamber", AT, None, car)?];
    assert_eq!((&within["size"], &within["early"]), (&without["size"], &without["early"]));
    Ok(())
}

/// The ways to the loops take all rays of the first picture.
#[test]
fn many_sounds_behind_walls_leave_the_room_to_a_later_picture() -> Result<()> {
    let folder = example();
    let loops = |world: &mut World| {
        let camera = world.find("camera").unwrap();
        world.with(camera, Hearing { doors: true, ..Hearing::default() });
        for i in 0..8 {
            let fire = world.spawn("fire");
            world.with(fire, Transform::at(Vec3::new(i as f32 * 2. - 7., 1.5, 12.)));
            world.with(fire, SoundSource { file: "fire".into(), repeat: true, ..SoundSource::default() });
        }
    };
    let told = ask_with(folder.path(), "chamber", AT, None, loops)?;
    assert_eq!(told["hears"][0]["room"], "measured", "{}", told["hears"]);

    // With so few rays every third picture has none left for the room, which stays all the same.
    for pictures in 58..=60 {
        let mut session = Session::<Chamber>::new(1, Some("chamber"), folder.path().to_owned())?;
        loops(&mut session.state.game.world);
        let world = &mut session.state.game.world;
        let camera = world.find("camera").unwrap();
        world.with(camera, Hearing { doors: true, rays: 16, ..Hearing::default() });
        session.step();
        let base = session.base();
        let heard = session.heard_from(Ear::Space(Transform3D { origin: AT, ..Transform3D::IDENTITY }), |around| {
            around.now.unwrap().settle(pictures, around, session.tick, &base.library);
            Now::echo(around, &base.library)
        });
        assert!(heard.iter().any(|one| one["room"] == "measured"), "{pictures}: {heard:?}");
    }
    Ok(())
}
