//! Compile real Rust guests with the workspace lock. Never skip this test if
//! the toolchain is missing its wasm32-unknown-unknown target.
mod common;

use agentengine_mod::{json, vec3};
use agentengine_mods::{Act, Call, Limits, Map, Running, Value, Wasmi, pack};
use common::engines;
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
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({})).unwrap();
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
            Running::restore(engine, "counter", &wasm, Limits::default(), run.kept(), json!({}), &reads).unwrap();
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
        let mut run = Running::open(engine, "counter", &wasm, Limits::default(), &[], json!({})).unwrap();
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
        "Wasmi, 100 changes, 10000 ticks: mean {:.2} us, median {:.2} us, p95 {:.2} us, {} fuel, {} bytes",
        times.iter().sum::<f64>() / times.len() as f64,
        times[5000],
        times[9500],
        guest.spent().fuel,
        guest.spent().memory
    );
}
