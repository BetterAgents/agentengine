//! What is shown has a place, also when its file says nothing of one.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Mesh {}
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Shape2 {}
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Emitter {}
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Sound {}
/// Of a game, and nothing flat.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
struct Phase2 {}

const LEVEL: &str = r#"
[entities.orb]
mesh = {}
parts.hat.mesh = {}
parts.smoke.emitter = {}
parts.rule.health = { now = 1 }

[entities.card]
parts.face.shape2 = {}
parts.glow.emitter = {}

[entities.rules]
health = { now = 1 }

[entities.music]
sound = {}
mesh = {}

[entities.taken]
prefab = "orb"
remove = ["transform"]

[entities.bare]
mesh = {}
remove = ["transform"]

[entities.there]
prefab = "orb"
at = [1, 2, 3]

[entities.boss]
prefab = "boss"
at = [1, 2, 3]

[entities.lurking]
prefab = "boss"

[entities.paper]
prefab = "orb"
at = [1, 2]

# Its wind is heard everywhere, and a place around it would change that.
[entities.radio]
mesh = {}
parts.wind.sound = {}

[entities.noisy]
prefab = "orb"
sound = {}
"#;

fn world(level: &str) -> (Scenes, World) {
    let scenes = more(&[
        ("scenes/level.toml", level),
        ("prefabs/orb.toml", "mesh = {}"),
        ("prefabs/boss.toml", "mesh = {}\nphase2 = {}"),
    ]);
    let mut types = types();
    types.add::<Mesh>().add::<Shape2>().add::<Emitter>().add::<Sound>().add::<Phase2>();
    let mut world = World::with_types(types);
    scenes.load(&mut world, "level").unwrap();
    (scenes, world)
}

#[test]
fn what_is_shown_has_a_place() {
    let (scenes, mut world) = world(LEVEL);
    let has = |world: &World, name: &str| {
        let entity = world.find(name).unwrap_or_else(|| panic!("no {name}"));
        (world.has::<Transform>(entity), world.has::<Transform2>(entity))
    };
    // An effect goes with what is around it.
    for name in ["orb", "orb.hat", "orb.smoke", "there", "boss", "lurking"] {
        assert_eq!(has(&world, name), (true, false), "{name}");
    }
    for name in ["card", "card.face", "card.glow", "paper"] {
        assert_eq!(has(&world, name), (false, true), "{name}");
    }
    for name in ["orb.rule", "rules", "music", "taken", "bare", "radio", "radio.wind", "noisy"] {
        assert_eq!(has(&world, name), (false, false), "{name}");
    }
    assert_eq!((place(&world, "orb"), place(&world, "there")), ([0.; 3], [1., 2., 3.]));
    // Nobody has to write it: the file of this world is the one that it came from.
    let text = scenes.to_text(&world, "level").unwrap().text;
    assert!(!text.contains("position") && text.contains("remove = [\"transform\"]"), "{text}");
    // So code that moves it finds it.
    let orb = world.find("orb").unwrap();
    world.get_mut::<Transform>(orb).unwrap().position.x = 4.;
    let text = scenes.to_text(&world, "level").unwrap().text;
    assert!(text.contains("at = [4, 0, 0]"), "{text}");
}

#[test]
fn a_shape_that_comes_later_gets_a_place_with_it() {
    let before = "[entities.orb]\nhealth = { now = 1 }\n";
    let (mut scenes, mut world) = world(before);
    let edits = Edits::new().write("scenes/level.toml", format!("{before}mesh = {{}}\n"));
    scenes.reload(&mut world, &edits).unwrap();
    assert_eq!(place(&world, "orb"), [0.; 3]);
}

#[test]
fn a_place_that_was_taken_away_stays_away_in_the_file() {
    let (scenes, mut world) = world("[entities.orb]\nmesh = {}\n");
    let same = scenes.to_text(&world, "level").unwrap().text;
    assert_eq!(same, "[entities.orb]\nmesh = {}\n");
    let orb = world.find("orb").unwrap();
    world.remove::<Transform>(orb);
    let text = scenes.to_text(&world, "level").unwrap().text;
    assert!(text.contains("remove = [\"transform\"]"), "{text}");
    let (_, world) = self::world(&text);
    assert!(!world.has::<Transform>(world.find("orb").unwrap()));
}

#[test]
fn who_spawns_it_says_where_and_in_which_world() {
    let (scenes, mut world) = world("");
    let has = |world: &World, entity| (world.has::<Transform>(entity), world.has::<Transform2>(entity));
    let plain = scenes.spawn(&mut world, "orb", "plain", ()).unwrap();
    assert_eq!(has(&world, plain), (true, false));
    let flat = scenes.spawn(&mut world, "orb", "flat", agentengine_core::Vec2::new(1., 2.)).unwrap();
    assert_eq!(has(&world, flat), (false, true));
    let table = serde_json::json!({"at": [1, 2]});
    let flat = scenes.spawn(&mut world, "orb", "table", table).unwrap();
    assert_eq!(has(&world, flat), (false, true));
}

#[test]
fn nothing_is_said_of_a_place_that_nobody_has_written() {
    // The game puts them somewhere. And the first place is no change of one that is given.
    let (scenes, world) = world(
        "[entities.a]\nmesh = {}\n[entities.b]\nmesh = {}\n\
         [entities.c]\nprefab = \"orb\"\nat = [1, 0, 0]\ntransform.rotation = [0, 0, 0]\n",
    );
    let told: Vec<String> = scenes.check(world.types()).iter().map(ToString::to_string).collect();
    assert!(told.iter().all(|one| one.contains("no scene or prefab uses this one")), "{told:?}");
}
