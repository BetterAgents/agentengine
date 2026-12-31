//! Guests written by hand, so that each does exactly one thing. `crates/game/tests/mods.rs` has a real one.
use super::*;
use crate::Play;
use crate::mods::share::Share;
use crate::mods::{Choice, Consent, Manifest, Selection};
use crate::prelude::*;
use crate::session::Session;
use agentengine_mods::pack::encode;
use agentengine_reflect::json;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

mod check;
mod consent;
#[cfg(feature = "mods-fast")]
mod engines;
#[cfg(all(feature = "physics", feature = "physics-flat"))]
mod extreme;
#[cfg(feature = "physics")]
mod grows;
mod honest;
mod hostile;
#[cfg(feature = "physics")]
mod in_play;
mod order;
mod pace;
mod page;
mod places;
#[cfg(all(feature = "physics", feature = "physics-flat", feature = "multiplayer"))]
mod reach;
#[cfg(all(feature = "physics", feature = "remote"))]
mod search;
mod shares;
mod store;

#[derive(Clone, Reflect, Component)]
struct Lamp {
    #[reflect(min = 0., max = 5.)]
    power: f32,
}
/// Its field has no limits, as most have none.
#[derive(Clone, Reflect, Component)]
struct Fog {
    depth: f32,
}
/// It can be large.
#[derive(Clone, Reflect, Component)]
struct Notes {
    all: Vec<f32>,
}
/// Its map can be large too, and is short to write.
#[derive(Clone, Default, Reflect, Component)]
#[reflect(default)]
struct Field {
    size: f32,
    cells: agentengine_sprite::Cells,
}
#[derive(Clone, Reflect)]
struct Town {
    world: World,
    life: f32,
    score: u32,
    price: u32,
}
#[derive(Clone, Reflect)]
enum Command {
    Hit(f32),
    Leave,
    Crowd(u32),
    Allow(String),
    Ask(u32),
    AskWrongly,
}
impl Game for Town {
    const NAME: &str = "town";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["world/**", "life", "score"],
            sends: &["Hit", "Allow"],
            does: &[
                "write:world/*/lamp/**",
                "write:world/*/fog/**",
                "write:world/*/notes/**",
                "write:world/*/field/**",
                "write:score",
                "spawn:*",
                "remove:*",
                "play",
                "tell",
            ],
            answers: &[("damage", f32::describe), ("price", u32::describe)],
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>();
        types.add::<Fog>();
        types.add::<Notes>();
        types.add::<Field>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        for name in ["hall", "gate"] {
            let one = world.spawn(name);
            world.insert(one, Lamp { power: 1. });
        }
        Ok(Self { world, life: 1000., score: 0, price: 0 })
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Hit(by) => self.life -= step.ask("damage", *by),
                Command::Leave => panic!("nobody can leave"),
                Command::Allow(digest) => step.allow_mod_code("lamps", digest),
                Command::Ask(count) => {
                    self.price = (0..*count).filter(|_| step.ask("price", 1_u32) == 7).count() as u32;
                }
                Command::AskWrongly => self.price = step.ask("damage", 1_u32),
                Command::Crowd(count) => (0..*count).for_each(|_| _ = self.world.spawn("")),
            }
        }
        if step.tick.0 % 5 == 2 {
            self.price += step.ask("price", 10_u32);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

const WANTS: &str = "reads = ['life', 'world/*/lamp/power']\nsends = ['Hit']\nanswers = ['damage', 'price']\n\
    does = ['write:world/*/lamp/power', 'write:score', 'spawn:firefly', 'remove:lamps:fly*', 'play', 'tell']";

/// `REPLY0` in the code is the first of these replies. `$n` counts what somebody wants to count.
fn guest(on_begin: &str, on_tick: &str, on_answer: &str, replies: &[Vec<u8>]) -> Vec<u8> {
    // There is a null at the start of the memory.
    guest_that_keeps("24)", on_begin, on_tick, on_answer, "i64.const 1", replies)
}
/// After the pages of its memory and a bracket `pages` may have more parts of a module.
fn guest_that_keeps(pages: &str, begin: &str, tick: &str, answer: &str, keep: &str, replies: &[Vec<u8>]) -> Vec<u8> {
    let (mut data, mut text) = (String::new(), [begin, tick, answer, keep].map(str::to_owned));
    let mut at = 1024 + replies.iter().map(Vec::len).sum::<usize>();
    // From the last one down, as the name of the first is the beginning of others.
    for (number, reply) in replies.iter().enumerate().rev() {
        at -= reply.len();
        write!(data, "(data (i32.const {at}) \"").unwrap();
        reply.iter().for_each(|byte| write!(data, "\\{byte:02x}").unwrap());
        data.push_str("\")\n");
        for text in &mut text {
            *text = text.replace(&format!("REPLY{number}"), &format!("i64.const {}", (at << 32) | reply.len()));
            *text = text.replace(&format!("PLACE{number}"), &format!("i32.const {}", at));
        }
    }
    let [on_begin, on_tick, on_answer, on_keep] = text;
    let text = format!(
        r#"(module
        (import "engine" "log" (func $log (param i32 i32)))
        (memory (export "memory") {pages}
        (global $n (mut i32) (i32.const 0))
        (func $nothing)
        {data}
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 1310720)
        (func (export "mod_call") (param $what i32) (param $at i32) (param $size i32) (result i64)
            local.get $what i32.eqz if {on_begin} i64.const 1 return end
            local.get $what i32.const 1 i32.eq if {on_tick} return end
            local.get $what i32.const 3 i32.eq if {on_keep} return end
            {on_answer}))"#
    );
    wat::parse_str(&text).unwrap_or_else(|fault| panic!("{fault}: {text}"))
}
fn packed(value: Value) -> Vec<u8> {
    encode(&value).unwrap()
}
/// Always the same acts and the same answer.
fn fixed(acts: Value, answer: Value) -> Vec<u8> {
    guest("", "REPLY0", "REPLY1", &[packed(json!([acts, null])), packed(answer)])
}
/// It counts its ticks and answers, keeps the number, writes it into `score` and answers with it.
fn counting() -> Vec<u8> {
    let ticks = packed(json!([[["write", "score", 0]], 0]));
    let next = "global.get $n i32.const 1 i32.add i32.const 100 i32.rem_u global.set $n";
    let store = |place: &str, back: usize| format!("{place} i32.const {back} i32.add global.get $n i32.store8");
    let on_tick = [next, &store("PLACE0", ticks.len() - 3), &store("PLACE0", ticks.len() - 1), "REPLY0"].join("\n");
    let on_answer = [next, &store("PLACE1", 1), "REPLY1"].join("\n");
    let on_keep = [&store("PLACE1", 1), "REPLY1"].join("\n");
    let on_begin = "local.get $at i32.load8_u offset=2 i32.const 3 i32.eq
        if local.get $at i32.load8_u offset=3 global.set $n end";
    guest_that_keeps("40)", on_begin, &on_tick, &on_answer, &on_keep, &[ticks, packed(json!(0))])
}

