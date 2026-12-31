//! A short text can stand for a large map. This program may take little memory, and ends if it asks for more.
use agentengine_core::Fault;
use agentengine_reflect::{Reader, Reflect, Value, serde_json::json};
use agentengine_scene::Scenes;
use agentengine_sprite::{Cells, Frames, types as add_types};
use agentengine_world::{Types, World};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const MOST: usize = 64 << 20;
static TAKEN: AtomicUsize = AtomicUsize::new(0);

struct Little;
// SAFETY: It gives each request to the system as it is, or refuses it.
#[expect(unsafe_code, reason = "an allocator")]
unsafe impl GlobalAlloc for Little {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TAKEN.fetch_add(layout.size(), Relaxed) + layout.size() > MOST {
            TAKEN.fetch_sub(layout.size(), Relaxed);
            return std::ptr::null_mut();
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        TAKEN.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Little = Little;

fn read<T: Reflect>(value: &Value, mut reader: Reader) -> Result<(T, usize), String> {
    let read = T::from_value(value, &mut reader);
    let made = reader.made();
    match (read, reader.finish()) {
        (Some(read), Ok(())) => Ok((read, made)),
        (_, fault) => Err(fault.unwrap_err().to_string()),
    }
}

fn types() -> Types {
    let mut types = Types::new();
    add_types(&mut types);
    types
}

fn scene(rows: &str) -> String {
    format!("[entities.ground]\ntilemap = {{ sets = ['ground.png'], layers = [{{ cells = {{ rows = [{rows}] }} }}] }}")
}

/// The scenes of a game with a mod that brings this one, and `left` bytes for it.
fn modded(own: &str, text: String, left: usize) -> Result<Scenes, Fault> {
    let game = Scenes::from_texts([("scenes/main.toml", scene(own))]);
    game.layered_bounded([("wide", "scenes/main.toml", text.as_str())], &mut { left })
}

#[test]
fn a_short_text_makes_no_large_map() {
    // 4 GB, and what would lie behind the last cell that a number can name.
    let rows = vec!["1000000*1"; 1024];
    let fault = read::<Cells>(&json!({ "rows": rows }), Reader::strict()).unwrap_err();
    assert!(fault.contains("this takes 4899 MB, and there is room for 512 MB"), "{fault}");
    for value in [
        json!({ "rows": [vec!["1000000*."; 2200].join(" ")] }),
        json!({ "at": [i32::MAX, 0], "rows": ["1 1"] }),
        json!({ "at": [0, i32::MAX], "rows": ["1", "1"] }),
    ] {
        let fault = read::<Cells>(&value, Reader::strict()).unwrap_err();
        assert!(fault.contains("too far away"), "{fault}");
    }
    // What a game holds has room.
    let (large, made) =
        read::<Cells>(&json!({ "at": [-3, -3], "rows": vec!["1000*7"; 200] }), Reader::strict()).unwrap();
    // 33 by 8 chunks, each with 4 bytes a cell and 16 more, and one for each cell that somebody goes through. A run has 8
    // bytes and its text.
    assert_eq!((large.count(), made), (200_000, 33 * 8 * (5 * 1024 + 16) + 200 * (8 + 6)));
    assert_eq!(read::<Cells>(&large.to_save(), Reader::tolerant()).unwrap().0, large);
}

#[test]
fn a_short_text_makes_no_long_list_of_frames() {
    let list = vec!["0-100000"; 200].join(",");
    let fault = read::<Frames>(&json!(list), Reader::strict().room(8 << 20)).unwrap_err();
    assert!(fault.contains("there is room for"), "{fault}");
    let (frames, made) = read::<Frames>(&json!("0-5, 8, 3-2, run"), Reader::strict()).unwrap();
    assert_eq!((frames.0.len(), made), (10, 8 * size_of_val(&frames.0[0])));
}

#[test]
fn a_mod_makes_no_large_map() {
    let wide = vec!["'1000000*1'"; 32].join(", ");
    assert!(wide.len() < 450);
    let faults = |own: &str, rows: &str, left: usize| match modded(own, scene(rows), left) {
        Ok(scenes) => scenes.check(&types()),
        Err(fault) => vec![fault],
    };
    let refused = faults("'1'", &wide, 32 << 20);
    assert!(refused.iter().any(|f| f.cause.contains("this takes 154 MB, and there is room for 32 MB")), "{refused:?}");
    assert!(refused.iter().all(|f| f.file == "mods/wide/scenes/main.toml" && f.line == 2), "{refused:?}");
    // The game itself has much room, but a long name comes again with each run.
    let long = scene(&format!("'4*1 4*{}'", "a".repeat(65)));
    let refused = Scenes::from_texts([("scenes/main.toml", long)]).check(&types());
    assert!(refused.iter().any(|f| f.cause.contains("`aaaaaaaaaaaaaaaaaaaa..` is too long")), "{refused:?}");
    assert!(refused.iter().all(|f| f.file == "scenes/main.toml" && f.line == 2), "{refused:?}");
    // Several share the room, and what is of the game itself takes nothing from it.
    let half = scene("'100000*1'") + "\n" + &scene("'100000*1'").replace("ground]", "hill]");
    let both = modded("'1'", half, 20 << 20).unwrap().check(&types());
    assert!(both.iter().any(|f| f.cause.contains("this takes 16 MB")), "{both:?}");
    let same = faults("'100000*1'", "'100000*2'", 1 << 20);
    assert!(same.is_empty(), "{same:?}");
    let mut world = World::with_types(types());
    modded("'1'", scene("'40*1'"), 1 << 20).unwrap().load(&mut world, "main").unwrap();
}
