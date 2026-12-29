//! Where the world of a game is, and what a mod can do if nobody can tell.
use super::*;
use std::cell::Cell;
use std::collections::BTreeMap;

thread_local! {
    /// How many tiles there are before the world, and whether that is the one farther down.
    static START: Cell<(u32, bool)> = const { Cell::new((0, false)) };
}

#[derive(Clone, Reflect)]
struct Inner {
    marks: BTreeMap<u32, u32>,
    world: World,
}
#[derive(Clone, Reflect)]
struct Wide {
    tiles: BTreeMap<u32, u32>,
    world: World,
    level: Inner,
    is_below: bool,
    rooms: Vec<Inner>,
    /// Not there yet.
    next: Option<Inner>,
}
impl Game for Wide {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        let does = &["write:world/**", "write:level/**", "write:rooms/**", "write:tiles/**", "write:next/**"];
        settings.mods = crate::Mods { files: true, code: true, reads: &["level/**"], does, ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let world = || {
            let mut world = start.world();
            for name in ["hall", "gate"] {
                let one = world.spawn(name);
                world.insert(one, Lamp { power: 1. });
            }
            world
        };
        let (tiles, is_below) = START.get();
        let tiles = (0..tiles).map(|n| (n, n)).collect();
        let [level, room] = [world(), world()].map(|world| Inner { marks: BTreeMap::new(), world });
        Ok(Self { tiles, world: world(), level, is_below, rooms: vec![room], next: None })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(if self.is_below { &self.level.world } else { &self.world })
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(if self.is_below { &mut self.level.world } else { &mut self.world })
    }
}

const PARTS: &str = "'write:world/*/*', 'write:world/*/*/**', 'write:tiles/*'";

fn wide(tiles: u32, is_below: bool, does: &str, acts: Value) -> (TempDir, Play<Wide>) {
    START.set((tiles, is_below));
    let root = folder();
    install(root.path(), "lamps", &format!("does = [{does}]"), &fixed(acts, json!(1)));
    let choices = Selection { active: vec![Choice::with_code("lamps")] };
    let play = Play::with_mods(root.path(), 1, None, &choices).unwrap();
    (root, play)
}
fn log_of(play: &Play<Wide>) -> String {
    play.log().join("\n")
}

#[test]
fn a_world_is_found_up_to_the_end_of_the_search_and_beyond_it_nothing_is_allowed() {
    let acts = json!([["write", "level/world/hall", null], ["write", "level/world/hall/lamp/power", 3]]);
    let does = "'write:level/world/*/*', 'write:level/world/*/*/**']\nreads = ['level/world/*/lamp/power'";
    // Beside the tiles there are five parts up to the world.
    for (tiles, is_found) in [(4091, true), (4092, false)] {
        let (_root, mut play) = wide(tiles, true, does, acts.clone());
        assert_eq!(world_at(play.game()).keys().is_some(), is_found);
        play.step(2);
        let log = log_of(&play);
        assert_eq!(all(Game::world(play.game()).unwrap()), untouched(), "{log}");
        assert_eq!(play.get("level/world/hall/lamp/power").unwrap(), if is_found { 3. } else { 1. }, "{log}");
        assert_eq!(log.contains("nobody can tell where"), !is_found, "{log}");
        // Nothing of the state has gone to it either.
        let session = &play.host.session;
        let mut runner =
            Runner::new(session.base().layers.as_ref().unwrap(), false, &session.state.game, session.base()).0;
        runner.restore(&Keeps::default());
        runner.tick(Tick(1), &session.state.game, session.base());
        let read = runner.mods[0].running.as_ref().map(|running| running.reads().len());
        assert_eq!(read, is_found.then_some(2));
    }
}

/// The entities of a world, and whether one hangs on another.
fn all(world: &World) -> (Vec<String>, bool) {
    let names = world.entities().map(|one| world.label(one)).collect();
    (names, world.entities().any(|one| world.parent(one).is_some()))
}
fn untouched() -> (Vec<String>, bool) {
    (vec!["hall".to_owned(), "gate".to_owned()], false)
}