fn install(root: &Path, name: &str, wants: &str, wasm: &[u8]) {
    let folder = root.join("mods").join(name);
    fs::create_dir_all(&folder).unwrap();
    let text = format!("name = '{name}'\nversion = '1.0.0'\ngame = 'town'\n[code]\nfile = 'mod.wasm'\n{wants}");
    fs::write(folder.join("mod.toml"), text).unwrap();
    fs::write(folder.join("mod.wasm"), wasm).unwrap();
}
fn folder() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("assets/prefabs")).unwrap();
    fs::write(root.path().join("assets/prefabs/firefly.toml"), "spawned = true\nlamp.power = 2").unwrap();
    fs::write(root.path().join("assets/prefabs/leaf.toml"), "spawned = true\ntransform2 = {}").unwrap();
    root
}
fn play(root: &TempDir, names: &[&str]) -> Play<Town> {
    let choices = Selection { active: names.iter().map(|name| Choice::with_code(*name)).collect() };
    Play::with_mods(root.path(), 1, None, &choices).unwrap()
}
/// A game with one mod, which has the share of one of so many.
fn beside(root: &TempDir, sandbox: &dyn Sandbox, mods: usize) -> Play<Town> {
    let mut play = play(root, &["lamps"]);
    let session = &mut play.host.session;
    let base = session.base().clone();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, &base).0;
    runner.share = Share::of(mods);
    let one = &mut runner.mods[0];
    one.share = runner.share;
    let limits = one.share.limits;
    one.module = Some(sandbox.compile(&one.program.as_ref().unwrap().wasm, limits).unwrap());
    session.run_mods(&["lamps".to_owned()], Box::new(runner));
    play.still()
}

