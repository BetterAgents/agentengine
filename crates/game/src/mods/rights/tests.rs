use super::*;
use crate::prelude::*;
use crate::session::Session;
use agentengine_reflect::json;
use tempfile::TempDir;

#[derive(Clone, Reflect, Component)]
struct Lamp {
    #[reflect(min = 0., max = 5.)]
    power: f32,
    tint: Color,
    #[reflect(transient, default)]
    flicker: f32,
}
/// It has a field that another component keeps for itself.
#[derive(Clone, Reflect, Component)]
struct Label {
    flicker: f32,
}
#[derive(Clone, Reflect)]
enum Mood {
    Calm,
    Angry {
        at: String,
        since: u32,
        #[reflect(transient, default)]
        red: f32,
    },
}
#[derive(Clone, Reflect)]
struct House {
    world: World,
    score: u32,
    mood: Mood,
    bag: Vec<Thing>,
}
#[derive(Clone, Reflect)]
struct Thing {
    weight: f32,
}
#[derive(Clone, Reflect)]
enum Command {
    Say(String),
    Leave,
}
impl Game for House {
    const NAME: &str = "house";
    type Command = Command;
    fn types(types: &mut Types) {
        types.add::<Lamp>();
        types.add::<Label>();
    }
    fn new(_: &mut Start) -> Result<Self> {
        let mut world = World::new();
        world.spawn("hall");
        Ok(Self { world, score: 0, mood: Mood::Calm, bag: Vec::new() })
    }
    fn step(&mut self, _: &mut Step<Command>) {}
}

const ALL: Mods = Mods {
    code: true,
    files: true,
    version: "",
    reads: &["world/**", "score", "mood", "mood/**", "bag/*/weight"],
    sends: &["Say"],
    does: &["write:world/*/lamp/**", "write:score", "spawn:*", "remove:lamp-*", "play", "tell"],
    answers: &[("damage", f32::describe), ("price-*", u32::describe)],
    bodies: 128,
    crowd_limit: 24,
};

fn house() -> (TempDir, Session<House>) {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("assets/prefabs/night");
    std::fs::create_dir_all(&folder).unwrap();
    for file in ["../firefly.toml", "owl.toml"] {
        std::fs::write(folder.join(file), "lamp = { power = 1, tint = [1, 1, 1, 1] }").unwrap();
    }
    let session = Session::new(1, None, root.path().into()).unwrap();
    (root, session)
}

fn asks(lists: [&[&str]; 4]) -> Code {
    let [reads, sends, does, answers] = lists.map(|list| list.iter().map(|one| (*one).to_owned()).collect());
    Code { file: "mod.wasm".into(), reads, sends, does, answers, every: 1 }
}

fn rights(session: &Session<House>, lists: [&[&str]; 4]) -> Result<Rights, String> {
    let told = |faults: Vec<Fault>| faults.iter().map(|one| format!("{one}\n")).collect();
    Rights::new(&asks(lists), &ALL, &session.state.game, session.base()).map_err(told)
}

#[test]
fn a_right_lies_within_one_of_the_game() {
    let within = [
        ("world/*/lamp/**", "world/*/lamp/power"),
        ("world/*/lamp/**", "world/lamp-*/lamp/**"),
        ("world/*/lamp/**", "world/hall/lamp"),
        ("**", "score"),
        ("**", "**"),
        ("lamp-*", "lamp-*"),
        ("*a*", "b*a"),
        ("spawn:**", "spawn:village/*"),
        ("spawn:**", "spawn:**"),
        ("spawn:village/**", "spawn:village/house"),
        ("write:**", "write:world/*/lamp/**"),
    ];
    for (outer, inner) in within {
        assert!(covers(outer, inner), "{inner} is in {outer}");
    }
    let beyond = [
        ("world/*/lamp", "world/*/lamp/power"),
        ("world/*/lamp", "world/*/lamp/**"),
        ("world/*/*", "world/*/**"),
        ("world/*", "world/a/b"),
        ("world/hall/lamp", "world/*/lamp"),
        ("lamp-*", "lamp*"),
        ("a*", "*"),
        ("score", "scor"),
        ("spawn:*", "spawn:village/*"),
        ("spawn:*", "spawn:**"),
        ("spawn:village/**", "spawn:town/house"),
        ("spawn:**", "remove:lamp"),
    ];
    for (outer, inner) in beyond {
        assert!(!covers(outer, inner), "{inner} is not in {outer}");
    }
}

