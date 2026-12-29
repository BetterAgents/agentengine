//! A square mask with a moving head. Node order in the file and in the rig differs.
use super::*;
mod marks;
mod morphs;
mod outputs;
use agentengine_core::{Vec3, table};
use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};
use std::{io::Cursor, path::Path};

fn mask(painted: bool, skinned: bool) -> Vec<u8> {
    let (mut data, mut views, mut accessors) = (Vec::new(), Vec::new(), Vec::new());
    let mut add = |bytes: Vec<u8>, kind: u32, shape: &str, count: usize| {
        views.push(json!({"buffer":0,"byteOffset":data.len(),"byteLength":bytes.len()}));
        data.extend(bytes);
        data.resize(data.len().next_multiple_of(4), 0);
        accessors.push(json!({"bufferView":views.len()-1,"componentType":kind,"type":shape,"count":count}));
        accessors.len() - 1
    };
    let floats = |values: &[f32]| values.iter().flat_map(|n| n.to_le_bytes()).collect();
    let mut points = Vec::new();
    let mut corners = Vec::new();
    let mut uv = Vec::new();
    for y in [-0.5, -0.20, -0.10, 0., 0.10, 0.20, 0.5] {
        for x in [0.5, 0.20, 0., -0.20, -0.5] {
            let i = points.len() as u16 / 3;
            points.extend([x, y, 0.]);
            uv.extend([0.5 - x, 0.5 + y]);
            if i % 5 != 4 && i < 30 {
                corners.extend([i, i + 1, i + 5, i + 5, i + 1, i + 6]);
            }
        }
    }
    let count = points.len() / 3;
    let position = add(floats(&points), 5126, "VEC3", count);
    let normal = add(floats(&[0., 0., -1.].repeat(count)), 5126, "VEC3", count);
    let indices = add(corners.iter().flat_map(|i| i.to_le_bytes()).collect(), 5123, "SCALAR", corners.len());
    let input = add(floats(&[0., 1.]), 5126, "SCALAR", 2);
    let output = add(floats(&[0., 1., 0., 1., 1., 0.]), 5126, "VEC3", 2);
    let mut root = json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"name":"base","children":[2,1]},{"name":"head","children":[3,4,5],"translation":[0,1,0],"scale":[2,2,2]},
                 {"name":"mask"},{"name":"jaw"},{"name":"brow.L"},{"name":"eye_right"}],
        "meshes":[{"primitives":[{"indices":indices,"attributes":{"POSITION":position,"NORMAL":normal}}]}],
        "animations":[{"name":"slide","samplers":[{"input":input,"output":output}],
            "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}}]}]
    });
    let primitive = &mut root["meshes"][0]["primitives"][0];
    if skinned {
        primitive["attributes"]["JOINTS_0"] = add(vec![0; 4 * count], 5121, "VEC4", count).into();
        primitive["attributes"]["WEIGHTS_0"] = add(floats(&[1., 0., 0., 0.].repeat(count)), 5126, "VEC4", count).into();
        root["nodes"][2]["mesh"] = 0.into();
        root["nodes"][2]["skin"] = 0.into();
        root["skins"] = json!([{"joints":[1]}]);
    } else {
        root["nodes"][1]["mesh"] = 0.into();
    }
    if painted {
        let primitive = &mut root["meshes"][0]["primitives"][0];
        primitive["attributes"]["TEXCOORD_0"] = add(floats(&uv), 5126, "VEC2", count).into();
        primitive["material"] = 0.into();
        let mut png = Cursor::new(Vec::new());
        RgbaImage::from_fn(32, 32, |x, y| {
            if x >= 23 {
                Rgba([40, 100, 210, 255])
            } else if (11..=20).contains(&x) && y == 11 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([220, 180, 140, 255])
            }
        })
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
        let png = png.into_inner();
        root["materials"] = json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]);
        root["textures"] = json!([{"source":0}]);
        root["images"] = json!([{"bufferView":views.len(),"mimeType":"image/png"}]);
        views.push(json!({"buffer":0,"byteOffset":data.len(),"byteLength":png.len()}));
        data.extend(png);
    }
    root["accessors"] = accessors.into();
    root["bufferViews"] = views.into();
    root["buffers"] = json!([{"byteLength":data.len()}]);
    data.resize(data.len().next_multiple_of(4), 0);
    let mut text = root.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let header = [2, (28 + text.len() + data.len()) as u32, text.len() as u32].map(u32::to_le_bytes);
    [b"glTF", header.as_flattened(), b"JSON", &text, &(data.len() as u32).to_le_bytes(), b"BIN\0", &data].concat()
}

fn options(path: &Path, args: &str) -> Result<Options> {
    let mut words = vec![path.display().to_string()];
    words.extend(args.split_whitespace().map(str::to_owned));
    Options::parse(&words)
}

const MARKS: &str = "--mouth 12,9 --width 6 --eyes 8,15 16,15";

