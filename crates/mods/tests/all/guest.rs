//! Compile real Rust guests with the workspace lock. Never skip this test if
//! the toolchain is missing its wasm32-unknown-unknown target.

use crate::common::engines;
use agentengine_mod::{json, vec3};
use agentengine_mods::{Act, Call, Limits, Map, Running, Value, Wasmi, pack};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn guest(name: &str) -> Vec<u8> {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    let examples = BUILT.get_or_init(|| {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mod-guests");
        let status = Command::new(env!("CARGO"))
            .args([
                "build",
                "--quiet",
                "--locked",
                "--offline",
                "--release",
                "--target",
                "wasm32-unknown-unknown",
                "-p",
                "agentengine-mod",
                "--examples",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_BUILD_BUILD_DIR", &target)
            .status()
            .unwrap();
        assert!(status.success(), "build the Rust test mods with the wasm32-unknown-unknown target");
        target.join("wasm32-unknown-unknown/release/examples")
    });
    std::fs::read(examples.join(format!("{name}.wasm"))).unwrap()
}

#[test]
fn rust_guest_keeps_its_memory_and_only_saves_its_fields() {
    let wasm = guest("counter");
    let settings = json!({"count":3, "label":"running"});
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], settings.clone()).unwrap();
        assert_eq!(run.log(), "running");
        let mut reads = Map::new();
        reads.insert("score".into(), 10.into());
        assert!(run.tick(&reads).unwrap().is_empty());
        assert!(run.log().is_empty());
        reads.insert("score".into(), 11.into());
        reads.insert("inspect".into(), true.into());
        let actions = run.tick(&reads).unwrap();
        assert_eq!(
            actions,
            [
                Act::Spawn { prefab: "light".into(), name: "light-0".into(), at: vec3(0., 1., 0.) },
                Act::Send(json!({"set":1})),
                Act::Write { path: "ticks".into(), value: 2.into() },
                Act::Remove { entity: "old".into() },
                Act::Play { sound: "bell".into(), at: None },
                Act::Tell("done".into()),
            ]
        );
        let cost = run.spent();
        assert!(cost.memory > 0 && cost.memory <= Limits::default().memory);
        assert!(cost.fuel > 0);
        assert_eq!(run.answer("score", Value::Null).unwrap(), 11);
        assert!(run.spent().fuel > cost.fuel);
        assert_eq!(run.answer("answers", Value::Null).unwrap(), 2);
        run.settle().unwrap();
        assert_eq!(pack::decode(run.kept()).unwrap(), json!({"made":1, "answers":2, "sample":null}));
        let mut restored =
            Running::open(engine, "counter", &wasm, Limits::default(), run.kept(), settings.clone()).unwrap();
        let next = restored.tick(&reads).unwrap();
        assert_eq!(next[0], Act::Spawn { prefab: "light".into(), name: "light-1".into(), at: vec3(1., 1., 0.) });
        assert_eq!(next[2], Act::Write { path: "ticks".into(), value: 1.into() });
        reads.remove("inspect");
        assert_eq!(restored.tick(&reads).unwrap().len(), 1); // score did not cross again
        reads.remove("score");
        assert!(restored.tick(&reads).unwrap().is_empty());
        assert_eq!(restored.answer("score", 1.into()).unwrap(), Value::Null);
    }
}

#[test]
fn changes_preserve_signed_zero_and_object_order_inside_a_path() {
    let wasm = guest("counter");
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({})).unwrap();
        let mut reads = Map::new();
        for value in [json!({"a":[0.0],"b":1}), json!({"a":[-0.0],"b":1}), json!({"b":1,"a":[-0.0]})] {
            reads.insert("score".into(), value.clone());
            run.tick(&reads).unwrap();
            let reply = run.answer("score", Value::Null).unwrap();
            assert_eq!(pack::encode(&reply).unwrap(), pack::encode(&value).unwrap());
        }
    }
}

