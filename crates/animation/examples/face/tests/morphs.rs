use super::*;

// File order is late, early, nested. Traversal visits early, the head subtree
// (including nested), then a child of the last sibling. Only late is animated.
fn siblings() -> Vec<u8> {
    let mut file = File::read(&mask(false, false)).unwrap();
    let root = &mut file.root;
    root["nodes"][0]["children"] = json!([2, 1, 6]);
    root["nodes"].as_array_mut().unwrap().extend([json!({"name":"outer","children":[7]}), json!({"name":"late"})]);
    for (node, names, weights) in [
        (7, json!(["fold"]), json!([0.7])),
        (2, json!(["raise"]), json!([0.4])),
        (3, json!(["wide", "long"]), json!([0.1, 0.2])),
    ] {
        let mut mesh = root["meshes"][0].clone();
        let targets = vec![json!({"POSITION":0}); names.as_array().unwrap().len()];
        mesh["primitives"][0]["targets"] = targets.into();
        mesh["extras"] = json!({"targetNames":names});
        mesh["weights"] = weights;
        let index = root["meshes"].as_array().unwrap().len();
        root["meshes"].as_array_mut().unwrap().push(mesh);
        root["nodes"][node]["mesh"] = index.into();
        root["nodes"][node]["scale"] = json!([0.1, 0.1, 0.1]);
        root["nodes"][node]["translation"] = json!([0, 0, 1]);
    }
    let clip = &mut root["animations"][0];
    let times = clip["samplers"][0]["input"].clone();
    clip["samplers"].as_array_mut().unwrap().push(json!({"input":times,"output":times}));
    clip["channels"].as_array_mut().unwrap().push(json!({"sampler":1,"target":{"node":7,"path":"weights"}}));
    file.finish().unwrap()
}

#[test]
fn a_mouth_between_subtrees_leaves_each_weight_on_its_own_node() {
    let folder = tempfile::tempdir().unwrap();
    for way in ["cards", "cut"] {
        let path = folder.path().join(format!("{way}.glb"));
        fs::write(&path, siblings()).unwrap();
        let options = options(&path, &format!("{MARKS} --way {way}")).unwrap();
        run(&options).unwrap();
        let bytes = fs::read(options.out).unwrap();
        let model = read_gltf("face.glb", &bytes, |_| None).unwrap().model;
        let rig = Rig::of(&model);
        for time in [0., 0.25, 1.] {
            let pose = rig.sample(rig.clip("slide").unwrap(), time);
            let drawn = rig.show(&pose);
            let mut first = 0;
            for node in &model.nodes {
                let Some(morph) = node.mesh.and_then(|m| model.morph(m)) else { continue };
                let end = first + morph.names.len();
                let weights = &drawn.morphs[first..end];
                match node.name.as_str() {
                    "mask" => assert_eq!(weights, [0.4]),
                    "jaw" => assert_eq!(weights, [0.1, 0.2]),
                    "late" => assert_eq!(weights, [time]),
                    "Mouth" | "head" => assert!(weights.iter().all(|&n| n == 0.)),
                    name => panic!("unexpected morph on {name}"),
                }
                first = end;
            }
            assert_eq!(first, if way == "cards" { 19 } else { 24 });
            assert_eq!(first, drawn.morphs.len());
        }
    }
}

#[test]
fn an_ambiguous_shared_mesh_gets_a_fault_instead_of_shifted_weights() {
    let mut file = File::read(&siblings()).unwrap();
    file.root["nodes"][6]["mesh"] = 1.into();
    let source = read_gltf("shared.glb", &file.finish().unwrap(), |_| None).unwrap();
    let mut file = File::read(&siblings()).unwrap();
    let fault = file.order_morphs(&source.model, None).unwrap_err();
    assert!(fault.fix.contains("unique"));
}