#[test]
fn a_world_is_found_behind_a_wide_map_and_its_entities_are_safe() {
    let acts = json!([
        ["write", "world/hall", null],
        ["write", "world/owl", {"lamp": {"power": 1}}],
        ["write", "world/gate/parent", "hall"],
        ["write", "world/hall/lamp/power", 3],
        ["write", "tiles/1", 7],
    ]);
    for (tiles, is_below) in [(10, false), (5000, false), (10, true), (3000, true)] {
        let of = |text: String| if is_below { text.replace("world/", "level/world/") } else { text };
        let into: Value = serde_json::from_str(&of(acts.to_string())).unwrap();
        // Nobody gets a right to whole entities.
        let whole = of("'write:world/*/**'".to_owned());
        let (_root, mut play) = wide(tiles, is_below, &whole, into.clone());
        play.step(1);
        assert!(log_of(&play).contains("is no part of an entity"), "{tiles}: {}", log_of(&play));
        assert_eq!(all(Game::world(play.game()).unwrap()), untouched());

        let (_root, mut play) = wide(tiles, is_below, &of(PARTS.to_owned()), into);
        play.step(1);
        let log = log_of(&play);
        assert_eq!(all(Game::world(play.game()).unwrap()), untouched(), "{tiles}: {log}");
        assert_eq!(log.matches("mod `lamps`: ").count(), 3, "{log}");
        let power = if is_below { "level/world/hall/lamp/power" } else { "world/hall/lamp/power" };
        assert_eq!(play.get(power).unwrap(), 3., "what it may do happens");
        assert_eq!(play.game().tiles[&1], 7);
        play.check().unwrap();
    }
}

#[test]
fn no_code_runs_if_nobody_can_tell_where_the_world_is() {
    let told = "nobody can tell where in the state the world of this game is";
    let write = json!([["write", "tiles/1", 7]]);
    let (_root, mut play) = wide(5000, true, "'write:tiles/*'", write.clone());
    play.step(3);
    assert!(log_of(&play).contains(told), "{}", log_of(&play));
    assert_eq!((play.game().tiles[&1], play.host.session.state.mods_broken().unwrap().len()), (1, 1));

    // The same if the game goes on in such a world later.
    let (_root, mut play) = wide(5000, false, "'write:tiles/*'", write);
    play.step(1);
    assert!(play.game().tiles[&1] == 7 && play.log().is_empty(), "{}", log_of(&play));
    play.game_mut().is_below = true;
    play.game_mut().tiles.insert(1, 1);
    play.step(3);
    assert!(log_of(&play).contains(told), "{}", log_of(&play));
    assert_eq!((play.game().tiles[&1], play.host.session.state.mods_broken().unwrap().len()), (1, 1));
}

#[test]
fn a_mod_changes_no_world_but_that_of_the_game() {
    let into = json!([
        ["write", "level/world/hall", null],
        ["write", "level/world/hall/lamp/power", 3],
        ["write", "level", {"marks": {}, "world": {}}],
        ["write", "rooms/0/world/hall", null],
        ["write", "rooms", []],
        ["write", "next", {"marks": {}, "world": {}}],
        ["write", "rooms/0/marks", {"1": 2}],
    ]);
    let same = |play: &Play<Wide>| {
        let (level, room) = (&play.game().level.world, &play.game().rooms[0].world);
        assert_eq!((all(level), all(room)), (untouched(), untouched()), "{}", log_of(play));
        assert_eq!(level.find("hall").and_then(|one| level.get::<Lamp>(one)).unwrap().power, 1.);
        assert!(play.game().next.is_none());
    };
    // Whoever asks for something that has a world, or can have one, gets nothing.
    for right in ["level/**", "level/world", "level/*", "rooms/**", "rooms/*", "rooms/0/world", "next/**", "next"] {
        let (_root, mut play) = wide(10, false, &format!("'write:{right}'"), into.clone());
        play.step(1);
        assert!(log_of(&play).contains("can have a world in it"), "{right}: {}", log_of(&play));
        same(&play);
    }
    // The way into it is known only when the mod acts.
    let does = "'write:level/world/*/**', 'write:rooms/*/world/*/**', 'write:rooms/*/marks'";
    let (_root, mut play) = wide(10, false, does, into);
    play.step(1);
    let log = log_of(&play);
    same(&play);
    assert_eq!(log.matches("is, has or lies in a world").count(), 3, "{log}");
    assert_eq!(play.game().rooms[0].marks[&1], 2, "beside a world it may");
    play.check().unwrap();
}
