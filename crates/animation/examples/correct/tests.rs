//! Joints of a tube made here, whose skin has a soft elbow.
use super::*;
use agentengine_animation::{Animator, Library, overlay_named};
use agentengine_core::{Quat, math::real};
use agentengine_world::World;
use serde_json::Value;

const SIDES: usize = 16;
const RINGS: usize = 33;
const RADIUS: f32 = 0.1;

/// A tube along X with its elbow at the origin and one shape, `old`. The clip `bend` goes to 140 degrees in a second.
fn tube() -> (Value, Vec<u8>) {
    let (mut points, mut normals, mut weights, mut corners) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ring in 0..RINGS {
        let x = 2.0 * ring as f32 / (RINGS - 1) as f32 - 1.0;
        let t = (2.0 * x + 0.5).clamp(0.0, 1.0);
        let w = t * t * (3.0 - 2.0 * t);
        for side in 0..SIDES {
            let (s, c) = real::sincosf(std::f32::consts::TAU * side as f32 / SIDES as f32);
            points.extend([x, c * RADIUS, s * RADIUS]);
            normals.extend([0.0, c, s]);
            weights.extend([1.0 - w, w, 0.0, 0.0]);
            if ring > 0 {
                let (a, b) = ((ring - 1) * SIDES + side, (ring - 1) * SIDES + (side + 1) % SIDES);
                corners.extend([a, b, a + SIDES, b, b + SIDES, a + SIDES].map(|i| i as u16));
            }
        }
    }
    let count = RINGS * SIDES;
    let (mut data, mut views, mut accessors) = (Vec::new(), Vec::new(), Vec::new());
    let mut column = |bytes: Vec<u8>, ty: u32, kind: &str, count: usize| {
        views.push(json!({"buffer":0,"byteOffset":data.len(),"byteLength":bytes.len()}));
        accessors.push(json!({"bufferView":views.len()-1,"componentType":ty,"type":kind,"count":count}));
        data.extend(bytes);
    };
    let floats = |list: &[f32]| list.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<_>>();
    column(floats(&points), 5126, "VEC3", count);
    column(floats(&normals), 5126, "VEC3", count);
    column([0, 1, 0, 0].repeat(count), 5121, "VEC4", count);
    column(floats(&weights), 5126, "VEC4", count);
    column(corners.iter().flat_map(|i| i.to_le_bytes()).collect(), 5123, "SCALAR", corners.len());
    let mut binds = [0.0; 32];
    [0, 5, 10, 15, 16, 21, 26, 31, 12].into_iter().for_each(|i| binds[i] = 1.0);
    column(floats(&binds), 5126, "MAT4", 2);
    column(floats(&[0.0, 1.0]), 5126, "SCALAR", 2);
    let turn = Quat::from_axis_angle(Vec3::BACK, 140f64.to_radians());
    column(floats(&[Quat::IDENTITY.to_array(), turn.to_array()].concat()), 5126, "VEC4", 2);
    let doc = json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,2]}], "scene":0,
        "nodes":[{"name":"upper_arm.l","translation":[-1,0,0],"children":[1]},
            {"name":"lowerarm.l","translation":[1,0,0]}, {"mesh":0,"skin":0,"weights":[0.25]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"JOINTS_0":2,"WEIGHTS_0":3},
            "indices":4,"targets":[{"POSITION":1}]}],"extras":{"targetNames":["old"],"by":"hand"}}],
        "skins":[{"joints":[0,1],"inverseBindMatrices":5}],
        "animations":[{"name":"bend","samplers":[{"input":6,"output":7}],
            "channels":[{"sampler":0,"target":{"node":1,"path":"rotation"}}]}],
        "buffers":[{"byteLength":data.len()}],"bufferViews":views,"accessors":accessors
    });
    (doc, data)
}

fn glb((doc, data): &(Value, Vec<u8>)) -> Vec<u8> {
    let mut text = doc.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let head = [2u32, (28 + text.len() + data.len()) as u32, text.len() as u32].map(u32::to_le_bytes);
    [b"glTF", head.as_flattened(), b"JSON", &text, &(data.len() as u32).to_le_bytes(), b"BIN\0", data].concat()
}

fn options(folder: &Path, more: &str) -> Result<Options> {
    let file = folder.join("arm.glb").display().to_string();
    let words: Vec<_> = std::iter::once(file.as_str()).chain(more.split_whitespace()).map(String::from).collect();
    Options::parse(&words)
}