/// A game with one mod.
fn with(wants: &str, wasm: &[u8]) -> (TempDir, Play<Town>) {
    let root = folder();
    install(root.path(), "lamps", wants, wasm);
    let play = play(&root, &["lamps"]);
    (root, play)
}
/// Play up to a tick as somebody does who strikes now and then.
fn go(play: &mut Play<Town>, until: u64) {
    while play.tick().0 < until {
        if play.tick().0 % 7 == 3 {
            play.send(Command::Hit(2.));
        }
        play.step(1);
    }
}
fn told(play: &Play<Town>) -> String {
    play.log().join("\n")
}

#[test]
fn a_mod_acts_and_answers_and_is_played_without_its_code() {
    let acts = json!([
        ["write", "world/hall/lamp/power", 2.5],
        ["send", {"hit": 1.0}],
        ["play", "bell", null],
        ["tell", "ready"],
    ]);
    let (root, mut play) = with(WANTS, &fixed(acts, json!(0.5)));
    go(&mut play, 60);
    assert_eq!(play.get("world/hall/lamp/power").unwrap(), 2.5);
    assert_eq!(play.get("world/gate/lamp/power").unwrap(), 1.);
    // Its command comes in each tick, and each strike takes what the mod says.
    let strikes = 60 + (0..60).filter(|tick| tick % 7 == 3).count();
    assert_eq!(play.game().life, 1000. - 0.5 * strikes as f32);
    // 0.5 is no price.
    assert_eq!(play.game().price, 120);
    let log = told(&play);
    assert!(log.contains("info: ready") && log.contains("mod `lamps`: its answer to `price`"), "{log}");
    play.check().unwrap();

    let file = root.path().join("a.replay");
    play.record(&file).unwrap();
    let replay = agentengine_sim::Replay::from_bytes(&fs::read(&file).unwrap()).unwrap();
    let mut plain = Session::<Town>::new(1, None, root.path().into()).unwrap();
    assert!(plain.base().layers.is_none());
    plain.play(replay).unwrap();
    while plain.is_played() {
        plain.step();
    }
    assert_eq!(plain.hash(), play.hash());
    assert!(plain.state.mods_keeps().is_none(), "a mod that keeps nothing leaves nothing");
}

#[test]
fn a_mod_goes_on_from_a_save_a_copy_and_a_new_beginning() {
    for every in [1, 7] {
        let (_root, mut play) = with(&format!("{WANTS}\nevery = {every}"), &counting());
        go(&mut play, 95);
        let (save, moment) = (play.save_bytes(), play.copy());
        go(&mut play, 240);
        let end = (play.hash(), play.host.session.state.mods_keeps());
        assert!(play.game().score > 0 && end.1.is_some());
        play.check().unwrap();

        play.load_bytes(&save).unwrap();
        go(&mut play, 240);
        assert_eq!((play.hash(), play.host.session.state.mods_keeps()), end, "loaded, every {every}");
        play.back(&moment);
        go(&mut play, 240);
        assert_eq!((play.hash(), play.host.session.state.mods_keeps()), end, "back, every {every}");
        play.restart().unwrap();
        go(&mut play, 240);
        assert_eq!((play.hash(), play.host.session.state.mods_keeps()), end, "anew, every {every}");
        play.check().unwrap();
        // Somebody else with the same mod goes on from the save too.
        let mut other = play.another(9).unwrap();
        other.load_bytes(&save).unwrap();
        go(&mut other, 240);
        assert_eq!((other.hash(), other.host.session.state.mods_keeps()), end);
    }
}

