//! Each mod has its own share of a tick, whatever the others do.
use super::*;

#[test]
fn all_shares_together_are_not_more_than_one_alone_has() {
    let one = Share::of(1);
    for mods in 1..=MOST {
        let share = Share::of(mods);
        let all = [
            (share.parts, one.parts),
            (share.bytes, one.bytes),
            (share.changed, one.changed),
            (share.entities, one.entities),
            (share.acts, one.acts),
            (share.text, one.text),
            (share.limits.values, one.limits.values),
            (share.limits.bytes, one.limits.bytes),
            (share.limits.fuel as usize, one.limits.fuel as usize),
            // A tick and a new beginning come for each.
            (share.limits.calls - 2, one.limits.calls - 2),
        ];
        assert!(all.iter().all(|(own, most)| *own > 0 && own * mods <= *most && (own + 1) * mods > *most), "{mods}");
        // Each has the memory that a mod in Rust needs, also if that is more together.
        let memory = share.limits.memory;
        assert!(memory >= 24 << 16 && (memory == 24 << 16 || memory * mods <= one.limits.memory), "{mods}");
        for tick in 0..50 {
            assert_eq!((0..mods).filter(|turn| share.may_start(*turn, tick)).count(), 1);
        }
    }
}

/// What a small mod does in each tick, beside another one or alone.
fn small(beside: Option<(&str, &[u8])>, is_first: bool) -> (Vec<(u32, u32, Option<Value>)>, String) {
    let root = folder();
    let wants = "reads = ['life', 'world/*/lamp/power']\nanswers = ['price']\ndoes = ['write:score']";
    install(root.path(), "small", wants, &counting());
    if let Some((wants, wasm)) = beside {
        install(root.path(), "greedy", wants, wasm);
    }
    let names: &[&str] = match (beside, is_first) {
        (None, _) => &["small"],
        (_, true) => &["small", "greedy"],
        _ => &["greedy", "small"],
    };
    let mut play = play(&root, names);
    let world = &mut play.game_mut().world;
    for at in 0..60 {
        let one = world.spawn(&format!("lamp-{at}"));
        world.insert(one, Lamp { power: 1. });
    }
    let did = (0..150).map(|_| {
        play.send(Command::Ask(3)).step(1);
        let keeps = play.host.session.state.mods_keeps().map(|keeps| keeps["small"].clone());
        (play.game().score, play.game().price, keeps)
    });
    let did = did.collect();
    play.check().unwrap();
    (did, told(&play))
}

#[test]
fn a_greedy_mod_takes_nothing_from_a_small_one() {
    let alone = small(None, true);
    assert!(alone.1.is_empty() && alone.0.windows(2).all(|two| two[0].0 != two[1].0), "{}", alone.1);
    let quiet = packed(json!([[], null]));
    let all = |one: &dyn Fn(usize) -> Value| fixed(Value::Array((0..256).map(one).collect()), json!("much"));
    // It takes away what it adds, for a `*` costs more in a larger world.
    let moves = |n: usize| match n % 2 {
        0 => json!(["spawn", "firefly", "one", [0, 0, 0]]),
        _ => json!(["remove", "greedy:one"]),
    };
    let asks = "sends = ['Hit', 'Allow']\nanswers = ['damage']";
    let wide: String = (0..200).map(|n| format!("'world/a*{n}/lamp', ")).collect();
    let greedy = [
        // It never ends, or not when it is asked.
        ("", guest("", "loop br 0 end unreachable", "unreachable", &[]), "fuel"),
        (
            asks,
            guest("", "REPLY0", "loop br 0 end unreachable", &[packed(json!([[["send", {"hit": 0}]], null]))]),
            "fuel",
        ),
        ("", guest("", "unreachable", "unreachable", &[]), "unreachable"),
        (&format!("reads = [{wide}'world/**']"), guest("", "REPLY0", "REPLY0", &[quiet]), "among more than"),
        ("does = ['spawn:firefly', 'remove:greedy*']", all(&moves), "more than 128 things"),
        ("does = ['write:world/*/fog/**']", all(&|_| json!(["write", "world/hall/fog", {"depth": 1}])), "things"),
        ("does = ['write:world/*/fog/**']", all(&|n| json!(["write", format!("world/{n}/fog"), 1])), "no entity"),
        ("does = ['tell']", all(&|_| json!(["tell", "x".repeat(900)])), "it rests for a second"),
        ("", fixed(Value::Array(vec![json!(1); 60_000]), json!(1)), "more values and keys"),
        (asks, all(&|_| json!(["send", {"hit": 0}])), "more than 128 things"),
    ];
    for (wants, wasm, said) in greedy {
        for is_first in [true, false] {
            let (did, log) = small(Some((wants, &wasm)), is_first);
            assert!(!log.contains("mod `small`"), "{log}");
            assert!(log.contains("greedy") && log.contains(said), "{said}: {log}");
            assert!(did == alone.0, "{said}, {is_first}: {log}");
        }
    }
}

