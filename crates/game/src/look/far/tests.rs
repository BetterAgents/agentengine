use super::*;
use agentengine_assets::far_model;
use agentengine_world::Transform;

#[test]
fn a_threshold_swings_an_open_leaf_shut_only_in_the_distant_copy() {
    let library = empty();
    let mut world = World::new();
    let frame = world.spawn("frame");
    let panel = world.spawn("panel");
    let knob = world.spawn("handle");
    world.attach(panel, Some(frame)).unwrap();
    world.attach(knob, Some(frame)).unwrap();
    let origin = Vec3::new(80., 0., 34.);
    world.with(frame, Transform::at(origin + Vec3::UP).turned(Vec3::UP, 90.));
    world.with(panel, Transform::at(Vec3::new(-0.94, 1.21, -1.))).with(panel, Mesh::cuboid(0.1, 2.32, 1.98));
    world.with(knob, Mesh::ball(0.07));
    let before = world.global(panel);
    let closed = collect(&world, &library, origin, &[frame], 0.).unwrap();
    assert_eq!(closed.len(), 1);
    let door = closed[0].surface();
    let model = far_model("atlas", &[door], 0.).unwrap().unwrap().model;
    let bounds = model.meshes[0].bounds;
    assert!(bounds.size.z >= 2. && bounds.size.y >= 2.4 && bounds.size.x < 0.11);
    assert!(bounds.get_center().is_equal_approx(Vec3::new(0., 2.21, 0.)));
    assert_eq!(world.global(panel), before);
    assert_eq!(collect(&world, &library, origin, &[], 0.).unwrap().len(), 2);
}

fn empty() -> Library {
    Library::from_origin(Default::default(), crate::library::Origin::Cooked(None))
}

#[test]
fn only_a_marked_door_with_a_visible_panel_can_close_an_opening() {
    let mut world = World::new();
    let door = world.spawn("entry");
    let marker = world.spawn("threshold");
    let hidden = world.spawn("hidden");
    world.with(door, Mesh::cuboid(0.08, 2.5, 1.4)).with(door, Transform::at(Vec3::UP));
    world.with(hidden, Mesh::cuboid(3., 2., 0.2)).with(hidden, crate::Hidden);
    world.attach(hidden, Some(marker)).unwrap();
    let library = empty();
    let get = |doors: &[Entity]| {
        let parts = collect(&world, &library, Vec3::ZERO, doors, 0.).unwrap();
        assert_eq!(parts.len(), 1);
        let model = far_model("atlas", &[parts[0].surface()], 0.).unwrap().unwrap().model;
        model.meshes[0].bounds
    };
    assert!(get(&[marker]).size.is_equal_approx(Vec3::new(0.08, 2.5, 1.4)));
    let closed = get(&[door, marker, door]);
    assert!(closed.size.is_equal_approx(Vec3::new(1.4, 2.5, 0.08)));
    assert!(closed.get_center().is_equal_approx(Vec3::UP));
}

#[test]
fn moving_and_hidden_parents_and_changing_or_transparent_surfaces_stay_out() {
    let mut world = World::new();
    fn omit<C: agentengine_world::Component>(world: &mut World, component: C) {
        let root = world.spawn("moving");
        let child = world.spawn("attached");
        world.attach(child, Some(root)).unwrap();
        world.with(root, component).with(root, Mesh::cube(1.)).with(child, Mesh::model("absent"));
    }
    omit(&mut world, crate::Hidden);
    omit(&mut world, crate::Movable);
    omit(&mut world, agentengine_animation::Animator::default());
    omit(&mut world, agentengine_animation::Attached::default());
    omit(&mut world, agentengine_nav::Walker::default());
    #[cfg(feature = "physics")]
    {
        omit(&mut world, crate::physics::Body::dynamic());
        omit(&mut world, crate::physics::Body::kinematic());
        omit(&mut world, crate::physics::Character::default());
    }
    for material in [
        Material::glass(Color::WHITE),
        Material::tinted(Color::WHITE),
        Material::film(Color::WHITE),
        Material::color(Color::WHITE.with_alpha(0.5)),
        Material { cut: 0.5, ..Material::default() },
        Material { flow: Vec2::ONE, ..Material::default() },
    ] {
        let one = world.spawn("thin");
        world.with(one, Mesh::model("absent")).with(one, material);
    }
    let moves = world.spawn("bends");
    let water = world.spawn("ripples");
    let fixed = world.spawn("fixed");
    world.with(moves, Mesh::cube(1.)).with(moves, crate::Sway::default());
    world.with(water, Mesh::plane(2., 5.)).with(water, crate::Water::default());
    world.with(fixed, Mesh::cube(1.));
    #[cfg(feature = "physics")]
    world.with(fixed, crate::physics::Body::fixed());
    let parts = collect(&world, &empty(), Vec3::ZERO, &[], 0.).unwrap();
    assert_eq!(parts.iter().map(|p| p.surface().name).collect::<Vec<_>>(), ["fixed"]);
}

