//! What an ordinary mod does for a long time. No limit may stand in its way, also when it is one of sixteen.
use super::*;

const NEXT: &str = "global.get $n i32.const 1 i32.add global.set $n";

/// It plays, and the mod has done nothing that is wrong or too much.
fn plays(wants: &str, wasm: &[u8], mods: usize, ticks: u64) -> Play<Town> {
    let root = folder();
    install(root.path(), "lamps", wants, wasm);
    let mut play = beside(&root, SANDBOX, mods);
    let hall = play.game().world.find("hall").unwrap();
    play.game_mut().world.insert(hall, Field::default());
    play.step(ticks);
    assert!(play.log().is_empty(), "{mods} mods: {}", told(&play));
    play
}
/// Where this text begins in a reply, each time.
fn places(reply: &[u8], text: &[u8]) -> Vec<usize> {
    (0..reply.len()).filter(|at| reply[*at..].starts_with(text)).collect()
}

#[test]
fn it_makes_and_removes_fifty_in_a_second() {
    // Five in six ticks, and each stays for half a second. In the first half there is nothing to remove.
    let acts = |at: usize| {
        let spawn = json!(["spawn", "firefly", format!("f{}", at % 60), [0, 0, 0]]);
        let remove = json!(["remove", format!("lamps:f{}", (at + 30) % 60)]);
        match at {
            _ if at % 6 == 5 => json!([]),
            0..30 => json!([spawn]),
            _ => json!([spawn, remove]),
        }
    };
    let (mut all, mut code) = (Vec::new(), String::new());
    for at in 0..90 {
        let reply = packed(json!([acts(at), null]));
        // After the first half a second it is always the next one of the others.
        write!(
            code,
            "global.get $n i32.const {at} i32.eq if
                i32.const {} global.set $n PLACE0 i32.const {} i32.add i64.extend_i32_u i64.const 32 i64.shl
                i64.const {} i64.or return end\n",
            if at == 89 { 30 } else { at + 1 },
            all.len(),
            reply.len()
        )
        .unwrap();
        all.extend(reply);
    }
    let wasm = guest("", &format!("{code} unreachable"), "unreachable", &[all]);
    for mods in [1, 16] {
        let play = plays("does = ['spawn:firefly', 'remove:lamps:*']", &wasm, mods, 3600);
        assert_eq!(play.game().world.len(), 2 + 25, "{mods} mods");
    }
}

#[test]
fn it_writes_a_counter_in_each_tick_of_an_hour() {
    // Numbers from here on have three bytes, with seven bits in each and the lowest first.
    const FIRST: usize = 1 << 14;
    const HOUR: u64 = 60 * 60 * 60;
    let reply = packed(json!([[["write", "score", FIRST]], null]));
    let at = places(&reply, &[0x80, 0x80, 1])[0];
    let digit = |by: usize, more: usize| {
        format!(
            "PLACE0 global.get $n i32.const {FIRST} i32.add i32.const {} i32.shr_u i32.const 127 i32.and
                i32.const {more} i32.or i32.store8 offset={}",
            7 * by,
            at + by
        )
    };
    let tick = [digit(0, 128), digit(1, 128), digit(2, 0), NEXT.to_owned(), "REPLY0".to_owned()].join("\n");
    let wasm = guest("", &tick, "unreachable", &[reply]);
    for mods in [1, 16] {
        let play = plays("does = ['write:score']", &wasm, mods, HOUR);
        assert_eq!(u64::from(play.game().score), FIRST as u64 + HOUR - 1, "{mods} mods");
    }
}

#[test]
fn it_fills_a_large_map_piece_by_piece() {
    const SIDE: usize = 256;
    for (mods, piece) in [(1, 128), (16, 8)] {
        let act = |at: usize| json!(["write", format!("world/hall/field/cells/{at:03},999"), 1]);
        let reply = packed(json!([(0..piece).map(act).collect::<Vec<_>>(), null]));
        let mut tick = String::new();
        // `$at` is the number of the cell.
        for (one, place) in places(&reply, b",999").into_iter().enumerate() {
            write!(tick, "global.get $n i32.const {piece} i32.mul i32.const {one} i32.add local.set $at\n").unwrap();
            for (number, end) in [("i32.rem_u", place - 1), ("i32.div_u", place + 3)] {
                for (digit, by) in [1, 10, 100].into_iter().enumerate() {
                    write!(
                        tick,
                        "PLACE0 local.get $at i32.const {SIDE} {number} i32.const {by} i32.div_u i32.const 10
                            i32.rem_u i32.const 48 i32.add i32.store8 offset={}\n",
                        end - digit
                    )
                    .unwrap();
                }
            }
        }
        let wasm = guest("", &format!("{tick} {NEXT} REPLY0"), "unreachable", &[reply]);
        let play = plays("does = ['write:world/*/field/**']", &wasm, mods, (SIDE * SIDE / piece) as u64);
        let hall = play.game().world.find("hall").unwrap();
        let cells = &play.game().world.get::<Field>(hall).unwrap().cells;
        assert_eq!((cells.count(), cells.bounds()), (SIDE * SIDE, Some([0, 0, 256, 256])), "{mods} mods");
    }
}