#[test]
fn a_crash_leaves_a_state_from_which_the_mod_goes_on() {
    for every in [1, 7] {
        let (root, mut play) = with(&format!("{WANTS}\nevery = {every}"), &counting());
        go(&mut play, 95);
        let mut other = play.another(1).unwrap();
        play.host.session.loud = false;
        play.send(Command::Leave).step(1);
        let fault = play.host.session.broken.clone().unwrap();
        assert!(fault.cause.contains("nobody can leave"), "{fault}");
        let files = fs::read_dir(root.path().join(".x/crash")).unwrap().map(|file| file.unwrap().path());
        let state = files.into_iter().find(|file| file.to_string_lossy().ends_with(".state.json")).unwrap();
        other.load_bytes(&fs::read(state).unwrap()).unwrap();
        go(&mut other, 240);
        let mut whole = other.another(1).unwrap();
        go(&mut whole, 240);
        assert_eq!(other.hash(), whole.hash(), "every {every}");
        assert_eq!(other.host.session.state.mods_keeps(), whole.host.session.state.mods_keeps());
    }
}

#[test]
fn a_crash_in_a_large_world_does_not_wait_for_its_state() {
    let (_root, mut play) = with(WANTS, &counting());
    play.host.session.loud = false;
    play.send(Command::Crowd(50_000)).step(1).send(Command::Leave).step(1);
    let fault = play.host.session.broken.clone().unwrap();
    assert!(fault.fix.contains("the world is too large") && !fault.fix.contains("--state"), "{fault}");
}

#[test]
fn only_the_game_itself_asks_a_mod_and_not_a_copy_that_looks_ahead() {
    let (_root, mut play) = with(WANTS, &counting());
    go(&mut play, 30);
    let session = &play.host.session;
    let mut ahead = session.copy_with(session.controls.clone()).unwrap();
    ahead.set_free();
    let (score, life) = (ahead.state.game.score, ahead.state.game.life);
    ahead.send(Command::Hit(2.));
    (0..20).for_each(|_| ahead.step());
    assert_eq!((ahead.state.game.score, ahead.state.game.life), (score, life - 2.));
    go(&mut play, 60);
    play.check().unwrap();
}

#[test]
fn what_a_mod_adds_stands_as_its_prefab_does() {
    let wants = "does = ['spawn:*']\nevery = 100";
    // The first has no place of its own, and nothing in this world is flat yet.
    let acts = json!([["spawn", "firefly", "fly", [1, 2, 3]], ["spawn", "leaf", "leaf", [1, 2, 3]]]);
    let (_root, mut play) = with(wants, &fixed(acts, json!(1)));
    play.step(100);
    let world = &play.game().world;
    assert_eq!(world.len(), 4, "{}", told(&play));
    let fly = world.get::<Transform>(world.find("lamps:fly").unwrap()).unwrap();
    assert_eq!(fly.position, Vec3::new(1., 2., 3.));
    let leaf = world.get::<agentengine_world::Transform2>(world.find("lamps:leaf").unwrap()).unwrap();
    assert_eq!(leaf.position, Vec2::new(1., 2.));
}

#[test]
fn only_a_yes_of_the_player_and_of_the_game_lets_code_run() {
    let root = folder();
    install(root.path(), "lamps", WANTS, &counting());
    let files = Selection { active: vec![Choice::files("lamps")] };
    let mut plain = Play::<Town>::with_mods(root.path(), 1, None, &files).unwrap();
    go(&mut plain, 30);
    assert_eq!(plain.game().score, 0);
    assert!(plain.host.session.state.mods.is_none());

    // A yes to other code or to other rights is none.
    let manifest = Manifest::parse(&fs::read_to_string(root.path().join("mods/lamps/mod.toml")).unwrap()).unwrap();
    let code = manifest.code.unwrap();
    let digest = crate::mods::rights::digest("lamps", &code, &counting());
    let mut choice = Choice { code: Some(Consent::Exact { digest, rights: code }), ..Choice::files("lamps") };
    let run = |choice: &Choice| {
        let choices = Selection { active: vec![choice.clone()] };
        let mut play = Play::<Town>::with_mods(root.path(), 1, None, &choices).unwrap();
        go(&mut play, 30);
        (play.game().score > 0, told(&play))
    };
    assert_eq!(run(&choice), (true, String::new()));
    let toml = root.path().join("mods/lamps/mod.toml");
    let text = fs::read_to_string(&toml).unwrap();
    fs::write(&toml, text.replace("'life', ", "")).unwrap();
    let (runs, log) = run(&choice);
    assert!(!runs && log.contains("the code of `lamps` does not run: its code or what it asks for is new"), "{log}");
    fs::write(&toml, &text).unwrap();
    assert!(run(&choice).0);
    fs::write(root.path().join("mods/lamps/mod.wasm"), fixed(json!([]), json!(1))).unwrap();
    assert!(!run(&choice).0);
    fs::write(root.path().join("mods/lamps/mod.wasm"), counting()).unwrap();

    let own = fs::canonicalize(root.path().join("mods/lamps")).unwrap();
    choice.code = Some(Consent::Folder(own.clone()));
    assert!(run(&choice).0);
    choice.code = Some(Consent::Folder(own.join("..")));
    assert!(!run(&choice).0);
}

