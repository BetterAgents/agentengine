//! What of a scene throws light on the rest, and what only takes it.
use super::*;
use crate::host::Host;
use crate::picture::{Pixels, Shot};
use crate::{Camera, Flash, Game, Light, Material, Mesh, Mood, Sky, Start, Step};
use agentengine_animation::Animator;
use agentengine_core::Result;
use agentengine_reflect::json;
use agentengine_world::Transform;

#[derive(Clone, Reflect)]
struct House {
    world: World,
    /// A picture over all of it.
    page: String,
}
impl Game for House {
    const NAME: &str = "house";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let world = if start.scene.is_some() { start.load("")? } else { start.world() };
        Ok(Self { world, page: String::new() })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut crate::Frame) {
        if !self.page.is_empty() {
            let page = agentengine_canvas::Image::new(self.page.as_str(), 320, 180);
            let all = agentengine_core::Rect2::new(Vec2::ZERO, frame.size);
            frame.canvas.draw_texture_rect(&page, all, false, Color::WHITE, false);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}
fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::at(Vec3::new(x, y, z))
}
/// A closed room with a lamp and a camera in it, and a box that stands there.
fn house(root: &Path) -> Host<House> {
    let mut host = Host::new(crate::session::Session::<House>::new(1, None, root.into()).unwrap());
    let world = &mut host.session.state.game.world;
    let mut put = |name: &str, size: [f32; 3], place: Transform| {
        let one = world.spawn(name);
        world
            .with(one, Mesh::cuboid(size[0], size[1], size[2]))
            .with(one, Material::color(Color::WHITE))
            .with(one, place);
    };
    put("floor", [6.4, 0.2, 4.4], at(0., -0.1, 0.));
    put("roof", [6.4, 0.2, 4.4], at(0., 3.1, 0.));
    put("back", [6.4, 3., 0.2], at(0., 1.5, -2.1));
    put("front", [6.4, 3., 0.2], at(0., 1.5, 2.1));
    put("left", [0.2, 3., 4.], at(-3.1, 1.5, 0.));
    put("right", [0.2, 3., 4.], at(3.1, 1.5, 0.));
    put("box", [0.6, 0.6, 0.6], at(-1., 0.3, 0.));
    let [sky, eye, lamp, probes] = ["sky", "eye", "lamp", "probes"].map(|name| world.spawn(name));
    world.with(sky, Sky::new(Mood::Day));
    world.with(eye, Camera::default()).with(eye, at(2.6, 1.6, 1.6).look_at(Vec3::new(-1., 0.8, 0.)));
    world.with(lamp, Light::lamp(Color::WHITE, 2., 8.)).with(lamp, at(1., 2.5, 0.));
    world.with(probes, Probes { size: Vec3::new(6.4, 3.4, 4.4), spacing: 1. }).with(probes, at(0., 1.5, 0.));
    host
}
fn entity(host: &Host<House>, name: &str) -> Entity {
    host.session.state.game.world.find(name).unwrap()
}
fn take(host: &mut Host<House>) -> Pixels {
    host.take(&Shot::new([320, 180])).unwrap()
}
fn bakes(host: &mut Host<House>) -> u64 {
    host.painter().unwrap().probes().unwrap().bakes
}

fn keep(image: &Pixels, name: &str) {
    if let Some(folder) = std::env::var_os("AGENTENGINE_PROBE_PICTURES") {
        image.write_png(Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn a_moving_box_keeps_one_bake_and_both_overlays_see_its_new_place() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let panel = entity(&host, "box");
    let world = &mut host.session.state.game.world;
    world.with(panel, crate::BlocksLight { size: Some(Vec3::splat(0.6)), color: Some(Color::rgb(0.9, 0.1, 0.1)) });
    let first = take(&mut host);
    keep(&first, "blocker-before");
    let report = host.painter().unwrap().drawn();
    assert_eq!(report["blockers"]["boxes"], 1);
    assert_eq!(report["blockers"]["updates"], 1);
    assert_eq!(report["blockers"]["rays_per_probe"], 1536);
    assert_eq!(report["blockers"]["bounce_rays_per_probe"], 1536);
    let mut shot = Shot::new([320, 180]);
    shot.overlays.push("blockers".into());
    let overlay = host.take(&shot).unwrap();
    assert!(first.rgba != overlay.rgba);
    keep(&overlay, "blockers");
    assert_eq!(host.painter().unwrap().drawn()["blockers"]["rays"], 0);
    host.session.state.game.world.with(panel, at(0.2, 0.3, -0.3));
    shot.overlays = vec!["probes".into()];
    let probes = host.take(&shot).unwrap();
    keep(&probes, "moving-probes");
    let after = take(&mut host);
    keep(&after, "blocker-after");
    assert!(after.rgba != probes.rgba && after.rgba != first.rgba);
    let report = host.painter().unwrap().drawn();
    assert_eq!(report["blockers"]["updates"], 2);
    assert_eq!(report["blockers"]["changed"], false);
    assert_eq!(bakes(&mut host), 1);
    host.session.state.game.world.with(panel, crate::Hidden);
    take(&mut host);
    assert!(host.painter().unwrap().drawn()["blockers"].is_null());
    assert_eq!(bakes(&mut host), 1);
    host.session.state.game.world.remove::<crate::Hidden>(panel);
    assert!(take(&mut host).rgba == after.rgba);
    assert_eq!(bakes(&mut host), 1);
}

#[test]
fn a_moving_parent_keeps_its_child_out_of_the_bake_in_both_cameras() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let child = entity(&host, "box");
    let world = &mut host.session.state.game.world;
    let panel = world.spawn("panel");
    let start = at(-1., 0.6, 0.);
    world.with(panel, start).with(panel, crate::BlocksLight { size: Some(Vec3::new(0.3, 1.2, 1.5)), color: None });
    world.attach(child, Some(panel)).unwrap();
    world.with(child, Transform::default()).with(child, Mesh::cuboid(0.3, 1.2, 1.5));
    host.session.state.game.page = "camera:eye".into();
    let mut light_at = |place, expected| {
        host.session.state.game.world.with(panel, place);
        take(&mut host);
        let report = host.painter().unwrap().probes().unwrap();
        assert_eq!((report.bakes, report.blockers, report.updates), (1, 1, expected));
        report.probes.into_iter().map(|p| p.light).collect::<Vec<_>>()
    };
    let a = light_at(start, 1);
    let end = at(0.4, 0.6, 0.2).turned(Vec3::UP, 45.);
    let b = light_at(end, 2);
    assert_ne!(a, b);
    assert_eq!(light_at(end, 2), b);
    assert_eq!(light_at(start, 3), a);
    assert_eq!(current(root.path()).len(), 1);
}

#[test]
fn a_suggested_grid_brings_the_color_of_a_red_wall_to_a_white_one() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let [eye, red, lamp, sky, grid] = ["eye", "left", "lamp", "sky", "probes"].map(|name| entity(&host, name));
    let world = &mut host.session.state.game.world;
    world.remove::<Probes>(grid);
    world.with(red, Material::color(Color::rgb(0.9, 0.03, 0.03)));
    world.with(eye, at(-1.8, 1.5, -0.2));
    world.with(lamp, Light::lamp(Color::WHITE, 0.6, 8.)).with(lamp, at(-2.3, 2.2, -0.3));
    world.with(
        sky,
        Sky {
            ambient_color: Some(Color::WHITE),
            sun_energy: 0.,
            shadows: false,
            glow: Some(0.),
            contrast: Some(1.),
            vignette: Some(0.),
            fog: Some(0.),
            ..Sky::new(Mood::Day)
        },
    );
    // The middle of the picture shows only the white wall.
    let ambient = take(&mut host);
    keep(&ambient, "ambient");
    let preview = host.probe_verb(&json!({"samples": [[0., 1.5, 0.]]})).unwrap();
    let files = agentengine_scene::Scenes::from_texts([("scenes/light.toml", preview["toml"].as_str().unwrap())]);
    files.load(&mut host.session.state.game.world, "light").unwrap();
    let baked = take(&mut host);
    keep(&baked, "baked");
    host.session.state.game.world.get_mut::<Sky>(sky).unwrap().occlusion = 1.;
    let contact = take(&mut host);
    keep(&contact, "with_occlusion");
    assert_eq!(bakes(&mut host), 1);
    let center = |image: &Pixels| {
        let at = 4 * (90 * 320 + 160);
        i32::from(image.rgba[at]) - i32::from(image.rgba[at + 2])
    };
    assert!(center(&ambient).abs() < 5, "{}", center(&ambient));
    for image in [baked, contact] {
        assert!(center(&image) > 8, "{}", center(&image));
    }
}

