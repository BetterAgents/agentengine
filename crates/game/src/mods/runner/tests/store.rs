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
    Mark(Vec<Cells>),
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
    let play = yard_in(&root, store);
    (root, play)
}
/// The same for the mods in this folder.
fn yard_in(root: &TempDir, store: i64) -> Play<Yard> {
    let mut names: Vec<String> = fs::read_dir(root.path().join("mods"))
        .unwrap()
        .map(|one| one.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let active = names.iter().map(Choice::with_code).collect();
    let mut play = Play::<Yard>::with_mods(root.path(), 1, None, &Selection { active }).unwrap();
    let session = &mut play.host.session;
    let base = session.base().clone();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, &base).0;
    for one in &mut runner.mods {
        (one.share.store, one.store) = (store, store);
    }
    session.run_mods(&names, Box::new(runner));
    // A look at the files would bring the usual share back.
    play.still()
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
    let (_root, mut play) = yard("does = ['write:lists/**', 'remove:*']\nevery = 5", acts, -10_000);
    play.step(6);
    assert!(play.game().lists.is_empty() && play.game().world.len() == 1 && log(&play).contains(FULL));
}

/// 32 rows of 1,568 cells take nearly all that one mod may make in a tick.
fn wide(last: &str) -> Value {
    let mut rows = vec!["1568*1".to_owned(); 32];
    rows[31] += last;
    json!(rows)
}
fn cells_of(play: &Play<Yard>, name: &str) -> usize {
    let one = play.game().world.find(name).unwrap();
    play.game().world.get::<Sign>(one).unwrap().cells.count()
}

/// Whoever makes something pays for it, whatever comes of it.
#[test]
fn what_is_made_and_then_refused_is_paid() {
    let wants = "does = ['write:world/*/sign/**']\nsends = ['*']";
    let small = json!(["write", "world/gate/sign/cells", ["900*1"]]);
    let both = json!({ "cells": wide(""), "frames": "0-100000" });
    for (act, count, store) in [
        // The last tile of the map is wrong.
        (json!(["write", "world/hall/sign/cells", wide(" 0*1")]), 1, MUCH),
        // There is room for the map and not for the frames, also if it is the store that has less.
        (json!(["write", "world/hall/sign", both]), 1, MUCH),
        (json!(["write", "world/hall/sign", both]), 200, 4096),
        (json!(["send", { "Mark": [wide(" 0*1")] }]), 1, MUCH),
    ] {
        let mut acts = vec![act.clone(); count];
        acts.push(small.clone());
        let (_root, mut play) = yard(wants, Value::Array(acts), store);
        play.step(1);
        assert_eq!((cells_of(&play, "hall"), cells_of(&play, "gate")), (0, 0), "{act:.60}: {}", log(&play));
        play.check().unwrap();
    }
    let (_root, mut play) = yard(wants, json!([small]), MUCH);
    play.step(1);
    assert_eq!(cells_of(&play, "gate"), 900, "{}", log(&play));
}

/// The game takes a text away in each tick, as one does with orders. The mod owes only what is there.
#[test]
fn what_the_game_has_taken_away_is_no_debt() {
    let acts = json!([["write", "world/hall/sign/text", "x".repeat(6400)], ["write", "lists/a", vec![1; 100]]]);
    let (_root, mut play) = yard("does = ['write:world/*/sign/**', 'write:lists/**']", acts, 1000);
    for tick in 0..300 {
        play.step(1);
        let hall = play.game().world.find("hall").unwrap();
        let sign = play.game_mut().world.get_mut::<Sign>(hall).unwrap();
        assert_eq!(sign.text.len(), 6400, "tick {tick}: the store is empty, and nothing is there");
        sign.text.clear();
        assert_eq!(play.game_mut().lists.remove("a").map(|list| list.len()), Some(100), "tick {tick}");
    }
}

/// It wrote only once, so nothing but the look at what is still there can give it back.
#[test]
fn what_is_gone_comes_back_without_another_write() {
    let once = packed(json!([
        [["write", "world/hall/sign/text", "x".repeat(6400)], ["write", "lists/a", vec![1; 100]]],
        null
    ]));
    let never = packed(json!([[], null]));
    let tick = "global.get $n i32.eqz if i32.const 1 global.set $n REPLY0 return end REPLY1";
    let (root, _) = yard("does = ['write:world/*/sign/**', 'write:lists/**']", json!([]), MUCH);
    let wants = "does = ['write:world/*/sign/**', 'write:lists/**']";
    install(root.path(), "lamps", wants, &guest("", tick, "unreachable", &[once, never]));
    let mut play = yard_in(&root, 100_000);
    let left = |play: &mut Play<Yard>| play.host.session.state.mods_live().store(0);
    play.step(1);
    let before = left(&mut play);
    assert!((99_700..99_800).contains(&before), "{before}: {}", log(&play));
    let hall = play.game().world.find("hall").unwrap();
    play.game_mut().world.get_mut::<Sign>(hall).unwrap().text.truncate(640);
    play.game_mut().lists.clear();
    // The 16 of a tick would take longer.
    play.step(3);
    assert!((99_975..=100_000).contains(&left(&mut play)), "{}", left(&mut play));
}