#[test]
fn a_mistake_in_the_rights_leaves_the_files_and_the_other_mods() {
    let root = folder();
    install(root.path(), "lamps", "reads = ['world/*/lmap']", &counting());
    install(root.path(), "count", WANTS, &counting());
    fs::create_dir_all(root.path().join("mods/lamps/prefabs")).unwrap();
    fs::write(root.path().join("mods/lamps/prefabs/owl.toml"), "lamp.power = 3").unwrap();
    let mut play = play(&root, &["lamps", "count"]);
    go(&mut play, 20);
    let log = told(&play);
    assert!(log.contains("the code of `lamps` does not run") && log.contains("did you mean `lamp`?"), "{log}");
    assert!(log.contains("mods/lamps/mod.toml"), "{log}");
    assert!(play.game().score > 0 && play.host.session.base().scenes.prefabs().any(|name| name == "owl"));
}

#[test]
fn answers_go_from_mod_to_mod_and_a_wrong_one_costs_only_its_mod() {
    let root = folder();
    install(root.path(), "wrong", WANTS, &fixed(json!([]), json!("a lot")));
    install(root.path(), "half", WANTS, &fixed(json!([]), json!(0.25)));
    let mut both = play(&root, &["half", "wrong"]);
    go(&mut both, 60);
    let strikes = (0..60).filter(|tick| tick % 7 == 3).count() as f32;
    assert_eq!(both.game().life, 1000. - 0.25 * strikes, "the value before the wrong one stands");
    let log = told(&both);
    assert!(log.contains("mod `wrong`: its answer to `damage`") && !log.contains("mod `half`: its answer to `damage`"));
    both.check().unwrap();
}

#[test]
fn new_code_takes_over_what_the_old_one_has_kept() {
    let (root, mut play) = with(WANTS, &counting());
    go(&mut play, 20);
    let wasm = root.path().join("mods/lamps/mod.wasm");
    let pause = || std::thread::sleep(std::time::Duration::from_millis(130));
    fs::write(&wasm, "broken").unwrap();
    pause();
    go(&mut play, 25);
    let log = told(&play);
    assert!(log.contains("expected a WebAssembly module"), "{log}");
    assert_eq!(play.game().score, 25 + (2..25).step_by(5).count() as u32 + 3, "the old one goes on");

    // The same with another act beside it.
    let before = play.game().score;
    let next = fixed(json!([["write", "world/hall/lamp/power", 4]]), json!(1));
    fs::write(&wasm, next).unwrap();
    pause();
    play.step(1);
    assert_eq!(play.get("world/hall/lamp/power").unwrap(), 4., "in the same tick");
    assert_eq!(play.game().score, before);
    fs::write(&wasm, counting()).unwrap();
    pause();
    play.step(1);
    assert!(play.game().score < before, "it has kept nothing in between");
    // The recording of all that needs no reload.
    play.check().unwrap();
}

#[test]
fn a_question_counts_only_since_the_mod_may_answer_it() {
    let (root, mut play) = with("answers = ['price']", &fixed(json!([]), json!(1)));
    play.step(20);
    install(root.path(), "lamps", "answers = ['price', 'damage']", &fixed(json!([]), json!(1)));
    std::thread::sleep(std::time::Duration::from_millis(130));
    play.step(10).send(Command::Hit(2.)).step(1);
    assert_eq!(play.game().life, 999., "{}", told(&play));
    let asks = play.host.session.state.mods_memory().unwrap().asks;
    assert_eq!(asks["price"], [1]);
    assert!(asks["damage"].len() == 1 && asks["damage"][0] > 20, "{asks:?}");
    play.check().unwrap();
}

