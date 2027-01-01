//! Makes `assets/mannequin.glb`, the figure that comes with the engine, from nothing but numbers.
//!
//! `cargo run --release -p agentengine-animation --example mannequin`
//! Add `-- --face mannequin-face.glb` for a separate figure with a speaking face.
mod body;
mod face;
mod file;
mod motion;

use agentengine_core::{Fault, Result};
use std::io::Write;
use std::path::Path;

fn main() {
    if let Err(fault) = run() {
        eprintln!("{fault}");
        std::process::exit(1);
    }
}

fn run() -> Result {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (path, expressive) = match &args[..] {
        [] => (Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/mannequin.glb")), false),
        [flag, path] if flag == "--face" && Path::new(path).extension().is_some_and(|ext| ext == "glb") => {
            (Path::new(path), true)
        }
        _ => {
            return Err(Fault::new("unknown arguments to mannequin")
                .fix("give no arguments, or use `--face mannequin-face.glb` for a new file"));
        }
    };
    let bytes = if expressive { generate(true) } else { make() };
    println!("{} bytes", bytes.len());
    let gltf = agentengine_assets::read_gltf("mannequin.glb", &bytes, |_| None)?;
    print!("{}", agentengine_animation::describe(&gltf.model));
    let write = || -> std::io::Result<()> {
        if expressive { std::fs::File::create_new(path)?.write_all(&bytes) } else { std::fs::write(path, &bytes) }
    };
    write().map_err(|e| Fault::from(e).at(path.display().to_string(), 0).fix("choose a new writable .glb file"))
}

/// The whole file. The same on every computer.
pub fn make() -> Vec<u8> {
    generate(false)
}

fn generate(expressive: bool) -> Vec<u8> {
    let mut parts = body::parts();
    // The clips need the skeleton, so it is read back once without them.
    let still = file::write(&parts, &[], false);
    let mut gltf = agentengine_assets::read_gltf("mannequin.glb", &still, |_| None).expect("the new file can be read");
    // The engine draws this file without cooking it. The one with a face is for the assets of a game, which are cooked.
    if !expressive {
        agentengine_assets::coarser_levels(&mut gltf.model).expect("the new file is whole");
        for (part, surface) in parts.iter_mut().zip(&gltf.model.meshes[0].surfaces) {
            // A model is clockwise, and a file is not.
            let corners = |lod: &agentengine_assets::Lod| {
                let mut corners = gltf.model.corners(lod.first_index, lod.indices);
                corners.as_chunks_mut::<3>().0.iter_mut().for_each(|face| face.swap(1, 2));
                corners
            };
            part.levels = surface.lods.iter().map(|lod| (lod.edge, corners(lod))).collect();
        }
    }
    let clips = motion::clips(&agentengine_animation::Skeleton::of(&gltf.model));
    file::write(&parts, &clips, expressive)
}

#[test]
fn each_pair_of_mouths_differs_by_three_millimetres_at_the_lips() {
    use agentengine_animation::face::SHAPES;
    let gltf = agentengine_assets::read_gltf("face.glb", &generate(true), |_| None).unwrap();
    let model = &gltf.model;
    assert!(model.notes.is_empty(), "{:?}", model.notes);
    let face = model.morph(1).unwrap();
    assert_eq!(face.names[..15], SHAPES);
    let lip = model.meshes[1]
        .surfaces
        .iter()
        .position(|s| model.materials[s.material.unwrap() as usize].name == "lip")
        .unwrap();
    let shapes: Vec<_> = (0..SHAPES.len()).map(|i| model.morph_offsets(face, lip, i)).collect();
    for (i, a) in shapes.iter().enumerate() {
        for (j, b) in shapes.iter().enumerate().take(i) {
            let sum = a.iter().zip(b).map(|(a, b)| (a.0 - b.0).length()).sum::<f64>();
            assert!(sum / a.len() as f64 >= 0.003, "{} and {}", SHAPES[i], SHAPES[j]);
        }
    }
}
