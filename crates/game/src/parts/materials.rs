//! Materials with a name, on things, on figures and on land.
use super::*;
use crate::{Layer, LayerBy};
use agentengine_core::Tick;
use agentengine_land::TerrainLook;

#[test]
fn the_alpha_of_a_film_travels_with_its_flow_and_can_stop() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(
        root,
        "scenes/main.toml",
        r##"
[entities.sky]
sky = { mood = "day", glow = 0, shadows = false, fog = 0, sun = [57, 40] }
[entities.eye]
at = [0, 4, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 2
[entities.floor]
mesh.plane.size = [3, 3]
material = { finish = "unshaded", color = "#192734" }
[entities.veil]
at = [0, 2, 0]
transform.rotation = [63, 0, 0]
mesh.plane.size = [2, 3.5]
material = { finish = "film", texture = "stripes.png", flow = [0, 1], tile = 1 }
"##,
    );
    // The only variation in the picture is in its alpha.
    let rgba = (0..1024).flat_map(|i| [205, 218, 223, if i < 512 { 0 } else { 255 }]).collect();
    Pixels { width: 32, height: 32, rgba }.write_png(root.join("assets/stripes.png")).unwrap();
    let mut host = host(root);
    let film = host.session.state.game.world.find("veil").unwrap();
    let shot = Shot::new([128, 128]);
    step(&mut host, 1);
    let a = host.take(&shot).unwrap();
    assert_eq!(host.composer.stage.shaders_of(film), ["film"]);
    step(&mut host, 20);
    let b = host.take(&shot).unwrap();
    assert!(a.mismatches(&b).unwrap() > 3200);
    host.session.state.game.world.get_mut::<Material>(film).unwrap().flow = agentengine_core::Vec2::ZERO;
    step(&mut host, 1);
    let stopped = host.take(&shot).unwrap();
    step(&mut host, 20);
    assert_eq!(stopped.mismatches(&host.take(&shot).unwrap()).unwrap(), 0);
    // Cut breaks up the clear portions of a film without changing its
    // pipeline or discarding the opaque streams. Zero restores the sheet.
    host.session.state.game.world.get_mut::<Material>(film).unwrap().cut = 0.6;
    step(&mut host, 1);
    let broken = host.take(&shot).unwrap();
    assert_eq!(host.composer.stage.shaders_of(film), ["film"]);
    assert!(stopped.mismatches(&broken).unwrap() > 1500);
    host.session.state.game.world.get_mut::<Material>(film).unwrap().cut = 0.;
    step(&mut host, 1);
    assert_eq!(stopped.mismatches(&host.take(&shot).unwrap()).unwrap(), 0);
    // A clear texel still catches the light. Fading the film itself must
    // leave no rim on the floor, even seen at a glancing angle.
    let material = host.session.state.game.world.get_mut::<Material>(film).unwrap();
    material.color = material.color.with_alpha(0.);
    step(&mut host, 1);
    let faded = host.take(&shot).unwrap();
    assert!(stopped.mismatches(&faded).unwrap() > 3000);
    assert!(broken.mismatches(&faded).unwrap() > 1500);
    host.session.state.game.world.remove::<Mesh>(film);
    step(&mut host, 1);
    assert_eq!(faded.mismatches(&host.take(&shot).unwrap()).unwrap(), 0);
    assert!(told(&mut host).is_empty());
}

#[test]
fn recorded_shadow_settings_keep_the_old_detail_encoding() {
    use crate::look::{Detail, ShadowQuality, Sky};
    use agentengine_reflect::{Reflect, state_hash};

    let old = Sky::default();
    assert_eq!(old.shadow_quality, ShadowQuality::Original);
    assert!(old.to_save().get("shadow_quality").is_none());
    for (choice, earlier) in [
        (ShadowQuality::Low, Detail::Low),
        (ShadowQuality::Medium, Detail::Medium),
        (ShadowQuality::High, Detail::High),
    ] {
        assert_eq!(state_hash(&choice), state_hash(&earlier));
        let sky = Sky { shadow_quality: choice, ..Sky::default() };
        assert_eq!(sky.to_save()["shadow_quality"], earlier.to_save());
        assert_ne!(state_hash(&sky), state_hash(&old));
    }
}

