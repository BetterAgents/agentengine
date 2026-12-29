//! What mods add for good, and names that stand for more than they say.
use super::*;
use agentengine_reflect::held;
use agentengine_sprite::{Cells, Frames};

#[derive(Clone, Reflect, Component)]
struct Glow {
    power: f32,
    #[reflect(transient, default)]
    heat: f32,
}
#[derive(Clone, Default, Reflect, Component)]
#[reflect(default)]
struct Sign {
    size: f32,
    text: String,
    pages: Vec<u32>,
    cells: Cells,
    frames: Frames,
}
#[derive(Clone, Default, Reflect)]
#[reflect(default)]
struct Node {
    left: Option<Box<Node>>,
    right: Option<Box<Node>>,
}
#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    lists: BTreeMap<String, Vec<f32>>,
    tree: Node,
}
#[derive(Clone, Reflect)]
enum Order {
    Say(String),
    Show(Frames),
    Clear,
}
impl Game for Yard {
    const NAME: &str = "town";
    type Command = Order;
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["**"],
            sends: &["*"],
            does: &["write:world/**", "write:world/*/parent", "write:lists/**", "spawn:*", "remove:*", "tell"],
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        types.add::<Glow>();
        types.add::<Sign>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        for name in ["hall", "gate"] {
            let one = world.spawn(name);
            world.insert(one, Glow { power: 1., heat: 0. });
            world.insert(one, Sign::default());
        }
        Ok(Self { world, lists: BTreeMap::new(), tree: Node::default() })
    }
    fn step(&mut self, step: &mut Step<Order>) {
        for order in step.commands {
            if let Order::Clear = order {
                let own = |world: &World, one: &Entity| world.name(*one).is_some_and(|name| name.starts_with("lamps:"));
                let all: Vec<Entity> = self.world.entities().filter(|one| own(&self.world, one)).collect();
                all.into_iter().for_each(|one| _ = self.world.despawn(one));
            }
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// A yard with one mod, which has at most this much in its store.
fn yard(wants: &str, acts: Value, store: i64) -> (TempDir, Play<Yard>) {
    let root = tempfile::tempdir().unwrap();
    let prefabs = root.path().join("assets/prefabs");
    fs::create_dir_all(&prefabs).unwrap();
    fs::write(prefabs.join("fly.toml"), "spawned = true\nglow.power = 2").unwrap();
    fs::write(prefabs.join("nest.toml"), "spawned = true\nglow.power = 2\n[parts.egg]\nglow.power = 1").unwrap();
    fs::write(prefabs.join("poster.toml"), format!("spawned = true\nsign.text = '{}'", "x".repeat(4 << 20))).unwrap();
    install(root.path(), "lamps", wants, &fixed(acts, json!(1)));
    let mut play =
        Play::<Yard>::with_mods(root.path(), 1, None, &Selection { active: vec![Choice::with_code("lamps")] });
    if let Ok(play) = &mut play {
        let session = &mut play.host.session;
        let base = session.base().clone();
        let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, &base).0;
        runner.mods.iter_mut().for_each(|one| one.share.store = store);
        session.run_mods(&["lamps".to_owned()], Box::new(runner));
    }
    // A look at the files would bring the usual share back.
    (root, play.unwrap().still())
}
fn log(play: &Play<Yard>) -> String {
    play.log().iter().map(|line| &line[..line.floor_char_boundary(300)]).collect::<Vec<_>>().join("\n")
}

const MUCH: i64 = 4_000_000;
const FULL: &str = "it has added so much to the state";

#[test]
fn what_a_mod_adds_has_an_end_until_it_is_gone() {
    let acts = json!([["spawn", "fly", "fly", [0, 0, 0]], ["write", "world/hall/glow/power", 3], ["tell", "ready"]]);
    let (_root, mut play) = yard("does = ['spawn:fly', 'write:world/*/glow/power', 'tell']", acts, 2000);
    play.step(20);
    assert!(play.game().world.len() == 22 && !log(&play).contains(FULL), "{}", log(&play));
    play.step(200);
    let full = play.game().world.len();
    // 16 parts come back in each tick, and an entity takes about 70.
    assert!((60..90).contains(&full), "{full}");
    // It is no mistake, and what makes nothing larger goes on.
    let told = log(&play);
    assert!(told.contains(FULL) && !told.contains("disabled"), "{told}");
    play.set("world/hall/glow/power", 1.).unwrap();
    play.step(1);
    assert_eq!(play.get("world/hall/glow/power").unwrap(), 3.);
    // The game removes them, and the mod has its place again.
    play.send(Order::Clear);
    play.step(20);
    assert_eq!(play.game().world.len(), 21);
    play.check().unwrap();
}

#[test]
fn a_child_that_was_moved_away_still_counts() {
    let acts = json!([
        ["spawn", "nest", "nest", [0, 0, 0]],
        ["write", "world/lamps:nest.egg/parent", null],
        ["remove", "lamps:nest"],
    ]);
    let (_root, mut play) = yard("does = ['spawn:nest', 'write:world/*/parent', 'remove:*']", acts, 2000);
    for tick in 0..200 {
        play.step(1);
        let world = &mut play.game_mut().world;
        if let Some(egg) = world.find("lamps:nest.egg") {
            world.rename(egg, &format!("egg {tick}"));
        }
    }
    let left = play.game().world.len();
    assert!((20..120).contains(&left) && log(&play).contains(FULL), "{left}, {}", log(&play));
}

#[test]
fn lists_and_new_keys_take_from_the_store_and_shorter_ones_give_back() {
    let long = vec![7; 700];
    let wants = "does = ['write:world/*/sign/**', 'write:lists/**']";
    // The same again costs nothing.
    let acts = json!([["write", "world/hall/sign/pages", long], ["write", "lists/a", [1, 2]]]);
    let (_root, mut play) = yard(wants, acts, 1000);
    play.step(300);
    assert!(play.log().is_empty() && play.game().lists.len() == 1, "{}", log(&play));
    // A long one and a short one in each tick.
    let acts = json!([["write", "world/hall/sign/pages", long], ["write", "world/hall/sign/pages", []]]);
    let (_root, mut play) = yard(wants, acts, 1000);
    play.step(300);
    assert!(play.log().is_empty(), "{}", log(&play));
    // What the game had before gives nothing.
    let acts = json!([["write", "world/hall/sign/pages", []], ["write", "world/gate/sign/pages", long]]);
    let (_root, mut play) = yard(wants, acts, 1000);
    for _ in 0..300 {
        for name in ["hall", "gate"] {
            let one = play.game().world.find(name).unwrap();
            play.game_mut().world.get_mut::<Sign>(one).unwrap().pages = vec![1; if name == "hall" { 700 } else { 0 }];
        }
        play.step(1);
    }
    let gate = play.game().world.find("gate").unwrap();
    let pages = &play.game().world.get::<Sign>(gate).unwrap().pages;
    assert!(log(&play).contains(FULL) || pages.len() == 700, "{}", log(&play));
}

#[test]
fn a_long_text_is_neither_copied_nor_made_often() {
    let spawns = Value::Array(vec![json!(["spawn", "poster", "", [0, 0, 0]]); 7]);
    let (_root, mut play) = yard("does = ['spawn:poster']", spawns, MUCH);
    play.step(3);
    assert!(play.game().world.len() == 2 && log(&play).contains("too large for one tick"), "{}", log(&play));
    let small = Value::Array(vec![json!(["write", "world/hall/sign/size", 2]); 7]);
    let (_root, mut play) = yard("does = ['write:world/*/sign/**']", small, MUCH);
    let hall = play.game().world.find("hall").unwrap();
    // 4,096 parts are 256 KB, so one of these fits and a second does not.
    for (size, fits) in [(200_000, 1.), (300_000, 0.)] {
        play.game_mut().world.get_mut::<Sign>(hall).unwrap().text = "x".repeat(size);
        play.game_mut().world.get_mut::<Sign>(hall).unwrap().size = 0.;
        play.step(1);
        assert_eq!(play.game().world.get::<Sign>(hall).unwrap().size, fits * 2., "{size}");
    }
}

#[test]
fn a_transient_field_is_not_written_behind_a_star() {
    for (right, act) in [
        ("world/*/glow/*", json!(["write", "world/hall/glow/heat", 7])),
        ("world/*/glow/**", json!(["write", "world/hall/glow/heat", 7])),
        ("world/*/glow", json!(["write", "world/hall/glow", {"power": 1, "heat": 7}])),
    ] {
        let (_root, mut play) = yard(&format!("does = ['write:{right}']"), json!([act]), MUCH);
        play.step(1);
        assert_eq!(play.get("world/hall/glow/heat").unwrap(), 0., "{right}");
        assert!(log(&play).contains("has no `heat`"), "{}", log(&play));
    }
}

#[test]
fn an_entity_with_a_name_has_no_other_one_for_a_mod() {
    for (right, act) in [
        ("remove:#*", json!(["remove", "#0"])),
        ("remove:0*", json!(["remove", "0v0"])),
        ("write:world/#*/glow/power", json!(["write", "world/#0/glow/power", 4])),
        ("write:world/0*/glow/power", json!(["write", "world/0v0/glow/power", 4])),
    ] {
        let (_root, mut play) = yard(&format!("does = ['{right}']"), json!([act]), MUCH);
        play.step(1);
        assert_eq!(play.get("world/hall/glow/power").unwrap(), 1., "{right}");
        assert!(log(&play).contains("there is no entity"), "{}", log(&play));
    }
    // One without a name is still found.
    let (_root, mut play) = yard("does = ['remove:#*']", json!([["remove", "#2"]]), MUCH);
    play.game_mut().world.spawn("");
    play.step(1);
    assert!(play.game().world.len() == 2 && play.log().is_empty(), "{}", log(&play));
}

#[test]
fn names_of_commands_and_rights_have_an_end() {
    let (_root, mut play) = yard("sends = ['*']", json!([["send", "a".repeat(600)], ["send", {"Say": "x"}]]), MUCH);
    play.step(1);
    let told = log(&play);
    assert!(told.contains("the name of a command has at most 512 bytes") && told.lines().count() == 1, "{told}");
    for (keys, fits) in [(15, true), (16, false), (200, false)] {
        let (_root, play) = yard(&format!("reads = ['tree{}']", "/*".repeat(keys)), json!([]), MUCH);
        assert_eq!(play.log().iter().all(|line| !line.contains("has more than 16 keys")), fits, "{}", log(&play));
    }
}

/// A short text can stand for much: it takes from the tick and from the store before anything is made of it.
#[test]
fn what_a_short_text_stands_for_has_to_have_room() {
    let wants = "does = ['write:world/*/sign/**']\nsends = ['*']";
    let long = "a".repeat(65);
    for (act, cause) in [
        (json!(["write", "world/hall/sign/cells", ["1000000*1"]]), "this takes"),
        (json!(["write", "world/hall/sign/cells", vec!["1 31*. ".repeat(40); 300]]), "this takes"),
        (json!(["write", "world/hall/sign/cells/2147483647,0", 1]), "too far away"),
        (json!(["write", "world/hall/sign/cells/3,3", long]), "at most 64 bytes"),
        (json!(["write", "world/hall/sign/frames", "0-100000"]), "this takes"),
        (json!(["write", "world/hall/sign", { "size": 1, "frames": "0-100000" }]), "this takes"),
        (json!(["send", { "Show": "0-100000" }]), "this takes"),
    ] {
        let (_root, mut play) = yard(wants, json!([act]), MUCH);
        play.step(1);
        let hall = play.game().world.find("hall").unwrap();
        let sign = play.game().world.get::<Sign>(hall).unwrap();
        assert!(sign.cells.is_empty() && sign.frames.0.is_empty() && sign.size == 0., "{act}");
        assert!(log(&play).contains(cause), "{act}: {}", log(&play));
        // Whoever computes it again does not know how much room there was.
        play.check().unwrap();
    }
    // One far cell makes the map as large as the way to it.
    let far = json!([["write", "world/hall/sign/cells/0,0", 1], ["write", "world/hall/sign/cells/900000,900000", 1]]);
    let (_root, mut play) = yard(wants, far, MUCH);
    play.step(1);
    let hall = play.game().world.find("hall").unwrap();
    assert_eq!(play.game().world.get::<Sign>(hall).unwrap().cells.count(), 1);
    assert!(log(&play).contains("this takes"), "{}", log(&play));
    // 4,096 parts are 256 KB. What is made of the first write leaves too little for the second.
    let cells = |x: i32| json!(["write", format!("world/{}/sign/cells", ["hall", "gate"][x as usize]), ["900*1"]]);
    let (_root, mut play) = yard(wants, json!([cells(0), cells(1)]), MUCH);
    play.step(1);
    let count = |name: &str| {
        let one = play.game().world.find(name).unwrap();
        play.game().world.get::<Sign>(one).unwrap().cells.count()
    };
    assert_eq!((count("hall"), count("gate")), (900, 0), "{}", log(&play));
}

#[test]
fn a_map_takes_its_memory_from_the_store() {
    let wants = "does = ['write:world/*/sign/**']";
    let acts = json!([["write", "world/hall/sign/cells", ["90*1"]], ["write", "world/hall/sign/size", 3]]);
    let (_root, mut play) = yard(wants, acts, 1000);
    play.step(1);
    let world = &play.game().world;
    let held = held(world, "hall/sign");
    assert!((3 * 80..3 * 80 + 20).contains(&held), "{held}");
    let left = |play: &mut Play<Yard>| play.host.session.state.mods_live().store(0);
    let before = left(&mut play);
    // The empty sign was there before.
    assert!((1000 - held as i64..1000 - 3 * 80 + 10).contains(&before), "{before}");
    // The same again takes nothing, and 16 come back in a tick.
    play.step(2);
    assert_eq!(left(&mut play), before + 32);
    assert!(play.log().is_empty(), "{}", log(&play));
    // With an empty store it makes no other map, and no mistake either.
    let acts = json!([["write", "world/hall/sign/cells/0,0", 1], ["write", "world/hall/sign/size", 3]]);
    let (_root, mut play) = yard(wants, acts, 0);
    play.step(1);
    let hall = play.game().world.find("hall").unwrap();
    let sign = play.game().world.get::<Sign>(hall).unwrap();
    assert!(sign.cells.is_empty() && sign.size == 3. && log(&play).contains(FULL), "{}", log(&play));
    play.check().unwrap();
}

/// A list of `{}` is short, and each stands for all its defaults. So the store ends up below nothing, but not without an
/// end.
#[test]
fn a_mod_that_owes_much_may_only_remove() {
    let many = |count: usize| json!(["write", "lists", { "a": vec![1; count] }]);
    let acts = json!([many(3000), ["write", "lists/a", [1]], ["remove", "gate"]]);
    let (_root, mut play) = yard("does = ['write:lists/**', 'remove:*']\nevery = 5", acts, 100);
    play.step(1);
    assert_eq!(play.game().world.len(), 2);
    play.host.session.state.mods_live().grew(0, Grown { now: 9000, path: "x".into(), ..Grown::default() });
    play.step(5);
    assert!(play.game().lists.is_empty() && play.game().world.len() == 1 && log(&play).contains(FULL));
}
