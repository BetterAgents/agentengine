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
    Limits { memory: 2 * 65_536, fuel: 10_000, answer: 4096 }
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
