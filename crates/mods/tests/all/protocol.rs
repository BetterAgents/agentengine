use crate::common::engines;
use agentengine_mod::json;
use agentengine_mods::{Act, Limits, Map, Running, Sandbox, Value, pack};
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

/// What a start took. After a failure it gets less fuel to read what comes, and takes the same.
fn cost(run: &Running) -> (usize, u64) {
    (run.spent().memory, run.spent().fuel)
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
    // Keep the same large value after an answer. It begins behind the two headers and the empty list.
    let data: String = packed.iter().map(|byte| format!("\\{byte:02x}")).collect();
    let answers = guest(
        "local.get 0 i32.const 2 i32.eq if i64.const 0x4000000001 return end i64.const 0x4100010000",
        &format!("\\00{data}"),
    );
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

        let mut run = Running::restore(engine, "test", &answers, Limits::default(), &old, json!({}), &reads).unwrap();
        run.skip_tick().unwrap();
        run.answer("ask", Value::Null).unwrap();
        assert_eq!(run.kept(), old);
        assert!(run.settle().unwrap_err().cause.contains("65536"));
        assert!(run.answer("ask", Value::Null).is_err());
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
        let startup = cost(&run);
        assert!(run.tick(&invalid).is_err());
        assert!(!run.recovery_only());
        let error = run.tick(&pending).unwrap_err();
        assert!(error.cause.contains("test") && error.fix.contains("retry"), "{error}");
        assert!(run.recovery_only());
        assert_eq!(run.kept(), saved);
        assert_eq!(run.reads(), &reads);
        assert_eq!(cost(&run), startup);
        assert!(run.answer("blocked", Value::Null).is_err());
        assert_eq!(cost(&run), startup);

        let mut loaded =
            Running::restore(engine, "test", &wasm, Limits::default(), run.kept(), settings.clone(), run.reads())
                .unwrap();
        // Both new strings must still be sent as literals. Only the removed
        // path was in Begin's dictionary.
        assert_eq!(run.tick(&pending).unwrap(), [Act::Send(19.into())]);
        assert_eq!(loaded.tick(&pending).unwrap(), [Act::Send(19.into())]);
        assert_eq!(cost(&run), cost(&loaded));
        assert!(!run.recovery_only());
        assert_eq!(run.reads(), &pending);
        assert_eq!(pack::decode(run.kept()).unwrap(), 42);
        assert_eq!(run.answer("new", "word".into()).unwrap(), json!([[["send", 6]], 42]));

        // A removal that fits exactly runs in the recovery tick itself.
        let mut small = restore();
        assert!(small.tick(&invalid).is_err());
        assert_eq!(small.tick(&Map::new()).unwrap(), [Act::Send(8.into())]);
        assert!(!small.recovery_only());
        assert!(small.spent().fuel > startup.1);
        assert!(small.reads().is_empty());
    }
}

