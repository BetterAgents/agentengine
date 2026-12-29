//! Every case is run through the public trait, under both engines when enabled.
mod common;

use agentengine_mods::{Call, Limits, Sandbox, pack};
use common::engines;

const MODULE: &str = r#"(module
    (memory (export "memory") 1)
    (func (export "mod_abi") (result i32) i32.const 1)
    (func (export "mod_space") (param i32) (result i32) i32.const 1024)
    (func $request (export "mod_call") (param i32 i32 i32) (result i64) i64.const 1))"#;
const LOG: &str = r#"(import "engine" "log" (func $log (param i32 i32)))"#;

fn insert(before: &str) -> String {
    MODULE.replacen("(module", &format!("(module {before}"), 1)
}

/// After the others, so that their numbers stay.
fn last(more: &str) -> String {
    format!("{} {more})", MODULE.strip_suffix(')').unwrap())
}

fn body(code: &str) -> String {
    MODULE.replace("i64.const 1", code)
}

fn logging(code: &str) -> String {
    insert(LOG).replace("i64.const 1", code)
}

fn wasm(source: &str) -> Vec<u8> {
    wat::parse_str(source).unwrap_or_else(|e| panic!("{e}: {source}"))
}

fn limits() -> Limits {
    Limits { memory: 2 * 65_536, fuel: 10_000, answer: 4096, ..Limits::default() }
}

fn rejected(engine: &dyn Sandbox, bytes: &[u8]) -> agentengine_core::Fault {
    match engine.open(bytes, limits()) {
        Ok(_) => panic!("unexpectedly opened a bad module"),
        Err(error) => {
            assert!(!error.cause.is_empty() && !error.fix.is_empty(), "{error}");
            error
        }
    }
}