#[test]
fn soft_shadow_sampling_changes_at_runtime_and_restores_the_default() {
    use crate::look::{ShadowQuality, Sky};
    let folder = tempfile::tempdir().unwrap();
    write(
        folder.path(),
        "scenes/main.toml",
        r#"
[entities.sky]
sky = { mood = "day", glow = 0, shadows = true, sun = [57, 40], shadow_distance = 18 }
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 7
[entities.floor]
mesh.plane.size = [8, 8]
[entities.box]
at = [0, 2.3, 0]
mesh.box.size = [1.25, 0.3, 1.25]
"#,
    );
    let mut host = host(folder.path());
    let sky = host.session.state.game.world.find("sky").unwrap();
    let shot = Shot::new([256, 256]);
    step(&mut host, 1);
    let original = host.take(&shot).unwrap().rgba;
    let mut take = |quality| {
        host.session.state.game.world.get_mut::<Sky>(sky).unwrap().shadow_quality = quality;
        step(&mut host, 1);
        host.take(&shot).unwrap().rgba
    };
    let low = take(ShadowQuality::Low);
    let medium = take(ShadowQuality::Medium);
    let high = take(ShadowQuality::High);
    assert!(high != low && high != medium && medium != low);
    assert!(take(ShadowQuality::Original) == original);
}