#[test]
fn only_what_stands_still_throws_light() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let first = take(&mut host);
    assert_eq!(bakes(&mut host), 1);
    let [eye, wall, lamp, own] = ["eye", "back", "lamp", "box"].map(|name| entity(&host, name));
    let world = &mut host.session.state.game.world;
    // A figure comes in, a wall flashes, the camera looks elsewhere and the lamp flickers.
    let one = world.spawn("person");
    world.with(one, Animator::with_graph("mannequin", "person")).with(one, at(0.6, 0., 0.));
    world.with(wall, Flash::default());
    world.with(eye, at(-2.6, 1.6, 1.6).look_at(Vec3::new(1., 0.8, 0.)));
    world.with(lamp, Light::lamp(Color::rgb(1., 0.5, 0.2), 1., 8.));
    let other = take(&mut host);
    assert!(other.mismatches(&first).unwrap() > 1000);
    assert_eq!(bakes(&mut host), 1);
    // What moves is no part of it, and what stands still is.
    let world = &mut host.session.state.game.world;
    world.with(own, Movable);
    take(&mut host);
    assert_eq!(bakes(&mut host), 2);
    for i in 0..3 {
        host.session.state.game.world.with(own, at(-1., 0.3, i as f32 * 0.3));
        take(&mut host);
    }
    assert_eq!(bakes(&mut host), 2);
    host.session.state.game.world.with(wall, Material::color(Color::rgb(0.8, 0.1, 0.1)));
    take(&mut host);
    assert_eq!(bakes(&mut host), 3);
}

#[test]
fn wind_and_a_walker_between_boxes_keep_one_bake() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let eye = entity(&host, "eye");
    let world = &mut host.session.state.game.world;
    let [second, leaf, actor] = ["other", "leaf", "walker"].map(|name| world.spawn(name));
    world.with(second, Probes { size: Vec3::splat(3.), spacing: 1. }).with(second, at(9., 1.5, 0.));
    world.with(leaf, Mesh::cuboid(0.5, 1., 0.05)).with(leaf, at(1., 0.5, 1.)).with(leaf, crate::Sway::default());
    world.with(actor, Mesh::ball(0.3)).with(actor, Movable);
    for x in [0., 5., 9., 0.] {
        let world = &mut host.session.state.game.world;
        world.with(actor, at(x, 1., 0.));
        world.with(eye, at(x, 1.6, 1.5).look_at(Vec3::new(x, 1., 0.)));
        host.step();
        let image = take(&mut host);
        keep(&image, &format!("walk-{}", host.session.tick.0));
        let report = host.painter().unwrap().probes().unwrap();
        assert_eq!((report.bakes, report.probes.len()), (1, 72 + 27));
    }
    assert_eq!(current(root.path()).len(), 1);
}

#[test]
fn the_next_start_has_the_light_from_a_file_and_the_same_picture() {
    let root = tempfile::tempdir().unwrap();
    let first = take(&mut house(root.path()));
    assert_eq!(current(root.path()).len(), 1);
    let mut again = house(root.path());
    assert_eq!(take(&mut again).mismatches(&first).unwrap(), 0);
    assert_eq!(bakes(&mut again), 0);
    let line = again.painter().unwrap().drawn()["probes"].as_str().unwrap().to_owned();
    assert!(line.starts_with("72 probes with the light of 2 lamps") && line.contains(".x/probes"), "{line}");
}

#[test]
fn whoever_moves_without_the_mark_is_named() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let mut told = |name: &str, moves: bool| -> Vec<String> {
        let own = entity(&host, name);
        let mut told = Vec::new();
        for i in 0..6 {
            let world = &mut host.session.state.game.world;
            world.with(own, at(-1., 2., i as f32 * 0.1));
            if moves {
                world.with(own, Movable);
            }
            told.extend(host.compose(&Shot::new([320, 180])).unwrap().faults.iter().map(|fault| fault.to_string()));
        }
        told
    };
    for name in ["box", "lamp"] {
        let line = told(name, false).pop().unwrap_or_default();
        assert!(line.contains(&format!("`{name}` changes")) && line.contains("movable = {}"), "{name}: {line}");
        assert_eq!(told(name, true), [""; 0]);
    }
}

