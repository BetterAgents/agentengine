//! Mods that do what they must not.
use super::*;

const REPLY: &str = "REPLY0";

#[test]
fn code_that_never_ends_or_breaks_stops_nothing_and_is_off_after_a_while() {
    let endless = "loop br 0 end unreachable";
    let quiet = packed(json!([[], null]));
    for (begin, tick, answer) in [("", endless, REPLY), ("", "unreachable", REPLY), (endless, REPLY, REPLY)] {
        let (_root, mut play) = with(WANTS, &guest(begin, tick, answer, std::slice::from_ref(&quiet)));
        go(&mut play, 100);
        assert_eq!((play.tick().0, play.game().price), (100, 200));
        let log = told(&play);
        assert!(begin.is_empty() == log.contains("disabled after 60 failed ticks"), "{log}");
        assert!(log.contains("mod `lamps`: ") && log.lines().count() < 12, "{log}");
        play.check().unwrap();
        // A new beginning tries it again.
        play.restart().unwrap().step(1);
        assert!(play.host.session.state.mods.is_some());
    }
    let (_root, mut play) = with(WANTS, &guest("", REPLY, endless, &[quiet]));
    go(&mut play, 100);
    assert_eq!(play.game().price, 200);
    play.check().unwrap();
}

#[test]
fn a_mod_that_wants_more_memory_than_there_is_for_it_is_stopped() {
    let grow = "loop i32.const 1 memory.grow i32.const -1 i32.ne br_if 0 end REPLY0";
    let (_root, mut play) = with(WANTS, &guest("", grow, "REPLY0", &[packed(json!([[["write", "score", 5]], null]))]));
    go(&mut play, 100);
    assert_eq!((play.game().score, play.game().price), (0, 200));
    assert!(told(&play).contains("disabled after 60 failed ticks"), "{}", told(&play));
    play.check().unwrap();
}

#[test]
fn a_mod_can_keep_much_in_every_tick_but_not_more_than_its_share() {
    let kept = packed(json!([[], "x".repeat(60_000)]));
    let (_root, mut play) = with("", &guest("", "REPLY0", "REPLY0", &[kept]));
    play.step(200);
    assert!(play.log().is_empty(), "{}", told(&play));
    // A save has it once, with two letters for a byte.
    let size = play.save_bytes().len();
    assert!((120_000..130_000).contains(&size), "{size}");
    play.check().unwrap();
    // More than that is a failed tick.
    let large = packed(json!([[["write", "score", 5]], "x".repeat(70_000)]));
    let (_root, mut play) = with(WANTS, &guest("", "REPLY0", "REPLY0", &[large]));
    play.step(3);
    assert!(play.game().score == 0 && told(&play).contains("mod `lamps`: "), "{}", told(&play));
}

#[test]
fn a_request_without_a_right_is_left_out_alone() {
    let wrong = [
        json!(["write", "life", 1]),
        json!(["write", "world/hall", null]),
        json!(["write", "world/*/lamp/power", 3]),
        json!(["write", "world/hall/lamp/power", 9]),
        json!(["write", "world/hall/lamp/power", "nan"]),
        json!(["write", "world//lamp/power", 3]),
        json!(["write", "world/../lamp/power", 3]),
        json!(["spawn", "owl", "a", [0, 0, 0]]),
        json!(["remove", "hall"]),
        json!(["remove", "flying"]),
        json!(["send", "leave"]),
        json!(["send", {"hit": "much"}]),
    ];
    for wrong in wrong.chunks(4) {
        let acts = Value::Array([wrong, &[json!(["write", "world/hall/lamp/power", 3])]].concat());
        let (_root, mut play) = with(WANTS, &fixed(acts, json!(1)));
        play.step(1);
        assert_eq!(play.get("world/hall/lamp/power").unwrap(), 3., "the right one happens");
        assert_eq!((play.game().life, play.game().world.len()), (1000., 2));
        let log = told(&play);
        assert_eq!(log.matches("mod `lamps`: ").count(), wrong.len(), "{log}");
        play.check().unwrap();
    }
}

#[test]
fn requests_that_cannot_be_done_end_the_tick_and_then_the_mod() {
    let kinds: [fn(usize) -> Value; 4] = [
        |n| json!(["write", format!("world/nobody-{n}/lamp/power"), 1]),
        |n| json!(["write", format!("life/{n}"), 1]),
        |n| json!(["remove", format!("fly-{n}")]),
        |n| json!(["write", "score", format!("much-{n}")]),
    ];
    for wrong in kinds {
        let acts = |count: usize| {
            let wrong: Vec<Value> = (0..count).map(wrong).collect();
            Value::Array([wrong, vec![json!(["write", "score", 5])]].concat())
        };
        let (_root, mut play) = with(WANTS, &fixed(acts(7), json!(1)));
        play.step(100);
        assert!(play.game().score == 5 && !told(&play).contains("disabled"), "{}", told(&play));
        let (_root, mut play) = with(WANTS, &fixed(acts(255), json!(1)));
        play.step(100);
        let log = told(&play);
        assert!(play.game().score == 0 && log.contains("disabled after 60 failed ticks"), "{log}");
        let run = &play.host.session.state.mods_broken().unwrap()["lamps"].why;
        assert!(run.contains("8 of its requests in this tick could not be done"), "{run}");
        play.check().unwrap();
    }
}

