//! The same mods in the interpreter and in the compiler.
use super::*;
use agentengine_mods::{Wasmi, Wasmtime};

/// A game whose mod runs in this one.
fn on(root: &TempDir, sandbox: &dyn Sandbox) -> Play<Town> {
    beside(root, sandbox, 1)
}
/// The same with the share that it has as one of so many.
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

#[test]
fn both_give_the_same_states_and_recordings() {
    let acts = json!([["write", "world/hall/lamp/power", 2.5], ["send", {"hit": 0.1}], ["tell", "ready"]]);
    for (wants, wasm) in [
        (WANTS.to_owned(), counting()),
        (format!("{WANTS}\nevery = 7"), counting()),
        (WANTS.to_owned(), fixed(acts, json!(0.3))),
        (WANTS.to_owned(), guest("", "unreachable", "REPLY0", &[packed(json!(1))])),
    ] {
        let root = folder();
        install(root.path(), "lamps", &wants, &wasm);
        let [mut slow, mut fast] = [&Wasmi as &dyn Sandbox, &Wasmtime].map(|sandbox| on(&root, sandbox));
        for tick in 1..=300 {
            for play in [&mut slow, &mut fast] {
                go(play, tick);
            }
            assert_eq!(slow.hash(), fast.hash(), "tick {tick}");
        }
        let keeps = |play: &Play<Town>| play.host.session.state.mods_keeps();
        assert_eq!(keeps(&slow), keeps(&fast));
        slow.check().unwrap();
        fast.check().unwrap();
    }
}

/// A unit of fuel is another thing in each. So two runs are only the same if both have the same engine, and a recording
/// is right with both, because no mod runs in it.
#[test]
fn the_fuel_ends_at_another_tick_and_a_recording_does_not_mind() {
    let work = "local.get $size drop global.get $n i32.const 2000 i32.add global.set $n i32.const 0 local.set $size
        loop local.get $size i32.const 1 i32.add local.tee $size global.get $n i32.lt_u br_if 0 end REPLY0";
    let wasm = guest("", work, "unreachable", &[packed(json!([[["write", "score", 5]], null]))]);
    let ends = [&Wasmi as &dyn Sandbox, &Wasmtime].map(|sandbox| {
        let root = folder();
        install(root.path(), "lamps", "does = ['write:score']", &wasm);
        let mut play = on(&root, sandbox);
        let mut last = 0;
        while play.log().is_empty() && last < 2000 {
            play.set("score", 0).unwrap();
            play.step(1);
            last += 1;
        }
        let log = told(&play);
        assert!(log.contains("mod `lamps`: ") && log.contains("fuel"), "{log}");
        play.check().unwrap();
        last
    });
    println!("the fuel ends at tick {} and {}", ends[0], ends[1]);
    assert!(ends.iter().all(|end| *end > 10), "{ends:?}");
}

/// Everything but the fuel ends at the same place in both: the last that fits, and the first that does not.
#[test]
fn both_end_at_the_same_limits() {
    let all =
        "reads = ['score']\nanswers = ['price']\ndoes = ['write:world/*/notes/**', 'write:score', 'spawn:*', 'tell']";
    let only = |act: Value, count: usize| (all.to_owned(), fixed(Value::Array(vec![act; count]), json!(7)));
    let score = json!(["write", "score", 5]);
    let grow = |pages: usize| {
        let tick = format!("i32.const {pages} memory.grow drop REPLY0");
        (all.to_owned(), guest("", &tick, "REPLY1", &[packed(json!([[score.clone()], null])), packed(json!(7))]))
    };
    for mods in [1, 4, 16] {
        let share = Share::of(mods);
        let (acts, values) = (share.acts, share.limits.values);
        let list = |count: usize| only(json!(["write", "world/hall/notes/all", vec![1; count]]), 1);
        // Those that the guest does not have at the start.
        let pages = (share.limits.memory >> 16) - 24;
        let mut cases = vec![
            ("acts", [only(score.clone(), acts), only(score.clone(), acts + 1)]),
            ("values", [list(values / 2), list(values + 1)]),
            ("entities", [0, 1].map(|more| only(json!(["spawn", "leaf", "", [0, 0, 0]]), share.entities + more))),
            ("memory", [grow(pages), grow(pages + 1)]),
        ];
        // One mod alone may say as much as a reply can hold.
        if mods > 1 {
            let tell = |size: usize| only(json!(["tell", "x".repeat(size)]), 1);
            cases.push(("bytes", [tell(share.bytes / 2), tell(share.bytes + 1)]));
        }
        for (name, [under, over]) in cases {
            for ((wants, wasm), fits) in [(under, true), (over, false)] {
                let root = folder();
                install(root.path(), "lamps", &wants, &wasm);
                let [slow, fast] = [&Wasmi as &dyn Sandbox, &Wasmtime].map(|sandbox| {
                    let mut play = beside(&root, sandbox, mods);
                    let hall = play.game().world.find("hall").unwrap();
                    play.game_mut().world.insert(hall, Notes { all: Vec::new() });
                    let calls = share.limits.calls as u32;
                    // As many questions as fit, and then more.
                    let states = [calls - 2, calls + 5].map(|asked| {
                        play.send(Command::Ask(asked)).step(1);
                        // Why the memory does not grow, each engine says in its own words.
                        let log = told(&play);
                        let own = |line: &&str| !line.starts_with(' ');
                        let until = |line: &str| line.split("mod_call: ").next().unwrap().to_owned();
                        let log: Vec<String> = log.lines().filter(own).map(until).collect();
                        (play.hash(), play.game().price, play.game().world.len(), log)
                    });
                    play.check().unwrap();
                    states
                });
                assert_eq!(slow, fast, "{name}, {mods} mods");
                let first = &slow[0].3;
                let is_well = !first.iter().any(|line| line.contains("mod `lamps`: "));
                assert_eq!(is_well, fits, "{name}, {mods} mods: {first:?}");
            }
        }
    }
}