#[test]
fn an_answer_only_recovery_preserves_the_budget_and_does_not_restart_again() {
    let wasm = guest("i32.const 67 local.get 2 i32.store8 i64.const 0x4200000002", r"\08\02\03\00\03\2a");
    let settings = json!({"s":"x".repeat(500_000)});
    let saved = pack::encode(&json!(17)).unwrap();
    let reads = near_limit(&json!(17), &settings, 6);
    let invalid: Map<_, _> = (0..10_001).map(|n| (n.to_string(), Value::Null)).collect();
    for engine in engines() {
        let mut run =
            Running::restore(engine, "test", &wasm, Limits::default(), &saved, settings.clone(), &reads).unwrap();
        let startup = cost(&run);
        run.skip_tick().unwrap();
        assert!(run.tick(&invalid).is_err());
        run.skip_tick().unwrap();
        assert!(run.answer("long", Value::Null).unwrap_err().cause.contains("recovery-only"));
        assert!(run.recovery_only());
        assert_eq!(cost(&run), startup);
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
    // Tick saves 42. An answer returns its request length, and the mod keeps 43 after it.
    let wasm = guest(
        "local.get 0 i32.const 1 i32.eq if i64.const 0x4000000006 return end
         local.get 0 i32.const 3 i32.eq if i64.const 0x4a00000002 return end
         i32.const 73 local.get 2 i32.store8 i64.const 0x4800000002",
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
                run.settle().unwrap();
                assert_eq!(pack::decode(run.kept()).unwrap(), 43);
            }
            let good = run.kept().to_vec();
            let charged = run.spent();
            let error = run.answer("probe", Value::Null).unwrap_err();
            assert!(error.cause.contains("more questions") && run.no_more_answers(), "{error}");
            assert!(!run.recovery_only());
            assert!(run.answer("first", Value::Null).is_err());
            assert_eq!(run.kept(), good);
            assert_eq!(run.reads(), &reads);
            assert_eq!(run.spent(), charged);
            run.skip_tick().unwrap();
            assert_eq!(run.spent().fuel, 0, "a skipped question must not force another restart");
            assert_eq!(run.answer("probe", Value::Null).unwrap(), 10);
            assert_eq!(run.answer("probe", Value::Null).unwrap(), 5);

            // A question that is too large by itself is no failure either.
            assert!(run.tick(&invalid).is_err());
            run.tick(&reads).unwrap();
            let error = run.answer("a", "y".repeat(pack::MAX_BYTES - 10).into()).unwrap_err();
            assert!(error.cause.contains("more questions"), "{error}");
            run.skip_tick().unwrap();
            assert_eq!(run.spent().fuel, 0);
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
fn whoever_burns_the_fuel_to_read_is_off_as_soon_as_any_other() {
    // Nothing in begin, and then for ever.
    let wasm = guest("loop br 0 end unreachable", "");
    let limits = Limits { fuel: 100_000, ..Limits::default() };
    let reads = |many: usize| -> Map<_, _> { (0..many).map(|n| (format!("world/{n}"), json!(n))).collect() };
    for engine in engines() {
        for (many, least, most) in [(0, 0, 200_000), (100, 3_000_000, 6_000_000), (5000, 16_000_000, 16_200_000)] {
            let mut run = Running::open(engine, "test-mod", &wasm, limits, &[], json!({})).unwrap();
            for n in 1..=60 {
                assert!(run.tick(&reads(many)).unwrap_err().cause.contains("fuel"));
                // The first is after a load, and has no other end than what is sent.
                let spent = run.spent().fuel;
                assert!(spent >= least && (n == 1 || spent <= most), "{many}, {n}: {spent}");
                assert_eq!(run.disabled(), n == 60);
            }
        }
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

#[test]
fn more_questions_than_a_mod_can_answer_are_no_failure() {
    // Answer 7, and keep a text of 60,000 bytes. A long question takes much work.
    let wasm = guest(
        "local.get 0 i32.const 1 i32.eq if i64.const 0x4000000005 return end
         local.get 0 i32.const 3 i32.eq if i64.const 0x500000ea64 return end
         local.get 2 i32.const 20 i32.gt_u if
            i32.const 0 local.set 1
            loop $again local.get 1 i32.const 1 i32.add local.tee 1 i32.const 20000 i32.lt_u br_if $again end
         end
         i64.const 0x4500000002",
        r"\08\02\08\00\00\03\07\00\00\00\00\00\00\00\00\00\06\e0\d4\03",
    );
    let long = Value::from("x".repeat(200));
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        for _ in 0..150 {
            run.tick(&Map::new()).unwrap();
            let answers = (0..2000).filter(|_| run.answer("ask", Value::Null).is_ok()).count();
            // The tick itself is one of the calls.
            assert_eq!(answers, pack::MAX_CALLS - 1);
            assert!(run.no_more_answers());
            run.settle().unwrap();
            assert_eq!(run.kept().len(), 60_004);
        }
        // Without a call that is too much, all are answered. The mod says only once what it keeps.
        run.tick(&Map::new()).unwrap();
        assert!((0..100).all(|_| run.answer("ask", Value::Null).unwrap() == 7));
        assert!(!run.no_more_answers());
        run.settle().unwrap();
        let spent = run.spent();
        run.settle().unwrap();
        assert_eq!(run.spent(), spent);
        // The fuel ends sooner here, before the guest runs out of it.
        for _ in 0..150 {
            run.skip_tick().unwrap();
            let answers = (0..2000).filter(|_| run.answer("ask", long.clone()).is_ok()).count();
            assert!((2..100).contains(&answers), "{answers}");
            assert!(run.spent().fuel < Limits::default().fuel);
            run.settle().unwrap();
        }
        assert!(!run.disabled());
    }
}

#[test]
fn the_game_learns_which_paths_a_mod_looked_for_in_vain() {
    let wasm = fixed(&pack::encode(&json!([[], null, ["world/hall/lamb"]])).unwrap());
    let wrong = fixed(&pack::encode(&json!([[], null, [1]])).unwrap());
    for engine in engines() {
        let mut run = open(engine, &wasm, &[]);
        for _ in 0..40 {
            run.tick(&Map::new()).unwrap();
        }
        assert_eq!(run.take_missed(), vec!["world/hall/lamb"; 16]);
        assert!(run.take_missed().is_empty());
        assert!(open(engine, &wrong, &[]).tick(&Map::new()).unwrap_err().cause.contains("expected a path"));
    }
}

#[test]
fn a_compiled_module_starts_fresh_each_time() {
    // Send how often this instance has run.
    let wasm = guest(
        "i32.const 77 i32.const 77 i32.load8_u i32.const 1 i32.add i32.store8 i64.const 0x400000000f",
        r"\08\02\08\01\08\02\06\04send\03\00\00",
    );
    for engine in engines() {
        let module = engine.compile(&wasm, Limits::default()).unwrap();
        for _ in 0..3 {
            let mut run = Running::start(&*module, "test", Limits::default(), &[], json!({}), &Map::new()).unwrap();
            for n in 1..=2 {
                assert_eq!(run.tick(&Map::new()).unwrap(), [Act::Send(n.into())]);
            }
        }
    }
}

#[test]
fn a_mod_says_no_more_than_its_limits() {
    // It answers with a list of ten, and keeps one of a hundred.
    let (tick, answer) = (pack::encode(&json!([[], null])).unwrap(), pack::encode(&json!(vec![0; 10])).unwrap());
    let keep = pack::encode(&json!(vec![0; 100])).unwrap();
    let all = [&tick[..], &answer, &keep].concat();
    let place = |from: usize, bytes: &[u8]| format!("i64.const {}", ((64 + from as u64) << 32) | bytes.len() as u64);
    let code = format!(
        "local.get 0 i32.const 1 i32.eq if {} return end local.get 0 i32.const 3 i32.eq if {} return end {}",
        place(0, &tick),
        place(tick.len() + answer.len(), &keep),
        place(tick.len(), &answer)
    );
    let data: String = all.iter().map(|byte| format!("\\{byte:02x}")).collect();
    let wasm = guest(&code, &data);
    let small = Limits { calls: 1026, values: 150, bytes: 1000, answer: 1000, ..Limits::default() };
    // How many answers there are: three values are for the tick, and a quarter stays.
    let cases = [
        (Limits { calls: 6, ..small }, 5, true),
        (small, 11, true),
        (Limits { values: 110, ..small }, 8, true),
        (Limits { values: 99, ..small }, 7, false),
        // The tick has said 5 bytes and each answer 22, and a quarter stays for one more. It keeps 202 bytes.
        (Limits { bytes: 240, answer: 240, ..small }, 8, true),
        (Limits { bytes: 200, answer: 200, ..small }, 7, false),
    ];
    for engine in engines() {
        for (limits, count, may_keep) in cases {
            let mut run = Running::open(engine, "test", &wasm, limits, &[], json!({})).unwrap();
            for _ in 0..3 {
                _ = run.tick(&Map::new());
                let answers = (0..2000).filter(|_| run.answer("ask", Value::Null).is_ok()).count();
                assert_eq!((answers, run.no_more_answers()), (count, true), "{limits:?}");
                assert_eq!(run.settle().is_ok(), may_keep, "{limits:?}");
            }
        }
        // One answer that is longer than a quarter is a mistake.
        let limits = Limits { bytes: 40, answer: 40, ..small };
        let mut run = Running::open(engine, "test", &wasm, limits, &[], json!({})).unwrap();
        run.tick(&Map::new()).unwrap();
        assert!(run.answer("ask", Value::Null).unwrap_err().cause.contains("reply budget") && !run.no_more_answers());
        assert!(run.starts_anew());
    }
}
