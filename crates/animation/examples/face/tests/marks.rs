use super::*;

#[test]
fn the_painted_cover_and_grid_follow_the_material_uv_transform() {
    for transform in
        [json!({"offset":[0.5,0],"scale":[0.5,1]}), json!({"rotation":std::f32::consts::FRAC_PI_2,"offset":[0.5,0.5]})]
    {
        let mut file = File::read(&mask(true, false)).unwrap();
        file.root["extensionsUsed"] = json!(["KHR_texture_transform"]);
        file.root["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] =
            json!({"KHR_texture_transform":transform});
        let bytes = file.finish().unwrap();
        let source = read_gltf("mask.glb", &bytes, |_| None).unwrap();
        let rig = Rig::of(&source.model);
        let head = Head::new(&source.model, &rig, None).unwrap();
        let mark = Vec2::new(12., 9.);
        let (part, v) = head.hit(mark).unwrap();
        let sample = head::paint(&source, part, v);
        assert!((sample - Vec3::new(40., 100., 210.) / 255.).length() < 1e-5);
        let grid = picture::grid(&source, &head.parts);
        let pixel = grid.get_pixel(34 + 12 * 36 + 3, 34 + 15 * 36 - 3);
        assert!(pixel[2] > pixel[0]);
        let mut file = File::read(&bytes).unwrap();
        let mouth = Mouth::new(&source.model, &head, mark, 6., None).unwrap();
        cards::add(&mut file, &source, &rig, &head, &mouth).unwrap();
        let output = read_gltf("face.glb", &file.finish().unwrap(), |_| None).unwrap();
        assert_eq!(source.model.finishes[0].uv, output.model.finishes[0].uv);
        let mut card = head::parts(&output.model, &Rig::of(&output.model), &[])
            .unwrap()
            .into_iter()
            .find(|p| p.mesh == 1)
            .unwrap();
        card.transform(head.grid);
        let cover = card.hit(Vec2::new(12., 9.4)).unwrap();
        assert!(cover.color.z > 0.8 && cover.color.x < 0.2);
    }
}

#[test]
fn a_reversed_panel_only_gets_the_mark_if_visible_in_the_grid() {
    for both in [false, true] {
        let mut file = File::read(&mask(false, false)).unwrap();
        let original = file.root["meshes"][0].clone();
        file.root["meshes"] = json!([original, original]);
        file.root["meshes"][1]["primitives"][0]["material"] = 0.into();
        file.root["materials"] = json!([{"doubleSided":both,"pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}}]);
        let panel = json!({"mesh":1,"name":"panel","scale":[-1,1,1],"translation":[0,0,-0.2]});
        file.root["nodes"].as_array_mut().unwrap().push(panel);
        file.root["nodes"][1]["children"].as_array_mut().unwrap().push(6.into());
        let source = read_gltf("mask.glb", &file.finish().unwrap(), |_| None).unwrap();
        let head = Head::new(&source.model, &Rig::of(&source.model), None).unwrap();
        let grid = picture::grid(&source, &head.parts);
        let pixel = grid.get_pixel(34 + 12 * 36 + 3, 34 + 15 * 36 - 3);
        assert_eq!(pixel[1] == 0, both);
        let mouth = Mouth::new(&source.model, &head, Vec2::new(12., 9.), 6., None).unwrap();
        assert_eq!(mouth.part.mesh, usize::from(both));
    }
}

#[test]
fn both_lids_close_even_between_widely_spaced_vertices() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mask.glb");
    let bytes = mask(false, true);
    fs::write(&path, &bytes).unwrap();
    let options = options(&path, "--mouth 12,9 --width 6 --eyes 10,17 14,17 --way cut").unwrap();
    run(&options).unwrap();
    let original = read_gltf("mask.glb", &bytes, |_| None).unwrap();
    let head = Head::new(&original.model, &Rig::of(&original.model), None).unwrap();
    let bytes = fs::read(options.out).unwrap();
    let made = read_gltf("cut.glb", &bytes, |_| None).unwrap();
    let rig = Rig::of(&made.model);
    let skin = |controls: &[(&str, f32)]| {
        let mut p = head::parts(&made.model, &rig, controls).unwrap().remove(0);
        p.transform(head.grid);
        p
    };
    let rest = skin(&[]);
    for (name, x) in [("eyeBlinkLeft", 14.), ("eyeBlinkRight", 10.)] {
        let shut = skin(&[(name, 1.)]);
        let mut closed = [false; 2];
        for (a, b) in rest.vertices.iter().zip(&shut.vertices) {
            if (a.p.y - b.p.y).abs() > 0.1 {
                assert!((a.p.x - x).abs() < 1.);
                assert!((b.p.y - 17.).abs() < (a.p.y - 17.).abs() * 0.2);
                assert_eq!(b.joints[0], (0, 1.));
                closed[usize::from(a.p.y > 17.)] = true;
            }
        }
        assert_eq!(closed, [true, true]);
    }

    // A named but empty target must still fail the final load check.
    let mut file = File::read(&bytes).unwrap();
    for p in file.root["meshes"][0]["primitives"].as_array_mut().unwrap() {
        p["targets"][18] = json!({});
    }
    let empty = read_gltf("missing.glb", &file.finish().unwrap(), |_| None).unwrap();
    let fault = verify(&original, &empty, &NAMES).unwrap_err();
    assert!(fault.cause.contains("eyeBlinkLeft") && fault.cause.contains("no vertices"));
}

#[test]
fn separate_eyes_receive_their_own_blinks() {
    let mut file = File::read(&mask(false, false)).unwrap();
    let face = file.root["meshes"][0].clone();
    file.root["meshes"] = json!([face, face, face]);
    file.root["nodes"][1]["children"] = json!([3, 4, 5, 7, 6]);
    for (mesh, x, name) in [(1, 0.2, "right"), (2, -0.2, "left")] {
        file.root["nodes"].as_array_mut().unwrap().push(json!({
            "name":name,"mesh":mesh,"translation":[x,0.15,-0.02],"scale":[0.1,0.1,0.1]
        }));
    }
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("eyes.glb");
    fs::write(&input, file.finish().unwrap()).unwrap();
    let options = options(&input, MARKS).unwrap();
    run(&options).unwrap();
    let made = read_gltf("cut.glb", &fs::read(options.out).unwrap(), |_| None).unwrap();
    assert_eq!(made.model.morphs.len(), 3);
    for (node, expected) in [("head", &NAMES[..18]), ("left", &NAMES[18..19]), ("right", &NAMES[19..20])] {
        let mesh = made.model.nodes.iter().find(|n| n.name == node).unwrap().mesh.unwrap();
        let m = made.model.morph(mesh).unwrap();
        assert_eq!(m.names, expected);
        if node != "head" {
            let delta = made.model.morph_offsets(m, 0, 0);
            assert!(delta.iter().any(|(p, _)| p.y < 0.));
            assert!(delta.iter().any(|(p, _)| p.y > 0.));
        }
    }
}