const SCENE: &str = "\
[entities.sky]
sky = { mood = \"studio\", glow = 0 }
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 4
[entities.floor]
mesh.plane.size = [4, 4]
material = \"brick\"
";

fn png(root: &Path, file: &str, color: [u8; 3]) {
    let [r, g, b] = color;
    let folder = root.join("assets");
    std::fs::create_dir_all(&folder).unwrap();
    let picture = Pixels { width: 8, height: 8, rgba: [r, g, b, 255].repeat(64) };
    picture.write_png(folder.join(file)).unwrap();
}
#[test]
fn a_meadow_takes_the_new_color_of_its_ground_after_a_file_edit() {
    let folder = tempfile::tempdir().unwrap();
    let file = "ground.png";
    png(folder.path(), file, [215, 20, 6]);
    let library = crate::library::Library::new(folder.path().into());
    let first = library.mean(file);
    assert!(first.r > first.g);
    assert_eq!(library.mean(file), first);
    png(folder.path(), file, [6, 215, 20]);
    library.reload();
    let next = library.mean(file);
    assert!(next.g > next.r);
    assert_eq!(library.mean(file), crate::materials::mean(file, &library));
}

fn told(host: &mut Host<Parts>) -> Vec<String> {
    host.reload().iter().map(|fault| format!("{}: {} ({})", fault.file, fault.cause, fault.fix)).collect()
}
fn middle(host: &mut Host<Parts>) -> [u8; 3] {
    let picture = host.take(&Shot::new([64, 64])).unwrap();
    picture.rgba[(32 * 64 + 32) * 4..][..3].try_into().unwrap()
}
fn is(what: &str, [r, g, b]: [u8; 3]) -> bool {
    match what {
        "red" => r > 150 && g < 90 && b < 90,
        "green" => g > 130 && r < 110 && b < 110,
        _ => b > 150 && g < 120 && r < 90,
    }
}

#[test]
fn a_name_stands_for_a_whole_material() {
    agentengine_testkit::at_night!();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    png(root, "red.png", [220, 40, 40]);
    write(root, "materials/brick.toml", "texture = \"red.png\"\ntile = 2\nroughness = 0.9\nvary = \"tone\"\n");
    write(root, "materials/moss.toml", "color = \"#20c020\"\nroughness = 1\n");
    write(root, "materials/old/brick.toml", "like = \"brick\"\nover = { like = \"moss\", amount = 1 }\n");
    write(root, "scenes/main.toml", SCENE);
    let mut host = host(root);
    assert_eq!(told(&mut host), Vec::<String>::new());
    // The picture is not multiplied with the usual color, which is not quite white.
    let red = middle(&mut host);
    assert!(is("red", red), "{red:?}");

    // The state has the name alone.
    let world = &mut host.session.state.game.world;
    let floor = world.find("floor").unwrap();
    assert_eq!(*world.get::<Material>(floor).unwrap(), Material::like("brick"));
    world.insert(floor, Material::like("old/brick"));
    assert!(is("green", middle(&mut host)), "moss on top of it");
    // What is said beside the name counts, and the rest comes from the file.
    let blue = Material { color: Color::rgb(0.1, 0.1, 1.), texture: Some("checker".into()), ..Material::like("moss") };
    let whole = host.session.state.base.library.materials().whole(&blue).into_owned();
    assert_eq!((whole.color, whole.roughness, &whole.like), (blue.color, 1., &None));
    let layer = Layer { like: Some("brick".into()), by: LayerBy::Low, roughness: 0.2, ..Layer::default() };
    let own = Material { over: Some(layer), ..Material::default() };
    let whole = host.session.state.base.library.materials().whole(&own).into_owned();
    let over = whole.over.unwrap();
    assert_eq!((over.by, over.tile, over.roughness, over.texture), (LayerBy::Low, 2., 0.2, Some("red.png".into())));
    assert_eq!((whole.tile, whole.texture), (1., None));

    // A changed file is seen in the running game, and one with a mistake leaves the last good one.
    host.session.state.game.world.insert(floor, Material::like("moss"));
    write(root, "materials/moss.toml", "color = \"#1030ff\"\n");
    host.reload();
    assert!(is("blue", middle(&mut host)));
    write(root, "materials/moss.toml", "colour = \"#ff0000\"\n");
    let faults = told(&mut host);
    assert!(faults.iter().any(|text| text.contains("moss.toml") && text.contains("`color`")), "{faults:?}");
    assert!(is("blue", middle(&mut host)));
}

#[test]
fn what_is_wrong_with_a_name_is_told_with_a_way_out() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(root, "materials/brick.toml", "tile = 2\n");
    write(root, "materials/a.toml", "like = \"b\"\n");
    write(root, "materials/b.toml", "over = \"a\"\n");
    write(root, "materials/c.toml", "like = \"stone\"\ntile = 1\n");
    write(root, "scenes/main.toml", SCENE.replace("\"brick\"", "\"brik\""));
    let mut host = host(root);
    let faults = told(&mut host);
    for (cause, fix) in [
        ("`floor`/material: there is no material `brik`", "`brick`"),
        ("like each other: ", "by itself"),
        ("c.toml: `tile` is 1.0 as usual", r#"reset = ["tile"]"#),
    ] {
        assert!(faults.iter().any(|text| text.contains(cause) && text.contains(fix)), "{cause}: {faults:#?}");
    }
    // It is told without a picture too, and once.
    (0..90).for_each(|_| host.session.step());
    let log = host.session.log(Tick(0));
    assert_eq!(log.iter().filter(|(_, line)| line.to_string().contains("`brik`")).count(), 1, "{log:?}");
    let [r, g, b] = middle(&mut host);
    assert!(r > 200 && g < 40 && b > 150, "nobody can miss it: {:?}", [r, g, b]);

    let about = |about: &str| crate::describe::describe::<Parts>(&host.session.state.base, about).unwrap();
    assert!(about("assets").contains("Materials: a, b, brick"), "{}", about("assets"));
    assert!(about("brick").contains("assets/materials/brick.toml") && about("material").contains("assets/materials"));
    // The file in the text is right.
    let text = about("materials");
    let lines = text.lines().filter_map(|line| line.strip_prefix("    ")).take_while(|line| !line.is_empty());
    let file = lines.take(6).collect::<Vec<_>>().join("\n");
    assert!(crate::library::read::<Material>("oak.toml", &file).is_ok(), "{file}");
}

#[test]
fn named_reset_chooses_defaults_even_through_other_files() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let brick = r##"
color = "#a04021"
texture = "checker"
normal = "grid"
orm = "dots"
tile = 3
roughness = 0.43
wet = 0.7
waterline = { level = 1.5, size = [8, 3] }
weather = "damp"
shadow = false
over = { amount = 0.7 }
"##;
    write(root, "materials/brick.toml", brick);
    let dry = "like = 'brick'\nreset = ['tile', 'wet', 'waterline', 'weather', 'shadow', 'normal', 'orm', 'over']\ntile = 1\nshadow = true\n";
    write(root, "materials/dry.toml", dry);
    write(root, "materials/plain.toml", "like = 'dry'\n");
    let cap = "like = 'dry'\nover = { like = 'brick', reset = ['tile', 'roughness', 'normal', 'color'] }\n";
    write(root, "materials/cap.toml", cap);
    let library = crate::library::Library::new(root.into());
    let get = |name| library.materials().whole(&Material::like(name)).into_owned();
    assert_eq!(crate::materials::mistakes(&library), Vec::<Fault>::new());
    let plain = get("plain");
    assert_eq!(get("brick").waterline.unwrap().level, 1.5);
    assert!(plain.waterline.is_none());
    assert_eq!(get("brick").weather, Some(crate::Weathering::Damp));
    assert!(plain.weather.is_none());
    assert_eq!((plain.tile, plain.wet, plain.shadow), (1., 0., true));
    assert_eq!((plain.texture.as_deref(), plain.roughness), (Some("checker"), 0.43));
    assert!(plain.like.is_none() && plain.reset.is_none());
    assert!(plain.normal.is_none() && plain.orm.is_none() && plain.over.is_none());
    let over = get("cap").over.unwrap();
    assert_eq!((over.tile, over.roughness, over.color), (1., 0.9, Color::WHITE));
    assert_eq!((over.texture.as_deref(), over.normal), (Some("checker"), None));
    assert!(over.like.is_none() && over.reset.is_none());

    // A misspelled field keeps the last good file, also for its descendants.
    write(root, "materials/dry.toml", "like = 'brick'\nreset = ['tilee']\n");
    library.reload();
    assert!(crate::materials::mistakes(&library).iter().any(|fault| fault.fix.contains("`tile`")));
    assert_eq!(get("plain"), plain);
}