/// One mod cannot empty the store of another.
#[test]
fn a_mod_does_not_pay_for_what_another_does() {
    let (root, _) = yard("", json!([]), MUCH);
    let wants = "does = ['write:world/*/sign/**']";
    let write = |text: String| fixed(json!([["write", "world/hall/sign/text", text]]), json!(1));
    install(root.path(), "lamps", wants, &write("x".repeat(6400)));
    install(root.path(), "moths", wants, &write(String::new()));
    let mut play = yard_in(&root, 2000);
    play.step(300);
    let live = play.host.session.state.mods_live();
    let left = [live.store(0), live.store(1)];
    assert!(left[0] > 1800 && left[1] == 2000, "{left:?}: {}", log(&play));
}

/// A short path must not make the engine write a whole map as text.
#[test]
fn nobody_goes_down_to_what_is_only_made_to_be_shown() {
    for part in ["rows/0", "rows", "at", "ro*"] {
        let (_root, mut play) = yard(&format!("reads = ['world/*/sign/cells/{part}']"), json!([]), MUCH);
        play.step(1);
        assert!(log(&play).contains("is not there by itself"), "{part}: {}", log(&play));
    }
    for (path, value, fits) in [("cells/rows", json!(["1"]), false), ("cells/0,0", json!(1), true)] {
        let act = json!([["write", format!("world/hall/sign/{path}"), value]]);
        let (_root, mut play) = yard("does = ['write:world/*/sign/**']", act, MUCH);
        play.step(1);
        assert_eq!(cells_of(&play, "hall"), usize::from(fits), "{}", log(&play));
        assert_eq!(log(&play).contains("is not there by itself"), !fits, "{}", log(&play));
    }
    // All of it is read by its price.
    let (_root, mut play) = yard("reads = ['world/*/sign/cells']", json!([]), MUCH);
    play.step(1);
    assert!(log(&play).is_empty(), "{}", log(&play));
}

/// Whoever asks where an entity is goes up all of its parents.
#[test]
fn a_mod_hangs_nothing_deep_down_and_pays_for_those_beside() {
    let row = |play: &mut Play<Yard>, count: usize| {
        let world = &mut play.game_mut().world;
        let mut end = world.find("hall").unwrap();
        for at in 1..count {
            let next = world.spawn(&if at + 1 == count { "end".to_owned() } else { String::new() });
            world.attach(next, Some(end)).unwrap();
            end = next;
        }
    };
    let hangs = |act: Value, count: usize, one: &str| {
        let (_root, mut play) = yard("does = ['write:world/*/parent']", json!([act]), MUCH);
        row(&mut play, count);
        play.step(1);
        let world = &play.game().world;
        (world.parent(world.find(one).unwrap()).is_some(), log(&play))
    };
    for (count, fits) in [(64, true), (65, false)] {
        // Below the last one, and all of them below another. The gate itself is one more.
        for (one, to, count) in [("gate", "end", count), ("hall", "gate", count)] {
            let (is_there, told) = hangs(json!(["write", format!("world/{one}/parent"), to]), count, one);
            assert_eq!(is_there, fits, "{one}: {count}, {told}");
            assert_eq!(told.contains("below each other"), !fits, "{told}");
        }
    }
    let there = json!(["write", "world/gate/parent", "hall"]);
    let back = json!(["write", "world/gate/parent", null]);
    let (_root, mut play) = yard("does = ['write:world/*/parent']", json!([there, back, there, back]), MUCH);
    let world = &mut play.game_mut().world;
    let hall = world.find("hall").unwrap();
    for _ in 0..200_000 {
        let one = world.spawn("");
        world.attach(one, Some(hall)).unwrap();
    }
    play.step(1);
    assert!(log(&play).contains("too large for one tick"), "{}", log(&play));
}

/// With a debt it still makes smaller what is there.
#[test]
fn a_mod_can_always_empty_what_it_has_written() {
    let wants = "does = ['write:world/*/sign/**']";
    for (store, act, goes) in [
        (-5, json!(["write", "world/hall/sign/text", "x".repeat(640)]), true),
        (-10_000, json!(["write", "world/hall/sign/text", ""]), true),
        (-10_000, json!(["write", "world/hall/sign/pages", []]), true),
        (-10_000, json!(["write", "world/hall/sign/size", 0]), true),
        (-10_000, json!(["write", "world/hall/sign/text", "x".repeat(640)]), false),
    ] {
        let (_root, mut play) = yard(wants, json!([act]), store);
        let hall = play.game().world.find("hall").unwrap();
        let sign = play.game_mut().world.get_mut::<Sign>(hall).unwrap();
        (sign.text, sign.pages, sign.size) = ("x".repeat(6400), vec![1; 100], 3.);
        play.step(1);
        assert_eq!(log(&play).contains(FULL), !goes, "{act:.60}: {}", log(&play));
    }
}

/// To look through all types takes long, so in some ticks that is done only for the first mistake of a mod.
#[test]
fn only_the_first_wrong_name_is_looked_for_everywhere() {
    let act = |name: &str| json!(["write", format!("world/hall/{name}"), 1]);
    let acts = json!([act("sign/power"), act("sign/heat"), act("glow/frames")]);
    let (_root, mut play) = yard("does = ['write:world/*/glow/**', 'write:world/*/sign/**']", acts, MUCH);
    play.step(5);
    let log = log(&play);
    assert_eq!((log.matches(" has no `").count(), log.matches("it is a field of").count()), (3, 1), "{log}");
}
