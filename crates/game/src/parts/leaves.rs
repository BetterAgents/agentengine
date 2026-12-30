//! Models whose materials are more than a color: holes, glass, both sides and lights of their own.
use super::*;

/// An upright square of 2 x 2 metres that faces the camera. The left half of its image has no alpha.
pub(super) fn square(material: serde_json::Value) -> (String, Vec<u8>) {
    let mut data: Vec<u8> = Vec::new();
    let points = [[-1f32, 0., 0.], [1., 0., 0.], [1., 2., 0.], [-1., 2., 0.]];
    data.extend(points.iter().flatten().flat_map(|number| number.to_le_bytes()));
    data.extend([[0f32, 1.], [1., 1.], [1., 0.], [0., 0.]].iter().flatten().flat_map(|number| number.to_le_bytes()));
    data.extend([0u16, 1, 2, 0, 2, 3].iter().flat_map(|corner| corner.to_le_bytes()));
    let text = json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"name": "square", "mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0}]}],
        "materials": [material], "textures": [{"source": 0}], "images": [{"uri": "leaf.png"}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-1, 0, 0], "max": [1, 2, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2"},
            {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 48}, {"buffer": 0, "byteOffset": 48, "byteLength": 32},
            {"buffer": 0, "byteOffset": 80, "byteLength": 12}
        ],
        "buffers": [{"byteLength": data.len(), "uri": "square.bin"}],
    });
    (text.to_string(), data)
}

#[test]
fn holes_glass_and_both_sides_have_the_same_light_as_all_else() {
    let folder = tempfile::tempdir().unwrap();
    let leaf = [200, 90, 60];
    let rgba: Vec<u8> =
        (0..16 * 16).flat_map(|i| [leaf[0], leaf[1], leaf[2], if i % 16 < 8 { 0 } else { 255 }]).collect();
    let mut image = Vec::new();
    Pixels { width: 16, height: 16, rgba }.write_png(folder.path().join("leaf.png")).unwrap();
    std::io::Read::read_to_end(&mut std::fs::File::open(folder.path().join("leaf.png")).unwrap(), &mut image).unwrap();
    write(folder.path(), "models/leaf.png", image);
    let mut scene = String::from(
        "[entities.sky]\nsky = { mood = \"day\", sun = [200, 35] }\n[entities.eye]\nat = [0, 3, 24]\n\
         camera = { fov = 20 }\n[entities.ground]\nat = [0, 0, 0]\nmesh.plane.size = [30, 30]\n",
    );
    let looks = [
        ("solid", json!({})),
        ("mask", json!({"alphaMode": "MASK"})),
        ("blend", json!({"alphaMode": "BLEND"})),
        ("both", json!({"doubleSided": true})),
        ("lamp", json!({"emissiveFactor": [0, 0, 1], "emissiveTexture": {"index": 0}})),
    ];
    for (i, (name, more)) in looks.iter().enumerate() {
        let mut material = json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0}});
        material.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let (text, data) = square(material);
        write(folder.path(), &format!("models/{name}.gltf"), text);
        write(folder.path(), "models/square.bin", data);
        let x = i as f32 * 2.6 - 5.2;
        scene += &format!("[entities.{name}]\nat = [{x}, 0.1, 0]\nmesh.model.file = \"models/{name}.gltf\"\n");
        scene += &format!("[entities.{name}-figure]\nat = [{x}, 3.1, 0]\nanimator.model = \"{name}\"\n");
    }
    write(folder.path(), "scenes/main.toml", scene);
    let mut host = host(folder.path());
    step(&mut host, 1);
    // In the middle of the left and of the right half of each square, still and with bones.
    let mut look = |name: &str| {
        let picture = host.take(&with(&[])).unwrap();
        keep(&picture, &format!("leaves-{name}"));
        [195, 100].map(|y| {
            [0, 1, 2, 3, 4].map(|i| {
                [-16, 16].map(|side| {
                    let at = (y * 480 + 74 + i * 83 + side) as usize * 4;
                    [0, 1, 2].map(|c| i32::from(picture.rgba[at + c]))
                })
            })
        })
    };
    let day = look("day");
    let far = |a: [i32; 3], b: [i32; 3]| (0..3).map(|c| (a[c] - b[c]).abs()).max().unwrap();
    // The picture is a little darker towards its corners. The sun is worth more than that, see below.
    for [solid, mask, blend, both, lamp] in day {
        for other in [mask, blend, both] {
            assert!(far(other[1], solid[1]) <= 20, "{day:?}");
        }
        assert!(far(solid[0], solid[1]) <= 20 && far(both[0], both[1]) <= 20, "{day:?}");
        assert!(far(mask[0], solid[0]) > 40 && far(blend[0], mask[0]) <= 12, "the sky is behind the holes: {day:?}");
        assert!(lamp[1][2] > solid[1][2] + 15 && (lamp[1][0] - solid[1][0]).abs() <= 20, "{day:?}");
    }
    assert_eq!(faults(&host), Vec::<String>::new());
    let sky = host.session.state.game.world.find("sky").unwrap();
    host.session.state.game.world.get_mut::<Sky>(sky).unwrap().sun_energy = 0.;
    step(&mut host, 1);
    let picture = host.take(&with(&[])).unwrap();
    keep(&picture, "leaves-night");
    for (y, row) in [195, 100].into_iter().zip(day) {
        for (i, square) in row.iter().enumerate() {
            let at = (y * 480 + 74 + i * 83 + 16) * 4;
            let dark = i32::from(picture.rgba[at]);
            assert!(dark + 60 < square[1][0], "the sun is on it: {dark} {square:?}");
        }
    }
}