fn make(painted: bool, skinned: bool) -> (Gltf, Head) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mask.glb");
    let bytes = mask(painted, skinned);
    fs::write(&path, &bytes).unwrap();
    let source = read_gltf("mask.glb", &bytes, |_| None).unwrap();
    let head = Head::new(&source.model, &Rig::of(&source.model), None).unwrap();
    let options = options(&path, MARKS).unwrap();
    run(&options).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let out = options.out;
    let result = read_gltf("made.glb", &fs::read(&out).unwrap(), |_| None).unwrap();
    let names = &NAMES[..if painted { 15 } else { 20 }];
    let mesh = u32::from(painted);
    let morph = result.model.morph(mesh).unwrap();
    assert_eq!(morph.names, names);
    assert_eq!(morph.weights, vec![0.; names.len()]);
    assert_eq!(source.model.keys(), result.model.keys());
    assert!(source.images.iter().map(|(_, t)| t).eq(result.images.iter().map(|(_, t)| t)));
    let mut seen = vec![];
    for t in 0..names.len() {
        let offsets: Vec<_> =
            (0..morph.first.len()).flat_map(|s| result.model.morph_offsets(morph, s, t)).map(|(v, _)| v).collect();
        assert!(offsets.iter().all(|v| v.is_finite()));
        assert!(offsets.iter().any(|&v| v != Vec3::ZERO), "{}", names[t]);
        assert!(!seen.contains(&offsets), "{}", names[t]);
        seen.push(offsets);
    }
    let table = fs::read_to_string(out.with_extension("toml")).unwrap();
    let table: Value = table::parse("face.toml", &table).unwrap();
    let face = &table["face"];
    assert_eq!(face["shapes"].as_object().unwrap().len(), names.len());
    assert_eq!(face["bones"]["jawOpen"]["turn"], json!([18, 0, 0]));
    assert_eq!(face["bones"]["browOuterUpLeft"]["bone"], "brow.L");
    assert_eq!(face["bones"]["eyeLookUpRight"]["bone"], "eye_right");
    assert_eq!(face["moods"].as_object().unwrap().len(), 2);
    assert_eq!(image::image_dimensions(out.with_extension("png")).unwrap(), (1220, if painted { 1380 } else { 1656 }));
    let strip = image::open(out.with_extension("strip.png")).unwrap().into_rgb8();
    assert_eq!(strip.dimensions(), (1764, 268));
    let chin = |i: u32| image::imageops::crop_imm(&strip, i * 196 + 70, 140, 56, 45).to_image();
    assert_eq!(chin(0), chin(8));
    assert_ne!(chin(3), chin(6));
    (result, head)
}

#[test]
fn painted_cards_follow_the_head_and_share_one_outline_between_keys() {
    let (made, head) = make(true, true);
    let rig = Rig::of(&made.model);
    let node = rig.skeleton.find("Mouth").unwrap();
    assert_eq!(rig.skeleton.bones[node].parent, rig.skeleton.find("head"));
    let pose = rig.sample(rig.clip("slide").unwrap(), 0.5);
    assert_eq!(pose.place(&rig.skeleton, node).origin, Vec3::new(0.5, 1., 0.));
    let card = |controls: &[(&str, f32)]| {
        let mut p = head::parts(&made.model, &rig, controls).unwrap().into_iter().find(|p| p.mesh == 1).unwrap();
        p.transform(head.grid);
        p
    };
    let (rest, a, b, mid) = (card(&[]), card(&[("E", 1.)]), card(&[("ou", 1.)]), card(&[("E", 0.5), ("ou", 0.5)]));
    for (i, v) in mid.vertices.iter().enumerate() {
        assert!(v.p.z > 0.);
        assert!((v.p - a.vertices[i].p.lerp(b.vertices[i].p, 0.5)).length() < 1e-5);
    }
    // The old black line is covered, and the inner bands are shut at rest.
    let mark = Vec2::new(12., 9.15);
    assert!(rest.hit(mark).unwrap().color.x > 0.7);
    assert!(mid.hit(mark).unwrap().color.x < 0.4);
}

#[test]
fn cut_separates_the_skin_and_closes_the_correct_eye() {
    let (made, head) = make(false, false);
    let rig = Rig::of(&made.model);
    let pose = |controls: &[(&str, f32)]| {
        let mut parts = head::parts(&made.model, &rig, controls).unwrap();
        for p in &mut parts {
            p.transform(head.grid);
        }
        parts
    };
    let (rest, open, blink) = (pose(&[]), pose(&[("aa", 1.)]), pose(&[("eyeBlinkLeft", 1.)]));
    let inside = Vec2::new(12., 8.45);
    assert!(rest[0].hit(inside).is_some());
    assert!(open[0].hit(inside).is_none());
    assert!(open[1].hit(inside).unwrap().color.x < 0.3);
    let vertices = rest[0].vertices.iter().zip(&blink[0].vertices);
    let moved: Vec<_> = vertices.filter(|(a, b)| (a.p.y - b.p.y).abs() > 0.1).collect();
    assert!(!moved.is_empty());
    assert!(moved.iter().all(|(a, b)| a.p.x > 12. && (b.p.y - 15.).abs() < (a.p.y - 15.).abs()));
}