#[test]
fn a_box_that_does_not_fit_says_what_does() {
    let (mut world, mut faults) = (World::new(), Vec::new());
    let one = world.spawn("cellar");
    for (size, spacing, wanted) in [
        (Vec3::splat(100.), 1., "a `spacing` of 5.3 metres fits"),
        (Vec3::splat(100.), 0.001, "a `spacing` of 5.3 metres fits"),
        (Vec3::new(4., 0., 4.), 1., "`spacing` above 0"),
        (Vec3::splat(4.), 0., "`spacing` above 0"),
        (Vec3::new(f32::NAN, 1., 1.), 1., "`spacing` above 0"),
        (Vec3::new(600., 1., 1.), 1., "a wider spacing"),
    ] {
        world.with(one, Probes { size, spacing });
        let grids = wanted_of(&world, &mut faults);
        let told = faults.pop().map(|fault| fault.to_string()).unwrap_or_default();
        assert!(grids == 0 && told.contains("`cellar`") && told.contains(wanted), "{told}");
    }
    world.with(one, Probes::default());
    assert_eq!((wanted_of(&world, &mut faults), faults.len()), (1, 0));
}
fn wanted_of(world: &World, faults: &mut Vec<Fault>) -> usize {
    wanted(world, &Places::default(), 1., faults).map_or(0, |all| all.grids.len())
}

#[test]
fn suggested_grids_round_trip_as_scene_entities_without_touching_the_world() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let existing = entity(&host, "probes");
    let world = &mut host.session.state.game.world;
    world.remove::<Probes>(existing);
    world.spawn("light_grid_1");
    let before = host.session.hash();
    let args = json!({"samples": [[0, 1.5, 0], [1, 1.5, 1], [8, 1.5, 0]], "ms_per_probe": 0.75});
    let preview = host.probe_verb(&args).unwrap();
    assert_eq!(host.session.hash(), before);
    assert_eq!(preview, host.probe_verb(&args).unwrap());
    assert_eq!(preview["probes"], 72, "{preview}");
    assert_eq!(preview["bake_faces"], 432);
    assert_eq!(preview["estimated_bake_ms"], 54.);
    assert!(preview["gpu_bytes"].as_u64().unwrap() > 72 * 6 * 16 * 16 * 2);
    assert_eq!(preview["grids"][0]["entity"], "light_grid_2");
    assert_eq!(preview["grids"][0]["count"], json!([6, 3, 4]));
    for i in 0..2 {
        assert!(preview["coverage"][i]["visible"].as_u64().unwrap() > 0, "{preview}");
    }
    assert_eq!(preview["coverage"][2]["sheltered"], false);
    assert!(preview["coverage"][2]["grid"].is_null());
    assert!(current(root.path()).is_empty());

    let folder = root.path().join("assets/scenes");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("room.toml"), preview["toml"].as_str().unwrap()).unwrap();
    let play = crate::Play::<House>::in_folder(root.path(), 1, Some("room")).unwrap();
    let next = play.suggest_probes(&[Vec3::new(0., 1.5, 0.)], 72).unwrap();
    assert_eq!(next["gpu_bytes"], preview["gpu_bytes"]);
    assert_eq!(next["grids"][0]["existing"], true);
    assert!(next["estimated_bake_ms"].is_null());
    assert_eq!(next["toml"], "");
}

#[test]
fn a_roof_only_shelters_the_level_below_and_a_thin_wall_is_named() {
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let roof = world.spawn("deck");
    world.with(roof, Mesh::cuboid(6., 0.2, 6.)).with(roof, at(0., 1., 0.));
    let wall = world.spawn("panel");
    world.with(wall, Mesh::cuboid(0.16, 3., 4.)).with(wall, at(1., 0., 0.).turned(Vec3::UP, 45.));
    let route = [Vec3::ZERO, Vec3::UP, Vec3::UP * 2.];
    let preview = play.suggest_probes(&route, 64).unwrap();
    assert_eq!(preview["coverage"][0]["sheltered"], true, "{preview}");
    assert_eq!(preview["coverage"][1]["inside"], "deck");
    assert_eq!(preview["coverage"][1]["visible"], 0);
    assert_eq!(preview["coverage"][2]["sheltered"], false);
    assert!(preview["warnings"].to_string().contains("`panel` may leak"), "{preview}");
    assert!(preview["probes"].as_u64().unwrap() <= 64);
    let small = play.suggest_probes(&route, 1).unwrap();
    assert_eq!(small["probes"], 0, "{small}");
    assert_eq!(small["gpu_bytes"], 0);
    assert!(small["warnings"].to_string().contains("sheltered sample 0"));
    for mesh in [Mesh::plane(6., 6.), Mesh::cuboid(6., 0.0005, 6.)] {
        play.game_mut().world.with(roof, mesh);
        let sheet = play.suggest_probes(&route[..1], 64).unwrap();
        assert!(sheet["warnings"].to_string().contains("`deck` may leak"), "{sheet}");
    }
}

#[test]
fn a_hidden_probe_only_counts_against_the_budget() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let existing = entity(&host, "probes");
    let world = &mut host.session.state.game.world;
    let divider = world.spawn("divider");
    world.with(divider, Mesh::cuboid(0.3, 3., 4.)).with(divider, at(0., 1.5, 0.));
    world.with(existing, Probes { size: Vec3::splat(4.), spacing: 5. }).with(existing, at(-0.5, 1.5, 0.));
    let args = json!({"samples": [[-0.2,1.5,0], [0.2,1.5,0]], "budget": 1});
    let preview = host.probe_verb(&args).unwrap();
    assert_eq!(preview["coverage"][0]["visible"], 1, "{preview}");
    assert_eq!(preview["coverage"][1]["visible"], 0);
    assert_eq!(preview["toml"], "");
    host.session.state.game.world.with(existing, at(0., 1.5, 0.));
    let inside = host.probe_verb(&args).unwrap();
    assert_eq!(inside["grids"][0]["inside"], 1, "{inside}");
    assert!(inside["warnings"].to_string().contains("divider"));
}

#[test]
fn a_long_walk_stops_at_the_grid_limit_even_if_there_are_probes_left() {
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let mut route = Vec::new();
    for i in 0..17 {
        let roof = world.spawn(&format!("roof_{i}"));
        let x = (i * 10) as f32;
        world.with(roof, Mesh::cuboid(4., 0.3, 4.)).with(roof, at(x, 2., 0.));
        route.push(Vec3::new(x, 0., 0.));
    }
    let preview = play.suggest_probes(&route, 8192).unwrap();
    assert_eq!(preview["grids"].as_array().unwrap().len(), 16);
    assert_eq!(preview["coverage"][16]["visible"], 0);
    assert!(preview["warnings"].to_string().contains("All 16 grids"));
}