#[test]
fn reject_bad_exports_imports_limits_and_startup_code() {
    let modules = [
        MODULE.replace(r#"(export "memory")"#, ""),
        MODULE.replace("mod_abi", "mode_abi"),
        MODULE.replace("mod_space", "mod_spac"),
        MODULE.replace("mod_call", "mod_caal"),
        MODULE.replace("i32.const 1)", "i32.const 2)"),
        MODULE.replace("(result i32) i32.const 1)", "(result i64) i64.const 1)"),
        MODULE.replace("(param i32) (result i32)", "(param i64) (result i32)"),
        MODULE.replace("(param i32 i32 i32)", "(param i32 i32)"),
        MODULE.replace("(result i64) i64.const 1", "(result i32) i32.const 0"),
        MODULE.replace(r#"(memory (export "memory") 1)"#, r#"(global (export "memory") i32 (i32.const 0))"#),
        MODULE.replace(r#""memory") 1"#, r#""memory") 3"#),
        MODULE.replace(r#""memory") 1"#, r#""memory") i64 1"#),
        MODULE.replace(r#""memory") 1"#, r#""memory") 1 1 shared"#),
        insert("(memory 1)"),
        insert("(table 16385 funcref)"),
        insert("(table 1 funcref) (table 1 funcref)"),
        insert("(func (local  i32) v128.const i32x4 1 2 3 4 drop)"),
        insert(r#"(import "wasi_snapshot_preview1" "fd_read" (func))"#),
        insert(r#"(import "wasi_snapshot_preview1" "sock_recv" (func))"#),
        insert(r#"(import "env" "clock" (func (result i64)))"#),
        insert(r#"(import "env" "random" (func (result f64)))"#),
        insert(r#"(import "engine" "write" (func (param i32 i32)))"#),
        insert(r#"(import "engine" "log" (memory 1))"#),
        insert(r#"(import "engine" "log" (func (param i64 i32)))"#),
        insert(r#"(import "engine" "log" (func (param i32 i32) (result i32)))"#),
        insert(&format!(r#"{LOG} (import "engine" "log" (func (param i32 i32)))"#)),
        insert("(func $start unreachable) (start $start)"),
        insert("(func $start (loop br 0)) (start $start)"),
        insert("(func $start i32.const 9 memory.grow drop) (start $start)"),
        insert(&format!("{LOG} (func $start i32.const 0 i32.const 4097 call $log) (start $start)")),
        MODULE.replace("i32.const 1)", "(loop br 0) i32.const 1)"),
        MODULE.replace("i32.const 1)", "unreachable)"),
    ];
    for engine in engines() {
        for source in &modules {
            let error = rejected(engine, &wasm(source));
            if source.contains("mod_caal") {
                assert!(error.fix.contains("mod_caal"), "{error}");
            }
        }
    }
}

#[test]
fn bad_calls_trap_before_any_unchecked_memory_or_allocation() {
    let modules = [
        MODULE.replace("i32.const 1024", "i32.const -1"),
        MODULE.replace("i32.const 1024", "i32.const 65535"),
        MODULE.replace("i32.const 1024", "unreachable"),
        MODULE.replace("i32.const 1024", "(loop br 0) i32.const 0"),
        body("unreachable"),
        body("(loop br 0) i64.const 1"),
        body("local.get 0 local.get 1 local.get 2 call $request"),
        body("i32.const 1 i32.const 0 i32.div_s drop i64.const 1"),
        body("i32.const 65535 i32.load drop i64.const 1"),
        body("i32.const 256 memory.grow drop i64.const 1"),
        body("i64.const 0xffffffff00000001"),
        body("i64.const 0x0000ffff00000002"),
        body("i64.const 0xffffffff"),
        body("i64.const 1073741824"),
        body("i64.const 4097"),
        logging("i32.const -1 i32.const 2 call $log i64.const 1"),
        logging("i32.const 0 i32.const -1 call $log i64.const 1"),
        logging("i32.const 65535 i32.const 2 call $log i64.const 1"),
        logging("i32.const 0 i32.const 4097 call $log i64.const 1"),
        logging("i32.const 0 i32.const 4096 call $log i32.const 0 i32.const 1 call $log i64.const 1"),
        logging("i32.const 0 i32.const 255 i32.store8 i32.const 0 i32.const 1 call $log i64.const 1"),
    ];
    for engine in engines() {
        for source in &modules {
            let mut guest = engine.open(&wasm(source), limits()).unwrap();
            let result = guest.call(Call::Tick, &[8, 0]);
            assert!(result.is_err(), "{source}");
            let problem = result.unwrap_err();
            assert!(!problem.fix.is_empty(), "{problem}");
            assert!(guest.spent().memory <= limits().memory);
            assert!(guest.call(Call::Tick, &[0]).is_err(), "a bad store must not run again");
        }
    }
}

#[test]
fn fuel_is_live_before_start_abi_space_and_begin() {
    let spin = "(loop br 0)";
    let begin = body(&format!("local.get 0 i32.eqz if {spin} end i64.const 1"));
    for engine in engines() {
        for source in [
            insert(&format!("(func $startup {spin}) (start $startup)")),
            MODULE.replace("i32.const 1)", &format!("{spin} i32.const 1)")),
        ] {
            let error = rejected(engine, &wasm(&source));
            assert!(error.cause.contains("fuel"), "{error}");
        }
        for source in [&begin, &MODULE.replace("i32.const 1024", "(loop br 0) i32.const 1024")] {
            let mut guest = engine.open(&wasm(source), limits()).unwrap();
            let error = guest.call(Call::Begin, &[0]).unwrap_err();
            assert!(error.cause.contains("fuel"), "{error}");
        }
    }
}

#[test]
fn one_fuel_budget_for_tick_and_all_questions() {
    let work = wasm(&body(
        "(local $n i32) i32.const 75 local.set $n
        (loop local.get $n i32.const 1 i32.sub local.tee $n br_if 0) i64.const 1",
    ));
    for engine in engines() {
        let mut guest = engine.open(&work, limits()).unwrap();
        let before = guest.spent().fuel;
        guest.call(Call::Begin, &[0]).unwrap();
        let begun = guest.spent().fuel;
        assert!(before > 0 && begun > before);
        guest.call(Call::Tick, &[0]).unwrap();
        let tick = guest.spent().fuel;
        guest.call(Call::Answer, &[0]).unwrap();
        assert!(guest.spent().fuel > tick);
        let last = (0..256).find_map(|_| guest.call(Call::Answer, &[0]).err()).unwrap();
        assert!(last.cause.contains("fuel"), "{last}");
        assert!(guest.spent().fuel <= limits().fuel);
        guest.restart().unwrap();
        guest.call(Call::Begin, &[0]).unwrap();
        assert_eq!(guest.spent().fuel, begun);
        guest.call(Call::Tick, &[0]).unwrap();
        assert_eq!(guest.spent().fuel, begun + tick);
        guest.skip_tick().unwrap();
        assert_eq!(guest.spent().fuel, 0);
        guest.call(Call::Answer, &[0]).unwrap();
        assert_eq!(guest.spent().fuel, tick);
    }
}

#[test]
fn log_is_bounded_across_calls_and_cleared_at_a_tick() {
    let module = wasm(&logging("i32.const 0 i32.const 2048 call $log i64.const 1"));
    for engine in engines() {
        let mut guest = engine.open(&module, limits()).unwrap();
        guest.call(Call::Tick, &[0]).unwrap();
        assert_eq!(guest.log().len(), 2048);
        guest.call(Call::Tick, &[0]).unwrap();
        assert_eq!(guest.log().len(), 2048);
        guest.call(Call::Answer, &[0]).unwrap();
        assert_eq!(guest.log().len(), 4096);
        let error = guest.call(Call::Answer, &[0]).unwrap_err();
        assert!(error.cause.contains("4096"), "{error}");
    }
}

#[test]
fn even_empty_log_calls_are_bounded() {
    let module = wasm(&logging("(loop i32.const 0 i32.const 0 call $log br 0) i64.const 1"));
    for engine in engines() {
        let mut guest = engine.open(&module, Limits::default()).unwrap();
        let error = guest.call(Call::Tick, &[0]).unwrap_err();
        assert!(error.cause.contains("engine.log"), "{error}");
        assert!(guest.log().is_empty());
    }
}

#[test]
fn valid_memory_growth_rechecks_the_output_slice_and_keeps_memory() {
    let source = body(
        "memory.size i32.const 1 i32.eq if i32.const 1 memory.grow drop end
        i32.const 65536 i32.const 65536 i32.load8_u i32.const 1 i32.add i32.store8
        i64.const 0x1000000000001",
    );
    for engine in engines() {
        let mut guest = engine.open(&wasm(&source), limits()).unwrap();
        assert_eq!(guest.call(Call::Tick, &[0]).unwrap(), [1]);
        assert_eq!(guest.call(Call::Tick, &[0]).unwrap(), [2]);
        assert_eq!(guest.spent().memory, 131072);
    }
}

#[test]
fn impossible_wasm32_growth_returns_minus_one_but_a_limit_violation_traps() {
    let module = wasm(&body("i32.const 0 local.get 1 i32.load memory.grow i32.store i64.const 4"));
    let startup =
        wasm(&insert("(func $start i32.const -1 memory.grow i32.const -1 i32.ne if unreachable end) (start $start)"));
    let declared_maximum =
        wasm(&body("i32.const 1 memory.grow drop i64.const 1").replace(r#""memory") 1"#, r#""memory") 1 1"#));
    for engine in engines() {
        let _ = engine.open(&startup, limits()).unwrap();
        let mut declared = engine.open(&declared_maximum, limits()).unwrap();
        assert!(declared.call(Call::Tick, &[0]).is_err());
        assert_eq!(declared.spent().memory, 65_536);
        let mut guest = engine.open(&module, limits()).unwrap();
        for pages in [65_536, u32::MAX] {
            assert_eq!(guest.call(Call::Tick, &pages.to_le_bytes()).unwrap(), (-1_i32).to_le_bytes());
            assert_eq!(guest.spent().memory, 65_536);
        }
        assert_eq!(guest.call(Call::Tick, &1_u32.to_le_bytes()).unwrap(), 1_i32.to_le_bytes());
        assert_eq!(guest.spent().memory, limits().memory);
        assert_eq!(guest.call(Call::Tick, &65_535_u32.to_le_bytes()).unwrap(), (-1_i32).to_le_bytes());
        // Exactly 65,536 pages is representable, so the host's hard cap applies.
        assert!(guest.call(Call::Tick, &65_534_u32.to_le_bytes()).is_err());
        assert_eq!(guest.spent().memory, limits().memory);
    }
}

#[test]
fn table_growth_distinguishes_an_unrepresentable_length_from_a_host_limit() {
    let source = insert("(table 1 funcref)")
        .replace("i64.const 1", "i32.const 0 ref.null func local.get 1 i32.load table.grow 0 i32.store i64.const 4");
    for engine in engines() {
        let mut guest = engine.open(&wasm(&source), limits()).unwrap();
        assert_eq!(guest.call(Call::Tick, &u32::MAX.to_le_bytes()).unwrap(), (-1_i32).to_le_bytes());
        assert_eq!(guest.call(Call::Tick, &0_u32.to_le_bytes()).unwrap(), 1_i32.to_le_bytes());
        assert!(guest.call(Call::Tick, &16_384_u32.to_le_bytes()).is_err());
    }
}

#[test]
fn arithmetic_nans_are_canonical() {
    let module = wasm(&body(
        "i32.const 0 f64.const nan:0x1234 local.get 0 f64.convert_i32_s f64.add f64.store
        i32.const 8 f32.const 0 f32.const 0 f32.div f32.store i64.const 12",
    ));
    for engine in engines() {
        let mut guest = engine.open(&module, limits()).unwrap();
        let reply = guest.call(Call::Tick, &[0]).unwrap();
        assert_eq!(&reply[..8], &0x7ff8000000000000u64.to_le_bytes());
        assert_eq!(&reply[8..], &0x7fc00000u32.to_le_bytes());
    }
}

#[test]
fn requests_and_repeated_replies_have_tick_wide_byte_limits() {
    let large = MODULE.replace(r#""memory") 1"#, r#""memory") 32"#).replace("i64.const 1", "i64.const 262144");
    for engine in engines() {
        let mut guest = engine.open(&wasm(&large), Limits::default()).unwrap();
        guest.call(Call::Tick, &vec![0; pack::MAX_BYTES]).unwrap();
        assert!(guest.call(Call::Answer, &[0]).is_err());
        guest.restart().unwrap();
        guest.call(Call::Tick, &[0]).unwrap();
        for _ in 0..3 {
            assert_eq!(guest.call(Call::Answer, &[0]).unwrap().len(), 262144);
        }
        assert!(guest.call(Call::Answer, &[0]).is_err());
    }
}

#[test]
fn arbitrary_module_bytes_return_faults() {
    let mut state = 731u32;
    for n in 0..4096 {
        let mut bytes = vec![0; n % 256];
        for byte in &mut bytes {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        if bytes.len() >= 8 && n % 2 == 0 {
            bytes[..8].copy_from_slice(b"\0asm\x01\0\0\0");
        }
        for engine in engines() {
            rejected(engine, &bytes);
        }
    }
}

/// How long the same fuel takes in different code, for one mod and for more with as much together. Run it in release.
#[test]
#[ignore = "a measurement"]
fn the_time_of_fuel() {
    const FUEL: u64 = 8_000_000;
    let far = "local.get $a i32.const 1664525 i32.mul i32.const 1013904223 i32.add local.tee $a
        i32.const 8388604 i32.and ";
    let way = format!("local.get $a {} local.set $a ", "i32.load ".repeat(64));
    // 12,000 functions in an order that nobody can guess. The first three are others.
    let calls: String = (0..12_000_u64).map(|at| format!("call {} ", 3 + at * 7_919 % 12_000)).collect();
    let stores =
        |at: u64| format!("i32.const 0 i32.const 0 i32.store offset={} ", 65_600 + at * 7_919 % 12_000 * 1_152);
    let stores: String = (0..12_000).map(stores).collect();
    // Nobody can guess the bits either.
    let bits: String = (16..31)
        .map(|bit| {
            let bit = 1 << bit;
            format!("local.get $a i32.const {bit} i32.and if local.get $b i32.const 1 i32.add local.set $b end ")
        })
        .collect();
    let jumps: String = (16..29).map(|bit| {
        format!("block block block block local.get $a i32.const {bit} i32.shr_u i32.const 3 i32.and br_table 0 1 2 3 end
            local.get $b i32.const 1 i32.add local.set $b end local.get $b i32.const 3 i32.mul local.set $b end
            local.get $b i32.const 5 i32.xor local.set $b end ")
    }).collect();
    let all_over = format!("{far} drop local.get $a i32.const 16 i32.shr_u i32.const 16383 i32.and call_indirect ");
    let all_over = all_over.repeat(8);
    let copy = |size: usize| format!("i32.const 65536 i32.const 600000 i32.const {size} memory.copy ").repeat(8);
    // With the size of a way through the memory, in which nobody can guess where the next line is.
    let kinds = [
        ("a way through 512 KB", 512, way.clone()),
        ("a way through 1.4 MB", 1408, way.clone()),
        ("a way through 2 MB", 2048, way.clone()),
        ("a way through 4 MB", 4096, way.clone()),
        ("a way through 14 MB", 14 << 10, way),
        ("loads", 14 << 10, format!("{far} i32.load offset=4194304 local.get $a i32.add local.set $a ").repeat(8)),
        ("stores", 14 << 10, format!("{far} local.get $a i32.store offset=4194304 ").repeat(8)),
        ("stores all over", 14 << 10, stores),
        ("copies from all over", 14 << 10, format!("i32.const 128 {far} i32.const 8 memory.copy ").repeat(8)),
        ("copies to all over", 14 << 10, format!("{far} i32.const 128 i32.const 8 memory.copy ").repeat(8)),
        ("near loads", 64, "local.get $a i32.load offset=64 drop ".repeat(32)),
        ("calls", 64, "call $nothing ".repeat(32)),
        ("calls by number", 64, "i32.const 0 call_indirect ".repeat(32)),
        ("calls all over", 64, all_over),
        ("calls of all", 64, calls),
        ("calls with much", 64, "call $much ".repeat(32)),
        ("branches", 64, format!("{far} drop {bits}").repeat(4)),
        ("jumps", 64, format!("{far} drop {jumps}").repeat(4)),
        ("divisions of f64", 64, "local.get $f f64.const 1.1 f64.div local.set $f ".repeat(16)),
        ("divisions of i64", 64, "local.get $l i64.const -7 i64.div_s i64.const -99 i64.xor local.set $l ".repeat(16)),
        ("rounding", 64, "local.get $f f64.nearest f64.floor local.set $f ".repeat(16)),
        ("globals", 64, "global.get $a global.set $a ".repeat(16)),
        ("divisions", 64, "local.get $a i32.const 7 i32.rem_u local.set $b ".repeat(16)),
        ("roots", 64, "local.get $f f64.sqrt local.set $f ".repeat(16)),
        ("copies of 64 KB", 64, copy(65_536)),
        ("copies of 63 bytes", 64, copy(63)),
        ("copies of nothing", 64, copy(0)),
        ("sizes", 64, "memory.size drop ".repeat(32)),
        ("growing by nothing", 64, "i32.const 0 memory.grow drop ".repeat(32)),
        ("numbers", 64, "local.get $a i32.const 3 i32.add local.set $a ".repeat(16)),
    ];
    let elements: String = (0..16_384).map(|at| format!("{} ", 3 + at * 7_919 % 16_000)).collect();
    let much = "(local i64) ".repeat(1000);
    let many = "(func) ".repeat(16_000);
    for (what, kilobytes, round) in &kinds {
        // One page before the way and one after it.
        let pages = (kilobytes / 64 + 2).max(16);
        let source = format!(
            r#"(module {LOG} (memory (export "memory") {pages}) (type $none (func)) (table 16384 funcref)
            (elem (i32.const 0) func {elements})
            (global $a (mut i32) (i32.const 65536)) (global $free (mut i32) (i32.const 65536))
            (func $nothing) (func $much {much}) {many}
            (func (export "mod_abi") (result i32) i32.const 1)
            (func (export "mod_space") (param i32) (result i32) global.get $free)
            (func (export "mod_call") (param $what i32) (param $at i32) (param $size i32) (result i64)
                (local $a i32) (local $b i32) (local $n i32) (local $f f64) (local $l i64)
                local.get $size i32.const 4 i32.gt_u if
                    global.get $free local.get $size i32.add global.set $free i64.const 1 return end
                global.get $a local.set $a
                loop $again {round} local.get $n i32.const 1 i32.add local.tee $n
                    local.get $at i32.load i32.lt_u br_if $again end
                local.get $a global.set $a i64.const 1))"#
        );
        let lines = kilobytes << 3;
        let mut order: Vec<usize> = (0..lines).collect();
        let mut seed = 1_u64;
        for at in (1..lines).rev() {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            order.swap(at, (seed >> 33) as usize % (at + 1));
        }
        let mut way = vec![0; lines << 7];
        for (at, line) in order.iter().enumerate() {
            let next = (1 << 16) + (order[(at + 1) % lines] << 7);
            way[line << 7..][..4].copy_from_slice(&(next as u32).to_le_bytes());
        }
        for engine in engines() {
            let mut said = String::new();
            for mods in [1, 4, 16] {
                let limits = Limits { fuel: FUEL / mods, ..Limits::default() };
                let module = engine.compile(&wasm(&source), limits).unwrap();
                let start = || {
                    let mut one = module.start(limits).unwrap();
                    way.chunks(1 << 19).for_each(|part| drop(one.call(Call::Tick, part).unwrap()));
                    one
                };
                let mut all: Vec<_> = (0..mods).map(|_| start()).collect();
                let mut spent = |rounds: u32| {
                    all[0].call(Call::Tick, &rounds.to_le_bytes()).unwrap();
                    all[0].spent().fuel
                };
                let one = spent(1);
                let rounds = ((limits.fuel - one) / (spent(2) - one)) as u32;
                let mut times: Vec<f64> = (0..20)
                    .map(|_| {
                        let began = std::time::Instant::now();
                        all.iter_mut().for_each(|one| drop(one.call(Call::Tick, &rounds.to_le_bytes()).unwrap()));
                        began.elapsed().as_secs_f64() * 1e3
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                said += &format!("{:.2} ms by {mods}, ", times[10]);
            }
            println!("{what}: {said}");
        }
    }
}

/// A jump and a return take one unit of fuel, so they move one value at most.
#[test]
fn nothing_moves_many_values_at_once() {
    let more = [
        "(func (param i32) local.get 0 loop (param i32) drop end)",
        "(func (result i32 i32) i32.const 1 i32.const 2)",
        "(func block (result i32 i32) i32.const 1 i32.const 2 end drop drop)",
        "(func i32.const 1 i32.const 1 if (param i32) drop else drop end)",
    ];
    for more in more {
        for engine in engines() {
            let fault = rejected(engine, &wasm(&last(more)));
            assert!(fault.cause.contains("more than one value") && fault.fix.contains("-multivalue"), "{fault}");
        }
    }
    let one = "(func (param i32) (result i32) loop (result i32) block (result i32) local.get 0 end end)";
    for engine in engines() {
        engine.open(&wasm(&last(one)), limits()).unwrap();
    }
}
