mod common;

use agentengine_mod::json;
use agentengine_mods::{Act, Limits, Map, Running, Sandbox, Value, pack};
use common::engines;
use std::fmt::Write;

fn guest(code: &str, data: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
        (import "engine" "log" (func $log (param i32 i32)))
        (memory (export "memory") 20)
        (data (i32.const 64) "{data}")
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 131072)
        (func $run (export "mod_call") (param i32 i32 i32) (result i64)
            local.get 0 i32.eqz if i64.const 1 return end
            {code}))"#
    ))
    .unwrap()
}

fn fixed(reply: &[u8]) -> Vec<u8> {
    let mut data = String::new();
    for byte in reply {
        write!(data, "\\{byte:02x}").unwrap();
    }
    guest(&format!("i64.const {}", (64u64 << 32) | reply.len() as u64), &data)
}

fn open(engine: &dyn Sandbox, wasm: &[u8], kept: &[u8]) -> Running {
    Running::open(engine, "test-mod", wasm, Limits::default(), kept, json!({})).unwrap()
}

fn near_limit(kept: &Value, settings: &Value, remaining: usize) -> Map<String, Value> {
    let sample = json!([kept, settings, {"r":"y".repeat(300_000)}]);
    let overhead = pack::encode(&sample).unwrap().len() - 300_000;
    let mut reads = Map::new();
    reads.insert("r".into(), "y".repeat(pack::MAX_BYTES - overhead - remaining).into());
    assert_eq!(pack::encode(&json!([kept, settings, reads])).unwrap().len(), pack::MAX_BYTES - remaining);
    reads
}

#[test]
fn a_tick_sends_only_changed_paths_and_numbers_earlier_names() {
    // The guest returns a single Send with the number of bytes it received.
    let wasm =
        guest("i32.const 77 local.get 2 i32.store8 i64.const 0x400000000f", r"\08\02\08\01\08\02\06\04send\03\00\00");
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        let mut reads = Map::new();
        reads.insert("score".into(), 7.into());
        assert_eq!(run.tick(&reads).unwrap(), [Act::Send(15.into())]);
        assert_eq!(run.tick(&reads).unwrap(), [Act::Send(6.into())]);
        reads.insert("score".into(), 0.into());
        assert_eq!(run.tick(&reads).unwrap(), [Act::Send(10.into())]);
        reads.insert("score".into(), Value::Null);
        assert_eq!(run.tick(&reads).unwrap(), [Act::Send(9.into())]);
        reads.clear();
        assert_eq!(run.tick(&reads).unwrap(), [Act::Send(8.into())]);
        assert_eq!(run.tick(&reads).unwrap(), [Act::Send(6.into())]);
    }
}

#[test]
fn changed_paths_have_the_same_wire_order_before_and_during_recovery() {
    // Log the exact Tick bytes (all below 128 here). An Answer traps to
    // recreate the guest with the same dictionary it had at first startup.
    let wasm = guest(
        "local.get 0 i32.const 2 i32.eq if unreachable end
         local.get 1 local.get 2 call $log i64.const 0x4000000005",
        r"\08\02\08\00\00",
    );
    let Value::Object(old) = json!({"b":0, "a":0}) else { unreachable!() };
    let Value::Object(next) = json!({"b":2, "a":1}) else { unreachable!() };
    let Value::Object(mixed) = json!({"d":{"z":1, "y":2}, "c":"other"}) else { unreachable!() };
    let mut sender = pack::Encoder::default();
    sender.encode(&json!([null, {}, {"a":0, "b":0}])).unwrap();
    let numbers = sender.encode(&json!([{"a":1, "b":2}, []])).unwrap();
    let general = sender.encode(&json!([{"c":"other", "d":{"z":1, "y":2}}, ["a", "b"]])).unwrap();
    for engine in engines() {
        let mut run = Running::restore(engine, "order", &wasm, Limits::default(), &[], json!({}), &old).unwrap();
        run.tick(&next).unwrap();
        assert_eq!(run.log().as_bytes(), numbers);
        run.tick(&old).unwrap();
        assert!(run.answer("trap", Value::Null).is_err());
        run.tick(&next).unwrap();
        assert_eq!(run.log().as_bytes(), numbers);
        run.tick(&mixed).unwrap();
        assert_eq!(run.log().as_bytes(), general);
    }
}