#[test]
fn suggestions_skip_moving_families_wind_and_glass() {
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let [parent, child, leaves, glass] = ["parent", "child", "leaves", "glass"].map(|name| world.spawn(name));
    for one in [child, leaves, glass] {
        world.with(one, Mesh::cuboid(4., 0.2, 4.)).with(one, at(0., 2., 0.));
    }
    world.with(parent, Movable);
    world.attach(child, Some(parent)).unwrap();
    world.with(leaves, crate::Sway::default());
    world.with(glass, Material { finish: crate::Finish::Glass, ..Material::default() });
    let before = play.suggest_probes(&[Vec3::ZERO], 512).unwrap();
    assert_eq!(before["probes"], 0, "{before}");
    play.game_mut().world.remove::<Movable>(parent);
    let after = play.suggest_probes(&[Vec3::ZERO], 512).unwrap();
    assert!(after["probes"].as_u64().unwrap() > 0);
}

#[test]
fn malformed_samples_and_impossible_budgets_give_a_fix() {
    let root = tempfile::tempdir().unwrap();
    let host = house(root.path());
    for args in [
        json!({"samples":[]}),
        json!({"samples":[[0,1]]}),
        json!({"samples":[[0,1,0]], "budget":0}),
        json!({"samples":[[0,1,0]], "budget":-1}),
        json!({"samples":[[0,1,0]], "budget":1.5}),
        json!({"samples":[[0,1,0]], "budget":71}),
        json!({"samples":[[0,1,0]], "budget":8193}),
        json!({"samples":[[0,1,0]], "ms_per_probe":-1.0}),
        json!({"sampels":[[0,1,0]]}),
    ] {
        assert!(!host.probe_verb(&args).unwrap_err().fix.is_empty(), "{args}");
    }
    let play = crate::Play::from_session(host.session);
    assert!(play.suggest_probes(&[Vec3::INF], 512).is_err());
    assert!(play.suggest_probes(&[Vec3::ZERO; 257], 512).is_err());
}

#[test]
fn a_walk_between_shelters_keeps_the_open_air_and_the_ground_separate() {
    use agentengine_land::{Landform, Terrain};
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let land = world.spawn("ground");
    let flat = Terrain { size: Vec2::splat(32.), kind: Landform::Flat, height: 0., ..Terrain::default() };
    world.with(land, flat).with(land, at(0., -0.5, 0.));
    for (name, x) in [("left", -8.), ("right", 8.)] {
        let roof = world.spawn(name);
        world.with(roof, Mesh::cuboid(5., 0.4, 5.)).with(roof, at(x, 2.5, 0.));
    }
    let route = [Vec3::LEFT * 8., Vec3::ZERO, Vec3::RIGHT * 8., Vec3::DOWN];
    let preview = play.suggest_probes(&route, 160).unwrap();
    assert_eq!(preview["grids"].as_array().unwrap().len(), 2, "{preview}");
    assert_eq!(preview["coverage"][0]["grid"], "light_grid_1");
    assert!(preview["coverage"][1]["grid"].is_null());
    assert_eq!(preview["coverage"][2]["grid"], "light_grid_2");
    assert_eq!(preview["coverage"][3]["inside"], "ground");
    assert_eq!(preview["grids"][0]["inside"], 0);
    let y = preview["grids"][0]["at"][1].as_f64().unwrap();
    assert!((y - 0.9).abs() < 0.01, "{preview}");
}

#[test]
fn the_overlay_shows_each_point_in_its_light() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let plain = take(&mut host);
    let shot = Shot { overlays: vec!["probes".to_owned()], ..Shot::new([320, 180]) };
    let shown = host.take(&shot).unwrap();
    assert!(shown.mismatches(&plain).unwrap() > 300);
    assert_eq!(take(&mut host).mismatches(&plain).unwrap(), 0);
}

/// A picture on its own begins a new scene when a group of equal things comes or goes. Its nodes count from the start again.
#[test]
fn a_new_shape_and_one_that_is_gone_have_their_own_light() {
    agentengine_testkit::at_night!();
    let root = tempfile::tempdir().unwrap();
    let edits: [fn(&mut World, Entity); 3] = [
        |world, own| _ = world.with(own, Mesh::cuboid(1.8, 1.4, 1.2)),
        |world, own| _ = world.with(own, Mesh::ball(0.7)),
        |world, own| _ = world.despawn(own),
    ];
    let mut host = house(root.path());
    for name in ["box", "left"] {
        for edit in edits {
            let own = entity(&host, name);
            edit(&mut host.session.state.game.world, own);
            let now = take(&mut host);
            let other = tempfile::tempdir().unwrap();
            let mut fresh = house(other.path());
            fresh.session.state.game.world = host.session.state.game.world.clone();
            assert_eq!(take(&mut fresh).mismatches(&now).unwrap(), 0, "{name}");
        }
    }
}

#[test]
fn a_second_camera_sees_nothing_twice() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let wall = entity(&host, "back");
    // The probes do not see that it flashes.
    host.session.state.game.world.with(wall, Flash::new(Color::rgb(1., 0., 0.), 8));
    let plain = take(&mut host);
    host.session.state.game.page = "camera:eye".into();
    let through = take(&mut host);
    let far = |a: &[u8], b: &[u8]| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 24);
    let others = plain.rgba.chunks(4).zip(through.rgba.chunks(4)).filter(|(a, b)| far(a, b)).count();
    assert!(others < 600, "{others} pixels");
}

#[test]
fn a_world_without_probes_has_none_of_the_one_before() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    take(&mut host);
    let own = entity(&host, "probes");
    host.session.state.game.world.remove::<Probes>(own);
    let plain = take(&mut host);
    assert!(host.painter().unwrap().probes().is_none() && host.painter().unwrap().drawn()["probes"].is_null());
    let shot = Shot { overlays: vec!["probes".to_owned()], ..Shot::new([320, 180]) };
    assert_eq!(host.take(&shot).unwrap().mismatches(&plain).unwrap(), 0);
    let faults = host.compose(&shot).unwrap().faults;
    assert!(faults.iter().any(|fault| fault.fix.contains("describe probes")), "{faults:?}");
}

