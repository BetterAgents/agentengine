//! A terrain tile beside an irregular model. The seam runs through the length of a wet bank.
use super::*;
use crate::land::TerrainLook;
use crate::physics::Filter;

const LOOK: &str = r#"
terrain_look = { ground = "dry", shore = "wet", bank = { level = 0, center = [0, -3], size = [12, 4], shore = 3, damp = 1.8 } }
"#;

fn fixture(colors: &[[u8; 4]]) -> (tempfile::TempDir, Host<Parts>) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let slab = painted_glb(
        &[[-2., 0., 4.], [2., 0., 3.8], [2., 0., -4.], [-2., 0., -4.], [-0.21, 0., 0.37]],
        &[[0., 1., 0.]; 5],
        &[0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4],
        colors,
    );
    write(root, "slab.glb", slab);
    let scene = format!(
        r#"
[entities.sky]
sky = {{ mood = "studio", glow = 0 }}
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 7
[entities.tile]
at = [-2, 0, 0]
terrain = {{ kind = "flat", size = [4, 8], height = 0, rough = 0, cell = 0.125 }}
{LOOK}
[entities.model]
at = [2, 0, 0]
mesh.model.file = "slab.glb"
solid = {{}}
{LOOK}
"#
    );
    write(root, "scenes/main.toml", scene);
    let write_map = |name: &str, side, pixel: [u8; 4]| {
        let image = Pixels { width: side, height: side, rgba: pixel.repeat((side * side) as usize) };
        image.write_png(root.join("assets").join(name)).unwrap();
    };
    write_map("normal.png", 8, [128, 128, 255, 255]);
    write_map("properties.png", 4, [248, 178, 0, 255]);
    write_map("low.png", 4, [0, 0, 0, 255]);
    write_map("high.png", 4, [255, 255, 255, 255]);
    for (name, color) in [("dry", [224, 60, 30, 255]), ("wet", [20, 75, 225, 255])] {
        write_map(&format!("{name}.png"), 8, color);
        write(
            root,
            &format!("materials/{name}.toml"),
            format!(
                "texture = \"{name}.png\"\nnormal = \"normal.png\"\nheight = \"low.png\"\norm = \"properties.png\"\ntile = 1.75\n"
            ),
        );
    }
    let host = host(root);
    (folder, host)
}

fn pixel(image: &Pixels, x: usize, y: usize) -> [u8; 3] {
    let start = 4 * (x + y * image.width as usize);
    image.rgba[start..start + 3].try_into().unwrap()
}

#[test]
fn a_model_keeps_its_own_material_but_meets_the_same_bounded_water() {
    let (_folder, mut host) = fixture(&[]);
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    let light = world.get_mut::<crate::look::Sky>(sky).unwrap();
    light.sun = Some([90., 0.]);
    light.sun_energy = 0.4;
    light.ambient = 0.1;
    let model = world.find("model").unwrap();
    let bank = world.get::<TerrainLook>(model).unwrap().bank.unwrap();
    world.remove::<TerrainLook>(model);
    world.with(
        model,
        Material { mapping: crate::Mapping::World, waterline: Some(bank.waterline()), ..Material::like("wet") },
    );
    step(&mut host, 1);
    let shot = Shot::new([320, 320]);
    let edge = host.take(&shot).unwrap();
    host.session.state.game.world.get_mut::<Material>(model).unwrap().waterline.as_mut().unwrap().level = 0.2;
    let under = host.take(&shot).unwrap();
    let a = pixel(&edge, 225, 50);
    let b = pixel(&under, 225, 50);
    assert!(a[0] > b[0].saturating_add(8), "reflected light: {a:?} {b:?}");
    assert!(b[2] > b[0], "the blue texture remains: {b:?}");
    // In front of the water, the surface is already dry. The nearby terrain has its own material.
    for (x, y) in [(225, 287), (95, 50)] {
        assert_eq!(pixel(&edge, x, y), pixel(&under, x, y));
    }
    host.session.state.game.world.get_mut::<Material>(model).unwrap().waterline = Some(bank.waterline());
    assert_eq!(host.take(&shot).unwrap().mismatches(&edge).unwrap(), 0);
    assert!(faults(&host).is_empty());
}