#[test]
fn exact_shapes_and_a_whole_valid_reply_before_any_change_is_committed() {
    let old = pack::encode(&json!({"old":true})).unwrap();
    let bad = [
        json!(null),
        json!([[]]),
        json!([[], 1, 2]),
        json!([false, 1]),
        json!([[["tell", "would succeed"], ["spwan", "a", "b", [0, 1, 2]]], 1]),
        json!([[["tell", 2]], 1]),
        json!([[["remove"]], 1]),
        json!([[["send", 1, 2]], 1]),
        json!([[["write", false, 1]], 1]),
        json!([[["spawn", "a", "b", [1, 2]]], 1]),
        json!([[["play", "a", [1, 2, "x"]]], 1]),
        json!([[["play", "a", [f64::MAX, 0, 0]]], 1]),
        json!([vec![json!(["tell", "one"]); 257], 1]),
        json!([[], "x".repeat(65_533)]),
    ];
    for value in bad {
        let wasm = fixed(&pack::encode(&value).unwrap());
        for engine in engines() {
            let mut run = open(engine, &wasm, &old);
            let error = run.tick(&Map::new()).unwrap_err();
            assert!(error.cause.contains("test-mod") && !error.fix.is_empty(), "{error}");
            if error.cause.contains("spwan") {
                assert!(error.fix.contains("spawn"));
            }
            assert_eq!(run.kept(), old);
        }
    }
    for reply in [&[][..], &[7, 0], &[6, 200], &[8, 2, 8, 0, 0, 0]] {
        let wasm = fixed(reply);
        for engine in engines() {
            let mut run = open(engine, &wasm, &old);
            assert!(run.tick(&Map::new()).is_err());
            assert_eq!(run.kept(), old);
        }
    }
}

#[test]
fn largest_allowed_keep_and_action_list_are_accepted() {
    let kept = Value::from("x".repeat(65_532));
    let actions = vec![json!(["play", "bell", [0, 1, 2]]); 256];
    let wasm = fixed(&pack::encode(&json!([actions, kept])).unwrap());
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        let requests = run.tick(&Map::new()).unwrap();
        assert_eq!(requests.len(), 256);
        assert_eq!(requests[0].clone().into_value(), actions[0]);
        assert_eq!(run.kept().len(), 65_536);
        assert_eq!(pack::decode(run.kept()).unwrap(), kept);
        let _restored = open(engine, &wasm, run.kept());
    }
}

#[test]
fn a_keep_must_fit_in_begin_with_the_settings_and_previous_scheduled_reads() {
    let large = Value::Array(vec![Value::Null; 65_532]);
    let packed = pack::encode(&large).unwrap();
    assert_eq!(packed.len(), 65_536);
    let wasm = fixed(&pack::encode(&json!([[], large])).unwrap());
    let old = pack::encode(&json!(42)).unwrap();
    let mut reads = Map::new();
    reads.insert("score".into(), 11.into());
    for engine in engines() {
        // With no settings or paths the whole packet has exactly 65,536 nodes.
        let mut allowed = open(engine, &wasm, &[]);
        allowed.tick(&Map::new()).unwrap();
        assert_eq!(allowed.kept(), packed);
        let _ = open(engine, &wasm, allowed.kept());

        let mut run = Running::open(engine, "test", &wasm, Limits::default(), &old, json!({"on":true})).unwrap();
        let error = run.tick(&Map::new()).unwrap_err();
        assert!(error.cause.contains("65536") && error.cause.contains("begin"), "{error}");
        assert_eq!(run.kept(), old);
        run.skip_tick().unwrap();

        let mut run = open(engine, &wasm, &old);
        assert!(run.tick(&reads).unwrap_err().cause.contains("65536"));
        assert_eq!(run.kept(), old);
        assert!(run.reads().is_empty());
        run.tick(&Map::new()).unwrap();
        assert_eq!(run.kept(), packed);

        let mut run = Running::restore(engine, "test", &wasm, Limits::default(), &old, json!({}), &reads).unwrap();
        run.skip_tick().unwrap();
        assert!(run.answer("ask", Value::Null).unwrap_err().cause.contains("65536"));
        assert_eq!(run.kept(), old);
        assert_eq!(run.reads(), &reads);
        run.skip_tick().unwrap();
    }
}