#[test]
fn a_box_that_moves_is_named_and_a_lamp_far_from_it_is_not() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    for (name, x, wanted) in [("lamp", 60., ""), ("probes", 0., "an entity that stands still")] {
        let own = entity(&host, name);
        let mut told = String::new();
        for i in 0..6 {
            host.session.state.game.world.with(own, at(x, 1.5, i as f32 * 0.1));
            let faults = host.compose(&Shot::new([320, 180])).unwrap().faults;
            told = faults.iter().map(ToString::to_string).collect();
        }
        assert!(told.contains(wanted) && told.is_empty() == wanted.is_empty(), "{name}: {told}");
    }
}

#[test]
fn players_get_the_light_of_what_is_there_now() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("assets/scenes");
    std::fs::create_dir_all(&folder).unwrap();
    for (name, probes) in [("cellar", "{ spacing = 1 }"), ("mill", "{ spacing = 2 }"), ("field", "")] {
        let own = if probes.is_empty() { String::new() } else { format!("probes = {probes}\n") };
        std::fs::write(folder.join(format!("{name}.toml")), format!("[entities.light]\n{own}")).unwrap();
    }
    let base = Base::open::<House>(root.path()).unwrap();
    let lit = scenes(&base);
    let without_light = || -> Vec<&str> {
        let files = current(root.path());
        lit.iter().filter(|(_, boxes)| !has_light(boxes, &files)).map(|(scene, _)| scene.as_str()).collect()
    };
    assert_eq!(without_light(), ["cellar", "mill"]);

    let store = Kept::new(root.path());
    let grid = |spacing| ProbeGrid { center: Vec3::ZERO, size: Probes::default().size, spacing };
    let boxes = |spacing| render::Probes { grids: vec![grid(spacing)], layers: LAYER, above: 1.14, below: 0.3 }.name();
    let (cellar, mill) = (boxes(1.), boxes(2.));
    // So many seconds ago.
    let touch = |file: &Path, ago: u64| {
        let file = std::fs::File::options().create(true).append(true).open(file).unwrap();
        file.set_modified(SystemTime::now() - std::time::Duration::from_secs(ago)).unwrap();
    };
    let edit = |name: &str, ago| touch(&root.path().join("assets").join(name), ago);
    let used = |name: &str, ago| {
        store.save(name, b"light");
        touch(&store.file(name).unwrap(), ago);
    };
    let names = || -> Vec<String> {
        current(root.path()).iter().map(|file| file.file_stem().unwrap().to_string_lossy().into_owned()).collect()
    };
    ["cellar", "mill", "field"].iter().for_each(|name| edit(&format!("scenes/{name}.toml"), 5000));
    // The house in the cellar was built in many steps. That does not push the other one out.
    used(&format!("{mill}-1"), 9000);
    (0..30).for_each(|i| used(&format!("{cellar}-{i}"), 8000 - i));
    assert_eq!(files(&below(root.path())).len(), 5);
    assert_eq!(names(), [format!("{cellar}-29"), format!("{mill}-1")]);
    assert_eq!(without_light(), [""; 0]);
    // The door is open and shut, after the last edit.
    used(&format!("{cellar}-shut"), 4000);
    used(&format!("{cellar}-open"), 3900);
    let both = [format!("{cellar}-open"), format!("{cellar}-shut"), format!("{mill}-1")];
    assert_eq!(names(), both);
    // What nobody sees does not make them old.
    ["icon.png", "step.ogg", ".DS_Store"].iter().for_each(|name| edit(name, 3000));
    assert_eq!(names(), both);
    // Three doors have eight ways to be open or shut.
    (0..8).for_each(|i| used(&format!("{cellar}-door{i}"), 2000 - i));
    assert_eq!(names().iter().filter(|name| name.contains("door")).count(), 8);
    // Before the next edit there is a limit too, and it is not the other scene that goes.
    (0..60).for_each(|i| used(&format!("{cellar}-wall{i}"), 1000 - i));
    assert!(files(&below(root.path())).len() == FILES && names().contains(&format!("{mill}-1")));
    edit("wall.png", 500);
    used(&format!("{cellar}-new"), 100);
    assert_eq!(files(&below(root.path())).len(), SAME + 1);
    assert_eq!(names(), [format!("{cellar}-new"), format!("{mill}-1")]);
}

/// Somebody has changed the code since the last picture, so that light is of other walls.
#[test]
fn an_export_has_the_light_of_the_walls_that_are_there() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("assets/scenes")).unwrap();
    let cellar = "[entities.light]\nprobes = { spacing = 4 }\n[entities.wall]\nmesh.box.size = [4, 3, 0.2]\n\
                  material.color = \"red\"\n[entities.eye]\nat = [0, 1, 5]\ncamera = {}\n";
    std::fs::write(root.path().join("assets/scenes/cellar.toml"), cellar).unwrap();
    let base = Base::open::<House>(root.path()).unwrap();
    let lit = scenes(&base);
    let old = format!("{}-old", lit[0].1);
    Kept::new(root.path()).save(&old, b"light");
    std::thread::sleep(std::time::Duration::from_millis(20));
    let lost = ("nowhere".to_owned(), String::new());
    let undrawn = crate::export::light::<House>(&base, vec![lost, lit[0].clone()]);
    assert!(undrawn.len() == 1 && undrawn[0].0 == "nowhere", "{undrawn:?}");
    let newest = &current(root.path())[0];
    assert!(boxes_of(newest) == lit[0].1 && newest.file_stem().unwrap().to_string_lossy() != old, "{newest:?}");
}

#[test]
fn an_export_bakes_the_textures_in_the_pack_even_if_the_source_changes() -> Result<()> {
    agentengine_testkit::at_night!();
    use crate::export;
    use crate::session::Session;
    let root = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    std::fs::create_dir_all(assets.join("scenes"))?;
    std::fs::write(assets.join("assets.toml"), "[[texture]]\nfiles = ['tile.svg']\ncompress = 'small'")?;
    let tile = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="red"/></svg>"#;
    std::fs::write(assets.join("tile.svg"), tile)?;
    std::fs::write(
        assets.join("scenes/cellar.toml"),
        "[entities.light]\nprobes = { spacing = 4 }\n[entities.wall]\nmesh.box.size = [4, 3, 0.2]\n\
         material.texture = 'tile.svg'\n[entities.eye]\nat = [0, 1, 5]\ncamera = {}\n",
    )?;
    let source = Base::open::<House>(root.path())?;
    let pack = export::pack::<House>(&source, out.path(), true)?.unwrap();
    // Even on a card that takes BC7 in both cases, these two textures have different keys.
    std::fs::write(assets.join("tile.svg"), tile.replace("red", "blue"))?;
    let baked = export::cooked::<House>(root.path(), &pack)?;
    let planned = scenes(&baked);
    assert_eq!(planned.len(), 1);
    assert!(export::light::<House>(&baked, planned).is_empty());
    assert_eq!(current(root.path()).len(), 1);

    let packed = export::cooked::<House>(root.path(), &pack)?;
    let session = Session::from_base(
        1,
        Some("cellar"),
        Default::default(),
        crate::Settings::of::<House>(),
        packed,
        crate::files::Files::none(),
        vec![],
    )?;
    let mut player = Host::<House>::new(session);
    take(&mut player);
    assert_eq!(bakes(&mut player), 0);
    let mut editor = Host::new(Session::<House>::new(1, Some("cellar"), root.path().into())?);
    take(&mut editor);
    assert_eq!(bakes(&mut editor), 1);
    Ok(())
}

