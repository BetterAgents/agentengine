//! What `check` finds out about code, and who is to blame if a game does not go on from a save as before.
use super::*;
use crate::any::GameKind;
use crate::mods::{Choosing, told as tool};
use crate::player::{Kept, Player};
use std::collections::BTreeMap;

/// It counts something that no save has.
#[derive(Clone, Reflect)]
struct Forgetful {
    score: u32,
    echo: u32,
    lost: BTreeMap<Lost, u32>,
    way: Way,
    #[reflect(transient, default)]
    tired: u32,
}
/// A key that a save has and that nobody can read again.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Lost;
impl agentengine_reflect::Key for Lost {
    fn text(&self) -> String {
        "lost".into()
    }
    fn parse(_: &str) -> Option<Self> {
        None
    }
}
/// What it does with that.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
enum Way {
    Changes,
    Asks,
    AsksMore,
    /// It saves in tick 100 and loads that in tick 400.
    GoesBack,
    Loses,
    /// It has a fault of its own in tick 50, with the name of the mod in it.
    Complains,
    /// Both come before the save.
    Quits,
    BreaksWithScore,
}
impl Game for Forgetful {
    const NAME: &str = "town";
    type Command = Way;
    fn settings(settings: &mut Settings) {
        Town::settings(settings);
        settings.mods.reads = &["score", "echo"];
        settings.mods.does = &["write:score"];
        settings.mods.sends = &[];
    }
    fn types(types: &mut Types) {
        Town::types(types);
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { score: 0, echo: 0, lost: BTreeMap::new(), way: Way::GoesBack, tired: 0 })
    }
    fn step(&mut self, step: &mut Step<Way>) {
        self.way = step.commands.last().copied().unwrap_or(self.way);
        self.tired += 1;
        self.echo = step.ask("price", if self.way == Way::Asks { self.tired % 50 } else { 1 });
        match self.way {
            Way::Changes if self.tired.is_multiple_of(50) => self.score += 1000,
            Way::AsksMore if self.tired.is_multiple_of(50) => _ = step.ask("price", 1_u32),
            Way::GoesBack if step.tick.0 == 100 => step.save("own"),
            Way::GoesBack if step.tick.0 == 400 => step.load("own"),
            Way::Loses => _ = self.lost.insert(Lost, 1),
            Way::Complains if step.tick.0 == 50 => {
                step.log(json!({"level": "error", "text": "nothing hangs on `lamps`"}));
            }
            Way::Quits if step.tick.0 == 105 => step.quit(),
            Way::BreaksWithScore if step.tick.0 == 105 && self.score > 0 => panic!("no room for a score"),
            _ => {}
        }
    }
}

/// It counts the commands that come, and tells that near the end.
#[derive(Clone, Reflect)]
struct Post {
    came: usize,
}
impl Game for Post {
    const NAME: &str = "town";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        Town::settings(settings);
        settings.mods.reads = &[];
        settings.mods.does = &[];
        settings.mods.sends = &["Hit"];
    }
    fn types(types: &mut Types) {
        Town::types(types);
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { came: 0 })
    }
    fn step(&mut self, step: &mut Step<Command>) {
        self.came += step.commands.len();
        if step.tick.0 == 590 {
            // `check` takes two texts that differ only in their numbers for the same.
            let count = ["none", "one", "two"][self.came.min(2)];
            step.log(json!({"level": "warn", "text": format!("commands that came: {count}")}));
        }
    }
}

/// For a mod that has no answer.
const WRITES: &str = "reads = ['score']\ndoes = ['write:score']";
const WANTS_SCORE: &str = "reads = ['score']\ndoes = ['write:score']\nanswers = ['price']";
const NEXT: &str = "global.get $n i32.const 1 i32.add i32.const 100 i32.rem_u global.set $n";