#[test]
fn shapes_join_with_their_own_colors_in_a_common_frame() {
    let mut world = World::new();
    let root = world.spawn("row");
    let origin = Vec3::new(100., 2., 300.);
    world.with(root, Transform::at(origin).turned(Vec3::UP, 90.).scaled(Vec3::new(-2., 1., 0.5)));
    for (i, mesh) in [
        Mesh::cuboid(1., 2., 3.),
        Mesh::rounded(Vec3::ONE, 0.1),
        Mesh::ball(0.7),
        Mesh::capsule(0.5, 1.5),
        Mesh::cylinder(1., 2.),
        Mesh::cone(0.4, 1.),
        Mesh::torus(1., 0.1),
        Mesh::plane(4., 5.),
        Mesh::wedge(3., 2., 1.),
    ]
    .into_iter()
    .enumerate()
    {
        let one = world.spawn(&format!("post{i}"));
        world.attach(one, Some(root)).unwrap();
        let color = Color::hex(0x4080a0ff + ((i as u32) << 24));
        world.with(one, mesh).with(one, Material::color(color)).with(one, Transform::at(Vec3::RIGHT * i as f64));
    }
    let parts = collect(&world, &empty(), origin, &[], 0.).unwrap();
    assert_eq!(parts.len(), 9);
    let mut all = parts.iter().map(Part::surface).collect::<Vec<_>>();
    for s in &all {
        let id = world.find(s.name).unwrap();
        assert_eq!(s.transform, world.global(id).translated(-origin));
        assert_eq!(s.color, world.get::<Material>(id).unwrap().color);
        assert_eq!(s.positions.len(), s.normals.len());
    }
    let joined = far_model("palette", &all, 0.).unwrap().unwrap();
    assert_eq!(joined.model.meshes[0].surfaces.len(), 1);
    assert_eq!(joined.atlas.regions.len(), 9);
    all.reverse();
    assert_eq!(far_model("palette", &all, 0.).unwrap().unwrap(), joined);
}

