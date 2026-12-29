//! The same mods in the interpreter and in the compiler.
use super::*;
use agentengine_mods::{Wasmi, Wasmtime};

/// A game whose mod runs in this one.
fn on(root: &TempDir, sandbox: &dyn Sandbox) -> Play<Town> {
    let mut play = play(root, &["lamps"]);
    let session = &mut play.host.session;
    let base = session.base().clone();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, &base).0;
    let one = &mut runner.mods[0];
    let limits = Limits { fuel: one.fuel, ..Limits::default() };
    one.module = Some(sandbox.compile(&one.program.as_ref().unwrap().wasm, limits).unwrap());
    session.run_mods(&["lamps".to_owned()], Box::new(runner));
    play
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