/// The recording of what somebody has played for so many ticks, without any mod.
fn played<G: Game>(root: &TempDir, ticks: u64, hands: impl Fn(u64) -> Option<G::Command>) -> String {
    let choices = Selection::default();
    let mut session = Session::<G>::selected(1, None, root.path().into(), Default::default(), &choices).unwrap();
    for tick in 0..ticks {
        hands(tick).into_iter().for_each(|command| session.send(command));
        session.step();
    }
    let file = root.path().join("play.replay");
    fs::write(&file, session.recorded().unwrap().to_bytes()).unwrap();
    file.to_str().unwrap().to_owned()
}
fn asked<G: Game>(root: &TempDir, play: Option<&str>) -> Result<Value> {
    let asked = json!({"do": "check", "name": "lamps", "play": play, "ticks": 600});
    tool::<G>(&asked.to_string(), root.path(), || Ok(None))
}
/// The save comes after tick 307 of 600.
fn check(wants: &str, wasm: &[u8], hands: impl Fn(u64) -> Option<Command>) -> Value {
    let root = folder();
    install(root.path(), "lamps", wants, wasm);
    let file = played::<Town>(&root, 600, hands);
    asked::<Town>(&root, Some(&file)).unwrap()
}
/// The same in a game that forgets something itself. The recording ends long before the save.
fn check_forgetful(wasm: &[u8], way: Way) -> Value {
    let root = folder();
    install(root.path(), "lamps", WANTS_SCORE, wasm);
    let file = played::<Forgetful>(&root, 20, |tick| (tick == 0).then_some(way));
    asked::<Forgetful>(&root, Some(&file)).unwrap()
}
fn strikes(tick: u64) -> Option<Command> {
    (tick % 7 == 3).then_some(Command::Hit(2.))
}
/// It goes on from the save as before, and nothing is wrong.
#[track_caller]
fn is_good(says: &Value) {
    assert_eq!((&says["good"], &says["kept"]), (&json!(true), &json!({"same": true, "saved": 307})), "{says}");
}
/// The only fault, with its tick.
#[track_caller]
fn blamed(says: &Value) -> (u64, String) {
    let faults = says["faults"].as_array().unwrap();
    assert!(says["good"] == false && says["unsure"] == json!([]) && faults.len() == 1, "{says}");
    (faults[0]["tick"].as_u64().unwrap(), faults[0]["text"].as_str().unwrap().to_owned())
}
/// The only thing that nobody knows.
#[track_caller]
fn unknown(says: &Value) -> String {
    let unsure = says["unsure"].as_array().unwrap();
    assert!(says["good"] == false && unsure.len() == 1, "{says}");
    format!("{} (fix: {})", unsure[0]["cause"].as_str().unwrap(), unsure[0]["fix"].as_str().unwrap())
}

/// It counts its ticks, and keeps nothing. After so many it does something.
fn forgets(every: u32) -> Vec<u8> {
    let act = packed(json!([[["write", "score", 5]], null]));
    let on_tick = format!(
        "global.get $n i32.const 1 i32.add global.set $n
        global.get $n i32.const {every} i32.rem_u i32.eqz if REPLY0 return end REPLY1"
    );
    guest("", &on_tick, "i64.const 1", &[act, packed(json!([[], null]))])
}

#[test]
fn a_mod_that_keeps_all_goes_on_from_a_save() {
    for every in [1, 7, 60] {
        is_good(&check(&format!("{WANTS}\nevery = {every}"), &counting(), strikes));
    }
}

#[test]
fn a_mod_that_forgets_to_keep_a_value_is_found() {
    // It writes the number itself.
    let ticks = packed(json!([[["write", "score", 0]], null]));
    let store = format!("PLACE0 i32.const {} i32.add global.get $n i32.store8", ticks.len() - 2);
    let writes = guest("", &format!("{NEXT}\n{store}\nREPLY0"), "i64.const 1", &[ticks]);
    let (tick, text) = blamed(&check(WRITES, &writes, strikes));
    assert!(tick == 308 && text.contains("after loading `lamps` does something else in tick 308"), "{text}");
    assert!(text.contains("forget to `keep` a value"), "{text}");
    // It is seen only when something comes at another time.
    let says = check(WRITES, &forgets(60), strikes);
    assert_eq!((blamed(&says).0, &says["kept"]["same"], &says["kept"]["tick"]), (360, &json!(false), &json!(360)));
    // It only answers.
    let on_answer = format!("{NEXT}\nPLACE1 i32.const 1 i32.add global.get $n i32.store8 REPLY1");
    let answers = guest("", "REPLY0", &on_answer, &[packed(json!([[], null])), packed(json!(0))]);
    let (tick, text) = blamed(&check(WANTS_SCORE, &answers, strikes));
    assert!(tick == 312 && text.contains("after loading `lamps` answers `price` otherwise"), "{text}");
}

