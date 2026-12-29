//! Mods that do what they must not.
use super::*;

const REPLY: &str = "REPLY0";

#[test]
fn code_that_never_ends_or_breaks_stops_nothing_and_is_off_after_a_while() {
    let endless = "loop br 0 end unreachable";
    let quiet = packed(json!([[], null]));
    for (begin, tick, answer) in [("", endless, REPLY), ("", "unreachable", REPLY), (endless, REPLY, REPLY)] {
        let (_root, mut play) = with(WANTS, &guest(begin, tick, answer, &[quiet.clone()]));
        go(&mut play, 100);
        assert_eq!((play.tick().0, play.game().price), (100, 200));
        let log = told(&play);
        assert!(begin.is_empty() == log.contains("disabled after 60 consecutive failed ticks"), "{log}");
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
fn a_request_without_a_right_is_left_out_alone() {
    let acts = json!([
        ["write", "life", 1],
        ["write", "world/hall", null],
        ["write", "world/*/lamp/power", 3],
        ["write", "world/hall/lamp/power", 9],
        ["write", "world/hall/lamp/power", "nan"],
        ["write", "world//lamp/power", 3],
        ["write", "world/../lamp/power", 3],
        ["spawn", "owl", "a", [0, 0, 0]],
        ["remove", "hall"],
        ["remove", "flying"],
        ["send", "leave"],
        ["send", {"hit": "much"}],
        ["write", "world/hall/lamp/power", 3],
    ]);
    let (_root, mut play) = with(WANTS, &fixed(acts, json!(1)));
    play.step(1);
    assert_eq!(play.get("world/hall/lamp/power").unwrap(), 3., "the right one happens");
    assert_eq!((play.game().life, play.game().world.len()), (1000., 2));
    assert!(told(&play).contains("mod `lamps`: it may not write `life`"), "{}", told(&play));
    play.check().unwrap();
}

#[test]
fn too_many_acts_values_and_texts_have_an_end() {
    let many = |count: usize, act: Value| Value::Array(vec![act; count]);
    let (_root, mut play) = with(WANTS, &fixed(many(257, json!(["write", "score", 5])), json!(1)));
    play.step(3);
    assert!(play.game().score == 0 && told(&play).contains("256 actions"), "{}", told(&play));

    // 256 of them in each tick, but not more entities than a game can bear.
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
    for at in 0..MAX_READS {
        let world = &mut play.game_mut().world;
        let one = world.spawn(&format!("lamp-{at}"));
        world.insert(one, Lamp { power: 1. });
    }
    play.step(2);
    assert!(told(&play).contains("it reads more than 10000 values"), "{}", told(&play));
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