#[test]
fn scheduled_reads_have_the_same_order_after_changes_reload_and_recovery() {
    let wasm = guest("counter");
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({"count":1})).unwrap();
        run.skip_tick().unwrap();
        assert_eq!(run.answer("initial_score", Value::Null).unwrap(), Value::Null);
        assert_eq!(run.answer("score", Value::Null).unwrap(), Value::Null);
        let mut reads = Map::new();
        reads.insert("b".into(), 2.into());
        run.tick(&reads).unwrap();
        reads.insert("score".into(), 11.into());
        reads.insert("a".into(), 1.into());
        run.tick(&reads).unwrap();
        assert_eq!(run.answer("paths", Value::Null).unwrap(), json!(["a", "b", "score"]));
        reads.shift_remove("b");
        reads.insert("B".into(), 3.into());
        run.tick(&reads).unwrap();
        let paths = json!(["B", "a", "score"]);
        assert_eq!(run.answer("paths", Value::Null).unwrap(), paths);
        assert_eq!(run.reads().keys().collect::<Vec<_>>(), ["B", "a", "score"]);
        assert_eq!(run.answer("initial_score", Value::Null).unwrap(), Value::Null);
        assert_eq!(run.answer("score", Value::Null).unwrap(), 11);

        // A save file may store the paths in a different order.
        let mut loaded =
            Running::restore(engine, "counter", &wasm, Limits::default(), run.kept(), json!({"count":1}), &reads)
                .unwrap();
        loaded.skip_tick().unwrap();
        assert_eq!(loaded.answer("initial_score", Value::Null).unwrap(), 11);
        assert_eq!(loaded.answer("score", Value::Null).unwrap(), 11);
        assert_eq!(loaded.answer("paths", Value::Null).unwrap(), paths);
        assert!(loaded.reads().iter().eq(run.reads()));

        reads.insert("fail".into(), true.into());
        reads.insert("score".into(), 0.into());
        assert!(loaded.tick(&reads).is_err());
        assert!(loaded.reads().iter().eq(run.reads()));
        loaded.skip_tick().unwrap();
        assert_eq!(loaded.answer("initial_score", Value::Null).unwrap(), 11);
        assert_eq!(loaded.answer("paths", Value::Null).unwrap(), paths);
        assert_eq!(loaded.answer("score", Value::Null).unwrap(), 11);
    }
}

#[test]
fn a_nonfinite_derived_field_discards_the_call_and_keeps_the_last_good_snapshot() {
    let wasm = guest("counter");
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({"count":1})).unwrap();
        let mut reads = Map::new();
        reads.insert("sample".into(), 4.into());
        run.tick(&reads).unwrap();
        let good = run.kept().to_vec();
        assert_eq!(pack::decode(&good).unwrap()["sample"], 2.0);
        reads.insert("sample".into(), (-1).into());
        reads.insert("score".into(), 11.into());
        let error = run.tick(&reads).unwrap_err();
        assert!(error.cause.contains("cannot keep sample: expected a finite f32"), "{error}");
        assert_eq!(run.kept(), good);
        assert_eq!(run.reads()["sample"], 4);
        assert!(!run.reads().contains_key("score"));
        run.skip_tick().unwrap();
        assert_eq!(run.answer("score", Value::Null).unwrap(), Value::Null);
        assert_eq!(pack::decode(run.kept()).unwrap()["sample"], 2.0);
    }
}

#[test]
fn a_custom_integer_save_survives_an_answer_before_the_next_scheduled_tick() {
    let wasm = guest("manual");
    for engine in engines() {
        let mut run = Running::open(engine, "manual", &wasm, Limits::default(), &[], json!({})).unwrap();
        run.tick(&Map::new()).unwrap();
        assert_eq!(pack::decode(run.kept()).unwrap(), 1);
        let mut loaded =
            Running::restore(engine, "manual", &wasm, Limits::default(), run.kept(), json!({}), run.reads()).unwrap();
        loaded.skip_tick().unwrap();
        for count in [2, 3] {
            assert_eq!(run.answer("increment", Value::Null).unwrap(), count);
            assert_eq!(loaded.answer("increment", Value::Null).unwrap(), count);
            run.settle().unwrap();
            loaded.settle().unwrap();
            assert_eq!(pack::decode(run.kept()).unwrap(), count);
            assert_eq!(loaded.kept(), run.kept());
        }
        loaded.tick(&Map::new()).unwrap();
        assert_eq!(pack::decode(loaded.kept()).unwrap(), 4);
    }
}