/// It keeps the last value that it was asked with, answers with it, and writes it into `score` in the next tick.
fn echoes() -> Vec<u8> {
    let ticks = packed(json!([[["write", "score", 0]], 0]));
    let store = |place: &str, back: usize| format!("{place} i32.const {back} i32.add global.get $n i32.store8");
    let on_tick = [&store("PLACE0", ticks.len() - 3), &store("PLACE0", ticks.len() - 1), "REPLY0"].join("\n");
    let heard = "local.get $at local.get $size i32.add i32.const 1 i32.sub i32.load8_u global.set $n";
    let on_answer = [heard, &store("PLACE1", 1), "REPLY1"].join("\n");
    let on_keep = [&store("PLACE1", 1), "REPLY1"].join("\n");
    let on_begin = "local.get $at i32.load8_u offset=2 i32.const 3 i32.eq
        if local.get $at i32.load8_u offset=3 global.set $n end";
    guest_that_keeps("24)", on_begin, &on_tick, &on_answer, &on_keep, &[ticks, packed(json!(0))])
}

#[test]
fn a_game_that_forgets_something_is_not_the_fault_of_the_mod() {
    for (way, tick) in [
        // The state is another one after a tick in which the mod did the same.
        (Way::Changes, 350),
        // The mod gets another question, and answers something else at once and acts otherwise in the next tick.
        (Way::Asks, 308),
        (Way::AsksMore, 350),
        // Nobody can even load that.
        (Way::Loses, 307),
    ] {
        let says = check_forgetful(&echoes(), way);
        let text = unknown(&says);
        assert!(text.contains(&format!("does not go on from its own save in tick {tick},")), "{way:?}: {text}");
        assert!(text.contains("whether `lamps` keeps all") && text.contains("whoever makes the game"), "{text}");
        assert_eq!((&says["faults"], &says["kept"]["same"]), (&json!([]), &json!(false)), "{says}");
    }
}

#[test]
fn what_a_game_does_by_itself_is_the_same_in_both() {
    for way in [Way::GoesBack, Way::Complains] {
        let says = check_forgetful(&counting(), way);
        is_good(&says);
        assert_eq!(says["ticks"], 600);
    }
    // Also if nobody does anything. The game begins in this way.
    let root = folder();
    install(root.path(), "lamps", WANTS_SCORE, &counting());
    is_good(&asked::<Forgetful>(&root, None).unwrap());
}

#[test]
fn a_mod_that_is_off_in_one_of_them_is_not_the_fault_of_the_game() {
    // Whoever is off or rests is not asked, and a load begins anew.
    let stops = guest("", "REPLY0", "unreachable", &[packed(json!([[], null]))]);
    let says = check("answers = ['damage']", &stops, |tick| (tick >= 280).then_some(Command::Hit(1.)));
    let unsure = says["unsure"].to_string();
    assert!(unsure.contains("goes on from a save: in tick 281 a mod did something wrong"), "{says}");
    assert!(says["faults"][0]["tick"] == 281 && !unsure.contains("its own save"), "{says}");
}

/// It answers 7. The more it was asked since it began, the longer that takes, as with a memory that fills up.
fn tires() -> Vec<u8> {
    let on_answer = "global.get $n i32.const 1500 i32.lt_u if global.get $n i32.const 1 i32.add global.set $n end
        i32.const 1500 global.get $n i32.add local.set $at
        loop local.get $at i32.const 1 i32.sub local.tee $at br_if 0 end
        REPLY1";
    guest("", "REPLY0", on_answer, &[packed(json!([[], null])), packed(json!(7))])
}

#[test]
fn a_mod_without_fuel_is_not_said_to_forget_a_value() {
    // Fresh from a load it answers more questions before its fuel ends, and has forgotten nothing.
    let says = check(WANTS_SCORE, &tires(), |_| Some(Command::Ask(1000)));
    assert!(unknown(&says).contains("in tick 1 a mod did something wrong or came to a limit"), "{says}");
    // As long as it has enough, it is the same mod before and after.
    is_good(&check(WANTS_SCORE, &tires(), |_| Some(Command::Ask(20))));
}