#[test]
fn named_reset_survives_save_and_can_be_removed_on_reload() {
    use agentengine_reflect::{load, save, state_hash};
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(root, "materials/brick.toml", "tile = 3\n");
    write(root, "materials/moss.toml", "tile = 2\n");
    let scene = |look| write(root, "scenes/main.toml", SCENE.replace("\"brick\"", look));
    let before = "{ like = 'brick', over = { like = 'moss' } }";
    scene(before);
    let mut session = Session::<Parts>::new(1, None, root.into()).unwrap();
    let floor = session.state.game.world.find("floor").unwrap();
    let own = |session: &Session<Parts>| session.state.game.world.get::<Material>(floor).unwrap().clone();
    let library = session.state.base.library.clone();
    let tiles = |look: &Material| {
        let all = library.materials().whole(look).into_owned();
        (all.tile, all.over.unwrap().tile)
    };
    let old = own(&session);
    // The hash of this material and layer before either had a reset field.
    assert_eq!(state_hash(&old), 0x3b5b_1672_9954_997b);
    assert_eq!(tiles(&old), (3., 2.));
    scene("{ like = 'brick', reset = ['tile'], over = { like = 'moss', reset = ['tile'] } }");
    session.reload_scenes().unwrap();
    let changed = own(&session);
    let (loaded, notes) = load::<Material>(&save(&changed)).unwrap();
    assert!(notes.is_empty());
    assert_ne!(state_hash(&changed), state_hash(&old));
    assert_eq!(loaded, changed);
    assert_eq!(tiles(&loaded), (1., 1.));
    assert_eq!(tiles(&Material { tile: 4., ..loaded }), (4., 1.));
    scene(before);
    session.reload_scenes().unwrap();
    assert_eq!(own(&session), old);
    assert_eq!(tiles(&own(&session)), (3., 2.));
}