#[cfg(not(feature = "packaged"))]
#[test]
fn unused_model_materials_cannot_turn_a_panel_into_a_bulb() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let (text, data) = square(json!({"doubleSided":true}));
    let mut file: serde_json::Value = serde_json::from_str(&text).unwrap();
    file["materials"].as_array_mut().unwrap().push(json!({"emissiveFactor": [1,1,1]}));
    write(root, "models/panel.gltf", file.to_string());
    write(root, "models/square.bin", data);
    let image = Pixels { width: 2, height: 2, rgba: vec![255; 16] };
    image.write_png(root.join("assets/models/leaf.png")).unwrap();
    write(
        root,
        "scenes/main.toml",
        r#"
[entities.sky]
sky = { mood = "day", auto_lamps = true }
[entities.eye]
at = [0, 1, 4]
camera = {}
[entities.panel]
mesh.model.file = "models/panel.gltf"
[entities.lamp]
at = [0, 1, 0]
light = {}
"#,
    );
    let mut host = host(root);
    host.compose(&with(&[])).unwrap();
    assert_eq!(host.composer.stage.lamps().next().unwrap().1.energy, 2.);
    let world = &mut host.session.state.game.world;
    let panel = world.find("panel").unwrap();
    world.with(panel, Material { emission: Color::WHITE, energy: 4., ..Default::default() });
    host.compose(&with(&[])).unwrap();
    assert_ne!(host.composer.stage.lamps().next().unwrap().1.energy, 2.);
}

#[cfg(not(feature = "packaged"))]
#[test]
fn a_model_keeps_its_cutout_when_light_passes_through_it() {
    use agentengine_render::Uniform;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let (text, data) = square(json!({
        "alphaMode": "MASK", "alphaCutoff": 0.3, "doubleSided": true,
        "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}
    }));
    write(root, "models/leaf.gltf", text);
    write(root, "models/square.bin", data);
    let image = Pixels { width: 2, height: 2, rgba: [70, 120, 30, 255].repeat(4) };
    image.write_png(root.join("assets/models/leaf.png")).unwrap();
    write(
        root,
        "scenes/main.toml",
        "\
[entities.camera]
at = [0, 1, 4]
camera = {}
[entities.branch]
mesh.model.file = \"models/leaf.gltf\"
[entities.pool]
water = {size = [3, 3]}
water_optics = {}
",
    );
    let mut host = host(root);
    step(&mut host, 1);
    let find = |name| host.session.state.game.world.find(name).unwrap();
    let (branch, pool, camera) = (find("branch"), find("pool"), find("camera"));
    host.compose(&with(&[])).unwrap();
    let stage = &host.composer.stage;
    assert_eq!(stage.shaders_of(branch), ["soft_model_cut"]);
    assert_eq!(stage.shaders_of(pool), ["water_optics"]);
    assert!(stage.shaders_of(camera).is_empty());
    host.session.state.game.world.get_mut::<crate::WaterOptics>(pool).unwrap().depth = 2.;
    host.compose(&with(&[])).unwrap();
    assert_eq!(host.composer.stage.shaders_of(pool), ["submerged", "water_optics"]);

    let check = |host: &mut Host<Parts>, through| {
        host.compose(&with(&[])).unwrap();
        let stage = &host.composer.stage;
        assert_eq!(stage.shaders_of(branch), ["rich_cut_sway"]);
        let scene = &stage.scene;
        let look = scene
            .roots()
            .iter()
            .filter_map(|id| scene[*id].material_override.as_ref())
            .find(|look| look.shader() == "rich_cut_sway")
            .unwrap();
        let value = |key: &str| {
            look.fields().into_iter().find_map(|(name, value)| match value {
                Uniform::Float(f) if key == name => Some(f),
                _ => None,
            })
        };
        assert_eq!(value("bend"), Some(through));
        assert_eq!(value("alpha_cut"), Some(0.3));
    };
    host.session.state.game.world.insert(branch, crate::Sway { through: 0.35, ..Default::default() });
    check(&mut host, -0.35);
    host.session.state.game.world.insert(branch, crate::Sway::default());
    check(&mut host, crate::Material::default().bend);
    assert!(faults(&host).is_empty());
}