#[test]
fn a_wood_on_the_floor_keeps_the_same_walkable_area() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::new(crate::session::Session::<House>::new(1, None, root.path().into()).unwrap());
    let world = &mut host.session.state.game.world;
    let [floor, sky, eye] = ["floor", "sky", "eye"].map(|name| world.spawn(name));
    world.with(floor, Mesh::plane(8., 8.)).with(floor, at(0., 0., 0.));
    world.with(sky, Sky { bounce: Some(true), ..Sky::new(Mood::Day) });
    world.with(eye, Camera::default()).with(eye, at(0., 1., 4.));
    let bare = host.probe_verb(&json!({})).unwrap();
    assert_eq!(bare["grids"][0]["size"][0], 8.);
    let trees = agentengine_land::Scatter { natural: Some(true), density: 10., ..Default::default() };
    host.session.state.game.world.with(floor, trees);
    let planted = host.probe_verb(&json!({})).unwrap();
    assert_eq!(bare["grids"], planted["grids"]);
}

#[cfg(feature = "remote")]
#[test]
fn the_small_print_reports_its_bytes_and_warns_once_when_unpacked() -> Result<()> {
    use agentengine_assets::{Assets, Format, Root, Texture, TextureTarget, cook_for};
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    std::fs::create_dir_all(assets.join("scenes"))?;
    let recipe = include_str!("../../../../docs/recipes/small-images.md");
    let print = &recipe[recipe.find("<svg ").unwrap()..recipe.find("</svg>").unwrap() + 6];
    let settings = recipe.split_once("[[texture]]").unwrap().1;
    let (rule, scene) = settings.split_once("# In `assets/scenes/main.toml`:").unwrap();
    std::fs::write(assets.join("print.svg"), print)?;
    std::fs::write(assets.join("assets.toml"), format!("[[texture]]{rule}"))?;
    std::fs::write(assets.join("scenes/main.toml"), scene.split_once("```").unwrap().0)?;

    let cooked = root.path().join("cooked");
    let roots = [Root::new("", assets)];
    for (target, format, top, total) in [
        (TextureTarget::DESKTOP, Format::Rgba8, 2_250_000, 2_998_156),
        (TextureTarget { bc: false, astc: true }, Format::Astc6, 250_000, 335_376),
    ] {
        let report = cook_for(&roots, &cooked, target)?;
        assert!(report.faults.is_empty(), "{:?}", report.faults);
        let image = Assets::open(&cooked)?.get::<Texture>("print.svg")?;
        assert_eq!((image.format, image.level(0, 0).len(), image.data().len()), (format, top, total));
    }

    let session = crate::session::Session::from_base(
        1,
        Some("main"),
        Default::default(),
        crate::Settings::of::<House>(),
        crate::export::cooked::<House>(root.path(), &cooked)?,
        crate::files::Files::none(),
        vec![],
    )?;
    let mut host = Host::<House>::new(session);
    let mut gpu = agentengine_gpu::Gpu::headless()?;
    gpu.features.remove(wgpu::Features::TEXTURE_COMPRESSION_ASTC);
    host.open(gpu)?;
    let mut shot = Shot::new([640, 360]);
    keep(&host.take(&shot)?, "print");
    shot.overlays.push("textures".into());
    keep(&host.take(&shot)?, "textures");
    let drawn = host.painter()?.drawn();
    assert_eq!(drawn["astc"]["stored_bytes"], 335_376);
    assert_eq!(drawn["astc"]["resident_bytes"], 2_998_156);
    assert!(drawn["astc"]["fault"].to_string().contains("assets.toml"));
    let mut marks = crate::Marks::default();
    crate::overlays::draw(
        "textures",
        &host.session.state.game.world,
        &host.session.places,
        0.,
        &host.composer.stage,
        &mut marks,
    );
    assert_eq!(marks.labels.len(), 1);
    assert_eq!(marks.labels[0].1, "ASTC 6x6  750x750  335376 B");
    let log = host.session.log(agentengine_core::Tick(0));
    let messages = log.iter().filter(|(_, event)| event["text"].to_string().contains("ASTC")).collect::<Vec<_>>();
    assert_eq!(messages.len(), 1, "{log:?}");
    assert_eq!(messages[0].1["level"], "warn");
    assert!(messages[0].1["text"].to_string().contains("assets.toml"));
    Ok(())
}

#[test]
fn an_export_finds_the_same_automatic_grid_as_a_picture() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("assets/scenes");
    std::fs::create_dir_all(&folder).unwrap();
    let field = "[entities.sky]\nsky = { bounce = true }\n[entities.floor]\nmesh.plane.size = [8, 8]\n\
                 [entities.eye]\nat = [0, 1, 4]\ncamera = {}\n";
    std::fs::write(folder.join("field.toml"), field).unwrap();
    let base = Base::open::<House>(root.path()).unwrap();
    let planned = scenes(&base);
    assert_eq!(planned.len(), 1);
    assert!(crate::export::light::<House>(&base, planned.clone()).is_empty());
    assert!(has_light(&planned[0].1, &current(root.path())));
}

#[test]
fn a_roof_at_the_shoulder_counts_only_on_this_side_of_a_wall() {
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let roof = world.spawn("awning");
    world.with(roof, Mesh::cuboid(4., 0.3, 4.)).with(roof, at(2.25, 2., 0.));
    let before = play.suggest_probes(&[Vec3::ZERO], 128).unwrap();
    assert_eq!(before["coverage"][0]["shelter_at"], json!([0.5, 0., 0.]), "{before}");
    assert!(before["coverage"][0]["visible"].as_u64().unwrap() > 0);
    let world = &mut play.game_mut().world;
    let wall = world.spawn("partition");
    world.with(wall, Mesh::cuboid(0.1, 4., 4.)).with(wall, at(0.15, 0., 0.));
    let after = play.suggest_probes(&[Vec3::ZERO], 128).unwrap();
    assert_eq!(after["coverage"][0]["sheltered"], false, "{after}");
    assert_eq!(after["probes"], 0);
}