#[test]
fn a_save_asks_for_a_mod_with_code_alone_and_a_recording_does_not() {
    let (root, mut play) = with(WANTS, &counting());
    go(&mut play, 50);
    let save = play.save_bytes();
    let file = root.path().join("a.replay");
    play.record(&file).unwrap();
    let replay = agentengine_sim::Replay::from_bytes(&fs::read(&file).unwrap()).unwrap();
    let mut plain = Play::<Town>::at(root.path().into(), 1, None).unwrap();
    assert!(crate::recording::missing_mods(&replay, plain.host.session.base()).is_empty());
    let fault = plain.load_bytes(&save).unwrap_err().to_string();
    assert!(fault.contains("lamps"), "{fault}");
    plain.load_without_missing_mods(&save).unwrap();
    assert_eq!((plain.tick(), plain.game().score), (Tick(50), play.game().score));
    plain.step(10);
    assert_eq!(plain.game().score, play.game().score, "nobody writes it any more");
}

/// No game has to allow it, and it stands beside the paths of the state.
#[test]
fn a_mod_reads_how_many_bodies_are_left_for_it() {
    let (_root, play) = with("reads = ['#bodies']", &fixed(json!([]), json!(1)));
    let session = &play.host.session;
    let base = session.base();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, base).0;
    runner.restore(&Keeps::default());
    for left in [24, 7] {
        runner.leaves(vec![left]);
        runner.tick(Tick(1), &session.state.game, base);
        let reads = runner.mods[0].running.as_ref().unwrap().reads();
        assert_eq!(json!(reads), json!({"#bodies": left}));
    }
}

#[test]
fn a_save_gives_a_mod_only_what_it_may_still_read() {
    let kept_by = |reads: &str| {
        let wants = format!("reads = [{reads}]\nanswers = ['damage']\nevery = 7");
        let (_root, mut play) = with(&wants, &fixed(json!([]), json!(1)));
        play.step(20);
        let keeps = play.host.session.state.mods_memory().unwrap().keeps;
        let session = &play.host.session;
        let base = session.base();
        (keeps, Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, base).0)
    };
    let (keeps, mut same) = kept_by("'life', 'world/*/lamp/power'");
    let (_, mut less) = kept_by("'world/hall/lamp/power'");
    let reads = |runner: &mut Runner| {
        runner.restore(&keeps);
        assert!(runner.wrong.is_empty());
        runner.mods[0].running.as_ref().unwrap().reads().keys().cloned().collect::<Vec<_>>()
    };
    assert_eq!(reads(&mut same), ["life", "world/gate/lamp/power", "world/hall/lamp/power"]);
    assert_eq!(reads(&mut less), ["world/hall/lamp/power"]);
}

#[test]
fn a_game_may_ask_more_than_a_mod_can_answer() {
    let (_root, mut play) = with(WANTS, &fixed(json!([]), json!(7)));
    for _ in 0..100 {
        play.send(Command::Ask(2000)).step(1);
        // In some ticks the game asks once more, and counts its own 10.
        assert!(play.game().price <= 1025 + 10, "{}", play.game().price);
    }
    let log = told(&play);
    assert_eq!(log.matches("more questions in this tick than it can answer").count(), 1, "{log}");
    assert!(!log.contains("disabled") && play.game().price >= 1023, "{}: {log}", play.game().price);
    play.check().unwrap();

    // What it keeps is no smaller with more questions, and counts once.
    let kept = packed(json!("x".repeat(60_000)));
    let large = packed(json!([[], "x".repeat(60_000)]));
    let wasm = guest_that_keeps("40)", "", "REPLY0", "REPLY1", "REPLY2", &[large, packed(json!(7)), kept]);
    let (_root, mut play) = with(WANTS, &wasm);
    for _ in 0..100 {
        play.send(Command::Ask(100)).step(1);
        assert!(play.game().price >= 100, "{}: {}", play.game().price, told(&play));
    }
    assert!(play.log().is_empty(), "{}", told(&play));
    play.check().unwrap();
}

