//! Put beside the generated main.rs as an example. Keep the normal allocator. Never draw.
mod kit;
mod state;
use agentengine_game::prelude::*;
use std::{env, fs, io::Write, time::Instant};

unsafe extern "C" {
    fn own_vm(out: *mut u64);
}

fn memory() -> [u64; 8] {
    let mut vm = [0u64; 8];
    // SAFETY: own_vm fills just the eight fields allocated above.
    unsafe { own_vm(vm.as_mut_ptr()) };
    assert!(vm[6] > 0 && vm[6] < 2_300_000_000, "missing footprint or 2.3 GB cutoff");
    vm
}

fn scan(n: usize, stage: &str, play: &Play<state::State>, ns: u128, len: usize) -> Result<()> {
    let hash = play.hash();
    let vm = memory();
    println!(
        "{n},{stage},{},{hash:016x},{},{ns},{len},{},{},{},{},{}",
        play.tick().0,
        play.heard().len(),
        vm[1],
        vm[6],
        vm[5],
        vm[2],
        vm[7]
    );
    std::io::stdout().flush()?;
    Ok(())
}

fn trip(play: &mut Play<state::State>, forest: bool) -> Result<()> {
    play.step(90).hold("w");
    if forest {
        play.step(540);
    } else {
        play.step(65).hold("a").step(45).release("a").step(146);
    }
    play.release("w");
    let steps = play.game().contacts;
    play.step(24).press("3").step(118);
    let wet = play.get(if forest { "wet" } else { "wading" })? as u32;
    assert_eq!(steps, play.game().contacts);
    assert_eq!((steps, wet), if forest { (30, 4) } else { (13, 5) });
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    let mode = &args[1];
    if mode == "cook" {
        let start = Instant::now();
        let root = agentengine_assets::Root::new("", "assets");
        let report = agentengine_assets::cook(&[root], std::path::Path::new("cold"))?;
        let ns = start.elapsed().as_nanos();
        assert!(report.faults.is_empty(), "{:?}", report.faults);
        println!("assets,ns,footprint\n{},{ns},{}", report.cooked.len(), memory()[6]);
        return Ok(());
    }
    let count = args[2].parse::<usize>().unwrap();
    let forest = env!("CARGO_PKG_NAME") == "grove";
    let mut play = Play::<state::State>::new(if forest { 7 } else { 27 })?.still();
    println!("loop,stage,tick,hash,cues,ns,bytes,resident,footprint,compressed,internal,regions");
    trip(&mut play, forest)?;
    // The second recording starts with all shapes present.
    let _ = play.game_mut();
    play.press("r").step(1);
    trip(&mut play, forest)?;
    scan(0, "ready", &play, 0, 0)?;
    for n in 1..=count {
        let start = Instant::now();
        let mut len = 0;
        let dt = match mode.as_str() {
            "edit" => {
                let _ = play.game_mut();
                play.press("r").step(1);
                let cost = start.elapsed();
                trip(&mut play, forest)?;
                cost
            }
            "save" => {
                let data = std::hint::black_box(agentengine_game::reflect::save(play.game()));
                let cost = start.elapsed();
                len = data.len();
                if n == count {
                    fs::write("last.json", &data)?;
                }
                cost
            }
            "record" => {
                play.record("last.replay")?;
                let cost = start.elapsed();
                len = fs::metadata("last.replay")?.len() as usize;
                cost
            }
            _ => unreachable!(),
        };
        scan(n, mode, &play, dt.as_nanos(), len)?;
    }
    if mode == "edit" {
        play.record("last.replay")?;
        fs::write("last.json", agentengine_game::reflect::save(play.game()))?;
    }
    Ok(())
}