#[test]
fn even_a_tight_budget_leaves_room_for_a_later_shelter() {
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    for (name, x) in [("first", -8.), ("second", 8.)] {
        let roof = world.spawn(name);
        world.with(roof, Mesh::cuboid(5., 0.4, 5.)).with(roof, at(x, 2., 0.));
    }
    let preview = play.suggest_probes(&[Vec3::LEFT * 8., Vec3::RIGHT * 8.], 40).unwrap();
    assert_eq!(preview["grids"].as_array().unwrap().len(), 2, "{preview}");
    assert!(preview["probes"].as_u64().unwrap() <= 40);
    for sample in preview["coverage"].as_array().unwrap() {
        assert!(sample["visible"].as_u64().unwrap() > 0);
    }
}

#[test]
fn a_coarser_grid_can_avoid_a_solid_without_hiding_the_walk() {
    let root = tempfile::tempdir().unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let roof = world.spawn("roof");
    let block = world.spawn("block");
    world.with(roof, Mesh::cuboid(6., 0.4, 6.)).with(roof, at(0., 1.8, 0.));
    world.with(block, Mesh::cube(0.4)).with(block, at(1., 0.1, 1.));
    let preview = play.suggest_probes(&[Vec3::ZERO], 128).unwrap();
    let grid = &preview["grids"][0];
    assert_eq!(grid["spacing"], 1.25, "{preview}");
    assert_eq!(grid["inside"], 0);
    assert!(preview["coverage"][0]["visible"].as_u64().unwrap() > 0);
}

#[test]
fn a_cutout_shelters_the_walk_only_where_it_has_leaves() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("assets")).unwrap();
    let rgba: Vec<_> = (0..256).flat_map(|i| [0, 255, 0, if i % 16 < 8 { 0 } else { 255 }]).collect();
    Pixels { width: 16, height: 16, rgba }.write_png(root.path().join("assets/leaves.png")).unwrap();
    let mut play = crate::Play::<House>::in_folder(root.path(), 1, None).unwrap();
    let world = &mut play.game_mut().world;
    let crown = world.spawn("crown");
    let leaf = Material { cut: 0.5, tile: 8., texture: Some("leaves.png".into()), ..Default::default() };
    world
        .with(crown, Mesh::plane(8., 8.))
        .with(crown, at(0., 6., 0.))
        .with(crown, leaf)
        .with(crown, crate::Sway::default());
    let preview = play.suggest_probes(&[Vec3::LEFT * 2., Vec3::RIGHT * 2.], 160).unwrap();
    assert_ne!(preview["coverage"][0]["sheltered"], preview["coverage"][1]["sheltered"], "{preview}");
    assert!(preview["warnings"].as_array().unwrap().is_empty(), "{preview}");
}

#[test]
fn automatic_lamps_follow_the_eye_and_exposure_and_restore_the_authored_light() {
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    host.without_card();
    let [sky, lamp, eye] = ["sky", "lamp", "eye"].map(|name| entity(&host, name));
    let world = &mut host.session.state.game.world;
    let [other, dark, hand] = ["other", "unlit", "manual"].map(|name| world.spawn(name));
    let mut day = Sky { auto_lamps: Some(true), lamp_shadows: Some(1), ..Sky::new(Mood::Day) };
    world.with(sky, day.clone()).with(eye, at(0., 2.5, 1.));
    let glow = Material { emission: Color::WHITE, energy: 4., ..Default::default() };
    let bulb = world.spawn("bulb");
    world.with(bulb, at(1., 2.5, 0.)).with(bulb, Mesh::ball(0.2)).with(bulb, glow.clone());
    world.with(other, Light::lamp(Color::WHITE, 1., 6.)).with(other, at(-1., 2.5, 0.));
    world.with(dark, Light::lamp(Color::WHITE, 0., 6.)).with(dark, at(0., 2.5, 1.));
    world.with(hand, Light { shadow: true, shadow_near: Some(12.), ..Light::default() });
    let before = host.probe_verb(&json!({})).unwrap();
    assert_eq!(before, host.probe_verb(&json!({})).unwrap());
    let lamps = &before["lamps"];
    assert_eq!(lamps[0]["shadow"], true, "{before}");
    assert!(lamps[0]["shadow_near"].as_f64().unwrap() > 0.2);
    assert!(lamps[0]["shadow_softness"].as_f64().unwrap() > 0.02);
    assert_eq!(lamps[1]["shadow"], false);
    assert_eq!(lamps[2]["energy"], 0.);
    assert_eq!(lamps[3]["shadow_near"], 4.);
    let compose = |host: &mut Host<House>| {
        host.composer.compose(&host.session, &Shot::new([320, 180]), &[]).unwrap();
        host.composer.stage.lamps().map(|(_, lamp)| *lamp).collect::<Vec<_>>()
    };
    let initial = compose(&mut host);
    // A separate shadow budget still clears the housing without changing the lamp's power.
    let budget = Sky { auto_lamps: None, ..day.clone() };
    host.session.state.game.world.with(sky, budget);
    let shadow_only = compose(&mut host);
    assert!(shadow_only[0].shadow && shadow_only[0].shadow_near.unwrap() > 0.2);
    assert_eq!(shadow_only[0].energy, 2.);
    day.exposure = 0.5;
    host.session.state.game.world.with(sky, day.clone()).with(eye, at(-1., 2.5, 1.));
    let next = compose(&mut host);
    assert!(!next[0].shadow && next[0].energy < initial[0].energy);
    assert!(next[1].shadow && next[1].energy == 1.);
    day.lamp_shadows = Some(0);
    host.session.state.game.world.with(sky, day);
    assert!(!compose(&mut host)[1].shadow);
    host.session.state.game.world.with(bulb, crate::Hidden);
    assert_eq!(compose(&mut host)[0].energy, 2.);
    host.session.state.game.world.remove::<crate::Hidden>(bulb);
    assert_eq!(compose(&mut host)[0].energy, next[0].energy);
    host.session.state.game.world.with(bulb, Material::default());
    assert_eq!(compose(&mut host)[0].energy, 2.);
    host.session.state.game.world.with(bulb, glow).with(lamp, at(0., 2.5, 0.));
    assert_eq!(compose(&mut host)[0].energy, 2.);
    host.session.state.game.world.with(lamp, at(1., 2.5, 0.));
    assert_eq!(compose(&mut host)[0].energy, next[0].energy);
    host.session.state.game.world.with(sky, Sky::new(Mood::Day));
    let restored = compose(&mut host);
    assert_eq!(restored[0], Light::lamp(Color::WHITE, 2., 8.));
    assert!(restored[3].shadow);
}