#[test]
fn recovery_has_room_for_a_fresh_dictionary_and_an_unchanged_tick() {
    let wasm = fixed(&pack::encode(&json!([[], null])).unwrap());
    let settings = json!({"s":"x".repeat(500_000)});
    let reads = near_limit(&Value::Null, &settings, 6);
    let extra = near_limit(&Value::Null, &settings, 5);
    for engine in engines() {
        let mut run = Running::open(engine, "test", &wasm, Limits::default(), &[], settings.clone()).unwrap();
        run.tick(&reads).unwrap();
        assert!(run.tick(&extra).unwrap_err().cause.contains("begin and an empty tick"));
        assert_eq!(run.reads(), &reads);
        run.tick(&reads).unwrap();
        assert!(!run.recovery_only());
        let _ = Running::restore(engine, "test", &wasm, Limits::default(), run.kept(), settings.clone(), run.reads())
            .unwrap();

        // Removing the sole key takes eight bytes. The empty snapshot is a
        // real pending change, even though there are no values to copy.
        assert!(run.tick(&extra).is_err());
        assert!(run.tick(&Map::new()).unwrap_err().cause.contains("recovery-only"));
        assert!(run.recovery_only());
        assert_eq!(run.reads(), &reads);
        run.tick(&Map::new()).unwrap();
        assert!(!run.recovery_only());
        assert!(run.reads().is_empty());
    }
}

#[test]
fn a_deferred_tick_retries_once_with_the_same_dictionary_as_a_reload() {
    // Return Send(request length) and replace the old save with 42.
    let wasm = guest(
        "i32.const 77 local.get 2 i32.store8 i64.const 0x4000000010",
        r"\08\02\08\01\08\02\06\04send\03\00\03\2a",
    );
    let settings = json!({"s":"x".repeat(500_000)});
    let reads = near_limit(&json!(17), &settings, 8);
    let saved = pack::encode(&json!(17)).unwrap();
    let invalid: Map<_, _> = (0..10_001).map(|n| (n.to_string(), Value::Null)).collect();
    let mut pending = Map::new();
    pending.insert("new".into(), "word".into());
    for engine in engines() {
        let restore =
            || Running::restore(engine, "test", &wasm, Limits::default(), &saved, settings.clone(), &reads).unwrap();
        let mut run = restore();
        let startup = run.spent();
        assert!(run.tick(&invalid).is_err());
        assert!(!run.recovery_only());
        let error = run.tick(&pending).unwrap_err();
        assert!(error.cause.contains("test") && error.fix.contains("retry"), "{error}");
        assert!(run.recovery_only());
        assert_eq!(run.kept(), saved);
        assert_eq!(run.reads(), &reads);
        assert_eq!(run.spent(), startup);
        assert!(run.answer("blocked", Value::Null).is_err());
        assert_eq!(run.spent(), startup);

        let mut loaded =
            Running::restore(engine, "test", &wasm, Limits::default(), run.kept(), settings.clone(), run.reads())
                .unwrap();
        // Both new strings must still be sent as literals. Only the removed
        // path was in Begin's dictionary.
        assert_eq!(run.tick(&pending).unwrap(), [Act::Send(19.into())]);
        assert_eq!(loaded.tick(&pending).unwrap(), [Act::Send(19.into())]);
        assert_eq!(run.spent(), loaded.spent());
        assert!(!run.recovery_only());
        assert_eq!(run.reads(), &pending);
        assert_eq!(pack::decode(run.kept()).unwrap(), 42);
        assert_eq!(run.answer("new", "word".into()).unwrap(), json!([["send", 6]]));

        // A removal that fits exactly runs in the recovery tick itself.
        let mut small = restore();
        assert!(small.tick(&invalid).is_err());
        assert_eq!(small.tick(&Map::new()).unwrap(), [Act::Send(8.into())]);
        assert!(!small.recovery_only());
        assert!(small.spent().fuel > startup.fuel);
        assert!(small.reads().is_empty());
    }
}

#[test]
fn an_answer_only_recovery_preserves_the_budget_and_does_not_restart_again() {
    let wasm = guest("i32.const 67 local.get 2 i32.store8 i64.const 0x4000000006", r"\08\02\03\00\03\2a");
    let settings = json!({"s":"x".repeat(500_000)});
    let saved = pack::encode(&json!(17)).unwrap();
    let reads = near_limit(&json!(17), &settings, 6);
    for engine in engines() {
        let mut run =
            Running::restore(engine, "test", &wasm, Limits::default(), &saved, settings.clone(), &reads).unwrap();
        let startup = run.spent();
        run.skip_tick().unwrap();
        assert!(run.answer("bad", "x".repeat(pack::MAX_BYTES).into()).is_err());
        run.skip_tick().unwrap();
        assert!(run.answer("long", Value::Null).unwrap_err().cause.contains("recovery-only"));
        assert!(run.recovery_only());
        assert_eq!(run.spent(), startup);
        assert_eq!(run.kept(), saved);
        assert_eq!(run.reads(), &reads);
        assert!(run.answer("q", Value::Null).is_err());
        run.skip_tick().unwrap();
        assert!(!run.recovery_only());
        assert_eq!(run.spent().fuel, 0);
        assert_eq!(run.answer("long", Value::Null).unwrap(), 9);
        assert_eq!(run.answer("long", Value::Null).unwrap(), 5);
    }
}