/// A square with a raised centre. At the second level the centre disappears.
/// A pane well behind it, a cutout and a custom shader share the mesh.
fn library() -> (tempfile::TempDir, Library) {
    use agentengine_assets::{Assets, Root, cook};
    use serde_json::json;
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let assets = root.path().join("assets");
    fs::create_dir_all(assets.join("materials")).unwrap();
    fs::write(assets.join("materials/base.toml"), "texture = 'swatch.png'").unwrap();
    fs::write(assets.join("materials/coat.toml"), "like = 'base'\ncolor = '#808080'").unwrap();
    fs::write(assets.join("materials/screen.toml"), "like = 'base'\ncut = 0.5").unwrap();
    crate::picture::Pixels { width: 1, height: 1, rgba: vec![128, 64, 32, 255] }
        .write_png(assets.join("swatch.png"))
        .unwrap();
    let points = [[0f32, 0., 0.], [2., 0., 0.], [2., 2., 0.], [0., 2., 0.], [1., 1., 0.125]];
    let mut bytes: Vec<_> = points.into_iter().chain([[0., 0., 1.]; 5]).flatten().flat_map(f32::to_le_bytes).collect();
    for k in 0..5 {
        bytes.extend([k, 255 - k, 33, 255]);
    }
    bytes.extend([0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4]);
    bytes.extend([0, 1, 2, 0, 2, 3]);
    bytes.resize(160, 0);
    bytes.extend(points.into_iter().flat_map(|[x, y, z]| [x, y, z - 8.]).flat_map(f32::to_le_bytes));
    let primitives: Vec<_> = (0..4)
        .map(|i| {
            json!({
                "attributes":{"POSITION":if i == 0 { 5 } else { 0 }, "NORMAL":1, "COLOR_0":2}, "material":i, "indices":3,
                "extras":{"lods":[{"edge":0.125,"indices":4}]}
            })
        })
        .collect();
    let model = json!({
        "asset":{"version":"2.0"},
        "nodes":[
            {"name":"outer","translation":[7,0,0],"scale":[2,1,1],"children":[1,2,3]},
            {"name":"piece","translation":[1,0,0],"mesh":0,"children":[4]},
            {"name":"other","translation":[2,0,0],"mesh":0},
            {"name":"off","mesh":0,"extras":{"visible":false}},
            {"name":"more","translation":[0,0,3],"mesh":0}
        ],
        "materials":[
            {"name":"pane","alphaMode":"BLEND"},
            {"name":"screen","alphaMode":"MASK"},
            {"name":"custom","extras":{"shader":"bend"}},
            {"name":"stone","pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}}
        ],
        "meshes":[{"primitives":primitives}],
        "buffers":[{"uri":"square.bin","byteLength":bytes.len()}],
        "bufferViews":[
            {"buffer":0,"byteLength":60},
            {"buffer":0,"byteOffset":60,"byteLength":60},
            {"buffer":0,"byteOffset":120,"byteLength":20},
            {"buffer":0,"byteOffset":140,"byteLength":12},
            {"buffer":0,"byteOffset":152,"byteLength":6},
            {"buffer":0,"byteOffset":160,"byteLength":60}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":5,"type":"VEC3"},
            {"bufferView":1,"componentType":5126,"count":5,"type":"VEC3"},
            {"bufferView":2,"componentType":5121,"count":5,"type":"VEC4","normalized":true},
            {"bufferView":3,"componentType":5121,"count":12,"type":"SCALAR"},
            {"bufferView":4,"componentType":5121,"count":6,"type":"SCALAR"},
            {"bufferView":5,"componentType":5126,"count":5,"type":"VEC3"}
        ]
    });
    fs::write(assets.join("square.bin"), bytes).unwrap();
    fs::write(assets.join("square.gltf"), model.to_string()).unwrap();
    let mut moving = model;
    moving["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":0}]);
    fs::write(assets.join("moving.gltf"), moving.to_string()).unwrap();
    let cooked = root.path().join("cooked");
    let report = cook(&[Root::new("", assets)], &cooked).unwrap();
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    let origin = crate::library::Origin::Cooked(Some(Assets::open(&cooked).unwrap()));
    let library = Library::from_origin(root.path().into(), origin);
    (root, library)
}

#[test]
fn a_rotated_model_leaf_fits_its_opaque_surfaces_alone() {
    let (_folder, library) = library();
    let mut world = World::new();
    let door = world.spawn("gate");
    let leaf = world.spawn("panel");
    world.attach(leaf, Some(door)).unwrap();
    world
        .with(leaf, Mesh::Model { file: "square".into(), part: "piece".into() })
        .with(leaf, Transform::at(Vec3::new(-1., 0., -1.)).turned(Vec3::UP, 90.));
    let parts = collect(&world, &library, Vec3::ZERO, &[door], 0.2).unwrap();
    assert_eq!(parts.len(), 1);
    let panel = parts[0].surface();
    assert_eq!(panel.colors.len(), 4);
    let bounds = far_model("atlas", &[panel], 0.).unwrap().unwrap().model.meshes[0].bounds;
    assert!(bounds.position.x < -1. && bounds.end().x > 1.);
    assert!(bounds.get_center().z.abs() < 0.1);
}