/// The narrowest and the widest ring of the bent tube, as shares of its radius.
fn widths(model: &Model, matrices: &[agentengine_core::Transform3D], shape: f32) -> [f64; 2] {
    let surface = &model.meshes[0].surfaces[0];
    let offsets = model.morph_offsets(model.morph(0).unwrap(), 0, 1);
    let rows = model.points(surface).into_iter().zip(offsets).zip(model.influences(surface));
    let points: Vec<Vec3> = rows
        .map(|((point, (offset, _)), (joints, weights))| {
            let point = point + offset * f64::from(shape);
            let parts = joints.into_iter().zip(weights);
            parts.fold(Vec3::ZERO, |sum, (j, w)| sum + matrices[usize::from(j)] * point * f64::from(w))
        })
        .collect();
    let mut found = [f64::INFINITY, 0.0];
    for ring in points.chunks_exact(SIDES) {
        let centre = ring.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / SIDES as f64;
        for point in ring {
            let width = (*point - centre).length() / f64::from(RADIUS);
            found = [found[0].min(width), found[1].max(width)];
        }
    }
    found
}

#[test]
fn an_elbow_with_its_shape_keeps_eight_tenths_at_140_degrees_and_never_swells() {
    let folder = tempfile::tempdir().unwrap();
    let bytes = glb(&tube());
    std::fs::write(folder.path().join("arm.glb"), &bytes).unwrap();
    let options = options(folder.path(), "--bone forearm.l --bend 140 --axis 0,0,1").unwrap();
    let text = run(&options).unwrap();
    assert!(text.starts_with("[correct.forearm_l_140]\n"), "{text}");
    assert!(text.contains("bone = \"lowerarm.l\"") && text.contains("bend = [87, 140]"), "{text}");
    let model = read(&options.out, &std::fs::read(&options.out).unwrap()).unwrap();
    let morph = model.morph(0).unwrap();
    assert_eq!((&morph.names[..], &morph.weights[..]), (&["old".into(), "forearm_l_140".into()][..], &[0.25, 0.0][..]));
    let old = read(&options.input, &bytes).unwrap();
    assert_eq!(model.keys(), old.keys());
    assert_eq!(model.morph_offsets(morph, 0, 0), old.morph_offsets(old.morph(0).unwrap(), 0, 0));

    let mut library = Library::new();
    library.add("arm", &model).add_graph("test", "test.toml", &text).unwrap();
    library.check("arm", "test").unwrap();
    let mut world = World::new();
    let entity = world.spawn("arm");
    let mut animator = Animator::with_graph("arm", "test");
    animator.play("bend", 0.0);
    world.with(entity, animator);
    for degrees in 0..=140 {
        let playing = &mut world.get_mut::<Animator>(entity).unwrap().playing[0];
        (playing.time, playing.once) = (f64::from(degrees) / 140.0, true);
        let shown = library.show(&world, entity).unwrap();
        let [linear, _] = widths(&model, &shown.matrices, 0.0);
        let [least, most] = widths(&model, &shown.matrices, shown.morphs[1]);
        assert!(least >= linear - 1e-6 && most < 1.12, "{degrees} degrees: {linear} to {least} and {most}");
        assert_eq!(shown.morphs[0], 0.25);
        if degrees == 140 {
            println!("width at 140 degrees: linear {linear:.3}, with a shape {least:.3}, at most {most:.3}");
            assert!((linear - 0.342).abs() < 0.001 && least >= 0.8, "{linear} to {least}");
            let overlay = overlay_named(&world, &library, &Default::default(), "correctives").unwrap();
            assert_eq!(overlay.labels[0].1, "forearm_l_140 140° 100 %");
        }
    }
    // The next call needs another name for both.
    assert!(run(&options).unwrap_err().fix.contains("--out"));
    let again = Options { input: options.out.clone(), out: folder.path().join("new.glb"), ..options };
    assert!(run(&again).unwrap_err().fix.contains("--shape"));
}

#[test]
fn without_an_axis_a_knee_bends_to_the_back_and_an_elbow_to_the_front() {
    let bytes = glb(&tube());
    let mut model = read(Path::new("limb.glb"), &bytes).unwrap();
    for (name, back) in [("LeftLeg", true), ("calf.l", true), ("LeftForeArm", false)] {
        model.nodes[1].name = name.into();
        let rig = Rig::of(&model);
        let make = |axis| shape::make(&model, &rig, 1, 90.0, axis).unwrap();
        let front = Vec3::RIGHT.cross(Vec3::FORWARD);
        assert!(make(None) == make(Some(if back { -front } else { front })), "{name}");
        assert!(make(Some(front)) != make(Some(-front)));
    }
}