#[test]
fn an_explicit_nonfinite_save_cannot_clear_the_last_good_state() {
    let wasm = guest("manual");
    for engine in engines() {
        let mut run = Running::open(engine, "manual", &wasm, Limits::default(), &[], json!({})).unwrap();
        let mut reads = Map::new();
        reads.insert("score".into(), 11.into());
        run.tick(&reads).unwrap();
        reads.insert("score".into(), 12.into());
        reads.insert("bad_save".into(), true.into());
        let fault = run.tick(&reads).unwrap_err();
        assert!(fault.cause.contains("cannot keep explicit value: expected a finite f64"), "{fault}");
        assert_eq!(pack::decode(run.kept()).unwrap(), 1);
        assert_eq!(run.reads()["score"], 11);
        assert!(!run.reads().contains_key("bad_save"));
        assert!(run.answer("increment", Value::Null).is_err());
        run.skip_tick().unwrap();
        assert_eq!(run.answer("score", Value::Null).unwrap(), 11);
        assert_eq!(run.answer("increment", Value::Null).unwrap(), 2);
        run.settle().unwrap();
        assert_eq!(pack::decode(run.kept()).unwrap(), 2);
    }
}

#[test]
fn a_trap_discards_the_call_and_recreates_the_guest_from_the_last_good_keep() {
    let wasm = guest("counter");
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({"count":4})).unwrap();
        let mut reads = Map::new();
        reads.insert("score".into(), 11.into());
        assert_eq!(run.tick(&reads).unwrap().len(), 1);
        assert_eq!(run.answer("answers", Value::Null).unwrap(), 1);
        run.settle().unwrap();
        let saved = run.kept().to_vec();
        reads.insert("fail".into(), true.into());
        let fault = run.tick(&reads).unwrap_err();
        assert!(fault.cause.contains("in counter.tick"), "{fault}");
        assert!(!fault.fix.is_empty());
        assert!(run.answer("answers", Value::Null).is_err());
        assert_eq!(run.kept(), saved);
        reads.remove("fail");
        reads.insert("inspect".into(), true.into());
        let next = run.tick(&reads).unwrap();
        assert_eq!(next[0], Act::Spawn { prefab: "light".into(), name: "light-1".into(), at: vec3(1., 1., 0.) });
        assert_eq!(next[2], Act::Write { path: "ticks".into(), value: 1.into() });
        assert_eq!(run.answer("answers", Value::Null).unwrap(), 2);
        assert!(!run.disabled());
    }
}

#[test]
fn the_same_rust_guest_returns_identical_bytes() {
    let wasm = guest("counter");
    let mut expected = None;
    for engine in engines() {
        let mut guest = engine.open(&wasm, Limits::default()).unwrap();
        let mut encoder = pack::Encoder::default();
        let mut replies = Vec::new();
        for (what, value) in [
            (Call::Begin, json!([null,{"count":20},{}])),
            (Call::Tick, json!([{"score":22,"inspect":true},[]])),
            (Call::Answer, json!(["question",{"score":22}])),
            (Call::Tick, json!([{}, []])),
            (Call::Tick, json!([{}, ["score", "inspect"]])),
            (Call::Answer, json!(["score", null])),
        ] {
            replies.push(guest.call(what, &encoder.encode(&value).unwrap()).unwrap());
        }
        assert_eq!(replies[0], [0]);
        assert_eq!(expected.get_or_insert_with(|| replies.clone()), &replies);
    }
}