#[test]
fn what_a_mod_looks_at_has_an_end() {
    let crowd = |play: &mut Play<Town>, many: usize| {
        let world = &mut play.game_mut().world;
        for at in 0..many {
            let one = world.spawn(&format!("lamp-{at}"));
            world.insert(one, Lamp { power: 1. });
        }
    };
    let many: Vec<String> = (0..256).map(|n| format!("'world/a*{n}/lamp/power'")).collect();
    // Nothing fits the second list, which costs the same.
    for reads in ["'world/*/*'".to_owned(), many.join(", ")] {
        let (_root, mut play) = with(&format!("reads = [{reads}]\ndoes = ['write:score']"), &counting());
        crowd(&mut play, 2000);
        play.step(100);
        let log = told(&play);
        assert!(log.contains("among more than") && log.contains("disabled after 60 failed ticks"), "{log}");
        assert_eq!(play.game().score, 0);
    }
    let (_root, mut play) = with("reads = ['world/*/lamp/power']\ndoes = ['write:score']", &counting());
    // Each lamp is one of many, a part itself, and its power is one more.
    let most = Share::of(1).parts / 3;
    crowd(&mut play, most - 5);
    play.step(50);
    assert!(play.game().score > 0 && play.log().is_empty(), "{}", told(&play));
    let score = play.game().score;
    crowd(&mut play, 5);
    play.step(1);
    assert!(play.game().score == score && told(&play).contains("among more than 8192"), "{}", told(&play));
}

#[test]
fn a_mod_adds_and_removes_only_so_many_entities_in_a_tick() {
    let root = folder();
    let parts: String = (0..99).map(|n| format!("[parts.p{n}]\nlamp.power = 1\n")).collect();
    fs::write(root.path().join("assets/prefabs/swarm.toml"), format!("spawned = true\n{parts}")).unwrap();
    let acts = Value::Array(vec![json!(["spawn", "swarm", "", [0, 0, 0]]); 256]);
    install(root.path(), "lamps", "does = ['spawn:*']", &fixed(acts, json!(1)));
    let mut play = play(&root, &["lamps"]);
    play.step(1);
    assert_eq!(play.game().world.len(), 2 + 200, "{}", told(&play));
    assert!(told(&play).contains("adds or removes more than 56 entities"), "{}", told(&play));

    let remove = fixed(json!([["remove", "crowd"], ["remove", "few"]]), json!(1));
    let (_root, mut play) = with("does = ['remove:*']", &remove);
    let world = &mut play.game_mut().world;
    for (name, count) in [("crowd", 300), ("few", 250)] {
        let parent = world.spawn(name);
        for _ in 0..count {
            let one = world.spawn("");
            world.attach(one, Some(parent)).unwrap();
        }
    }
    play.step(1);
    assert_eq!(play.game().world.len(), 2 + 301, "{}", told(&play));
}

#[test]
fn too_many_acts_values_and_texts_have_an_end() {
    let many = |count: usize, act: Value| Value::Array(vec![act; count]);
    let (_root, mut play) = with(WANTS, &fixed(many(257, json!(["write", "score", 5])), json!(1)));
    play.step(3);
    assert!(play.game().score == 0 && told(&play).contains("256 actions"), "{}", told(&play));

    // 256 of them in each tick.
    let (_root, mut play) = with(WANTS, &fixed(many(256, json!(["spawn", "firefly", "fly", [0, 1, 0]])), json!(1)));
    play.step(3);
    assert_eq!(play.game().world.len(), 2 + 3 * 256);
    play.check().unwrap();

    let long = "x".repeat(900);
    let (_root, mut play) = with(WANTS, &fixed(many(256, json!(["tell", long])), json!(1)));
    play.step(64);
    let log = play.log();
    assert!(log.len() < 80 && log.iter().any(|line| line.contains("into the log")), "{}", log.len());
    assert!(log.iter().any(|line| line.contains("more than a recording can hold")));
    play.check().unwrap();

    let (_root, mut play) = with(WANTS, &counting());
    for at in 0..2000 {
        let world = &mut play.game_mut().world;
        let one = world.spawn(&format!("{}-{at}", "x".repeat(600)));
        world.insert(one, Lamp { power: 1. });
    }
    play.step(2);
    assert!(told(&play).contains("it reads more than 1024 KB"), "{}", told(&play));
    assert_eq!(play.game().score, 0);
}