#[test]
fn a_shape_leaves_the_normals_across_the_bent_skin() {
    let model = read(Path::new("arm.glb"), &glb(&tube())).unwrap();
    let rig = Rig::of(&model);
    let made = shape::make(&model, &rig, 1, 140.0, Some(Vec3::BACK)).unwrap();
    let mut pose = rig.skeleton.rest.clone();
    pose.bones[1].rotation = Quat::from_axis_angle(Vec3::BACK, 140f64.to_radians());
    let shown = rig.show(&pose);
    let surface = &model.meshes[0].surfaces[0];
    // The ring in the middle follows both bones by half, so it stands at 70 degrees.
    let across = Vec3::RIGHT.rotated(Vec3::BACK, 70f64.to_radians());
    for i in RINGS / 2 * SIDES..(RINGS / 2 + 1) * SIDES {
        let (joints, weights) = model.influences(surface)[i];
        let mut basis = agentengine_core::Basis::from_scale(Vec3::ZERO);
        for (joint, weight) in joints.into_iter().zip(weights) {
            let rows = basis.rows.iter_mut().zip(shown.matrices[usize::from(joint)].basis.rows);
            rows.for_each(|(sum, row)| *sum += row * f64::from(weight));
        }
        let normal = model.directions(surface)[i];
        let bent = |n: Vec3| (basis.inverse().transposed() * n).normalized();
        let want = normal.rotated(Vec3::BACK, 70f64.to_radians());
        assert!(want.dot(across).abs() < 1e-3);
        assert!(bent(normal + made[&0][0][i].1).dot(want) > 0.9999);
    }
}

#[test]
fn a_model_without_clips_gets_no_empty_list_of_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut file = tube();
    file.0.as_object_mut().unwrap().remove("animations");
    std::fs::write(folder.path().join("arm.glb"), glb(&file)).unwrap();
    let options = options(folder.path(), "--bone forearm.l --bend 140").unwrap();
    run(&options).unwrap();
    // glTF has no empty lists.
    let made = File::read(&std::fs::read(&options.out).unwrap()).unwrap();
    assert!(made.root.get("animations").is_none() && made.root["nodes"].is_array());
}

#[test]
fn a_file_that_cannot_take_a_shape_says_what_to_do() {
    let folder = tempfile::tempdir().unwrap();
    let mut file = tube();
    // Keys for the weights have one number for each shape that there is now.
    file.0["animations"][0]["samplers"].as_array_mut().unwrap().push(json!({"input":6,"output":6}));
    let channel = json!({"sampler":1,"target":{"node":2,"path":"weights"}});
    file.0["animations"][0]["channels"].as_array_mut().unwrap().push(channel);
    let mut shared = tube();
    shared.0["nodes"].as_array_mut().unwrap().push(json!({"mesh":0,"skin":0}));
    let mut bare = tube();
    bare.0["meshes"][0]["primitives"][0]["attributes"].as_object_mut().unwrap().remove("JOINTS_0");
    for (file, more, fix) in [
        (&file, "forearm.l", "file of their own"),
        (&shared, "forearm.l", "mesh of its own"),
        (&bare, "forearm.l", "choose a bone"),
        (&tube(), "lowerarm.m", "lowerarm.l"),
        (&tube(), "forearm.l --axis 1,0,0", "--axis X,Y,Z"),
    ] {
        std::fs::write(folder.path().join("arm.glb"), glb(file)).unwrap();
        let options = options(folder.path(), &format!("--bend 140 --bone {more}")).unwrap();
        let fault = run(&options).unwrap_err();
        assert!(fault.fix.contains(fix), "{fault}");
        assert!(!options.out.exists());
    }
}

#[test]
fn wrong_options_are_told_with_a_repair() {
    let folder = Path::new("models");
    for more in ["--bend 0", "--bend 171", "--bend NaN", "--bend many", "", "--bend 90 --axis 0,0", "--bend"] {
        assert!(options(folder, &format!("--bone hand.l {more}")).is_err_and(|f| !f.fix.is_empty()), "{more}");
    }
    assert!(options(folder, "--bnd 90").is_err_and(|f| f.fix.contains("--bend")));
    let own = options(folder, "--bone hand.l --bend 90").unwrap();
    assert_eq!((own.out, own.shape), (folder.join("arm-corrected.glb"), "hand_l_90".into()));
}