#[test]
fn what_is_more_than_the_share_is_left_out_and_told_once() {
    let writes = |count: usize| {
        let write = |n: usize| json!(["write", format!("world/{}/lamp/power", ["hall", "gate"][n / 128]), 3]);
        fixed(Value::Array((0..count).map(write).collect()), json!(1))
    };
    let quiet = fixed(json!([]), json!(1));
    for (mods, gate) in [(1, 3.), (2, 1.)] {
        let root = folder();
        install(root.path(), "lamps", WANTS, &writes(200));
        install(root.path(), "quiet", WANTS, &quiet);
        let mut play = play(&root, &["lamps", "quiet"][..mods]);
        play.step(130);
        let log = told(&play);
        assert_eq!(
            [play.get("world/hall/lamp/power"), play.get("world/gate/lamp/power")].map(Result::unwrap),
            [3., gate]
        );
        // The others are left out. It is no failure, so the mod stays on.
        assert_eq!(log.matches("asks for more than 128 things in this tick").count(), mods - 1, "{log}");
        assert!(!log.contains("disabled"), "{log}");
        play.check().unwrap();
    }
}

#[test]
fn a_long_list_of_rights_makes_a_request_count_for_more() {
    let rights: String = (0..100).map(|n| format!("'write:world/{}{n}/lamp/power', ", "x".repeat(30))).collect();
    let acts = Value::Array(vec![json!(["spawn", "firefly", "", [0, 0, 0]]); 256]);
    let wants = format!("does = [{rights}'spawn:firefly']");
    let (_root, mut play) = with(&wants, &fixed(acts, json!(1)));
    play.step(1);
    // The rights have 5,200 bytes.
    assert_eq!(play.game().world.len(), 2 + 256 / 11, "{}", told(&play));
    assert!(told(&play).contains("fewer and shorter rights"), "{}", told(&play));
}

#[test]
fn a_prefab_with_much_in_it_counts_with_its_parts() {
    let root = folder();
    let notes = format!("spawned = true\nnotes.all = [{}]", "1, ".repeat(Share::of(1).changed / 3));
    fs::write(root.path().join("assets/prefabs/letter.toml"), notes).unwrap();
    let acts = Value::Array(vec![json!(["spawn", "letter", "", [0, 0, 0]]); 7]);
    install(root.path(), "lamps", "does = ['spawn:*']", &fixed(acts, json!(1)));
    let mut play = play(&root, &["lamps"]);
    play.step(1);
    assert_eq!(play.game().world.len(), 2 + 2, "{}", told(&play));
    assert!(told(&play).contains("too large for one tick"), "{}", told(&play));
}

#[test]
fn only_one_mod_starts_anew_in_a_tick() {
    // Each third tick breaks, and the others count.
    let ticks = packed(json!([[["send", {"hit": 1}]], null]));
    let on_tick = "global.get $n i32.const 1 i32.add global.set $n
        global.get $n i32.const 3 i32.eq if unreachable end REPLY0";
    let root = folder();
    let names = ["a", "b", "c", "d"];
    for name in names {
        install(root.path(), name, "sends = ['Hit']", &guest("", on_tick, "REPLY0", std::slice::from_ref(&ticks)));
    }
    let mut play = play(&root, &names);
    let base = play.host.session.base().clone();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &play.host.session.state.game, &base).0;
    runner.restore(&Keeps::default());
    let anew = |runner: &Runner| -> Vec<bool> {
        runner.mods.iter().map(|one| one.running.as_ref().unwrap().starts_anew()).collect()
    };
    let mut started = [0; 4];
    for tick in 1..=100 {
        let before = anew(&runner);
        runner.tick(Tick(tick), &play.host.session.state.game, &base);
        let after = anew(&runner);
        let now: Vec<usize> = (0..4).filter(|one| before[*one] && !after[*one]).collect();
        assert!(now.len() <= 1, "{tick}: {now:?}");
        now.into_iter().for_each(|one| started[one] += 1);
    }
    assert!(started.iter().all(|count| *count > 10), "{started:?}");
    play.step(200);
    play.check().unwrap();
}