// The timing control accepts the same input lengths and returns null for
// Begin and [[], null] for Tick without decoding the request.
fn constant_reply() -> Vec<u8> {
    wat::parse_str(
        r#"(module
        (memory (export "memory") 1)
        (data (i32.const 64) "\08\02\08\00\00")
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 128)
        (func (export "mod_call") (param i32 i32 i32) (result i64)
            local.get 0 i32.eqz if i64.const 1 return end i64.const 0x4000000005))"#,
    )
    .unwrap()
}

#[test]
fn numbered_ticks_use_less_fuel_for_identical_packets_and_replies() {
    let fast = guest("empty");
    let full = guest("reference");
    let initial: Map<_, _> = (0..100).map(|n| (format!("world/{n}/health"), Value::from(n))).collect();
    for engine in engines() {
        let mut quick = engine.open(&fast, Limits::default()).unwrap();
        let mut general = engine.open(&full, Limits::default()).unwrap();
        let mut control = engine.open(&constant_reply(), Limits::default()).unwrap();
        let mut send = pack::Encoder::default();
        let mut receive = pack::Decoder::default();
        let mut changes = pack::NumericChanges::default();
        for (what, value) in [(Call::Begin, json!([null, {}, {}])), (Call::Tick, json!([initial, []]))] {
            let bytes = send.encode(&value).unwrap();
            let reply = quick.call(what, &bytes).unwrap();
            assert_eq!(reply, general.call(what, &bytes).unwrap());
            assert_eq!(reply, control.call(what, &bytes).unwrap());
            receive.decode(&reply).unwrap();
        }
        let mut previous = initial.clone();
        previous.sort_keys();
        for round in 0..3 {
            let mut next = initial.clone();
            for (index, value) in next.values_mut().enumerate() {
                *value = Value::from(1000 + round + index);
            }
            let bytes = changes.encode(&send, &previous, &next).unwrap();
            next.sort_keys();
            assert_eq!(bytes.len(), 506);
            assert_eq!(bytes, send.encode(&json!([next, []])).unwrap());
            let reply = quick.call(Call::Tick, &bytes).unwrap();
            assert_eq!(reply, general.call(Call::Tick, &bytes).unwrap());
            assert_eq!(reply, control.call(Call::Tick, &bytes).unwrap());
            assert_eq!(receive.decode(&reply).unwrap(), json!([[], null]));
            let (optimized, baseline) = (quick.spent().fuel, general.spent().fuel);
            assert!(optimized < baseline, "{optimized} vs {baseline}");
            if round == 2 {
                println!("100 numeric changes, 506 bytes: general {baseline} fuel, in-place {optimized} fuel");
            }
            changes.apply(&mut previous);
            assert!(previous.iter().eq(next.iter()));
            quick.skip_tick().unwrap();
            general.skip_tick().unwrap();
            let question = send.encode(&json!(["snapshot", null])).unwrap();
            let reply = quick.call(Call::Answer, &question).unwrap();
            assert_eq!(reply, general.call(Call::Answer, &question).unwrap());
            let answer = receive.decode(&reply).unwrap();
            assert!(answer.as_object().unwrap().iter().eq(next.iter()));
        }
    }
}