fn hits(tick: u64) -> Option<Command> {
    (tick < 3).then_some(Command::Hit(1.))
}

#[test]
fn check_tells_what_a_mod_did_and_what_that_took() {
    let good = fixed(json!([["write", "score", 3]]), json!(5));
    let wants = "reads = ['score', 'world/*/fog/depth']\ndoes = ['write:score', 'tell', 'play']\nanswers = ['damage']";
    let says = check(wants, &good, hits);
    is_good(&says);
    assert_eq!((&says["ticks"], &says["called"]), (&json!(600), &json!(600)));
    assert_eq!((&says["acts"], &says["answers"]), (&json!({"write": 600}), &json!(3)));
    let unused = json!([{"in": "reads", "right": "world/*/fog/depth"}, {"in": "does", "right": "tell"}, {"in": "does", "right": "play"}]);
    assert_eq!(says["unused"], unused);
    let fuel = |key: &str| says["fuel"][key].as_u64().unwrap();
    assert!(0 < fuel("mean") && fuel("mean") <= fuel("most") && fuel("most") < fuel("of_many"), "{says}");
    assert_eq!((fuel("alone"), fuel("of_many")), (8_000_000, 500_000));
    assert!(says["memory"].as_u64().unwrap() > 0, "{says}");
}

#[test]
fn check_leaves_out_the_fuel_to_read_everything_at_once() {
    // It works for longer when more comes, as whoever reads it, and as long in each other tick.
    let work = |rounds: &str| {
        format!("{rounds} local.set $at loop local.get $at i32.const 1 i32.sub local.tee $at br_if 0 end")
    };
    let first = "global.get $n i32.eqz if (result i32) i32.const 2000 else i32.const 1000 end";
    let on_tick = format!("{}\n i32.const 1 global.set $n REPLY0", work(first));
    let says =
        check(WRITES, &guest("", &on_tick, "i64.const 1", &[packed(json!([[["write", "score", 3]], null]))]), hits);
    is_good(&says);
    let [mean, most, tick] = ["mean", "most", "tick"].map(|key| says["fuel"][key].as_u64().unwrap());
    assert!(tick > 1 && 0 < mean && most < mean * 11 / 10, "{says}");
}

#[test]
fn check_says_who_came_to_a_limit_and_who_may_not_do_that() {
    // So much that not all of it is told.
    let says = check("does = ['tell']", &fixed(json!([["tell", "hello"]]), json!(1)), hits);
    assert_eq!((&says["good"], &says["faults"][0]["tick"]), (&json!(false), &json!(33)), "{says}");
    assert_eq!(says["log"].as_array().unwrap().len(), 8, "{says}");
    assert!(says["log"][7].as_str().unwrap().ends_with(": hello"), "{says}");
    let act = packed(json!([[["write", "life", 5]], null]));
    let says = check(WANTS_SCORE, &guest("", "REPLY0", "i64.const 1", &[act]), hits);
    assert!(says["faults"][0]["text"].as_str().unwrap().contains("life") && says["faults"][0]["tick"] == 1, "{says}");
    let unsure = says["unsure"].to_string();
    assert!(says["good"] == false && unsure.contains("in tick 1 ") && unsure.contains("do less in a tick"), "{says}");
}

#[test]
fn check_finds_a_right_that_the_mod_cannot_have() {
    let good = fixed(json!([]), json!(5));
    for (right, cause, fix) in [
        ("world/*/freeze/**", "no mod writes `freeze`: it stops the whole world", "with a command of its own"),
        ("world/*/lamp/pwer", "there is no `pwer`", "did you mean `write:world/*/lamp/power`"),
        ("life", "this game lets no mod do `write:life`", "agentengine mod api"),
    ] {
        let says = check(&format!("does = ['write:score', 'write:{right}']"), &good, hits);
        // The game has told it as well when it did not start the code. That is one fault, and the rest comes from it.
        let (tick, text) = blamed(&says);
        assert!(tick == 0 && text.starts_with("mods/lamps/mod.toml: `does` in its mod.toml: "), "{text}");
        assert!(text.contains(cause) && text.contains(fix), "{right}: {text}");
    }
}