#[test]
fn named_reset_reports_the_exact_fix_and_checks_names_on_writes() {
    use agentengine_reflect::parse;
    for (input, advice) in [
        (json!({"like":"stone", "tile":1}), r#"reset = ["tile"]"#),
        (json!({"like":"stone", "reset":["wet"], "tile":1}), r#"reset = ["wet", "tile"]"#),
        (json!({"reset":["tile"]}), "`like`"),
        (json!({"over":{"reset":["tile"]}}), "`like`"),
        (json!({"like":"stone", "reset":["tilee"]}), "`tile`"),
        (json!({"over":{"like":"stone", "reset":["norml"]}}), "`normal`"),
    ] {
        let fault = parse::<Material>(&input).unwrap_err();
        assert!(fault.fix.contains(advice), "{input}: {fault:?}");
    }
    let invalid = json!({"over":{"like":"stone", "reset":["wet"]}});
    assert!(parse::<Material>(&invalid).unwrap_err().cause.contains("`wet`"));
    let mut own = Material::like("stone");
    agentengine_reflect::write(&mut own, "reset", r#"["tile"]"#).unwrap();
    let old = own.clone();
    let fault = agentengine_reflect::write(&mut own, "reset", r#"["tilee"]"#).unwrap_err();
    assert!(fault.fix.contains("`tile`"), "{fault:?}");
    assert_eq!(own, old);
}

#[test]
fn land_and_figures_take_a_name_too() {
    agentengine_testkit::at_night!();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    png(root, "red.png", [220, 40, 40]);
    write(root, "materials/clay.toml", "texture = \"red.png\"\ntile = 3\nvary = \"turn\"\n");
    let land = "[entities.land]\nterrain = { size = [16, 16], kind = \"flat\", height = 1 }\nterrain_look = { ground = \"clay\" }\n";
    write(root, "scenes/main.toml", SCENE.split("[entities.floor]").next().unwrap().to_owned() + land);
    let mut host = host(root);
    assert_eq!(told(&mut host), Vec::<String>::new());
    let red = middle(&mut host);
    assert!(is("red", red), "{red:?}");
    let library = host.session.state.base.library.clone();
    let look =
        TerrainLook { ground: agentengine_land::Layer { size: Some(5.), ..like("clay") }, ..TerrainLook::default() };
    let [ground, path, ..] = crate::materials::of_terrain(&look, &library).layers();
    assert_eq!((ground.size, ground.texture.as_deref()), (5., Some("red.png")));
    assert!(ground.color == Color::WHITE && ground.second != ground.color && path.texture.is_none());

    let world = &mut host.session.state.game.world;
    let somebody = world.spawn("somebody");
    let model = Animator { model: "mannequin".into(), ..Animator::default() };
    world.with(somebody, model).with(somebody, Transform::at(Vec3::new(0., 1., 0.)));
    world.insert(somebody, Material::like("clay"));
    host.session.step();
    assert!(is("red", middle(&mut host)));
}
fn like(name: &str) -> agentengine_land::Layer {
    agentengine_land::Layer { like: Some(name.into()), ..Default::default() }
}

#[test]
fn a_bank_gets_the_maps_of_its_material_and_can_change_them() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let library = crate::library::Library::new(root.into());
    let stone = r#"
texture = "stone.png"
normal = "bumps.png"
height = "relief.png"
orm = "surface.png"
tile = 1.5
normal_strength = 0.45
wet = 0.2
"#;
    write(root, "materials/stone.toml", stone);
    write(root, "materials/worn.toml", "like = \"stone\"\nroughness = 0.3\n");
    let mut look = TerrainLook { ground: like("stone"), shore: like("worn"), ..TerrainLook::default() };
    let plain = crate::materials::of_terrain(&look, &library);
    assert_eq!(
        (plain.ground.height, plain.ground.orm, plain.ground.normal_strength, plain.ground.wet),
        (None, None, None, None)
    );

    look.bank = Some(Default::default());
    look.shore.height = Some("flat.png".into());
    look.shore.normal_strength = Some(0.);
    look.shore.wet = Some(0.);
    let [ground, _, shore, ..] = crate::materials::of_terrain(&look, &library).layers();
    assert_eq!((ground.texture.as_deref(), ground.normal.as_deref()), (Some("stone.png"), Some("bumps.png")));
    assert_eq!((ground.height.as_deref(), ground.orm.as_deref()), (Some("relief.png"), Some("surface.png")));
    assert_eq!((ground.size, ground.normal_strength, ground.wet, ground.roughness), (1.5, 0.45, 0.2, 0.6));
    assert_eq!((shore.height.as_deref(), shore.orm.as_deref()), (Some("flat.png"), Some("surface.png")));
    assert_eq!((shore.normal_strength, shore.wet, shore.roughness), (0., 0., 0.3));
}

#[test]
fn a_cutout_keeps_its_light_and_coverage_after_reload_and_packing() {
    use crate::library::{Library, Origin};
    use agentengine_assets::{Assets, Format, Texture, write_pack};
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(root, "assets.toml", "[[texture]]\nfiles = ['blade.png']\ncompress = 'color'\n");
    write(root, "materials/blade.toml", "texture = 'blade.png'\ncut = 0.5\nthrough = 0.4\ntile = 3\n");
    write(root, "materials/tip.toml", "like = 'blade'\nthrough = 0.7\n");
    let rgba = (0..64).flat_map(|i| [68, 120, 44, if i % 8 < 4 { 0 } else { 255 }]).collect();
    Pixels { width: 8, height: 8, rgba }.write_png(root.join("assets/blade.png")).unwrap();
    let library = Library::new(root.into());
    let tip = |library: &Library| library.materials().whole(&Material::like("tip")).into_owned();
    assert_eq!((tip(&library).through, tip(&library).tile), (0.7, 3.));
    write(root, "materials/tip.toml", "like = 'blade'\nthrough = 0.25\nreset = ['tile']\n");
    library.reload();
    let live = tip(&library);
    assert_eq!((live.cut, live.through, live.tile), (0.5, 0.25, 1.));
    let map = library.find::<Texture>("blade.png").unwrap().1;
    assert_eq!((map.format, map.levels), (Format::Bc7, 4));
    assert!(map.rgba(0, 3)[3].abs_diff(128) <= 1);
    let package = root.join("assets.pack");
    write_pack(&root.join(".x/assets"), &package).unwrap();
    let packed = Library::from_origin(root.join("empty"), Origin::Cooked(Some(Assets::open(package).unwrap())));
    assert_eq!(tip(&packed), live);
    assert_eq!(packed.find::<Texture>("blade.png").unwrap().1, map);
}

#[test]
fn ridges_in_the_shadow_of_a_wall_do_not_borrow_light_from_back_faces() {
    use crate::look::{ShadowQuality, Sky};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    // Opposing normals cross the terminator inside a 2 by 2 pixel quad.
    let ridge = |i: usize| if (i + i / 128).is_multiple_of(2) { [207, 204, 190, 255] } else { [48, 51, 190, 255] };
    let pixels = Pixels { width: 128, height: 128, rgba: (0..128 * 128).flat_map(ridge).collect() };
    write(
        path,
        "scenes/main.toml",
        r##"
[entities.sky]
sky = { mood = "day", ambient = 0.06, sun_energy = 4, glow = 0, shadows = true, sun = [20, 90], shadow_distance = 15, smoothing = "none" }
[entities.eye]
at = [0, 5, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 3.95
[entities.floor]
mesh.plane.size = [4, 4]
material = { color = "#dfdfdf", normal = "grooves.png", tile = 4, roughness = 1.0 }
[entities.wall]
at = [[2.25, 1.3, 0], [-2.25, 1.3, 0]]
mesh.box.size = [0.3, 3, 8]
"##,
    );
    pixels.write_png(path.join("assets/grooves.png")).unwrap();
    let mut host = host(path);
    let sky = host.session.state.game.world.find("sky").unwrap();
    let mut capture = |energy, shadows, quality| {
        let sun = host.session.state.game.world.get_mut::<Sky>(sky).unwrap();
        sun.sun_energy = energy;
        sun.shadows = shadows;
        sun.shadow_quality = quality;
        step(&mut host, 1);
        let shot = host.take(&Shot::new([128, 128])).unwrap();
        let light = shot.rgba.chunks_exact(4).map(|p| u64::from(p[1])).sum::<u64>();
        light as f64 / (128. * 128.)
    };
    let original = capture(4., true, ShadowQuality::Original);
    let unlit = capture(0., true, ShadowQuality::Original);
    let lit = capture(4., false, ShadowQuality::Original);
    assert!(lit > unlit + 35., "{lit} {unlit}");
    for detail in [ShadowQuality::Low, ShadowQuality::Medium, ShadowQuality::High] {
        let shade = capture(4., true, detail);
        assert!(shade < unlit + 5. && shade < original, "{lit} {original} {shade} {unlit}");
    }
    assert_eq!(capture(4., true, ShadowQuality::Original), original);
}

#[test]
fn weather_follows_the_surface_and_the_nearest_water_and_can_be_removed() {
    use crate::Weathering::{Damp, Dust, Moss, Off, Wear};
    use crate::{Hidden, Water};
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(root, "materials/stone.toml", "color = '#81796c'\n");
    write(root, "scenes/main.toml", SCENE.replace("brick", "stone"));
    let mut host = host(root);
    let world = &mut host.session.state.game.world;
    let floor = world.find("floor").unwrap();
    let sky = world.find("sky").unwrap();
    let shot = Shot::new([96, 96]);
    let clear = host.take(&shot).unwrap();
    assert_eq!(host.composer.stage.shaders_of(floor), ["soft"]);
    // The change of sky may happen on a frame where the mesh isn't visited.
    let world = &mut host.session.state.game.world;
    world.with(floor, Hidden);
    world.get_mut::<Sky>(sky).unwrap().weathering = Some(true);
    host.take(&shot).unwrap();
    host.session.state.game.world.remove::<Hidden>(floor);
    let inferred = host.take(&shot).unwrap();
    assert!(differ(&inferred, &clear) > 800);
    // A reset keeps the grain of a stone aligned even though the sky still gives it moss.
    let state = &host.session.state;
    let climate = crate::materials::Weather::default().climate(&state.game.world, &host.session.places, 1., true);
    let turns = |own: &Material| climate.on(floor, Vec3::ZERO, Some(own), None, &state.base.library).unwrap().stone;
    let mut stone = Material::like("stone");
    assert!(turns(&stone));
    stone.reset = Some(vec![crate::MaterialField::Vary]);
    assert!(!turns(&stone));
    let mut take = |weather, automatic| {
        let world = &mut host.session.state.game.world;
        world.get_mut::<Material>(floor).unwrap().weather = weather;
        world.get_mut::<Sky>(sky).unwrap().weathering = automatic;
        host.take(&shot).unwrap()
    };
    assert_eq!(differ(&take(Some(Off), Some(true)), &clear), 0);
    let explicit = take(Some(Moss), Some(false));
    for kind in [Wear, Dust, Damp] {
        let coated = take(Some(kind), None);
        assert!(differ(&coated, &clear) > 200 && differ(&coated, &explicit) > 200);
    }
    assert_eq!(differ(&take(Some(Moss), None), &explicit), 0);
    let world = &mut host.session.state.game.world;
    let water = world.spawn("water");
    world
        .with(water, Water { size: Vec2::splat(4.), ..Water::default() })
        .with(water, Transform::at(Vec3::new(0., -0.3, 0.)));
    let damp = host.take(&shot).unwrap();
    assert!(differ(&explicit, &damp) > 1800);
    host.session.state.game.world.get_mut::<Transform>(water).unwrap().position.x = 12.;
    assert_eq!(differ(&host.take(&shot).unwrap(), &explicit), 0);
    assert!(faults(&host).is_empty(), "{:?}", faults(&host));
}