#[test]
fn the_selected_level_uses_placed_error_and_only_its_own_vertices() {
    let (_folder, library) = library();
    let mut world = World::new();
    let whole = world.spawn("whole");
    let piece = world.spawn("part");
    let moving = world.spawn("bent");
    world.with(moving, Mesh::model("moving"));
    world.with(whole, Mesh::model("square"));
    let origin = Vec3::new(32., 4., 16.);
    let select = Mesh::Model { file: "square".into(), part: "piece".into() };
    world
        .with(piece, select)
        .with(piece, Transform::at(origin).scaled(Vec3::new(1., 0.5, -1.)))
        .with(piece, Look::new().color("stone", Color::WHITE).tint(Color::hex(0x335599ff)));
    let parts = collect(&world, &library, origin, &[], 0.125).unwrap();
    assert_eq!(parts.len(), 5);
    let full: Vec<_> = parts.iter().filter(|part| part.edge == 0.).map(Part::surface).collect();
    assert_eq!(full.len(), 3);
    assert_eq!(full[0].transform.origin, Vec3::RIGHT * 9. - origin);
    assert_eq!(full[0].color.to_rgba32(), 0xff0000ff);
    assert_eq!(full[0].indices.len(), 12);
    assert_eq!(full[0].positions.len(), 5);
    let coarse: Vec<_> = parts.iter().filter(|p| p.edge == 0.125).map(Part::surface).collect();
    assert_eq!(coarse.len(), 2);
    assert_eq!(coarse[0].transform.origin, Vec3::ZERO);
    assert_eq!(coarse[1].transform.origin, Vec3::FORWARD * 3.);
    assert_eq!(coarse[0].color.to_rgba32(), 0x335599ff);
    assert_eq!(coarse[0].indices.len(), 6);
    assert_eq!(coarse[0].positions.len(), 4);
    assert!(std::ptr::eq(coarse[0].positions, coarse[1].positions));
    for (i, pos) in coarse[0].positions.iter().enumerate() {
        let old = full[0].positions.iter().position(|v| v == pos).unwrap();
        assert_eq!(coarse[0].normals[i], full[0].normals[old]);
        assert_eq!(coarse[0].colors[i], [old as u8, 255 - old as u8, 33, 255]);
    }
    let surfaces: Vec<_> = parts.iter().map(Part::surface).collect();
    assert_eq!(far_model("atlas", &surfaces, 0.).unwrap().unwrap().model.materials.len(), 1);
    let all = collect(&world, &library, origin, &[], 0.25).unwrap();
    assert!(all.iter().all(|part| part.surface().indices.len() == 6));
    assert_eq!(all[0].edge, 0.25);
}

#[test]
fn the_bound_covers_shear_from_a_rotated_child_under_an_uneven_scale() {
    let (_folder, library) = library();
    let mut world = World::new();
    let root = world.spawn("root");
    let child = world.spawn("child");
    world.with(root, Transform::default().scaled(Vec3::new(4., 1., 1.)));
    world.attach(child, Some(root)).unwrap();
    world
        .with(child, Transform::default().turned(Vec3::UP, 45.))
        .with(child, Mesh::Model { file: "square".into(), part: "piece".into() });
    // Every column is shorter than 3, but one direction stretches fourfold.
    let fine = collect(&world, &library, Vec3::ZERO, &[], 0.4).unwrap();
    assert_eq!(fine[0].surface().indices.len(), 12);
    let coarse = collect(&world, &library, Vec3::ZERO, &[], 0.51).unwrap();
    assert!((coarse[0].edge - 0.5).abs() < 1e-6);
    assert_eq!(coarse[0].surface().indices.len(), 6);
}

#[test]
fn misspelled_materials_and_model_parts_name_the_entity_and_a_fix() {
    let (_folder, library) = library();
    let mut world = World::new();
    let one = world.spawn("slab");
    world.with(one, Mesh::Model { file: "square".into(), part: "peice".into() });
    let fault = collect(&world, &library, Vec3::ZERO, &[], 0.).unwrap_err();
    assert!(fault.cause.contains("slab") && fault.fix.contains("piece"), "{fault}");
    world.with(one, Material::like("caot"));
    let fault = collect(&world, &library, Vec3::ZERO, &[], 0.).unwrap_err();
    assert!(fault.cause.contains("slab") && fault.fix.contains("coat"), "{fault}");
}

#[test]
fn a_named_coat_replaces_model_materials_and_keeps_its_texture_mean() {
    let (_folder, library) = library();
    let mut world = World::new();
    let model = world.spawn("coated");
    let masked = world.spawn("masked");
    world.with(model, Mesh::model("square")).with(model, Material::like("coat"));
    world.with(masked, Mesh::cube(1.)).with(masked, Material::like("screen"));
    let parts = collect(&world, &library, Vec3::ZERO, &[], 0.).unwrap();
    assert_eq!(parts.len(), 12);
    for part in parts {
        assert_eq!(part.surface().color.to_rgba32(), 0x402010ff);
        assert_eq!(part.surface().material, "material/coat");
        assert_eq!(part.edge, 0.);
    }
}

#[test]
fn a_surface_function_leaves_its_plain_color_to_the_distance() {
    let mut world = World::new();
    let one = world.spawn("one");
    let color = Color::rgb(0.8, 0.3, 0.1);
    let own = Material { shader: Some("lava".into()), ..Material::color(color) };
    world.with(one, Mesh::cube(1.)).with(one, own);
    let parts = collect(&world, &empty(), Vec3::ZERO, &[], 0.).unwrap();
    assert_eq!(parts[0].surface().color, color);
}