/// Three boxes, of which mods may move two.
#[cfg(feature = "physics")]
#[derive(Clone, Reflect)]
struct Boxes {
    world: World,
}
#[cfg(feature = "physics")]
impl Game for Boxes {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        let does = &[
            "write:world/*/transform/**",
            "write:world/*/emitter/**",
            "write:world/*/music/**",
            "write:world/*/hidden",
            "spawn:*",
            "play",
        ];
        settings.mods = crate::Mods { files: true, code: true, does, bodies: 2, ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        for name in ["a", "b", "c"] {
            let one = world.spawn(name);
            world.insert(one, Transform::default());
            world.insert(one, crate::physics::Collider::cuboid(Vec3::ONE));
        }
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

#[cfg(feature = "physics")]
#[test]
fn check_tells_what_the_engine_has_taken_back_and_does_not_count_it() {
    let root = folder();
    let moves = |name: &str| json!(["write", format!("world/{name}/transform/position"), [0, 5, 0]]);
    let wasm = fixed(json!([moves("a"), moves("b"), moves("c")]), json!(null));
    // The last one is a right that a mod can have, and nothing comes of it.
    let wants = "does = ['write:world/*/transform/**', 'write:world/*/emitter/remove_at']";
    install(root.path(), "lamps", wants, &wasm);
    let says = asked::<Boxes>(&root, None).unwrap();
    let faults = says["faults"].to_string();
    assert!(faults.contains("may bring 2 bodies into play together"), "{says}");
    assert!(faults.contains("no mod writes `emitter/remove_at`"), "{says}");
    assert_eq!((&says["good"], &says["acts"]), (&json!(false), &json!({"write": 1200})), "{says}");
}

#[cfg(feature = "physics")]
#[test]
fn check_calls_no_right_unused_that_something_else_needs() {
    let root = folder();
    fs::create_dir_all(root.path().join("mods/lamps/prefabs")).unwrap();
    fs::write(root.path().join("mods/lamps/prefabs/shy.toml"), "spawned = true\ntransform = {}\nhidden = {}").unwrap();
    let wants = "does = ['write:world/a/music/**', 'write:world/lamps:*/hidden', 'spawn:shy', 'play']";
    let unused = |acts: Value, wanted: [&str; 2]| {
        install(root.path(), "lamps", wants, &fixed(json!([acts]), json!(null)));
        let says = asked::<Boxes>(&root, None).unwrap();
        let all = says["unused"].as_array().unwrap().iter().map(|one| one["right"].as_str().unwrap());
        assert_eq!(all.collect::<Vec<_>>(), wanted, "{says}");
    };
    let (music, hidden) = ("write:world/a/music/**", "write:world/lamps:*/hidden");
    // Music is heard.
    unused(json!(["write", "world/a/music", {"name": "calm"}]), [hidden, "spawn:shy"]);
    // The prefab hides itself.
    unused(json!(["spawn", "shy", "shy", [0, 5, 0]]), [music, "play"]);
}

#[test]
fn check_shows_why_a_mod_does_not_start() {
    let good = fixed(json!([]), json!(5));
    // The number of its interface follows `i32.const`, in the first of its functions.
    let at = good.windows(4).position(|code| code == [0, 0x41, 1, 0x0b]).unwrap();
    let mut other = good.clone();
    other[at + 2] = 2;
    let says = check(WANTS_SCORE, &other, hits);
    assert!(says["faults"][0]["text"].as_str().unwrap().contains("mod_abi returned 2, expected 1"), "{says}");
    // The rest comes from that, so it helps nobody.
    assert_eq!((&says["good"], &says["unsure"], &says["unused"]), (&json!(false), &json!([]), &json!([])), "{says}");
    assert_eq!(says["kept"], Value::Null);
}

#[test]
fn check_says_what_to_type_when_nothing_has_happened() {
    let root = folder();
    let wants = "reads = ['score', 'world/nobody/lamp/power']\nanswers = ['damage']";
    install(root.path(), "lamps", wants, &fixed(json!([]), json!(5)));
    let says = asked::<Town>(&root, None).unwrap();
    assert_eq!((&says["good"], &says["faults"], &says["kept"]["same"]), (&json!(false), &json!([]), &json!(true)));
    let causes: Vec<_> = says["unsure"].as_array().unwrap().iter().map(|one| one["cause"].as_str().unwrap()).collect();
    assert_eq!(causes, ["there was nothing at `world/nobody/lamp/power`", "the game never asked `damage`"]);
    // With a number that this game has.
    let fix = says["unsure"][0]["fix"].as_str().unwrap();
    let script = "a script such as `agentengine mod check lamps \"hold right; until life != 1000.0\"`";
    assert!(fix.starts_with("play longer: `agentengine mod check lamps --ticks 6000`. Or play"), "{fix}");
    assert!(fix.contains(script) && !fix.contains("score"), "{fix}");
    // In so few ticks nobody sees what a load does.
    let short = json!({"do": "check", "name": "lamps", "ticks": 59}).to_string();
    let says = tool::<Town>(&short, root.path(), || Ok(None)).unwrap();
    assert!(says["unsure"].to_string().contains("goes on from a save as before") && says["kept"].is_null(), "{says}");
}

#[test]
fn a_game_that_ends_before_the_save_is_never_good() {
    let says = check_forgetful(&counting(), Way::Quits);
    assert!(unknown(&says).contains("ended by itself in tick 105 of 600"), "{says}");
    assert!(says["kept"].is_null() && says["called"] == 105, "{says}");
    let says = check_forgetful(&counting(), Way::BreaksWithScore);
    assert!(says["good"] == false && says["kept"].is_null(), "{says}");
    assert!(says["faults"].to_string().contains("no room for a score"), "{says}");
}

/// Start with these mods and their code, and record from the first tick.
fn recorded<G: Game>(root: &TempDir, names: &[&str], player: Player) -> Session<G> {
    let choices = Selection { active: names.iter().map(|name| Choice::with_code(*name)).collect() };
    let mut session = Session::<G>::selected(1, None, root.path().into(), player, &choices).unwrap();
    session.record().unwrap();
    session
}

#[test]
fn what_a_mod_has_sent_is_not_in_the_recording_and_comes_once() {
    let root = folder();
    let sends = fixed(json!([["send", {"hit": 1.0}]]), json!(null));
    install(root.path(), "lamps", "sends = ['Hit']\nevery = 400", &sends);
    let mut session = recorded::<Post>(&root, &["lamps"], Player::default());
    (0..600).for_each(|_| session.step());
    assert_eq!(session.state.game.came, 1);
    let replay = session.finish().unwrap();
    assert!(replay.commands.is_empty(), "it has what the mod has sent");
    let file = root.path().join("play.replay");
    fs::write(&file, replay.to_bytes()).unwrap();
    let says = asked::<Post>(&root, file.to_str()).unwrap();
    is_good(&says);
    assert_eq!(says["acts"], json!({"send": 1}));
    // What the game tells without the mod too is not told. So there it was another number.
    let notes = says["notes"].to_string();
    assert!(notes.contains("commands that came: one"), "{says}");
}

#[test]
fn check_takes_no_recording_from_the_middle_of_a_game() {
    let root = folder();
    install(root.path(), "lamps", WANTS_SCORE, &fixed(json!([]), json!(5)));
    let mut session = Session::<Town>::new(1, None, root.path().into()).unwrap();
    session.step();
    session.record().unwrap();
    session.step();
    let file = root.path().join("later.replay");
    fs::write(&file, session.finish().unwrap().to_bytes()).unwrap();
    let fault = asked::<Town>(&root, file.to_str()).unwrap_err();
    assert!(fault.cause.contains("in the middle") && fault.file.ends_with("later.replay"), "{fault}");
    fs::write(&file, [7; 40]).unwrap();
    assert!(asked::<Town>(&root, file.to_str()).is_err());
}

#[test]
fn check_runs_the_code_of_a_folder_and_never_that_of_a_pack() {
    let root = folder();
    let writes = fixed(json!([["write", "score", 3]]), json!(5));
    install(root.path(), "lamps", WRITES, &writes);
    let place = root.path().join("mods/lamps");
    is_good(&asked::<Town>(&root, None).unwrap());
    // The same mod as somebody else gives it away.
    let mods = root.path().join("mods");
    crate::mods::pack(&place, &root.path().join("lamps.mod")).unwrap();
    fs::remove_dir_all(&place).unwrap();
    fs::rename(root.path().join("lamps.mod"), mods.join("lamps.mod")).unwrap();
    let says = asked::<Town>(&root, None).unwrap();
    assert!(unknown(&says).contains("`lamps` is a pack with code, and that did not run here"), "{says}");
    assert!(says.get("acts").is_none() && says.get("called").is_none(), "{says}");
    // Also not if a folder needs it.
    fs::rename(mods.join("lamps.mod"), mods.join("other.mod")).unwrap();
    assert!(asked::<Town>(&root, None).is_err(), "there is no `lamps`");
    fs::rename(mods.join("other.mod"), mods.join("lamps.mod")).unwrap();
    install(root.path(), "own", WRITES, &writes);
    let text = fs::read_to_string(mods.join("own/mod.toml")).unwrap();
    fs::write(mods.join("own/mod.toml"), format!("after = ['lamps']\n{text}")).unwrap();
    let own = json!({"do": "check", "name": "own", "ticks": 600}).to_string();
    let says = tool::<Town>(&own, root.path(), || Ok(None)).unwrap();
    assert!(unknown(&says).contains("`lamps` is a pack with code"), "{says}");
    assert_eq!((&says["called"], &says["acts"]), (&json!(600), &json!({"write": 600})), "{says}");
}

#[test]
fn a_yes_in_a_recording_is_none() {
    let root = folder();
    let mods = root.path().join("mods");
    // Whoever runs it hears of it.
    install(root.path(), "lamps", WRITES, &guest("", "unreachable", "REPLY0", &[packed(json!([[], null]))]));
    crate::mods::pack(&mods.join("lamps"), &root.path().join("lamps.mod")).unwrap();
    fs::remove_dir_all(mods.join("lamps")).unwrap();
    fs::rename(root.path().join("lamps.mod"), mods.join("lamps.mod")).unwrap();
    install(root.path(), "own", WRITES, &fixed(json!([["write", "score", 3]]), json!(5)));
    let text = fs::read_to_string(mods.join("own/mod.toml")).unwrap();
    fs::write(mods.join("own/mod.toml"), format!("after = ['lamps']\n{text}")).unwrap();

    let permissions = Settings::of::<Town>().mods;
    let listed = Choosing::new(root.path(), None, GameKind::of::<Town>(), permissions, Selection::default()).list();
    let digest = listed.into_iter().find(|one| one.name == "lamps").unwrap().digest;
    // Somebody has played with that code, has said yes to it there, and the game has kept that as well.
    let mut player = Player::default();
    player.keep(&Kept::from_map(&BTreeMap::from([("lamps".to_owned(), json!(digest))])));
    let mut session = recorded::<Town>(&root, &["lamps", "own"], player);
    session.send(Command::Allow(digest.clone()));
    (0..100).for_each(|_| session.step());
    let log = session.log(Tick(0)).iter().map(|(_, event)| event.to_string()).collect::<String>();
    assert!(log.contains("mod `lamps`"), "it has run there: {log}");
    let listed = session.mods.borrow_mut().list();
    assert!(listed.iter().any(|one| one.name == "lamps" && one.allowed && one.digest == digest), "{listed:?}");
    let replay = session.finish().unwrap();
    assert_eq!(replay.commands.len(), 1);
    let file = root.path().join("play.replay");
    fs::write(&file, replay.to_bytes()).unwrap();

    let asked = json!({"do": "check", "name": "own", "play": file.to_str(), "ticks": 600}).to_string();
    let says = tool::<Town>(&asked, root.path(), || Ok(None)).unwrap();
    assert!(unknown(&says).contains("`lamps` is a pack with code, and that did not run here"), "{says}");
    assert_eq!((&says["faults"], &says["called"]), (&json!([]), &json!(600)), "{says}");
}