#[test]
fn recovery_overhead_cannot_discard_a_successful_tick_or_an_earlier_answer() {
    // Tick saves 42. An answer returns its request length and saves 43.
    let wasm = guest(
        "local.get 0 i32.const 1 i32.eq if i64.const 0x4000000006 return end
         i32.const 73 local.get 2 i32.store8 i64.const 0x4600000006",
        r"\08\02\08\00\03\2a\08\02\03\00\03\2b",
    );
    let settings = json!({"s":"x".repeat(500_000)});
    let saved = pack::encode(&json!(17)).unwrap();
    let invalid: Map<_, _> = (0..10_001).map(|n| (n.to_string(), Value::Null)).collect();
    for remaining in [6, 16] {
        let reads = near_limit(&json!(17), &settings, remaining);
        for engine in engines() {
            let mut run =
                Running::restore(engine, "test", &wasm, Limits::default(), &saved, settings.clone(), &reads).unwrap();
            assert!(run.tick(&invalid).is_err());
            assert!(run.tick(&reads).unwrap().is_empty());
            assert_eq!(pack::decode(run.kept()).unwrap(), 42);
            if remaining == 16 {
                assert_eq!(run.answer("first", Value::Null).unwrap(), 10);
                assert_eq!(pack::decode(run.kept()).unwrap(), 43);
            }
            let good = run.kept().to_vec();
            let charged = run.spent();
            let error = run.answer("probe", Value::Null).unwrap_err();
            assert!(error.cause.contains("recovery") && !run.recovery_only(), "{error}");
            assert!(run.answer("first", Value::Null).is_err());
            assert_eq!(run.kept(), good);
            assert_eq!(run.reads(), &reads);
            assert_eq!(run.spent(), charged);
            run.skip_tick().unwrap();
            assert_eq!(run.spent().fuel, 0, "a skipped question must not force another restart");
            assert_eq!(run.answer("probe", Value::Null).unwrap(), 10);
            assert_eq!(run.answer("probe", Value::Null).unwrap(), 5);

            // An answer that would exceed the budget even without Begin is
            // still a normal failure. The tick's six bytes count either way.
            assert!(run.tick(&invalid).is_err());
            run.tick(&reads).unwrap();
            let error = run.answer("a", "y".repeat(pack::MAX_BYTES - 10).into()).unwrap_err();
            assert!(error.cause.contains("1 MiB of requests"), "{error}");
            run.skip_tick().unwrap();
            assert!(run.spent().fuel > 0);
        }
    }
}

#[test]
fn dictionary_references_cannot_hide_too_much_expanded_text_in_begin() {
    let wasm = fixed(&pack::encode(&json!([[], null])).unwrap());
    let word = "x".repeat(128);
    let settings = json!({"s": vec![&word; 8191]});
    let mut reads = Map::new();
    reads.insert("r".into(), word.into());
    for engine in engines() {
        let mut run = Running::open(engine, "test", &wasm, Limits::default(), &[], settings.clone()).unwrap();
        assert!(run.tick(&reads).unwrap_err().cause.contains("expanded text"));
        assert!(run.reads().is_empty());
        assert!(Running::restore(engine, "test", &wasm, Limits::default(), &[], settings.clone(), &reads).is_err());
    }
}

#[test]
fn preflight_has_a_fresh_budget_except_for_recovery_work() {
    let wasm = guest("i32.const 69 i32.const 8 call $log i64.const 0x4000000005", r"\08\02\08\00\00old tick");
    let invalid: Map<_, _> = (0..10_001).map(|n| (n.to_string(), Value::Null)).collect();
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        let startup = run.spent().fuel;
        assert!(startup > 0);
        run.tick(&Map::new()).unwrap();
        let tick = run.spent().fuel;
        assert!(tick > 0);
        assert_eq!(run.log(), "old tick");
        let error = run.tick(&invalid).unwrap_err();
        assert!(error.cause.contains("10000") && !error.cause.contains("old tick"), "{error}");
        assert_eq!(run.spent().fuel, 0);
        assert!(run.log().is_empty());
        assert!(run.tick(&invalid).is_err());
        assert_eq!(run.spent().fuel, startup);
        run.tick(&Map::new()).unwrap();
        assert_eq!(run.spent().fuel, startup + tick);
        assert!(Running::restore(engine, "test", &wasm, Limits::default(), &[], json!({}), &invalid).is_err());
    }
}