#[test]
fn a_numeric_tick_commits_its_slots_only_after_the_whole_reply() {
    let wasm = guest("counter");
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({"count":4})).unwrap();
        let mut reads = Map::new();
        reads.insert("score".into(), 10.into());
        reads.insert("sample".into(), 4.into());
        assert!(run.tick(&reads).unwrap().is_empty());
        reads.insert("sample".into(), 9.into());
        reads.insert("score".into(), 11.into());
        let actions = run.tick(&reads).unwrap();
        assert!(matches!(&actions[..], [Act::Spawn { name, .. }] if name == "light-0"));
        let good = run.kept().to_vec();
        assert_eq!(pack::decode(&good).unwrap()["sample"], 3.0);
        reads.insert("score".into(), 12.into());
        reads.insert("sample".into(), (-1).into());
        assert!(run.tick(&reads).unwrap_err().cause.contains("finite f32"));
        assert_eq!(run.kept(), good);
        assert_eq!(run.reads()["score"], 11);
        assert_eq!(run.reads()["sample"], 9);
        run.skip_tick().unwrap();
        assert_eq!(run.answer("initial_score", Value::Null).unwrap(), 11);
        reads.insert("sample".into(), 16.into());
        let actions = run.tick(&reads).unwrap();
        assert!(matches!(&actions[..], [Act::Spawn { name, .. }] if name == "light-1"));
        assert_eq!(pack::decode(run.kept()).unwrap()["sample"], 4.0);
        assert_eq!(run.answer("score", Value::Null).unwrap(), 12);
    }
}

#[test]
fn numeric_and_general_ticks_can_alternate_across_a_reload() {
    let wasm = guest("empty");
    let long = "p".repeat(129);
    for engine in engines() {
        let mut run = Running::open(engine, "reads", &wasm, Limits::default(), &[], json!({})).unwrap();
        for (index, value) in [
            json!({"b":1,"a":0.0,"c":{"b":1,"a":2}}),
            json!({"a":-0.0,"c":{"b":1,"a":2},"b":u64::MAX}),
            json!({"a":1.0,"b":i64::MIN,"c":{"b":1,"a":2}}),
            json!({"a":1,"b":-1.5,"c":{"a":2,"b":1}}),
            json!({"a":null,"b":true,"x":"x"}),
            json!({"a":1,"b":2,"c":3}),
            json!({"c":4,"a":0.5,"b":-1}),
            json!({&long:1,"a":[{"nested":1}]}),
            json!({&long:2,"a":[{"nested":1}]}),
        ]
        .into_iter()
        .enumerate()
        {
            let Value::Object(mut reads) = value else { unreachable!() };
            run.tick(&reads).unwrap();
            reads.sort_keys();
            let expected = pack::encode(&Value::Object(reads)).unwrap();
            let answer = run.answer("snapshot", Value::Null).unwrap();
            assert_eq!(pack::encode(&answer).unwrap(), expected);
            assert_eq!(pack::encode(&json!(run.reads())).unwrap(), expected);
            if index == 1 {
                run = Running::restore(engine, "reads", &wasm, Limits::default(), run.kept(), json!({}), run.reads())
                    .unwrap();
            }
        }
    }
}

#[test]
fn an_unsorted_legacy_delta_falls_back_and_a_duplicate_still_traps() {
    let wasm = guest("empty");
    for engine in engines() {
        let mut guest = engine.open(&wasm, Limits::default()).unwrap();
        let mut send = pack::Encoder::default();
        let begin = send.encode(&json!([null, {}, {"a":1,"b":2}])).unwrap();
        guest.call(Call::Begin, &begin).unwrap();
        let reverse = send.encode(&json!([{"b":20, "a":10}, []])).unwrap();
        guest.call(Call::Tick, &reverse).unwrap();
        let reply = guest.call(Call::Answer, &send.encode(&json!(["snapshot", null])).unwrap()).unwrap();
        assert_eq!(pack::decode(&reply).unwrap(), json!({"a":10,"b":20}));
        let duplicate = [8, 2, 9, 2, 7, 0, 3, 30, 7, 0, 3, 40, 8, 0];
        assert!(guest.call(Call::Tick, &duplicate).is_err());
        assert!(guest.log().contains("duplicate object key"));
    }
}

fn hundred() -> (Running, Map<String, Value>) {
    let mut guest = Running::open(&Wasmi, "empty", &guest("empty"), Limits::default(), &[], json!({})).unwrap();
    let reads = (0..100).map(|n| (format!("world/{n}/health"), Value::from(n))).collect();
    assert!(guest.tick(&reads).unwrap().is_empty());
    (guest, reads)
}