#[test]
fn an_author_hears_what_the_code_logs_and_looks_for_in_vain() {
    let missed = json!([[], null, ["world/hall/lamb", "world/hall/lamp/power", "world/none/lamp/power", "life/x"]]);
    let text = b"ready\nalso\x1b!".to_vec();
    let [on_begin, on_tick] = [5, text.len()].map(|size| format!("PLACE2 i32.const {size} call $log"));
    let wasm = guest(&on_begin, &(on_tick + " REPLY0"), "REPLY1", &[packed(missed), packed(json!(1)), text]);
    let (_root, mut play) = with("reads = ['world/*/lamp', 'life']\nevery = 100", &wasm);
    play.step(100);
    let log = told(&play);
    assert_eq!(log.matches("info: ready").count(), 2, "at its start and in its only tick: {log}");
    assert!(log.contains("info: also") && !log.contains('\u{1b}'), "{log}");
    assert!(log.contains("it looks for `world/hall/lamb`"), "{log}");
    assert_eq!(log.matches("it looks for").count(), 1, "{log}");
}

#[test]
fn a_question_has_the_type_that_the_game_has_told() {
    let (_root, mut play) = with(WANTS, &fixed(json!([]), json!(1)));
    play.send(Command::Hit(1.)).send(Command::Ask(1)).step(3);
    assert!(play.log().is_empty(), "{}", told(&play));
    play.send(Command::AskWrongly).step(1);
    let log = told(&play);
    assert!(log.contains("asks `damage` with") && log.contains("(\"damage\", <u32>::describe)"), "{log}");
    // Also without any mod, so the one who writes the game hears it.
    let mut plain = Play::<Town>::at(folder().path().into(), 1, None).unwrap();
    plain.send(Command::AskWrongly).step(1);
    assert!(told(&plain).contains("asks `damage` with"), "{}", told(&plain));
}

#[test]
fn code_is_compiled_once() {
    let (_root, play) = with(WANTS, &counting());
    let session = &play.host.session;
    let base = session.base();
    let new = || Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, base).0;
    let module = |runner: &Runner| runner.mods[0].module.clone().unwrap();
    let mut runner = new();
    assert!(runner.mods[0].module.is_none(), "not before it runs");
    runner.restore(&Keeps::default());
    let first = module(&runner);
    runner.restore(&Keeps::default());
    assert!(Arc::ptr_eq(&first, &module(&runner)));
    // Other rights are another program with the same code.
    let mut next = new();
    next.mods[0].program.as_mut().unwrap().every = 5;
    runner.reload(next);
    assert_eq!(runner.mods[0].program.as_ref().unwrap().every, 5);
    assert!(Arc::ptr_eq(&first, &module(&runner)));
}

#[test]
fn a_game_that_takes_no_files_runs_the_code_alone() {
    let root = folder();
    install(root.path(), "lamps", WANTS, &counting());
    let choices = Selection { active: vec![Choice::with_code("lamps")] };
    let permissions = crate::Mods { files: false, ..Settings::of::<Town>().mods };
    let layers = choices.resolve(root.path(), None, "town", permissions).unwrap();
    assert_eq!((layers.with_code().count(), layers.of_files().count()), (1, 0));
    let choices = Selection { active: vec![Choice::files("lamps")] };
    assert!(choices.resolve(root.path(), None, "town", permissions).is_err());
}

#[test]
fn a_mod_that_has_said_too_much_rests_and_goes_on() {
    let mut acts = vec![json!(["tell", "x".repeat(900)]); 255];
    acts.push(json!(["write", "score", 5]));
    let acts = Value::Array(acts);
    let (_root, mut play) = with(WANTS, &fixed(acts, json!(1)));
    let mut wrote = Vec::new();
    for tick in 1..=80 {
        play.set("score", 0).unwrap();
        play.step(1);
        if play.game().score == 5 {
            wrote.push(tick);
        }
    }
    assert!(wrote.starts_with(&[1, 2, 3]) && wrote.contains(&64) && !wrote.contains(&40), "{wrote:?}");
    assert!(told(&play).contains("so it rests for a second"), "{}", told(&play));

    // Its code does not even run while it rests.
    let session = &play.host.session;
    let base = session.base();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, base).0;
    runner.restore(&Keeps::default());
    let ran = (1..=64).filter(|tick| {
        runner.tick(Tick(*tick), &session.state.game, base);
        let ran = runner.mods[0].ran;
        runner.keeps();
        ran
    });
    let ran: Vec<u64> = ran.collect();
    assert!(ran.starts_with(&[1, 2, 3]) && ran.ends_with(&[64]) && !ran.contains(&40), "{ran:?}");
}