#[test]
fn saves_settings_and_paths_are_bounded() {
    let wasm = fixed(&pack::encode(&json!([[], null])).unwrap());
    let mut reads: Map<_, _> = (0..10_000).map(|n| (n.to_string(), Value::from(n))).collect();
    for engine in engines() {
        for kept in [&[7, 0][..], &vec![0; 65_537]] {
            let result = Running::open(engine, "broken", &wasm, Limits::default(), kept, json!({}));
            assert!(result.is_err_and(|e| e.cause.contains("broken") && !e.fix.is_empty()));
        }
        assert!(Running::open(engine, "broken", &wasm, Limits::default(), &[], json!([])).is_err());
        let mut run = open(engine, &wasm, &pack::encode(&json!(42)).unwrap());
        run.tick(&reads).unwrap();
        assert!(run.kept().is_empty());
        reads.insert("extra".into(), 0.into());
        assert!(run.tick(&reads).unwrap_err().cause.contains("10000"));
        reads.remove("extra");
    }
}

#[test]
fn an_answer_trap_blocks_this_tick_and_sixty_failed_ticks_switch_the_mod_off() {
    let wasm = guest(
        r#"local.get 0 i32.const 1 i32.eq if i64.const 0x4000000005 return end
        i32.const 69 i32.const 17 call $log unreachable"#,
        r"\08\02\08\00\00first\0afinal entry",
    );
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        for n in 1..=60 {
            assert!(run.tick(&Map::new()).unwrap().is_empty());
            let error = run.answer("ask", Value::Null).unwrap_err();
            assert!(error.cause.contains("test-mod"), "{error}");
            assert!(error.cause.contains("mod_call, run"), "{error}");
            assert!(error.cause.contains("last log: final entry"), "{error}");
            assert!(!error.fix.is_empty());
            let cost = run.spent();
            assert!(run.answer("ask", 0.into()).is_err());
            assert_eq!(run.spent(), cost);
            assert_eq!(run.disabled(), n == 60);
            assert_eq!(error.cause.contains("disabled after 60"), n == 60);
        }
        assert!(run.tick(&Map::new()).unwrap_err().cause.contains("disabled"));
        assert!(run.skip_tick().is_err());
    }
}

#[test]
fn skipped_ticks_without_questions_do_not_hide_a_mod_that_always_traps() {
    let wasm = guest("unreachable", "");
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        for _ in 0..59 {
            assert!(run.tick(&Map::new()).is_err());
            run.skip_tick().unwrap();
        }
        assert!(!run.disabled());
        assert!(run.tick(&Map::new()).is_err());
        assert!(run.disabled());
    }
}

#[test]
fn good_ticks_do_not_hide_the_failed_ones_among_them() {
    let wasm = guest("local.get 0 i32.const 2 i32.eq if unreachable end i64.const 0x4000000005", r"\08\02\08\00\00");
    for engine in engines() {
        // One bad tick after so many good ones.
        for (good, stops) in [(1, true), (2, false)] {
            let mut run = open(engine, &wasm, &[]);
            let mut bad = 0;
            while bad < 200 && !run.disabled() {
                for _ in 0..good {
                    run.tick(&Map::new()).unwrap();
                }
                run.skip_tick().unwrap();
                assert!(run.answer("ask", Value::Null).is_err());
                bad += 1;
            }
            assert_eq!((run.disabled(), bad), (stops, if stops { 60 } else { 200 }));
        }
    }
}

#[test]
fn a_tick_that_the_game_refuses_counts_as_failed() {
    let wasm = fixed(&pack::encode(&json!([[], null])).unwrap());
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        for n in 1..=60 {
            run.tick(&Map::new()).unwrap();
            let error = run.fail(agentengine_core::Fault::new("refused").fix("ask for less"));
            run.fail(agentengine_core::Fault::new("refused again"));
            assert!(error.cause.contains("test-mod") && error.cause.contains("refused"), "{error}");
            assert_eq!((run.disabled(), error.cause.contains("disabled after 60")), (n == 60, n == 60));
        }
    }
}
