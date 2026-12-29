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
    measure(&mut Session::<Chamber>::new(1, Some(scene), folder.to_owned())?, at, bake)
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
    let wav = folder.path().join("assets/echo/hall.wav");
    std::fs::write(&wav, crate::sound::wav(48000, &[20000, 0, 900]))?;
    refused("chamber", AT, Some("hall"), ["hall.wav", "another name"]);
    assert!(!wav.with_extension("echo").exists());

    let mut words = Session::<Words>::new(1, None, folder.path().to_owned())?;
    let fault = measure(&mut words, AT, None).unwrap_err();
    assert!(fault.cause.contains("no physics") && fault.fix.contains("Physics"), "{fault}");
    Ok(())
}
