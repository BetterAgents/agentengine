//! A mod that may write into every component still does only what its rights say. The engine makes, moves, removes, plays
//! and shows things because of a component, and each of that is a right of its own or none at all.
use super::*;
use crate::mods::table;
use crate::physics::{Body, Collider, Joint, JointKind, Physics};
use crate::{Navigation, Navigation2};
use agentengine_land::{Landform, Scatter, Terrain};

/// What a mod asks for that wants everything.
const ALL: &str = "does = ['write:world/*/*/**', 'write:walks/**', 'write:flat/**', 'write:chance/**', \
    'write:physics/**', 'spawn:*']";

/// Something of each kind that the engine looks after.
#[derive(Clone, Reflect)]
struct Farm {
    world: World,
    physics: Physics,
    walks: Navigation,
    flat: Navigation2,
    chance: Random,
    /// How often a clip has said that something strikes, or a figure was down, or was moved by its clip.
    struck: u32,
}
/// One of the game whose fields have to fit together.
#[derive(Clone, Default, Reflect, Component)]
#[reflect(default, check = Self::check)]
struct Gate {
    low: f32,
    high: f32,
}
impl Gate {
    fn check(&self, _: &Value, reader: &mut agentengine_reflect::Reader) {
        if self.low > self.high {
            reader.problem("`low` is above `high`", "write both at once");
        }
    }
}
impl Game for Farm {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["world/*/*/**"],
            does: &[
                "write:world/*/*/**",
                "write:world/*/camera/**",
                "write:world/*/hidden",
                "write:world/*/spans/**",
                "write:world/*/music/**",
                "write:world/*/hearing/**",
                "write:world/*/parent",
                "write:world/*/water/**",
                "write:walks/**",
                "write:flat/**",
                "write:chance/**",
                "write:physics/**",
                "write:physics/gravity",
                "spawn:*",
                "remove:lamps:*",
                "play",
            ],
            bodies: 24,
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        // As in a game with a map.
        agentengine_scene::map::types(types);
        types.add::<Lamp>().add::<Gate>();
        types.add::<crate::net::Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let mut at = |name: &str, x: f32| {
            let one = world.spawn(name);
            world.insert(one, Transform::at(Vec3::new(x, 0., 0.)));
            one
        };
        let [mark, land, grove, eye, hero, lamp, _hill] =
            [("mark", 0.), ("land", 0.), ("grove", 0.), ("eye", 5.), ("hero", 9.), ("lamp", 12.), ("hill", 30.)]
                .map(|(n, x)| at(n, x));
        let [cart, pond, man, view] =
            [("cart", 100.), ("pond", 0.), ("man", 110.), ("view", 0.)].map(|(n, x)| at(n, x));
        let boxes: Vec<_> = (0..30).map(|n| at(&format!("box-{n}"), n as f32 * 3.)).collect();
        let flat =
            Terrain { size: Vec2::splat(128.), kind: Landform::Flat, rough: 0., height: 0., ..Terrain::default() };
        world.insert(land, flat);
        world.insert(
            grove,
            Scatter { prefabs: vec!["post".into()], radius: Some(12.), density: 4., ..Scatter::default() },
        );
        world.insert(pond, crate::Water::default());
        world.insert(view, Camera { priority: -1, ..Camera::default() });
        world.attach(pond, Some(cart))?;
        world.attach(view, Some(man))?;
        world.insert(mark, Decal { life: 0.02, ..Decal::default() });
        world.insert(eye, Camera::default());
        world.insert(hero, Animator::new("mannequin"));
        world.insert(lamp, Light::default());
        for one in &boxes {
            world.insert(*one, Collider::cuboid(Vec3::ONE));
            world.insert(*one, Body { gravity_scale: 0., ..Body::dynamic() });
        }
        world.insert(boxes[28], Joint::new(JointKind::Ball, boxes[29]));
        Ok(Self {
            world,
            physics: Physics::new(),
            walks: Navigation::default(),
            flat: Navigation2::default(),
            chance: Random::new(7),
            struck: 0,
        })
    }
    fn step(&mut self, step: &mut Step<()>) {
        for (_, figure) in self.world.all::<Animator>() {
            self.struck += figure.fired.len() as u32 + u32::from(figure.down) + u32::from(figure.moved.x > 1.);
        }
        step.physics(&mut self.world, &mut self.physics);
        step.animate(&mut self.world);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// The game with a mod that does the same in each tick. `brings` are prefabs of the mod.
fn farm(wants: &str, acts: Value, brings: &[(&str, &str)]) -> (TempDir, Play<Farm>) {
    let root = folder();
    let post = "spawned = true\nbody.gravity_scale = 0.0\ncollider.shape.box.size = [0.2, 1.0, 0.2]";
    fs::write(root.path().join("assets/prefabs/post.toml"), post).unwrap();
    install(root.path(), "lamps", wants, &fixed(acts, json!(1)));
    fs::create_dir_all(root.path().join("mods/lamps/prefabs")).unwrap();
    for (name, text) in brings {
        fs::write(root.path().join(format!("mods/lamps/prefabs/{name}.toml")), format!("spawned = true\n{text}"))
            .unwrap();
    }
    let mut play = Play::with_mods(root.path(), 1, None, &Selection { active: vec![Choice::with_code("lamps")] })
        .unwrap_or_else(|fault| panic!("{fault}"));
    play.host.session.loud = false;
    (root, play)
}
fn write(path: &str, value: Value) -> Value {
    json!(["write", format!("world/{path}"), value])
}

/// What a mod is told that asks for more than it may.
const REFUSED: [&str; 4] = ["no mod writes", "a right that names", "the right `play`", "a mod writes at most"];

/// After so many ticks the game goes on as if nobody had written this. What does not is in the text that comes back.
fn felt(what: &str, act: Value, brings: &[(&str, &str)]) -> String {
    const TICKS: usize = 6;
    let run = |acts: Value| {
        let (_root, mut play) = farm(ALL, acts, brings);
        let hashes: Vec<_> = (0..TICKS).map(|_| play.step(1).host.session.hash()).collect();
        let world = &play.game().world;
        let here = (world.len(), ["box-1", "lamp", "hero"].map(|name| world.find(name).is_some()));
        (hashes, here, play.log().join("\n"), play.check().err())
    };
    let (other, now) = (run(json!([])), run(json!([act])));
    if now.0 == other.0 && now.3.is_none() && REFUSED.iter().any(|why| now.2.contains(why)) {
        return String::new();
    }
    let at = now.0.iter().zip(&other.0).position(|(now, other)| now != other);
    format!(
        "{what}: another state from tick {at:?}, {} entities instead of {}, there are box-1, lamp and hero: {:?}, replay {:?}, told: {}\n",
        now.1.0, other.1.0, now.1.1, now.3, now.2
    )
}
fn none_is_felt(acts: Vec<(&str, Value)>) {
    let wrong: String = acts.into_iter().map(|(what, act)| felt(what, act, &[])).collect();
    assert!(wrong.is_empty(), "\n{wrong}");
}

#[test]
fn f1_no_component_lets_the_engine_remove_what_is_not_of_the_mod() {
    none_is_felt(vec![
        ("freeze", write("box-1/freeze", json!({"ticks": 1}))),
        ("limb", write("box-1/limb", json!({"of": "hero", "part": 3}))),
        ("doll", write("hero/doll", json!({"limbs": ["box-1"]}))),
        ("remove_at", write("box-1/emitter", json!({"effect": "smoke", "remove_at": 1}))),
        ("remove_at at once", write("box-1/emitter", json!({"effect": "smoke", "remove_at": 0}))),
        ("played", write("mark/played", json!({}))),
        ("group", write("box-1/body/group", json!("hero"))),
    ]);
}

#[test]
fn f2_a_prefab_of_a_mod_has_only_what_the_mod_may_write() {
    let brings = [
        ("stop", "freeze.ticks = 1000"),
        ("eyes", "transform = {}\ncamera.priority = 99"),
        ("dark", "[parts.sun]\nsky = {}"),
        ("noise", "transform = {}\nsound = { file = 'hum', repeat = true }"),
        ("bomb", "transform = {}\nemitter = { effect = 'smoke', remove_at = 1 }"),
        ("late", "transform = {}\n[parts.two]\nanimator = { model = 'mannequin', fired = ['hit'] }"),
    ];
    let wrong: String =
        brings.iter().map(|(name, _)| felt(name, json!(["spawn", name, "a", [30, 0, 30]]), &brings)).collect();
    assert!(wrong.is_empty(), "\n{wrong}");
}

#[test]
fn f3_no_mod_stops_the_world() {
    none_is_felt(vec![("freeze", write("hill/freeze", json!({"ticks": 1_000_000})))]);
}

#[test]
fn f4_nothing_is_heard_without_the_right_to_play() {
    none_is_felt(vec![
        ("sound", write("hill/sound", json!({"file": "hum", "repeat": true}))),
        ("sounds", write("hero/sounds", json!({"footstep": "hum"}))),
        ("music", write("hill/music", json!({"name": "", "volume": 0}))),
        ("room", write("hill/room", json!({}))),
        ("hearing", write("eye/hearing", json!({"walls": false}))),
        ("spoken_line", write("hero/spoken_line", json!({"last": {"line": "hum", "began": 1, "until": 100}}))),
    ]);
}

#[test]
fn f5_no_mod_says_where_an_entity_comes_from() {
    none_is_felt(vec![(
        "origin",
        write("box-1/origin", json!({"file": "scenes/a.toml", "name": "", "group": "box-1"})),
    )]);
}

#[test]
fn f6_the_ground_and_what_grows_on_it_have_rights_of_their_own() {
    none_is_felt(vec![
        ("planted", write("grove/planted/hash", json!(3))),
        ("no planted", write("grove/planted", json!(null))),
        ("stamp", write("hill/stamp", json!({"flatten": {"size": [9, 9]}}))),
        ("clearing", write("hill/clearing", json!({"radius": 60}))),
        ("tile", write("hill/terrain_tile", json!({}))),
        ("terrain", write("land/terrain/seed", json!(9))),
        ("terrain_look", write("land/terrain_look", json!({}))),
    ]);
}

#[test]
fn f7_the_picture_has_rights_of_its_own() {
    none_is_felt(vec![
        ("camera", write("hill/camera", json!({"priority": 99}))),
        ("no camera", write("eye/camera", json!(null))),
        ("camera2", write("hill/camera2", json!({}))),
        ("sky", write("hill/sky", json!({}))),
        ("hidden", write("hero/hidden", json!({}))),
        ("rig", write("eye/rig", json!({"kind": "behind", "target": "hero"}))),
    ]);
}

#[test]
fn f8_no_mod_loads_or_keeps_cells_of_a_map() {
    none_is_felt(vec![("anchor", write("hill/anchor", json!({}))), ("stays", write("hill/stays", json!(true)))]);
}

/// Each of these moves its entity in every tick, so it counts like any other body.
#[test]
fn f9_what_moves_a_body_brings_it_into_play() {
    let mut wrong = String::new();
    for (what, component) in [
        ("walker", json!({"moves": true, "goal": {"point": [9, 0, 9]}})),
        ("spans", json!({"bone": "hips"})),
        ("on_ground", json!({"offset": 1})),
        ("turns", json!({})),
    ] {
        let wants = "does = ['write:world/*/*/**', 'write:world/*/spans/**']";
        let (_root, mut play) = farm(wants, json!([write(&format!("box-1/{what}"), component)]), &[]);
        play.step(1);
        let counted = play.host.session.state.mods_memory().unwrap().bodies.used();
        if counted.get("lamps") != Some(&1) {
            writeln!(wrong, "{what}: counted {counted:?}, told: {}", play.log().join("\n")).unwrap();
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// The mod may write only what it has made and the lamp, and it may read nothing.
#[test]
fn f10_no_link_reaches_what_the_mod_may_not_and_none_tells_what_is_there() {
    let wants = "does = ['write:world/lamp/*/**', 'write:world/lamp/camera/**', 'write:world/lamp/parent']";
    let mut wrong = String::new();
    for (what, path, link) in [
        ("joint", "lamp/joint", r#"{"kind": "ball", "to": "NAME"}"#),
        ("walker", "lamp/walker", r#"{"goal": {"entity": "NAME"}}"#),
        ("turns", "lamp/turns", r#"{"at": {"entity": "NAME"}}"#),
        ("camera", "lamp/camera", r#"{"focus": "NAME"}"#),
        ("parent", "lamp/parent", r#""NAME""#),
    ] {
        let mut told = Vec::new();
        for name in ["box-1", "nobody"] {
            let acts = json!([write(path, serde_json::from_str(&link.replace("NAME", name)).unwrap())]);
            let (_root, mut play) = farm(wants, acts, &[]);
            play.step(1);
            let world = &play.game().world;
            let lamp = world.find("lamp").unwrap();
            if world.component(lamp, what).is_some() || world.parent(lamp).is_some() {
                writeln!(wrong, "{what}: it holds `{name}`").unwrap();
            }
            told.push(play.log().join("\n").replace(name, "NAME"));
        }
        if told[0] != told[1] || told[0].is_empty() {
            writeln!(wrong, "{what}: it is told what is there: {told:?}").unwrap();
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

#[test]
fn f11_no_mod_tells_the_game_that_a_figure_has_struck() {
    none_is_felt(vec![
        ("fired", write("hero/animator/fired", json!(["hit"]))),
        ("open", write("hero/animator/open", json!(["strike"]))),
        ("down", write("hero/animator/down", json!(true))),
        ("moved", write("hero/animator/moved", json!([9, 0, 0]))),
        ("all of it", write("hill/animator", json!({"model": "mannequin", "fired": ["hit"]}))),
    ]);
}

#[test]
fn f12_no_mod_writes_what_the_engine_remembers_for_itself() {
    let write = |path: &str, value: Value| json!(["write", path, value]);
    none_is_felt(vec![
        ("made", write("walks/made", json!({"land": 1}))),
        ("links", write("walks/links", json!(["land"]))),
        ("mesh", write("walks/mesh/version", json!(9))),
        ("flat", write("flat/made", json!(9))),
        ("grid", write("flat/grid", json!({}))),
        ("chance", write("chance/state", json!(1))),
        ("gravity", write("physics/gravity", json!([0, 9, 0]))),
        ("iterations", write("physics/iterations", json!(100))),
        ("the limit of a crowd", write("physics/crowd_limit", json!(0))),
        ("all of the physics", write("physics", json!({"crowd_limit": 0}))),
        ("an empty key", write("physics//gravity", json!([0, 9, 0]))),
        ("an empty key before", write("walks//made", json!({"land": 1}))),
    ]);
}

/// What the engine remembers in a component follows from its ticks, and an end can take away the whole entity.
#[test]
fn no_mod_writes_what_the_engine_remembers_in_a_component() {
    let clip = |key: &str, value: Value| write("hill/sprite_animation", json!({"clip": "walk", key: value}));
    none_is_felt(vec![
        ("ticks of a trail", write("hill/trail", json!({"ticks": u32::MAX}))),
        ("past of a trail", write("hill/trail", json!({"past": [{"at": 9}, {"at": 1}]}))),
        ("passed of a flash", write("hill/flash", json!({"passed": u32::MAX}))),
        ("life of a decal", write("mark/decal/life", json!(0.001))),
        ("fade of a decal", write("mark/decal/fade", json!(0.001))),
        ("a decal with an end", write("hill/decal", json!({"life": 1}))),
        ("since of a decal", write("mark/decal/since", json!(0))),
        ("time of a clip", clip("time", json!(-1e300))),
        ("start of a clip", clip("started", json!(true))),
        ("end of a clip", clip("finished", json!(true))),
        ("clips of a figure", write("hero/animator/playing", json!([{"state": "walk"}]))),
        ("way of a walker", write("hill/walker", json!({"memory": {"cross": true}}))),
        ("motion of a camera", write("hill/rig", json!({"now": {"lift": 3}}))),
        ("speed of a clip", clip("speed", json!(8.5))),
        ("iterations of a body", write("hill/body", json!({"iterations": 9}))),
        ("light on others", write("hill/movable", json!({}))),
        ("a larger figure", write("hero/build", json!({"legs": 10}))),
        ("a figure that spans nothing", write("hero/spans", json!({}))),
    ]);
    for (name, part) in [("walker", "speed"), ("feet", "reach")] {
        let (_root, mut play) = farm(ALL, json!([write(&format!("hill/{name}"), json!({part: 2.0}))]), &[]);
        play.step(4);
        assert!(!play.log().join("\n").contains("mod `lamps`"), "{name}: {:?}", play.log());
        assert_eq!(play.get(&format!("world/hill/{name}/{part}")).unwrap(), json!(2.0));
    }
    // It is there with all else, and it can begin anew.
    for (name, part, value) in
        [("trail", "width", json!(0.5)), ("flash", "ticks", json!(90)), ("sprite_animation", "speed", json!(8.0))]
    {
        let begin = write(&format!("hill/{name}"), json!({part: value}));
        let anew = json!([write(&format!("hill/{name}"), json!(null)), begin]);
        let (_root, mut play) = farm(ALL, anew, &[]);
        play.step(4);
        assert!(play.log().is_empty(), "{name}: {:?}", play.log());
        assert_eq!(play.get(&format!("world/hill/{name}/{part}")).unwrap(), value);
        play.check().unwrap();
    }
}

/// A field alone can fit where the whole does not. The next load of a save would fail because of it, or a cell of a map
/// that comes back.
#[test]
fn nobody_writes_a_component_that_no_save_can_have() {
    for (name, part, wrong) in [
        ("blocks_light", "size", json!([-1, 1, 1])),
        ("water_optics", "half_distance", json!([0, 0, 0])),
        ("gate", "low", json!(7)),
    ] {
        let hill = |play: &Play<Farm>| {
            let world = &play.game().world;
            world.component(world.find("hill").unwrap(), name).unwrap().to_save()
        };
        let acts = json!([write(&format!("hill/{name}"), json!({})), write(&format!("hill/{name}/{part}"), wrong)]);
        let (_root, mut play) = farm(ALL, acts, &[]);
        let before = {
            let (_root, mut play) = farm(ALL, json!([write(&format!("hill/{name}"), json!({}))]), &[]);
            play.step(2);
            hill(&play)
        };
        play.step(2);
        assert_eq!(hill(&play), before, "{name}");
        assert_eq!(play.log().len(), 1, "{:?}", play.log());
        let save = play.save_bytes();
        play.load_bytes(&save).unwrap();
        play.step(2).check().unwrap();
    }
}

/// `play` alone is for the sounds of things. Music and the ears of the player have their own names.
#[test]
fn the_music_and_the_ears_need_their_names_and_the_right_to_play() {
    for name in ["music", "hearing"] {
        for (does, lacks) in [
            ("'play', 'write:world/*/*/**'", "a right that names"),
            (&*format!("'write:world/*/{name}/**'"), "it needs the right `play`"),
        ] {
            let (_root, mut play) =
                farm(&format!("does = [{does}]"), json!([write(&format!("hill/{name}"), json!({}))]), &[]);
            play.step(1);
            let hill = play.game().world.find("hill").unwrap();
            assert!(play.game().world.component(hill, name).is_none(), "{name} {does}");
            assert!(play.log().join("\n").contains(lacks), "{name} {does}: {:?}", play.log());
        }
    }
}

/// The game can do anything because of a component of its own, so a prefab brings none without the right to write it.
#[test]
fn a_prefab_has_no_component_of_the_game_without_the_right_for_it() {
    let brings = [("coin", "transform = {}\n[parts.edge]\nlamp.power = 4")];
    let run = |wants: &str| {
        let (_root, mut play) = farm(wants, json!([["spawn", "coin", "a", [30, 0, 30]]]), &brings);
        play.step(1);
        play.check().unwrap();
        (play.game().world.find("lamps:a").is_some(), play.log().join("\n"))
    };
    let (is_there, log) = run("does = ['spawn:*', 'write:world/*/light/**']");
    assert!(!is_there && log.contains("it may not write `world/lamps:a.edge/lamp`"), "{log}");
    let (is_there, log) = run("does = ['spawn:*', 'write:world/lamps:*/lamp/**']");
    assert!(is_there && log.is_empty(), "{log}");
}

/// A right for what has the name of the mod in front is none for something without a name, and the log says what helps.
#[test]
fn a_prefab_without_a_name_needs_one_or_a_wider_right() {
    let brings = [("coin", "transform = {}\nlamp.power = 4"), ("ghost", "transform = {}\nhidden = {}")];
    for (prefab, component) in [("coin", "lamp"), ("ghost", "hidden")] {
        let run = |name: &str, on: &str| {
            let wants = format!("does = ['spawn:*', 'write:world/{on}/{component}']");
            let (_root, mut play) = farm(&wants, json!([["spawn", prefab, name, [30, 0, 30]]]), &brings);
            play.step(1);
            play.check().unwrap();
            play.log().join("\n")
        };
        assert_eq!(run("a", "lamps:*"), "");
        assert_eq!(run("", "*"), "");
        let log = run("", "lamps:*");
        assert!(log.contains("give it a name when you spawn it"), "{log}");
        assert!(log.contains(&format!("write `write:world/*/{component}` into `does`")), "{log}");
    }
}

/// A name that only looks alike is no help for whoever lacks a right.
#[test]
fn a_missing_right_is_named_before_a_similar_name() {
    let run = |act: Value| {
        let (_root, mut play) =
            farm("does = ['write:world/*/light2/color', 'spawn:coin']", json!([act]), &[("coin", ""), ("corn", "")]);
        play.step(1);
        play.log().join("\n")
    };
    for (act, right) in [
        (write("hill/lamp/power", json!(3)), "write:world/hill/lamp/power"),
        (write("hill/light/color", json!([1, 1, 1])), "write:world/hill/light/color"),
        (json!(["spawn", "corn", "a", [0, 0, 0]]), "spawn:corn"),
    ] {
        let log = run(act);
        assert!(log.contains(&format!("write `{right}` into `does`")) && !log.contains("did you mean"), "{log}");
    }
    for (act, meant) in [
        (write("hill/lamp/powr", json!(3)), "power"),
        (write("hill/lmap/color", json!(3)), "lamp"),
        (json!(["spawn", "coyn", "a", [0, 0, 0]]), "coin"),
    ] {
        let log = run(act);
        assert!(log.contains(&format!("did you mean `{meant}`?")) && !log.contains("into `does`"), "{log}");
    }
}

/// `#1` is another entity in each world. The mod could reach anybody with it.
#[test]
fn a_prefab_needs_nothing_by_its_number() {
    let text = "needs = ['#1']\ntransform = {}\nbody = {}\njoint = { kind = 'ball', to = '#1' }";
    let (_root, mut play) = farm(ALL, json!([["spawn", "bomb", "a", [30, 0, 30]]]), &[("bomb", text)]);
    play.step(2);
    assert!(play.game().world.find("lamps:a").is_none(), "{:?}", play.log());
    assert!(play.log().join("\n").contains("a number is no name"), "{:?}", play.log());
    play.check().unwrap();
}

/// Whoever may write everything has nothing of what a right has to name, of what is heard, and of what no mod writes.
#[test]
fn a_star_stands_for_none_of_the_others() {
    let hashes = |acts: Value| {
        let (_root, mut play) = farm(ALL, acts, &[]);
        let hashes = [0; 2].map(|_| play.step(1).host.session.hash());
        (hashes, play.log().join("\n"))
    };
    let (wanted, _) = hashes(json!([]));
    let mut wrong = String::new();
    let mut count = 0;
    for name in table::held() {
        for entity in ["hill", "hero"] {
            let (now, log) = hashes(json!([write(&format!("{entity}/{name}"), json!({}))]));
            if now != wanted || !REFUSED.iter().any(|why| log.contains(why)) {
                writeln!(wrong, "{entity}/{name}: the same {}, told: {log}", now == wanted).unwrap();
            }
            count += 1;
        }
    }
    assert!(wrong.is_empty() && count > 60, "{count}\n{wrong}");
}

/// Each write is looked at by the type of one component, so none may reach more than that.
#[test]
fn no_right_is_for_a_whole_entity() {
    for value in
        [json!({"sky": {}}), json!({"freeze": {"ticks": 9}}), json!({"transform": {}, "body": {}}), json!(null)]
    {
        for wants in [ALL, "does = ['write:world/hill/**']"] {
            let felt = |acts: Value| {
                let (_root, mut play) = farm(wants, acts, &[]);
                (play.step(2).host.session.hash(), play.log().join("\n"))
            };
            let (now, log) = felt(json!([write("hill", value.clone())]));
            assert!(now == felt(json!([])).0 && !log.is_empty(), "{wants} {value}");
        }
    }
}

#[test]
fn a_mod_still_moves_a_lamp_and_brings_its_own() {
    let brings = [(
        "firefly",
        "transform = {}\nlight.energy = 2.0\nbody.gravity_scale = 0.0\ncollider.shape.ball.radius = 0.1\n\
         look.tint = '#ff8800'\nsprite = {}\nsound = { file = 'hum', repeat = true }\n\
         [parts.wing]\nlight = {}\ntransform.position = [0, 1, 0]",
    )];
    let wants = "does = ['write:world/lamp/*/**', 'write:world/lamps:*/*/**', 'write:world/box-*/look/**', 'spawn:firefly', 'play']";
    let acts = json!([
        write("lamp/transform/position", json!([1, 2, 3])),
        write("lamp/light/energy", json!(3)),
        write("box-1/look", json!({"tint": "#ff0000"})),
        write("lamp/sound", json!({"file": "hum", "repeat": true})),
        ["spawn", "firefly", "a", [30, 0, 30]],
        write("lamps:a/transform/position", json!([30, 1, 30])),
        write("lamps:a/joint", json!({"kind": "ball", "to": "lamp"})),
    ]);
    let (_root, mut play) = farm(wants, acts, &brings);
    play.step(1);
    // Its sprite has no image, and that is told of any game.
    let log = play.log().join("\n");
    assert!(!log.contains("mod `lamps`"), "{log}");
    let world = &play.game().world;
    let has = |name: &str, component: &str| world.component(world.find(name).unwrap(), component).is_some();
    let lamp = world.find("lamp").unwrap();
    assert_eq!(world.get::<Transform>(lamp).unwrap().position, Vec3::new(1., 2., 3.));
    assert!(has("lamp", "sound") && has("box-1", "look"));
    assert!(["light", "body", "look", "sprite", "sound", "joint"].iter().all(|name| has("lamps:a", name)));
    play.check().unwrap();
}

#[test]
fn a_right_that_names_it_is_enough_if_the_game_names_it_too() {
    let run = |right: &str, acts: Value, brings: &[(&str, &str)]| {
        let (_root, mut play) = farm(&format!("does = ['write:{right}', 'spawn:*']"), acts, brings);
        play.step(2);
        play.check().unwrap();
        (play.log().join("\n"), play)
    };
    for (right, path, value, is_enough) in [
        ("world/*/camera/**", "world/hill/camera", json!({"priority": 99}), true),
        ("world/*/hidden", "world/hero/hidden", json!({}), true),
        ("physics/gravity", "physics/gravity", json!([0, 9, 0]), true),
        // The game has only a star for these.
        ("world/*/sky/**", "world/hill/sky", json!({}), false),
        ("world/*/parent", "world/hero/parent", json!("hill"), true),
        ("world/*/camera/priority", "world/eye/camera/priority", json!(99), true),
        ("world/*/wind", "world/hill/wind", json!({}), false),
        ("physics/iterations", "physics/iterations", json!(100), false),
        ("physics/crowd_limit", "physics/crowd_limit", json!(1000), false),
        ("physics/**", "physics/crowd_limit", json!(1000), false),
        ("walks/mesh/links", "walks/mesh/links", json!([]), false),
    ] {
        let (log, play) = run(right, json!([["write", path, value]]), &[]);
        let (_, other) = run(right, json!([]), &[]);
        let same = play.host.session.hash() == other.host.session.hash();
        assert!(log.is_empty() == is_enough && same != is_enough, "{right}: {log}");
    }
    // The same goes for what a prefab of the mod has.
    let eyes = [("eyes", "transform = {}\ncamera.priority = 99")];
    let (log, play) = run("world/*/camera/**", json!([["spawn", "eyes", "a", [30, 0, 30]]]), &eyes);
    assert!(log.is_empty() && play.game().world.find("lamps:a").is_some(), "{log}");
}

/// A prefab says no more about what is there than a write does.
#[test]
fn a_prefab_reaches_only_what_its_mod_may() {
    let mut told = Vec::new();
    for name in ["box-1", "nobody"] {
        let text =
            format!("needs = ['{name}']\ntransform = {{}}\nbody = {{}}\njoint = {{ kind = 'ball', to = '{name}' }}");
        let run = |wants: &str| {
            let (_root, mut play) = farm(wants, json!([["spawn", "bomb", "a", [30, 0, 30]]]), &[("bomb", &text)]);
            play.step(1);
            (play.game().world.find("lamps:a").is_some(), play.log().join("\n").replace(name, "NAME"))
        };
        let (is_there, log) = run("does = ['spawn:*', 'write:world/lamp/*/**']");
        assert!(!is_there && !log.is_empty(), "{name}: {log}");
        told.push(log);
        let (is_there, log) = run("does = ['spawn:*', 'write:world/box-*/*/**']");
        assert_eq!(is_there, name == "box-1", "{log}");
    }
    assert_eq!(told[0], told[1]);
}

/// Also what a mod has left to make things with is the same after an act that is taken back.
#[test]
fn what_is_refused_costs_nothing_that_stays() {
    let left = |acts: Value| {
        let (_root, mut play) = farm(ALL, acts, &[("bomb", "transform = {}\nfreeze.ticks = 9")]);
        play.step(1);
        play.check().unwrap();
        (play.host.session.state.mods.as_ref().unwrap().left(0), play.host.session.hash(), play.log().is_empty())
    };
    let (store, hash, _) = left(json!([]));
    for act in [
        json!(["spawn", "bomb", "a", [30, 0, 30]]),
        write("hero/animator/fired", json!(["hit", "hit", "hit"])),
        write("hill/animator", json!({"model": "mannequin", "fired": ["hit"]})),
        write("box-1/body/group", json!("hero")),
        write("hill/sky", json!({})),
        write("box-1/joint", json!({"kind": "ball", "to": "nobody"})),
    ] {
        let (after, now, silent) = left(json!([act]));
        assert!(!silent && now == hash && after == store, "{act}: {after} of {store}");
    }
}

/// A link can name somebody who is gone. The next act is taken back to just that.
#[test]
fn a_link_to_nobody_does_not_keep_the_next_one() {
    let wants = "does = ['write:world/lamp/*/**', 'write:world/lamps:*/*/**', 'spawn:*', 'remove:lamps:*']";
    let to = |path: &str, name: &str| write(path, serde_json::from_str(&format!("\"{name}\"")).unwrap());
    for (first, second) in [
        (write("lamp/joint", json!({"kind": "ball", "to": "lamps:a"})), to("lamp/joint/to", "box-1")),
        (
            write("lamp/walker", json!({"goal": {"entity": "lamps:a"}})),
            write("lamp/walker/goal", json!({"entity": "box-1"})),
        ),
    ] {
        let brings = [("one", "transform = {}\nbody = {}")];
        let acts = json!([["spawn", "one", "a", [30, 0, 30]], first, ["remove", "lamps:a"], second]);
        let (_root, mut play) = farm(wants, acts, &brings);
        play.step(1);
        let world = &play.game().world;
        let (lamp, other) = (world.find("lamp").unwrap(), world.find("box-1").unwrap());
        let held = ["joint", "walker"].map(|name| world.component(lamp, name).map(|own| own.to_save().to_string()));
        let log = play.log().join("\n");
        assert!(log.contains("names an entity"), "{log}");
        assert!(!format!("{held:?}").contains(&other.to_string()), "{second}: {held:?}\n{log}");
        play.check().unwrap();
    }
}

/// To move what sees, shapes the ground or shows a way is as much as to write that. A camera that hangs on something else
/// only goes along.
#[test]
fn who_moves_a_camera_or_the_ground_needs_the_right_that_names_it() {
    let hangs = |name: &str| write(&format!("{name}/transform/position"), json!([1, 2, 3]));
    let to = |name: &str| json!({"kind": "ball", "to": name});
    none_is_felt(vec![
        ("the place of a camera", hangs("eye")),
        ("no place at all", write("eye/transform", json!(null))),
        ("a body", write("eye/body", json!({"velocity": [1, 0, 0]}))),
        ("a walk", write("eye/walker", json!({"goal": {"point": [9, 0, 9]}}))),
        ("a turn", write("eye/turns", json!({}))),
        ("a bone", write("eye/spans", json!({"bone": "hips"}))),
        ("the ground below it", write("eye/on_ground", json!({"offset": 1}))),
        ("the place of the land", hangs("land")),
        ("a joint of the land", write("land/joint", json!({"kind": "ball"}))),
        ("a joint to the land", write("box-1/joint", to("land"))),
        ("a pond that hangs on what is moved", hangs("cart")),
        ("the pond itself", hangs("pond")),
        ("a joint to what carries a pond", write("box-1/joint", to("cart"))),
    ]);
    let hook = [("hook", "needs = ['cart']\ntransform = {}\nbody = {}\njoint = { kind = 'ball', to = 'cart' }")];
    assert_eq!(felt("a prefab that pulls the pond", json!(["spawn", "hook", "a", [30, 0, 30]]), &hook), "");
    for (wants, name) in [(ALL, "man"), ("does = ['write:world/*/transform/**', 'write:world/*/water/**']", "cart")] {
        let (_root, mut play) = farm(wants, json!([hangs(name)]), &[]);
        play.step(2);
        let world = &play.game().world;
        assert!(play.log().is_empty(), "{:?}", play.log());
        assert_eq!(world.get::<Transform>(world.find(name).unwrap()).unwrap().position, Vec3::new(1., 2., 3.));
    }
}

/// A joint pulls the body above what it names, and a mod has to have the right to write that one.
#[test]
fn a_joint_pulls_no_body_that_the_mod_may_not_write() {
    let to = |name: &str| json!({"kind": "ball", "to": name});
    let wants = "does = ['write:world/lamp/*/**', 'write:world/hook/*/**', 'write:world/lamp/parent', 'spawn:*']";
    let both = "does = ['write:world/lamp/*/**', 'write:world/hook/*/**', 'write:world/box-1/body', 'spawn:*']";
    for (wants, is_enough) in [(wants, false), (both, true)] {
        for (what, act) in [
            ("a joint to what hangs on it", write("lamp/joint", to("hook"))),
            ("a joint of what hangs on it", write("hook/joint", json!({"kind": "ball"}))),
        ] {
            let (_root, mut play) = farm(wants, json!([act]), &[]);
            // The game has hung it there.
            let world = &mut play.host.session.state.game.world;
            let hook = world.spawn("hook");
            let one = world.find("box-1");
            world.insert(hook, Transform::default());
            world.attach(hook, one).unwrap();
            play.step(1);
            let world = &play.game().world;
            let has = ["lamp", "hook"].iter().any(|name| world.has::<Joint>(world.find(name).unwrap()));
            assert_eq!(has, is_enough, "{what}: {:?}", play.log());
        }
    }
}