#[test]
fn words_of_a_mod_are_shown_without_what_a_terminal_obeys() {
    let acts = json!([
        ["tell", "\u{1b}[2J\u{202e}red\u{7}"],
        ["remove", "\u{1b}]0;title\u{7}"],
        ["write", format!("world/{}/lamp/power", "a".repeat(200_000)), 1],
    ]);
    let (_root, mut play) = with(WANTS, &fixed(acts, json!(1)));
    play.step(2);
    let log = told(&play);
    assert!(!log.contains(['\u{1b}', '\u{7}', '\u{202e}']) && log.contains("red"), "{log}");
    assert!(log.len() < 8000, "{}", log.len());
}

#[test]
fn a_mod_can_remove_what_it_may_name_and_the_game_goes_on() {
    let wants = "does = ['remove:*', 'write:world/*/lamp/power']";
    let acts =
        json!([["remove", "hall"], ["write", "world/hall/lamp/power", 1], ["remove", "gate"], ["remove", "hall"]]);
    let (_root, mut play) = with(wants, &fixed(acts, json!(1)));
    play.step(5);
    assert!(play.game().world.is_empty(), "{}", told(&play));
    play.check().unwrap();
}

#[test]
fn a_text_for_an_endless_number_is_none() {
    let wants = "sends = ['Hit']\nanswers = ['damage']\ndoes = ['write:world/*/fog/**']";
    for text in ["nan", "inf", "-inf"] {
        let acts = json!([
            ["write", "world/hall/fog", {"depth": 1}],
            ["write", "world/hall/fog/depth", text],
            ["write", "world/gate/fog", {"depth": text}],
            ["send", {"hit": text}],
        ]);
        let (_root, mut play) = with(wants, &fixed(acts, json!(text)));
        play.send(Command::Hit(2.)).step(1);
        assert_eq!(play.game().life, 998., "{text}: {}", told(&play));
        assert_eq!(play.get("world/hall/fog/depth").unwrap(), 1., "{text}");
        assert!(play.get("world/gate/fog").is_err(), "{text}");
        assert_eq!(told(&play).matches("expected a number").count(), 4, "{}", told(&play));
        play.check().unwrap();
    }
    // The game itself can write down any number.
    let mut play = with(wants, &fixed(json!([]), json!(1))).1;
    play.set("world/hall/fog", json!({"depth": "inf"})).unwrap();
    assert_eq!(play.value("world/hall/fog/depth").unwrap(), "inf");
}

#[test]
fn only_a_sound_that_is_there_is_played() {
    let root = folder();
    fs::create_dir_all(root.path().join("assets/sounds")).unwrap();
    for file in ["pop.wav", "tap-1.wav", "tap-2.wav"] {
        fs::write(root.path().join("assets/sounds").join(file), crate::sound::wav(8000, &[1; 64])).unwrap();
    }
    let play_it = |name: &str| json!(["play", name, null]);
    let long = "x".repeat(600);
    let acts =
        Value::Array(["pop", "tap", "click", "sounds/pop.wav", "gone", "\u{1b}[2J", &long].map(play_it).to_vec());
    install(root.path(), "lamps", WANTS, &fixed(acts, json!(1)));
    let mut play = play(&root, &["lamps"]);
    play.step(1);
    assert_eq!(play.sounds(), ["pop", "tap", "click", "sounds/pop.wav"]);
    let log = told(&play);
    assert!(log.contains("there is no sound `gone`"), "{log}");
    assert_eq!(log.matches("the name of a sound has at most 512 visible bytes").count(), 1, "{log}");
}

#[test]
fn what_a_mod_adds_never_has_a_name_of_the_game() {
    let long = "é".repeat(100);
    let acts = json!([
        ["spawn", "firefly", "hall", [0, 0, 0]],
        ["spawn", "firefly", "\u{1b}[2J\u{202e}key", [0, 0, 0]],
        ["spawn", "firefly", long, [0, 0, 0]],
        ["remove", "lamps:hall"],
        ["spawn", "firefly", "", [0, 0, 0]],
    ]);
    let (_root, mut play) = with("does = ['spawn:*', 'remove:lamps:*']", &fixed(acts, json!(1)));
    play.step(1);
    let world = &play.game().world;
    let names: Vec<String> = world.entities().map(|one| world.label(one)).collect();
    assert_eq!(names, ["hall", "gate", "#2", "lamps:[2Jkey", &format!("lamps:{}", "é".repeat(32))]);
    assert!(play.log().is_empty(), "{}", told(&play));
    play.check().unwrap();
}

#[test]
fn a_mod_hangs_nothing_on_another_thing_without_that_right() {
    let write = json!([["write", "world/hall/parent", "gate"]]);
    let of = |world: &World| world.parent(world.find("hall").unwrap());
    // The game allows only what it names itself.
    let (_root, mut play) = with("does = ['write:world/*/parent']", &fixed(write, json!(1)));
    play.step(1);
    assert!(of(&play.game().world).is_none() && told(&play).contains("lets no mod do"), "{}", told(&play));
}