#[test]
fn what_exists_and_is_allowed_is_a_right() {
    let (_root, session) = house();
    let reads: &[&str] = &["world/*/lamp/power", "world/*/parent", "world/hall/lamp/**", "score", "mood/angry/since"];
    let more: &[&str] = &["bag/*/weight", "world/*/la*/tint", "world/*/label/flicker", "world/*/*/*", "mood/*/*"];
    let does: &[&str] = &["write:world/*/lamp/tint", "spawn:firefly", "remove:lamp-7", "play", "tell"];
    let rights = rights(&session, [&[reads, more].concat(), &["Say"], does, &["damage", "price-of-bread"]]).unwrap();
    assert_eq!(world_at(&session.state.game), Site::At(vec!["world".to_owned()]));
    assert_eq!(rights.reads[2], "world/hall/lamp", "`**` is the whole value");
    assert!(rights.may_answer("damage") && rights.may_answer("price-of-bread") && !rights.may_answer("price-of-tea"));
}

#[test]
fn a_mistake_says_what_was_meant() {
    let (_root, session) = house();
    let cases: [(usize, &str, &str); 27] = [
        (0, "world/*/lmap/power", "there is no component `lmap` (fix: did you mean `lamp`?)"),
        (0, "world/*/lamp/pwer", "there is no `pwer` (fix: did you mean `power`?)"),
        (0, "scor", "there is no `scor` (fix: did you mean `score`?)"),
        (0, "world/*/lamp/flicker", "`flicker` is in no save"),
        (0, "world/hall/lamp/flicker", "`flicker` is in no save"),
        (0, "world/*/*/flicker", "`flicker` is in no save"),
        (0, "world/*/lamp/fl*", "there is no `fl*`"),
        (0, "mood/angry/red", "`red` is in no save"),
        (0, "mood/*/red", "`red` is in no save"),
        (2, "write:world/*/lamp/flicker", "`flicker` is in no save"),
        (0, "score/now", "there is no `now` in a single value"),
        (0, "bag/first/weight", "in a single value"),
        (0, "mood/angry/sinse", "did you mean `since`?"),
        (0, "world//lamp", "an empty key"),
        (0, "world/**/lamp", "is not its last key"),
        (0, "**", "nobody can read the whole state"),
        (0, "bag", "this game lets no mod read `bag`"),
        (1, "Sya", "there is no command `Sya` (fix: did you mean `say`?)"),
        (1, "leave", "this game lets no mod send `leave`"),
        (2, "spwan:owl", "there is no action `spwan` (fix: did you mean `spawn`?)"),
        (2, "spawn:fierfly", "there is no prefab `fierfly` (fix: did you mean `firefly`?)"),
        (2, "spawn", "does not say what it is for"),
        (2, "tell:all", "`tell` stands alone"),
        (2, "write:world/*/id", "nobody can write the id"),
        (2, "write:world/hall", "`world/hall` is no part of an entity"),
        (2, "remove:*", "this game lets no mod do `remove:*`"),
        (3, "damge", "this game lets no mod answer `damge` (fix: did you mean `damage`?)"),
    ];
    for (list, right, told) in cases {
        let mut lists: [&[&str]; 4] = [&[]; 4];
        let one = [right];
        lists[list] = &one;
        let fault = rights(&session, lists).unwrap_err();
        assert!(fault.contains(told), "`{right}`: {fault}");
        assert!(fault.contains("in its mod.toml"), "{fault}");
    }
    let many: Vec<String> = (0..200).map(|at| format!("wrong-{at}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(rights(&session, [&many, &[], &[], &[]]).unwrap_err().lines().count(), TOLD);
}

#[test]
fn each_request_is_checked_against_the_rights() {
    let (_root, session) = house();
    let does: &[&str] = &["write:world/lamp-*/lamp/**", "spawn:firefly", "remove:lamp-*", "tell"];
    let own = rights(&session, [&[], &["Say"], does, &[]]).unwrap();
    let world = world_at(&session.state.game);
    let world = world.keys();
    let write = |path: &str| Act::Write { path: path.into(), value: json!(1) };
    let spawn = |prefab: &str| Act::Spawn { prefab: prefab.into(), name: "a".into(), at: json!([0, 0, 0]) };
    let remove = |entity: &str| Act::Remove { entity: entity.into() };
    let fine = [
        write("world/lamp-3/lamp/power"),
        write("/world/lamp-3/lamp"),
        spawn("firefly"),
        remove("lamp-3"),
        Act::Tell("ready".into()),
        Act::Send(json!({"Say": "a"})),
        Act::Send(json!({"say": "a"})),
    ];
    for act in fine {
        assert_eq!(own.allow(&act, world), Ok(()), "{act:?}");
    }
    let refused = [
        write("score"),
        write("world/lamp-3"),
        write("world/lamp-3/origin"),
        write("world/#1/lamp/power"),
        write("world/hall/lamp/power"),
        write("world/hall/../lamp-3/lamp/power"),
        write("world//lamp-3/lamp/power"),
        write(""),
        write("*"),
        write(&"a/".repeat(500_000)),
        spawn("owl"),
        spawn("night/../firefly"),
        remove("player"),
        remove("#0"),
        Act::Play { sound: "bell".into(), at: None },
        Act::Send(json!("leave")),
        Act::Send(json!({"say": "a", "leave": null})),
        Act::Send(json!(null)),
    ];
    for act in refused {
        assert!(own.allow(&act, world).is_err(), "{act:?}");
    }
    let nothing = rights(&session, [&[], &[], &[], &[]]).unwrap();
    assert!(nothing.allow(&Act::Tell("a".into()), None).is_err() && !nothing.may_answer(""));
    // A right for everything below still names a component.
    let own = Rights { does: vec!["write:**".into()], ..own };
    assert!(own.allow(&write("world/hall"), world).is_err() && own.allow(&write("world"), world).is_err());
    assert_eq!(own.allow(&write("world/hall/lamp"), world), Ok(()));
}

#[test]
fn the_check_at_the_start_and_each_tick_know_the_same_world() {
    // It says nowhere that it has one.
    let (_root, session) = house();
    assert!(Game::world(&session.state.game).is_none());
    let mut place = crate::mods::reads::Place::default();
    place.follow(&session.state.game);
    assert_eq!((place.site(), place.keys().is_some()), (&world_at(&session.state.game), true));
    let own = Rights { does: vec!["write:**".into()], ..Rights::default() };
    let write = |path: &str| Act::Write { path: path.into(), value: json!(null) };
    assert!(own.allow(&write("world/hall"), place.keys()).is_err());
}

#[test]
fn what_hangs_on_another_thing_has_to_be_named() {
    let act = Act::Write { path: "world/hall/parent".into(), value: json!("gate") };
    for right in ["write:world/*/*", "write:world/**", "write:**", "write:world/*/par*", "write:world/*/parent"] {
        let own = Rights { does: vec![right.into()], ..Rights::default() };
        let may = own.allow(&act, Some(&["world".to_owned()])).is_ok();
        assert_eq!(may, right.ends_with("/parent"), "{right}");
    }
}

#[test]
fn a_right_sees_the_parts_of_what_it_stands_for() {
    let own = Rights { reads: vec!["world/*/lamp".into(), "score".into()], ..Rights::default() };
    for path in ["world/hall/lamp", "world/hall/lamp/power", "world/none/lamp/x/y", "score", "score/x"] {
        assert!(own.sees(path), "{path}");
    }
    for path in ["world", "world/hall", "world/hall/label/power", "scores", "", "/score"] {
        assert!(!own.sees(path), "{path}");
    }
}