#[test]
fn submerging_a_wet_stone_dulls_the_glint_only_below_the_surface() {
    let (_folder, mut host) = fixture(&[]);
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    let light = world.get_mut::<crate::look::Sky>(sky).unwrap();
    light.sun = Some([90., 0.]);
    light.sun_energy = 0.4;
    light.ambient = 0.1;
    step(&mut host, 1);
    let shot = Shot::new([320, 320]);
    let rim = host.take(&shot).unwrap();
    let world = &mut host.session.state.game.world;
    for name in ["model", "tile"] {
        let entity = world.find(name).unwrap();
        world.get_mut::<TerrainLook>(entity).unwrap().bank.as_mut().unwrap().level = 0.2;
    }
    let bed = host.take(&shot).unwrap();
    for x in [95, 225] {
        let edge = pixel(&rim, x, 50);
        let under = pixel(&bed, x, 50);
        assert!(edge[0] > under[0].saturating_add(12), "glint at {x}: {edge:?} {under:?}");
        // The edge of the water in Z is farther away than either change in height.
        let a = pixel(&rim, x, 287);
        let b = pixel(&bed, x, 287);
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 2), "outside at {x}: {a:?} {b:?}");
    }
}

#[test]
fn wet_to_dry_matches_across_a_model_seam_and_relief_never_moves_collision() {
    let (_folder, mut host) = fixture(&[]);
    step(&mut host, 1);
    let shot = Shot::new([320, 320]);
    let flat = host.take(&shot).unwrap();
    keep(&flat, "bank-flat");
    assert_eq!(faults(&host), Vec::<String>::new());
    for x in [100, 220] {
        let [r, _, b] = pixel(&flat, x, 50);
        assert!(b.saturating_sub(r) > 50, "shore at {x}: {r} {b}");
        let [r, _, b] = pixel(&flat, x, 285);
        assert!(r.saturating_sub(b) > 50, "dry ground at {x}: {r} {b}");
    }
    for y in 50..285 {
        let (left, right) = (pixel(&flat, 157, y), pixel(&flat, 162, y));
        assert!(left.iter().zip(right).all(|(a, b)| a.abs_diff(b) < 7), "seam at row {y}: {left:?} {right:?}");
    }
    let raise = |host: &mut Host<Parts>, height: &str| {
        let state = &mut host.session.state.game;
        for (name, x) in [("tile", -1.), ("model", 1.)] {
            let entity = state.world.find(name).unwrap();
            let hit = state.physics.ray(Vec3::new(x, 3., 0.5), Vec3::DOWN, 5., &Filter::default()).unwrap();
            assert_eq!(hit.entity, entity);
            assert!(hit.point.y.abs() < 0.001);
            state.world.get_mut::<TerrainLook>(entity).unwrap().shore.height = Some(height.to_owned());
        }
    };
    raise(&mut host, "high.png");
    let raised = host.take(&shot).unwrap();
    keep(&raised, "bank-raised");
    for x in [100, 220] {
        let before = pixel(&flat, x, 183);
        let after = pixel(&raised, x, 183);
        assert!(
            after[2].saturating_sub(before[2]) > 15,
            "the higher grains come through on both sides: {before:?} {after:?}"
        );
    }
    raise(&mut host, "low.png");
    let returned = host.take(&shot).unwrap();
    assert_eq!(differ(&flat, &returned), 0);
    // Crossing a piece boundary, then seeing it from the far side at a grazing angle.
    for (i, z) in [3.5, 3., 2.5, 2., -2.5].into_iter().enumerate() {
        let sight = Sight::Free { eye: Vec3::new(0., 0.6, z), target: Vec3::new(0., 0., 0.5), fov: 55. };
        let picture = host.take(&Shot { sight, grain: false, ..Shot::new([320, 180]) }).unwrap();
        keep(&picture, &format!("bank-pan-{i}"));
        for y in 82..106 {
            let (left, right) = (pixel(&picture, 157, y), pixel(&picture, 162, y));
            assert!(left.iter().zip(right).all(|(a, b)| a.abs_diff(b) < 8), "at z={z}, row {y}: {left:?} {right:?}");
        }
    }
    // With no opt-in, the model keeps its own material and the terrain keeps its ordinary shader.
    let world = &mut host.session.state.game.world;
    for name in ["tile", "model"] {
        let entity = world.find(name).unwrap();
        world.get_mut::<TerrainLook>(entity).unwrap().bank = None;
    }
    let original = host.take(&shot).unwrap();
    keep(&original, "bank-off");
    assert!(differ(&flat, &original) > 30_000);
    assert!(pixel(&original, 157, 50)[2].abs_diff(pixel(&original, 162, 50)[2]) > 40);
    assert_eq!(faults(&host), Vec::<String>::new());
}