#[test]
fn an_empty_rust_mod_accepts_a_hundred_changed_values() {
    let (mut guest, mut reads) = hundred();
    for value in reads.values_mut() {
        *value = 101.into();
    }
    assert!(guest.tick(&reads).unwrap().is_empty());
    assert!(guest.kept().is_empty());
    assert!(guest.spent().fuel < Limits::default().fuel);
}

#[test]
#[ignore = "measure in a quiet turn in release mode"]
fn hundred_changes() {
    use std::time::Instant;
    let guest_code = guest("empty");
    let (mut guest, mut reads) = hundred();
    let mut times = Vec::with_capacity(10_000);
    for n in 0..10_100 {
        for (index, value) in reads.values_mut().enumerate() {
            *value = Value::from(1000 + n + index);
        }
        let before = Instant::now();
        let result = guest.tick(std::hint::black_box(&reads)).unwrap();
        let elapsed = before.elapsed().as_secs_f64() * 1e6;
        assert!(result.is_empty());
        if n >= 100 {
            times.push(elapsed);
        }
    }
    times.sort_by(f64::total_cmp);
    println!(
        "Wasmi, 100 changes, 10000 ticks: mean {:.2} us, median {:.2} us, p95 {:.2} us, {} fuel, {} bytes; a start takes {}",
        times.iter().sum::<f64>() / times.len() as f64,
        times[5000],
        times[9500],
        guest.spent().fuel,
        guest.spent().memory,
        Running::open(&Wasmi, "empty", &guest_code, Limits::default(), &[], json!({})).unwrap().spent().fuel
    );
}

/// Diagnostic companion to hundred_changes. The raw calls use the same
/// prepacked requests, so their difference isolates work inside the guest.
#[test]
#[ignore = "measure in a quiet turn in release mode"]
fn hundred_components() {
    use agentengine_mods::Sandbox;
    use std::hint::black_box;
    use std::time::Instant;

    fn measure(name: &str, mut run: impl FnMut(usize)) {
        const TICKS: usize = 10_000;
        for n in 0..100 {
            run(n);
        }
        let start = Instant::now();
        for n in 0..TICKS {
            run(n);
        }
        let mean = start.elapsed().as_secs_f64() * 1e6 / TICKS as f64;
        println!("{name}, 100 changes, {TICKS} ticks: mean {mean:.2} us");
    }

    let snapshot = |offset: usize| -> Map<String, Value> {
        (0..100).map(|n| (format!("world/{n}/health"), Value::from(n + offset))).collect()
    };
    let mut previous = snapshot(0);
    let next = [snapshot(1000), snapshot(1001)];
    let mut send = pack::Encoder::default();
    let begin = send.encode(&json!([null, {}, {}])).unwrap();
    let first = send.encode(&json!([previous, []])).unwrap();
    previous.sort_keys();
    let mut changes = pack::NumericChanges::default();
    let requests = next.each_ref().map(|reads| changes.encode(&send, &previous, reads).unwrap());
    let settings = pack::BeginBudget::new(&json!({})).unwrap();
    measure("host snapshot checks, packing and slot updates", |n| {
        let reads = &next[n % 2];
        let budget = settings.with_reads(reads).unwrap();
        black_box(changes.encode(&send, &previous, reads).unwrap());
        black_box(budget.with_keep(&Value::Null).unwrap());
        changes.apply(&mut previous);
    });

    for (label, module) in [
        ("Wasmi calls and copies, constant reply", constant_reply()),
        ("Wasmi calls and copies plus in-place guest", guest("empty")),
        ("Wasmi calls and copies plus general guest", guest("reference")),
    ] {
        let mut instance = Wasmi.open(&module, Limits::default()).unwrap();
        instance.call(Call::Begin, &begin).unwrap();
        instance.call(Call::Tick, &first).unwrap();
        measure(label, |n| {
            black_box(instance.call(Call::Tick, &requests[n % 2]).unwrap());
        });
    }
}