#[test]
fn a_mod_that_is_called_seldom_starts_anew_too() {
    // Its second call breaks. It is called in even ticks, and its turn to start is in the others.
    let on_tick = "global.get $n if unreachable end i32.const 1 global.set $n REPLY0";
    let wasm = guest("", on_tick, "REPLY0", &[packed(json!([[["write", "score", 5]], null]))]);
    let root = folder();
    install(root.path(), "first", "", &fixed(json!([]), json!(1)));
    install(root.path(), "lamps", "does = ['write:score']\nevery = 2", &wasm);
    let mut play = play(&root, &["first", "lamps"]);
    let wrote = (1..=16).filter(|_| {
        play.set("score", 0).unwrap();
        play.step(1);
        play.game().score == 5
    });
    assert_eq!(wrote.collect::<Vec<_>>(), [2, 6, 10, 14], "{}", told(&play));
    play.check().unwrap();
}

/// A mod that takes long is told once. Only while somebody plays it goes off, and all times here are given by hand.
#[test]
fn mods_that_take_long_are_told_and_the_slowest_goes_off_while_somebody_plays() {
    let root = folder();
    ["a", "b"].iter().for_each(|name| install(root.path(), name, "", &fixed(json!([]), json!(1))));
    let play = play(&root, &["a", "b"]);
    let base = play.host.session.base().clone();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &play.host.session.state.game, &base).0;
    runner.restore(&Keeps::default());
    /// The ticks in which something was said, and whether one went off.
    fn slow(runner: &mut Runner, ticks: usize, each: [u64; 2]) -> Vec<(usize, bool)> {
        let said = (1..=ticks).filter_map(|tick| {
            (0..).zip(each).for_each(|(who, time)| runner.took(who, Duration::from_millis(time)));
            Some((tick, runner.slow()?.1))
        });
        said.collect()
    }
    assert_eq!(slow(&mut runner, 5000, [5, 7]), []);
    // The computer did something else.
    assert_eq!([slow(&mut runner, 1, [9000, 0]), slow(&mut runner, 9, [0, 0])], [[], []]);
    assert_eq!(slow(&mut runner, 200, [8, 12]), [(126, false)]);
    assert_eq!(slow(&mut runner, 200, [8, 12]), [], "it is told once");
    assert!(runner.broken().unwrap()["b"].why.contains("switch it off") && runner.mods.iter().all(|one| !one.is_off()));
    // The time since all was well counts, and not the last tick.
    runner.watch();
    slow(&mut runner, 99, [0, 0]);
    slow(&mut runner, 6, [0, 90]);
    assert_eq!(slow(&mut runner, 7, [100, 0]), [(7, true)]);
    let off = |runner: &Runner| runner.mods.iter().map(One::is_off).collect::<Vec<_>>();
    assert_eq!(off(&runner), [true, false]);
    let why =
        "`a` took the game more than 12 ms in a tick for too long, so its code is off until you load or start again";
    assert_eq!(runner.broken().unwrap()["a"].why, why);
    // One long hiccup of the computer is not held against an honest one.
    runner.restore(&Keeps::default());
    slow(&mut runner, 1, [9000, 0]);
    assert_eq!(slow(&mut runner, 20, [0, 100]).len(), 1);
    assert_eq!(off(&runner), [false, true]);
    runner.restore(&Keeps::default());
    assert_eq!((off(&runner), runner.broken().unwrap().len()), (vec![false, false], 0));
}

#[test]
fn a_mod_that_went_off_for_its_time_is_the_same_in_a_recording() {
    let (_root, mut play) = with(WANTS, &counting());
    go(&mut play, 20);
    let mut at = Vec::new();
    for tick in 21..=60 {
        let live = play.host.session.state.mods_live();
        live.watch();
        live.took(0, Duration::from_millis(100));
        go(&mut play, tick);
        at.push(play.game().score);
    }
    // The last of 12 such ticks was still whole.
    assert!(at[10] != at[11] && at[11..].iter().all(|score| *score == at[11]), "{at:?}");
    let log = told(&play);
    assert_eq!(log.matches("`lamps` took the game more than 12 ms in a tick for too long").count(), 1, "{log}");
    let hash = play.hash();
    play.check().unwrap();
    assert_eq!(play.hash(), hash);
}

/// `net/live/page/tests.rs` has the same for a game with a menu for rooms.
#[test]
fn a_slow_mod_goes_off_in_a_window() -> Result<()> {
    let (_root, play) = with(WANTS, &counting());
    let args = crate::args::Args { mute: true, ..Default::default() };
    let mut screen = crate::run::Screen::new(play.host, &args)?;
    for _ in 0..40 {
        screen.host.session.state.mods_live().took(0, Duration::from_millis(100));
        screen.advance(false, Duration::from_millis(20))?;
    }
    let log: String = screen.host.session.log(Tick(0)).iter().map(|(_, event)| event.to_string()).collect();
    assert!(log.contains("in a tick for too long, so its code is off"), "{log}");
    Ok(())
}