#[cfg(not(feature = "packaged"))]
#[test]
fn a_wet_model_keeps_its_separate_metal_and_roughness_map_above_the_line() {
    agentengine_testkit::at_night!();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let (text, data) = square(json!({
        "pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.35, 0.1, 1.0], "metallicRoughnessTexture": {"index": 0}}
    }));
    write(root, "models/panel.gltf", text);
    write(root, "models/square.bin", data);
    // One half is rough stone, the other polished metal. Only porous material
    // darkens appreciably in the damp band.
    let image = Pixels { width: 2, height: 2, rgba: [90, 234, 0, 255, 90, 45, 225, 255].repeat(2) };
    image.write_png(root.join("assets/models/leaf.png")).unwrap();
    write(
        root,
        "scenes/main.toml",
        r#"
[entities.sky]
sky = { mood = "day", glow = 0, fog = 0, shadows = false }
[entities.eye]
at = [0, 1.2, 4]
camera = {}
[entities.panel]
mesh.model.file = "models/panel.gltf"
[entities.pool]
at = [0, 0.7, 0]
water = { size = [3, 3], waves = 0, foam = 0 }
water_optics = {}
"#,
    );
    let mut host = host(root);
    let dry = host.take(&with(&[])).unwrap();
    let world = &mut host.session.state.game.world;
    let panel = world.find("panel").unwrap();
    let pool = world.find("pool").unwrap();
    assert_eq!(host.composer.stage.shaders_of(panel), ["soft_model"]);
    world.get_mut::<crate::Water>(pool).unwrap().contact = Some(true);
    let wet = host.take(&with(&[])).unwrap();
    assert_eq!(host.composer.stage.shaders_of(panel), ["soft_model_wet"]);
    keep(&dry, "dry-panel");
    keep(&wet, "wet-panel");
    // Ignore one code value of rounding between pipelines.
    let top = |p: &Pixels| {
        p.rgba
            .chunks_exact(480 * 4)
            .skip(97)
            .take(36)
            .flat_map(|row| row[212 * 4..268 * 4].iter().copied())
            .collect::<Vec<_>>()
    };
    assert!(top(&dry).iter().zip(top(&wet)).all(|(a, b)| a.abs_diff(b) <= 1));
    assert!(differ(&wet, &dry) > 10);

    // The camera can make the model translucent without moving the shore.
    let world = &host.session.state.game.world;
    let stage = &mut host.composer.stage;
    stage.thin = Some(([panel, panel], 0.9));
    stage.sync((world, &Sky::default()), &host.session.places, 1., &[], &host.composer.library, true);
    let scene = &stage.scene;
    let veil = scene
        .roots()
        .iter()
        .filter_map(|id| scene[*id].material_override.as_ref())
        .find(|m| m.shader() == "veil")
        .unwrap();
    assert!(veil.fields().into_iter().any(|(name, value)| {
        name == "waterline" && matches!(value, agentengine_render::Uniform::Vec2([0.7, reach]) if reach > 0.)
    }));
}

#[test]
fn the_crown_takes_the_sky_setting_unless_the_scatter_decides() {
    agentengine_testkit::at_night!();
    let (_folder, mut host) = game(
        r#"
[entities.sun]
sky = { mood = "day", sun = [22, 5], fog = 0, smoothing = "best" }
wind = { strength = 0.75 }
[entities.eye]
at = [0, 3, 7]
camera.fov = 55
[entities.tree]
at = [0, 0, 0]
scatter = { plant = "tree", seed = 39, area = [1, 1], density = 100, size = [1, 1] }
"#,
    );
    let world = &host.session.state.game.world;
    let tree = world.find("tree").unwrap();
    let sun = world.find("sun").unwrap();
    let see = |host: &mut Host<Parts>, sky, natural, through| {
        let world = &mut host.session.state.game.world;
        world.get_mut::<Sky>(sun).unwrap().foliage = sky;
        let scatter = world.get_mut::<crate::land::Scatter>(tree).unwrap();
        scatter.natural = natural;
        scatter.through = through;
        host.take(&Shot::new([256, 192])).unwrap()
    };
    step(&mut host, 1);
    let old = see(&mut host, None, None, None);
    assert_eq!(host.composer.stage.shaders_of(tree), ["foliage"]);
    let new = see(&mut host, Some(true), None, None);
    assert_eq!(host.composer.stage.shaders_of(tree), ["canopy"]);
    assert!(differ(&old, &new) > 1000);
    assert_eq!(differ(&old, &see(&mut host, Some(true), Some(false), None)), 0);
    assert_eq!(differ(&new, &see(&mut host, Some(false), Some(true), None)), 0);
    let opaque = see(&mut host, Some(true), None, Some(0.));
    let green = |image: &Pixels| image.rgba.chunks_exact(4).map(|p| u64::from(p[1])).sum::<u64>();
    assert!(green(&new) > green(&opaque));
    step(&mut host, 21);
    assert!(differ(&new, &see(&mut host, Some(true), None, None)) > 100);
    assert_eq!(faults(&host), Vec::<String>::new());
}