#[test]
fn grid_and_faults_help_place_marks_without_replacing_the_input() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mask.glb");
    let bytes = mask(false, true);
    fs::write(&path, &bytes).unwrap();
    let grid = options(&path, "").unwrap();
    run(&grid).unwrap();
    assert_eq!(image::image_dimensions(grid.out).unwrap(), (933, 933));
    for arg in [
        "--mouth NaN,0",
        "--eyes 25,0 4,4",
        "--width 0",
        "--look --way cards",
        "--mouth 1,2 --width",
        "--head hed",
        "--mouth 12,9 --width 6 --way cut",
        "--mouth 1,1 --width 2",
        "--mouth 12,9 --width 6 --eyes 16,15 8,15",
        "--mouth 12,9 --width 22",
    ] {
        let fault = options(&path, arg).and_then(|o| run(&o)).unwrap_err();
        assert!(!fault.fix.is_empty(), "{arg}");
    }
    assert!(options(&path, "--way crds").err().unwrap().fix.contains("cards"));
    assert!(
        Options::parse(&[
            path.display().to_string(),
            "--out".into(),
            path.display().to_string(),
            "--way".into(),
            "cut".into()
        ])
        .is_err()
    );
    for n in [0, 4, 16, 20, bytes.len() - 1] {
        assert!(File::read(&bytes[..n]).is_err());
    }
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn a_cut_on_an_existing_edge_stays_sewn_to_the_skin() {
    let bytes = mask(false, true);
    let mut file = File::read(&bytes).unwrap();
    file.root["meshes"][0]["primitives"][0]["extras"] = json!({"part":"chin"});
    let source = read_gltf("mask.glb", &bytes, |_| None).unwrap();
    let head = Head::new(&source.model, &Rig::of(&source.model), None).unwrap();
    let eyes = [Vec2::new(8., 15.), Vec2::new(16., 15.)];
    let mouth = Mouth::new(&source.model, &head, Vec2::new(12., 12.), 6., Some(eyes)).unwrap();
    cut::add(&mut file, &head, &mouth).unwrap();
    assert_eq!(file.root["meshes"][0]["primitives"][0]["extras"]["part"], "chin");
    assert!(file.root.get("images").is_none());
    let made = read_gltf("cut.glb", &file.finish().unwrap(), |_| None).unwrap();
    let rig = Rig::of(&made.model);
    for pose in [&[("aa", 1.)][..], &[("E", 0.5), ("ou", 0.5)]] {
        let mut parts = head::parts(&made.model, &rig, pose).unwrap();
        for part in &mut parts {
            part.transform(head.grid);
            assert!(part.vertices.iter().all(|v| v.joints[0] == (0, 1.)));
            part.triangles.retain(|t| {
                let [a, b, c] = t.map(|i| part.vertices[i as usize].p);
                (b - a).cross(c - a).z > 0.
            });
        }
        assert!(parts[0].hit(Vec2::new(12., 12.)).is_none());
        for i in -14..=14 {
            for j in -8..=6 {
                let point = Vec2::new(12. + i as f32 * 0.25, 12. + j as f32 * 0.25);
                assert!(parts.iter().any(|p| p.hit(point).is_some()), "hole at {point:?}");
            }
        }
    }
}

#[test]
fn cards_preserve_vertex_data_that_cut_cannot_interpolate() {
    let mut file = File::read(&mask(true, false)).unwrap();
    let attributes = &mut file.root["meshes"][0]["primitives"][0]["attributes"];
    attributes["TEXCOORD_1"] = attributes["TEXCOORD_0"].clone();
    let bytes = file.finish().unwrap();
    let mut file = File::read(&bytes).unwrap();
    let source = read_gltf("mask.glb", &bytes, |_| None).unwrap();
    let rig = Rig::of(&source.model);
    let head = Head::new(&source.model, &rig, None).unwrap();
    let eyes = [Vec2::new(8., 15.), Vec2::new(16., 15.)];
    let mouth = Mouth::new(&source.model, &head, Vec2::new(12., 9.), 6., Some(eyes)).unwrap();
    let fault = cut::add(&mut file, &head, &mouth).unwrap_err();
    assert!(fault.cause.contains("TEXCOORD_1") && fault.fix.contains("cards"));
    let mesh = file.root["meshes"][0].clone();
    cards::add(&mut file, &source, &rig, &head, &mouth).unwrap();
    assert_eq!(file.root["meshes"][0], mesh);
    let made = read_gltf("cards.glb", &file.finish().unwrap(), |_| None).unwrap();
    assert!(made.model.uv2);
    verify(&source, &made, &NAMES[..15]).unwrap();
}
