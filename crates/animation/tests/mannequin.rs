//! The figure that comes with the engine.
use agentengine_animation::{MANNEQUIN, Rig, describe, mannequin};
use agentengine_core::Vec3;

#[path = "../examples/mannequin/main.rs"]
#[allow(dead_code)]
mod generator;

#[test]
fn the_file_is_what_the_example_makes() {
    let made = generator::make();
    assert!(made == MANNEQUIN, "run `cargo run -p agentengine-animation --example mannequin` and commit the file");
}

#[test]
fn it_is_described_without_a_warning() {
    let text = describe(mannequin());
    for part in ["1.80 m high", "faces: -Z", "walk: 1.00 s, suits 1.4 m/s", "footstep", "hand.r"] {
        assert!(text.contains(part), "{part} is missing in\n{text}");
    }
    assert!(!text.contains("warnings:") && !text.contains("left out:"), "{text}");
}

/// Far away it has fewer triangles, which face the same way.
#[test]
fn its_levels_look_like_it() {
    let model = mannequin();
    let surfaces = &model.meshes[0].surfaces;
    let most = surfaces.iter().map(|surface| surface.indices / 3).sum::<u32>();
    let least = surfaces.iter().map(|surface| surface.lods.last().unwrap().indices / 3).sum::<u32>();
    assert!(most > 25_000 && least < 1500, "{most} {least}");
    for surface in surfaces {
        let (points, normals) = (model.points(surface), model.directions(surface));
        let outward = |first, count| {
            let faces = model.corners(first, count);
            let all = faces.as_chunks::<3>().0.iter().map(|face| {
                let [a, b, c] = face.map(|i| points[i as usize]);
                (c - a).cross(b - a).dot(normals[face[0] as usize])
            });
            all.sum::<f64>()
        };
        let whole = outward(surface.first_index, surface.indices);
        for lod in &surface.lods {
            let share = outward(lod.first_index, lod.indices) / whole;
            // Large facets stand at an angle to the normal of a corner. The wrong way round it is below 0.
            assert!((0.5..1.1).contains(&share), "{share}");
        }
    }
}

/// While a foot is on the ground it moves back as fast as the figure goes forward.
#[test]
fn feet_do_not_slide() {
    let rig = Rig::of(mannequin());
    let skeleton = &rig.skeleton;
    for (clip, speed, stance) in [("walk", 1.4f32, 0.5), ("run", 4.0, 0.2)] {
        let clip = rig.clip(clip).unwrap();
        let toe = skeleton.find("toe.l").unwrap();
        let place = |time: f32| rig.sample(clip, time).place(skeleton, toe).origin;
        let start = place(0.1 * clip.length);
        let mut time = 0.1;
        while time < stance {
            let at = place(time * clip.length);
            let slid = at - start - Vec3::new(0.0, 0.0, speed * (time - 0.1) * clip.length);
            assert!(slid.length() < 0.012, "{} slides by {slid:?} at {time}", clip.name);
            time += 0.02;
        }
    }
}
