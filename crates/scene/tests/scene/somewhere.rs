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

[entities.there]
prefab = "orb"
at = [1, 2, 3]
"#;

fn world(level: &str) -> (Scenes, World) {
    let scenes = more(&[("scenes/level.toml", level), ("prefabs/orb.toml", "mesh = {}")]);
    let mut types = types();
    types.add::<Mesh>().add::<Shape2>().add::<Emitter>().add::<Sound>();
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
    for name in ["orb", "orb.hat", "orb.smoke", "there"] {
        assert_eq!(has(&world, name), (true, false), "{name}");
    }
    for name in ["card", "card.face", "card.glow"] {
        assert_eq!(has(&world, name), (false, true), "{name}");
    }
    for name in ["orb.rule", "rules", "music", "taken"] {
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