/// `many` things in a world, as a mod sees them that asks where all are.
fn places(many: usize) -> Map<String, Value> {
    let place = |n: usize| (format!("world/village:bush-{n}/transform/position"), vec3(n as f32 + 0.3, 0.4, -2.));
    (0..many).map(place).collect()
}

/// Each kind of value, so that no price is too low. The mod has nearly nothing for itself.
#[test]
fn the_fuel_to_read_what_is_sent_comes_with_a_load() {
    let wasm = guest("empty");
    let kinds: [fn(usize) -> (String, Value); 6] = [
        |n| (format!("a{n}"), (n as f64 + 0.5).into()),
        |n| (format!("world/{}{n}/life/now", "x".repeat(200)), n.into()),
        |n| (format!("world/{n}/name"), format!("{n}{}", "x".repeat(200)).into()),
        |n| (format!("world/{n}/way"), json!([n, 1.5, 2.5, 3, 4, 5, 6, 7, 8, 9.5])),
        |n| (format!("world/{n}/on"), json!([[[[true]]], n])),
        |n| (format!("world/{n}/lamp"), json!({"a_long_name": {"power": n, "is_on": true}, "another_long_name": null})),
    ];
    for engine in engines() {
        let limits = Limits { fuel: 500_000, ..Limits::default() };
        let all = kinds.iter().map(|kind| (0..800).map(kind).collect()).chain([places(800)]);
        for reads in all {
            let reads: Map<String, Value> = reads;
            let what = reads.keys().next().unwrap().clone();
            let none = Map::new();
            let start = |kept: &[u8], reads| Running::restore(engine, "empty", &wasm, limits, kept, json!({}), reads);
            let mut run = start(&[], &none).unwrap();
            // It can be asked before it sees something.
            run.skip_tick().unwrap();
            run.tick(&reads).unwrap_or_else(|fault| panic!("{what}: {fault}"));
            run.tick(&reads).unwrap();
            assert!(run.spent().fuel < 100_000);
            // With what it has seen before.
            start(run.kept(), &reads).unwrap_or_else(|fault| panic!("{what}: {fault}")).tick(&reads).unwrap();
        }
    }
}

#[test]
fn a_mod_goes_on_after_a_failure_and_has_more_fuel_only_in_that_tick() {
    let wasm = guest("counter");
    for engine in engines() {
        let limits = Limits { fuel: 2_000_000, ..Limits::default() };
        let mut run = Running::open(engine, "counter", &wasm, limits, &[], json!({"count": 1})).unwrap();
        run.tick(&places(100)).unwrap();
        // So many new ones at once are too much in an ordinary tick.
        assert!(run.tick(&places(200)).unwrap_err().cause.contains("fuel"));
        run.tick(&places(200)).unwrap();
        let mut reads = places(201);
        run.tick(&reads).unwrap();
        reads.insert("fail".into(), true.into());
        assert!(run.tick(&reads).unwrap_err().cause.contains("counter.tick"));
        run.tick(&places(201)).unwrap();
        // It has seen something in the tick before, so this is an ordinary one.
        assert!(run.tick(&places(400)).is_err());
    }
}

#[test]
fn new_paths_come_between_the_others_whether_few_or_many() {
    let wasm = guest("counter");
    for engine in engines() {
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({"count": 1})).unwrap();
        // 7919 has no common factor with 101, so each comes once and in no order.
        let path = |n: usize| format!("{}/a", n * 7919 % 101);
        let mut reads = Map::new();
        for (from, to) in [(0, 1), (1, 3), (3, 4), (4, 40), (40, 42), (42, 101)] {
            reads.extend((from..to).map(|n| (path(n), n.into())));
            // One changes in the same tick, and one goes away.
            reads.insert(path(0), json!([from]));
            reads.shift_remove(&path(from + 1));
            run.tick(&reads).unwrap();
            let mut sorted: Vec<_> = reads.keys().cloned().collect();
            sorted.sort();
            assert_eq!(run.answer("paths", Value::Null).unwrap(), json!(sorted));
        }
    }
}