#[test]
fn only_a_model_that_asks_for_vertex_paint_interpolates_it_across_the_triangles() {
    // The red channel paints a path from nothing at the rim to full at the middle vertex.
    let mut colors = [[0, 0, 0, 255]; 5];
    colors[4][0] = 255;
    let (_folder, mut host) = fixture(&colors);
    step(&mut host, 1);
    let shot = Shot::new([320, 320]);
    let paint = |host: &mut Host<Parts>, active| {
        let world = &mut host.session.state.game.world;
        for name in ["tile", "model"] {
            let entity = world.find(name).unwrap();
            let look = world.get_mut::<TerrainLook>(entity).unwrap();
            look.path = look.shore.clone();
            let bank = look.bank.as_mut().unwrap();
            bank.level = -4.;
            bank.vertex_paint = active;
        }
        host.take(&shot).unwrap()
    };
    let off = paint(&mut host, false);
    let on = paint(&mut host, true);
    keep(&on, "bank-painted");
    let samples = |picture: &Pixels| [165, 201, 241].map(|x| pixel(picture, x, 177));
    let plain = samples(&off);
    assert!(plain.iter().all(|[r, _, b]| r.saturating_sub(*b) > 50), "{plain:?}");
    let [rim, middle, center] = samples(&on);
    assert!(rim[0] > middle[0] && middle[0] > center[0]);
    assert!(rim[2] < middle[2] && middle[2] < center[2]);
    assert!(center[2].saturating_sub(center[0]) > 50, "{center:?}");
    assert_eq!(faults(&host), Vec::<String>::new());
}

#[test]
fn misplaced_or_empty_maps_explain_what_to_change() {
    let bad = "mesh_tint = { texture = 'baked.png', center = [0, 0], size = [8, 0] }";
    let value = agentengine_core::table::parse("scene.toml", bad).unwrap();
    let fault = agentengine_reflect::parse::<TerrainLook>(&value).unwrap_err();
    assert!(fault.cause.contains("mesh_tint/size") && fault.fix.contains("[8, 16]"));
    let (_folder, mut host) = fixture(&[]);
    let world = &mut host.session.state.game.world;
    let tile = world.find("tile").unwrap();
    let look = world.get_mut::<TerrainLook>(tile).unwrap();
    look.mesh_tint =
        Some(crate::land::MeshTint { texture: "low.png".into(), center: Vec2::ZERO, size: Vec2::splat(2.) });
    let faults = crate::materials::problems(world, &host.session.state.base.library);
    assert!(faults.iter().any(|f| f.cause.contains("tile") && f.fix.contains("terrain_look.bank")));
}