#[test]
fn a_walk_under_trees_keeps_the_bake_when_the_nearest_lamp_changes() {
    agentengine_testkit::at_night!();
    use agentengine_land::{Landform, Scatter, Terrain};
    let root = tempfile::tempdir().unwrap();
    let mut host = house(root.path());
    let [sky, eye, lamp, grid] = ["sky", "eye", "lamp", "probes"].map(|name| entity(&host, name));
    let world = &mut host.session.state.game.world;
    let [ground, other] = ["ground", "other"].map(|name| world.spawn(name));
    let flat = Terrain { size: Vec2::splat(12.), kind: Landform::Flat, height: 0., ..Terrain::default() };
    world.with(ground, flat).with(ground, at(0., -0.3, 0.));
    world.with(ground, Scatter { density: 8., distance: 25., ..Default::default() });
    world.with(other, Light::default()).with(other, at(-2., 2.5, 0.));
    world.with(lamp, Mesh::ball(0.2)).with(lamp, Material { emission: Color::WHITE, ..Default::default() });
    let day = Sky { bounce: Some(true), auto_lamps: Some(true), lamp_shadows: Some(1), ..Sky::new(Mood::Day) };
    world.with(sky, day.clone());
    let manual = host.probe_verb(&json!({})).unwrap();
    assert_eq!(manual["probes"], 72);
    assert_eq!(manual["probe_sky"], 0.);
    host.session.state.game.world.remove::<Probes>(grid);
    let automatic = host.probe_verb(&json!({})).unwrap();
    assert!(automatic["probe_sky"].as_f64().unwrap() > 0.);
    assert_eq!(automatic["grids"][0]["size"][0], 12.);
    assert_eq!(automatic["probe_suns"], json!(outdoors::SUNS));
    assert!(automatic["grids"].as_array().unwrap().len() >= 2, "{automatic}");
    assert!(automatic["grids"][1]["size"][0].as_f64().unwrap() <= 6.41);
    assert!(automatic["grids"][1]["size"][2].as_f64().unwrap() <= 4.41);
    assert!(automatic["toml"].as_str().unwrap().contains("light_grid_1"));
    take(&mut host);
    let first = host.painter().unwrap().probes().unwrap();
    assert_eq!(first.bakes, 1);
    let field = host.composer.stage.still.field.as_ref().unwrap().plan.as_ref().unwrap().clone().unwrap();
    let later = Sky { sun: Some([25., 147.]), ..day.clone() };
    host.session.state.game.world.with(eye, at(-2., 1.6, 1.6)).with(sky, later);
    host.step();
    take(&mut host);
    let next = host.painter().unwrap().probes().unwrap();
    assert_eq!((next.bakes, next.lit), (1, first.lit));
    let plan = host.composer.stage.still.field.as_ref().unwrap().plan.as_ref().unwrap().as_ref().unwrap();
    assert!(Arc::ptr_eq(plan, &field));
    host.session.state.game.world.with(sky, Sky::new(Mood::Day));
    take(&mut host);
    assert!(host.composer.stage.still.field.is_none());
    assert!(host.composer.stage.still.bulbs.is_empty());
    host.session.state.game.world.with(sky, day);
    take(&mut host);
    let stage = &host.composer.stage;
    assert_eq!(stage.items[stage.scenery.terrain_items().next().unwrap()].entity, ground);
    let again = stage.still.field.as_ref().unwrap().plan.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(again.grids, field.grids);
}

#[test]
fn probe_ray_cost_counts_each_shared_pass_once() {
    let pass = |name: &str, ms| (name.to_owned(), std::time::Duration::from_millis(ms));
    let mut passes = vec![pass("whole", 30), pass("solid", 7)];
    assert_eq!(ray_cost(&passes), None);
    passes.extend([pass("trace probes", 3), pass("probe shadows", 2), pass("exclude probes", 1)]);
    passes.extend([pass("measure blockers", 1), pass("light blockers", 2), pass("bounce blockers", 4)]);
    assert_eq!(ray_cost(&passes), Some(13.));
}

#[test]
fn probe_layers_split_mixed_meshes_and_keep_children_of_a_marked_wall() {
    let mut world = World::new();
    let [still, moving, wall, child, lamp, grid] =
        ["still", "moving", "wall", "child", "lamp", "grid"].map(|name| world.spawn(name));
    for (i, id) in [still, moving, wall, child].into_iter().enumerate() {
        world.with(id, Mesh::cube(1.)).with(id, at(i as f32, 0., 0.));
    }
    world.with(moving, Movable).with(wall, crate::BlocksLight::default());
    world.attach(child, Some(wall)).unwrap();
    world.with(grid, Probes::default());
    world.with(lamp, Movable).with(lamp, Light::lamp(Color::WHITE, 1., 4.));
    let mut stage = crate::stage::Stage::default();
    let library = crate::library::Library::new(Default::default());
    for on in [false, true, false, true] {
        let sky = Sky { rays: Some(crate::Rays { probes: on, ..Default::default() }), ..Default::default() };
        stage.sync((&world, &sky), &Places::default(), 1., &[], &library, true);
        let (mut baked, mut live, mut lights) = (Vec::new(), Vec::new(), 0);
        stage.scene.visit(LAYER, |id, node, _| {
            let mover = stage.scene.probe_mover(id);
            if let Content::MultiMesh(copies) = &node.content {
                for copy in &copies.instances {
                    let x = copy.transform.origin.x as i32;
                    if mover {
                        live.push(x);
                    } else {
                        baked.push(x);
                    }
                }
            } else if matches!(node.content, Content::Light(_)) {
                assert!(mover);
                lights += 1;
            }
        });
        live.sort_unstable();
        assert_eq!(baked, [0]);
        // The wall is at 2. Its child is at 2 + 3.
        assert_eq!(live, if on { vec![1, 5] } else { vec![] });
        assert_eq!(lights, usize::from(on));
    }
}