#[test]
fn a_tint_covers_one_world_rectangle_and_leaves_the_rest_of_the_mesh_intact() {
    let (_folder, mut host) = fixture(&[]);
    step(&mut host, 1);
    let shot = Shot::new([320, 320]);
    let before = host.take(&shot).unwrap();
    let model = host.session.state.game.world.find("model").unwrap();
    let draw = |host: &mut Host<Parts>, texture: &str, center| {
        let world = &mut host.session.state.game.world;
        let look = world.get_mut::<TerrainLook>(model).unwrap();
        look.mesh_tint = Some(crate::land::MeshTint { texture: texture.into(), center, size: Vec2::splat(1.5) });
        host.take(&shot).unwrap()
    };
    let center = Vec2::new(1.8, 0.);
    let dark = draw(&mut host, "low.png", center);
    let sum = |picture: &Pixels| pixel(picture, 241, 177).into_iter().map(u16::from).sum::<u16>();
    assert!(sum(&before) > sum(&dark) + 35, "{} and {}", sum(&before), sum(&dark));
    assert_eq!(pixel(&before, 241, 55), pixel(&dark, 241, 55));
    assert_eq!(pixel(&before, 85, 177), pixel(&dark, 85, 177));
    let moved = draw(&mut host, "low.png", Vec2::new(1.8, -2.3));
    assert_eq!(sum(&before), sum(&moved));
    assert_ne!(pixel(&before, 241, 55), pixel(&moved, 241, 55));
    let clean = draw(&mut host, "high.png", center);
    assert_eq!(before.rgba, clean.rgba);
    assert!(faults(&host).is_empty());
}

#[test]
fn a_painted_bank_uses_vertex_alpha_for_ambient_occlusion_and_stays_solid() {
    let mut colors = [[0, 0, 0, 255]; 5];
    colors[4][3] = 0;
    let (_folder, mut host) = fixture(&colors);
    step(&mut host, 1);
    let shot = Shot::new([320, 320]);
    let before = host.take(&shot).unwrap();
    let world = &mut host.session.state.game.world;
    let model = world.find("model").unwrap();
    world.get_mut::<TerrainLook>(model).unwrap().bank.as_mut().unwrap().vertex_paint = true;
    let after = host.take(&shot).unwrap();
    let sum = |picture: &Pixels| pixel(picture, 241, 177).into_iter().map(u16::from).sum::<u16>();
    assert!(sum(&before) > sum(&after) + 10, "{} and {}", sum(&before), sum(&after));
    assert_eq!(pixel(&before, 85, 177), pixel(&after, 85, 177));
    assert_eq!(after.rgba[4 * (177 * 320 + 241) + 3], 255);
    assert!(faults(&host).is_empty());
}

#[test]
fn the_path_in_the_guide_stays_clear_between_the_stones() {
    let guide = include_str!("../../../land/Bank.md").split("```toml").nth(1).unwrap().split("```").next().unwrap();
    let (_folder, mut host) = game(&format!("{guide}\n[entities.sky]\nsky = {{ mood = \"day\", glow = 0 }}\n"));
    step(&mut host, 1);
    assert_eq!(faults(&host), Vec::<String>::new());
    let state = &host.session.state;
    let bank = state.game.world.find("bank").unwrap();
    let look = state.game.world.get::<TerrainLook>(bank).unwrap();
    let files = &state.base.library;
    let grounds = files.land().grounds(&state.game.world, files);
    let ground = grounds.of(bank).unwrap();
    for i in 0..=16 {
        let eye = Vec3::new(2.5, 3., 6.).lerp(Vec3::new(3.8, 3., 3.), f64::from(i) / 16.);
        let foot = ground.sample(eye, look).unwrap();
        let hit = state.game.physics.ray(eye, Vec3::DOWN, 5., &Filter::default()).unwrap();
        assert!(foot.path > 0.6);
        assert!((hit.point.y - foot.surface.at.y).abs() < 0.005);
    }
    for (name, eye, target) in [
        ("bank-inlet", Vec3::new(-5.8, 0.85, 2.4), Vec3::new(-4.1, -0.2, 0.)),
        ("bank-reverse", Vec3::new(-3.2, 0.55, -1.), Vec3::new(-4.3, -0.28, 0.9)),
        ("bank-path", Vec3::new(2.5, 1.4, 6.), Vec3::new(3.6, -0.3, 2.)),
    ] {
        let sight = Sight::Free { eye, target, fov: 58. };
        let image = host.take(&Shot { sight, grain: false, ..Shot::new([640, 360]) }).unwrap();
        keep(&image, name);
    }
    assert_eq!(faults(&host), Vec::<String>::new());
}
