use super::super::SkyAir;
use super::*;
use crate::{Camera, Eye, Hidden, Material, library::Library, places::Places, sky::Weather};
use agentengine_core::{Result, Tick};
use agentengine_reflect::{json, parse, state_hash};
use agentengine_world::{Transform, Types, World};

#[test]
fn old_settings_leave_no_new_fields_in_a_save() -> Result<()> {
    let sky: Sky = parse(&json!({"air": {"density": 0.02}}))?;
    assert_eq!(sky.cover_at(Tick(100), Vec3::new(10., 20., 30.)), 0.);
    assert_eq!(sky.upscale, Upscale::Off);
    assert!(sky.upscale.temporal([800, 600]).is_none());
    let saved = sky.to_save();
    for key in ["cover", "rays", "reflections", "upscale"] {
        assert!(saved.get(key).is_none(), "{key}");
    }
    for key in ["shadows", "sun"] {
        assert!(saved["air"].get(key).is_none(), "{key}");
    }
    assert!(parse::<Air>(&json!({"density": 0.4}))?.to_save().get("shadow").is_none());
    assert!(parse::<Material>(&json!({"roughness": 0.2}))?.to_save().get("polish").is_none());
    assert_eq!(parse::<Sky>(&json!({"upscale":"off"}))?, Sky::default());
    Ok(())
}

#[test]
fn a_sky_saved_without_a_shadow_error_takes_the_default() -> Result<()> {
    let old: Sky = parse(&json!({"sun_energy": 2.}))?;
    assert_eq!(old.shadow_error, 0.25);
    assert!(old.to_save().get("shadow_error").is_none());
    // Every triangle is a choice, and stays one.
    let all = Sky { shadow_error: 0., ..old.clone() };
    assert_eq!(all.to_save()["shadow_error"], 0.);
    assert_eq!(parse::<Sky>(&all.to_save())?, all);
    assert_ne!(state_hash(&all), state_hash(&old));
    Ok(())
}

#[test]
fn a_cloud_that_casts_a_shadow_needs_the_maps_of_the_sky() -> Result<()> {
    let sky: Sky = parse(&json!({"air":{"shadows":true,"density":0.03,"sun":0.4}}))?;
    let cloud: Air = parse(&json!({"shadow":0.75,"density":0.1}))?;
    assert_eq!(sky.air.unwrap().sun, 0.4);
    assert_eq!(cloud.shadow, 0.75);
    let mut world = World::new();
    let mist = world.spawn("mist");
    world.with(mist, cloud);
    let mut faults = vec![];
    check(&world, &sky, None, &mut faults);
    assert!(faults.is_empty());
    check(&world, &Sky::default(), None, &mut faults);
    assert_eq!(faults.len(), 1);
    assert!(faults[0].cause.contains("mist") && faults[0].cause.contains("air.shadow"));
    assert!(faults[0].fix.contains("shadows = true"));
    assert!(parse::<Air>(&json!({"shadow":1.5})).is_err());
    assert!(parse::<Sky>(&json!({"air":{"sun":-1}})).is_err());
    Ok(())
}

#[test]
fn settings_that_are_not_ready_name_the_field_and_the_line() {
    let mut types = Types::new();
    crate::types(&mut types);
    let example = r#"[entities.outside.sky]
air = { density = 0.02, shadows = true, sun = 1 }
cover = { amount = 0.45, size = 600, height = 1500, wind = [6, 2], shade = 0.7, seed = 3, draw = true }
reflections = { screen = true, fine = false }
rays = { mirrors = true, probes = true, sun = false }
upscale = "fsr"
[entities.mist]
air = { size = [8, 2, 8], density = 0.4, shadow = 1 }
[entities.hall]
mirror_room = { size = [12, 3.2, 8] }
[entities.door]
movable = {}
blocks_light = {}
[entities.floor]
material = { roughness = 0.12, polish = true }
"#;
    let files = agentengine_scene::Scenes::from_texts([("scenes/light.toml", example)]);
    let faults = files.check(&types);
    let pending = [(5, "sky.rays.mirrors")];
    for (line, field) in pending {
        let cause = format!("`{field}` is not built yet");
        assert!(
            faults.iter().any(|f| f.line == line && f.cause.contains(&cause) && !f.fix.is_empty()),
            "{field}: {faults:?}"
        );
    }
    assert_eq!(faults.len(), pending.len(), "{faults:?}");
}

#[test]
fn a_way_to_enlarge_is_one_of_three() -> Result<()> {
    for (name, method) in [("fsr", render::Method::Fsr), ("metalfx", render::Method::MetalFx)] {
        let sky = parse::<Sky>(&json!({"upscale": name}))?;
        assert_eq!(sky.upscale.temporal([800, 600]).unwrap().method, method);
        assert_eq!(parse::<Sky>(&sky.to_save())?, sky);
    }
    assert_eq!(parse::<Sky>(&json!({"upscale": "off"}))?.upscale, Upscale::Off);
    // A save with one of the names that were only planned is refused like any other wrong word.
    for name in ["auto", "dlss", "fsr2", "metal"] {
        let fault = parse::<Sky>(&json!({"upscale": name})).unwrap_err();
        let told = format!("{fault}");
        assert!(told.contains(name) && ["off", "fsr", "metalfx"].iter().all(|known| told.contains(known)), "{told}");
    }
    let near = parse::<Sky>(&json!({"upscale": "metalfs"})).unwrap_err();
    assert!(near.fix.contains("metalfx"), "{near}");
    Ok(())
}

#[test]
fn the_description_of_the_sky_says_what_is_not_built_yet() {
    let mut shapes = agentengine_reflect::Shapes::default();
    <Sky as agentengine_reflect::Reflect>::describe(&mut shapes);
    let text = shapes.text();
    assert!(text.contains("Ray reflections are not built yet"), "{text}");
}

#[test]
fn settings_from_code_reach_the_view_and_report_the_same_problems() {
    let sky = Sky {
        air: Some(SkyAir { shadows: true, sun: 0.75, ..Default::default() }),
        cover: Some(Cover { amount: 0.5, size: 500., height: 800., ..Default::default() }),
        reflections: Some(Reflections { screen: true, fine: false }),
        rays: Some(Rays { probes: true, ..Default::default() }),
        ..Default::default()
    };
    let mut world = World::new();
    let room = world.spawn("hall");
    world.with(room, Transform::at(Vec3::UP)).with(room, MirrorRoom { size: Vec3::new(12., 4., 8.) });
    let panel = world.spawn("panel");
    let paint = Color::rgb(0.5, 0.3, 0.2);
    world.with(panel, Material { polish: true, ..Material::color(paint) });
    world.with(panel, BlocksLight { size: Some(Vec3::new(1., 2., 0.5)), color: None });
    let mist = world.spawn("mist");
    world.with(mist, Air { shadow: 0.5, ..Air::default() });
    let mut faults = Vec::new();
    check(&world, &sky, None, &mut faults);
    let built = ["sky.cover", "polish", "reflections", "sky.rays.probes"];
    assert!(faults.iter().all(|f| built.iter().all(|name| !f.cause.contains(name))));
    assert!(faults.iter().all(|f| f.cause.contains("not built yet") && !f.fix.is_empty()));

    let library = Library::from_origin(Default::default(), crate::library::Origin::Cooked(None));
    let eye = Eye::looking(Vec3::BACK, Vec3::ZERO, Camera::default());
    let mut env = Weather::default().light(&sky, &eye, None, true, Tick(0), false, &library).environment;
    let places = Places::default();
    crate::stage::lighting::boxes(&mut env, &world, &places, 1.);
    let grid = world.spawn("grid");
    world.with(grid, crate::Probes::default());
    env.probes = crate::probes::wanted(&world, &places, 1., &mut faults);
    let stage = crate::stage::Stage::default();
    crate::probes::blockers::add(&mut env, &world, &places, 1., &library, &stage, &mut faults);
    crate::sky::add_air(&mut env, &world, &places, 1., true);
    assert!(env.cloud_shadows);
    let air = env.air.as_ref().unwrap();
    assert_eq!((air.sun, air.clouds[0].shadow), (0.75, 0.5));
    assert!(env.rays.unwrap().probes);
    assert_eq!(env.cover.unwrap().amount, 0.5);
    let mirrors = env.mirrors.as_ref().unwrap();
    assert!(mirrors.screen);
    assert_eq!(env.mirror_layers, Some(crate::probes::LAYER));
    assert_eq!(mirrors.rooms[0].eye, [0., 1., 0.]);
    assert_eq!(mirrors.rooms[0].bounds, [[-6., -1., -4.], [6., 3., 4.]]);
    let block = env.blockers.as_ref().unwrap()[0];
    assert_eq!(block.key, panel.to_bits());
    assert_eq!(block.half, [0.5, 1., 0.25]);
    assert_eq!(block.color, paint.srgb_to_linear().to_array()[..3]);
    assert!(crate::stage::coating(world.get::<Material>(panel).unwrap(), None, &library).polish);

    world.with(panel, Hidden);
    let mut empty = render::Environment::default();
    crate::probes::blockers::add(&mut empty, &world, &places, 1., &library, &stage, &mut faults);
    assert!(empty.blockers.unwrap().is_empty());
}

#[test]
fn the_new_overlays_leave_a_picture_alone() {
    let mut marks = crate::Marks::default();
    let (world, places, stage) = (World::new(), Places::default(), crate::stage::Stage::default());
    for name in ["soft-shadows", "mirrors", "polish", "blockers", "motion", "upscale", "rays"] {
        assert!(crate::picture::OVERLAYS.contains(&name));
        crate::overlays::draw(name, &world, &places, 1., &stage, &mut marks);
    }
    assert_eq!(marks, crate::Marks::default());
}

#[test]
fn screen_reflections_and_polish_can_be_set_independently() -> Result<()> {
    let sky: Sky = parse(&json!({"reflections": {"screen": true}}))?;
    assert_eq!(sky.reflections, Some(Reflections { screen: true, fine: false }));
    let sky: Sky = parse(&json!({"reflections": {"screen": true, "fine": true}}))?;
    let look: Material = parse(&json!({"polish": true, "wet": 0.8}))?;
    assert!(look.polish);
    assert_eq!(look.wet, 0.8);
    let mirrors = render::Mirrors::from(sky.reflections.unwrap());
    assert!(mirrors.screen && mirrors.fine);
    let fault = parse::<Sky>(&json!({"reflections": {"scren": true}})).unwrap_err();
    assert!(fault.cause.contains("scren") && fault.fix.contains("screen"), "{fault}");
    Ok(())
}

mod polish;

#[test]
fn a_ray_scene_is_explicit_and_each_unavailable_use_has_its_own_fault() -> Result<()> {
    let mut world = World::new();
    let id = world.spawn("outside");
    world.with(id, Sky::default());
    assert!(!crate::overlays::rays::requested(Some(&world)));
    let sky = parse::<Sky>(&json!({"rays":{}}))?;
    assert_eq!(sky.rays, Some(Rays::default()));
    assert_eq!(sky, parse::<Sky>(&json!({"rays":{"mirrors":false,"probes":false,"sun":false}}))?);
    world.with(id, sky);
    assert!(crate::overlays::rays::requested(Some(&world)));
    let active = parse::<Sky>(&json!({"rays":{"probes":true}}))?;
    assert_eq!(active.rays, Some(Rays { probes: true, ..Default::default() }));
    for key in ["mirrors", "sun"] {
        let fault = parse::<Sky>(&json!({"rays":{(key):true}})).unwrap_err();
        assert!(fault.cause.contains(&format!("sky.rays.{key}")), "{fault}");
        assert!(!fault.fix.is_empty());
        assert_eq!(fault.cause.contains("not built yet"), key == "mirrors", "{fault}");
    }
    Ok(())
}

#[test]
fn rooms_work_without_screen_tracing_and_mark_the_capture_eye() -> Result<()> {
    let room = parse::<MirrorRoom>(&json!({"size":[8,4,6]}))?;
    let sky = parse::<Sky>(&json!({"reflections":{"screen":false,"fine":false}}))?;
    let mut world = World::new();
    let eye = world.spawn("hall");
    world.with(eye, Transform::at(Vec3::UP)).with(eye, room);
    let mut faults = Vec::new();
    check(&world, &sky, None, &mut faults);
    assert!(faults.is_empty(), "{faults:?}");
    assert!(crate::probes::enabled(&world, &sky));
    let draw = |world: &World| {
        let mut marks = crate::Marks::default();
        crate::overlays::draw("mirrors", world, &Places::default(), 1., &crate::stage::Stage::default(), &mut marks);
        marks
    };
    let marks = draw(&world);
    assert_eq!(marks.labels[0].0, Vec3::UP);
    assert!(marks.labels[0].1.contains("hall"));
    assert!(marks.lines.iter().any(|(from, _, _)| *from == Vec3::new(-4., -1., -3.)));
    world.with(eye, Hidden);
    assert_eq!(draw(&world), crate::Marks::default());
    let fine = parse::<Sky>(&json!({"reflections":{"screen":false,"fine":true}}))?;
    assert!(fine.reflections.is_some_and(|r| !r.screen && r.fine));
    Ok(())
}

#[test]
fn bad_mirror_rooms_name_the_size_and_the_smallest_box() {
    let problem = parse::<MirrorRoom>(&json!({"size":[1,0,1]})).unwrap_err();
    assert!(problem.cause.contains("mirror_room") && !problem.fix.is_empty());
    let mut world = World::new();
    let invalid = world.spawn("bad");
    world.with(invalid, MirrorRoom { size: Vec3::new(-1., 1., 1.) });
    let little = world.spawn("niche");
    world.with(little, MirrorRoom { size: Vec3::ONE });
    for id in 0..render::Mirrors::MAX_ROOMS {
        let entity = world.spawn(&format!("box{id}"));
        world.with(entity, MirrorRoom { size: Vec3::splat(10.) });
    }
    let mut faults = Vec::new();
    check(&world, &Sky::default(), None, &mut faults);
    assert!(faults.iter().any(|f| f.cause.contains("bad") && f.cause.contains("size")));
    assert!(faults.iter().any(|f| f.cause.contains("32") && f.fix.contains("niche")));
}

#[test]
fn a_shot_reports_the_room_and_reuses_its_walls_when_a_lamp_changes() -> Result<()> {
    use crate::{Game, Light, Mesh, Movable, Start, Step, host::Host, picture::Shot, session::Session};
    #[derive(Clone, Reflect)]
    struct Room {
        world: World,
    }
    impl Game for Room {
        const NAME: &str = "room";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { world: start.world() })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }

    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Room>::new(1, None, root.path().into())?);
    let help = crate::describe::describe::<Room>(&host.session.state.base, "mirror_room")?;
    assert!(help.contains("overlay mirrors") && help.contains("movable"), "{help}");
    let world = &mut host.session.state.game.world;
    let [room, camera, plate, wall, lamp, sky] =
        ["room", "eye", "mirror", "wall", "lamp", "sky"].map(|name| world.spawn(name));
    let at = |x, y, z| Transform::at(Vec3::new(x, y, z));
    world.with(sky, Sky { sun_energy: 0., ambient: 0., fog: Some(0.), ..Sky::new(crate::Mood::Studio) });
    world.with(room, MirrorRoom { size: Vec3::new(8., 6., 8.) }).with(room, at(0., 0., 1.));
    world.with(camera, Camera::default()).with(camera, at(0., 0., 3.).look_at(Vec3::ZERO));
    let chrome = Material { metallic: 1., roughness: 0., ..Material::color(Color::WHITE) };
    world
        .with(plate, Mesh::cuboid(6., 4., 0.1))
        .with(plate, at(0., 0., -0.05))
        .with(plate, chrome)
        .with(plate, Movable);
    world.with(wall, Mesh::cuboid(5., 4., 0.1)).with(wall, at(0., 0., 5.05)).with(wall, Material::color(Color::RED));
    world.with(lamp, Light::lamp(Color::WHITE, 6., 8.)).with(lamp, at(1.5, 0., 3.));
    let shot = Shot::new([160, 120]);
    let lit = host.take(&shot)?;
    let report = host.painter()?.drawn();
    let mirrors = &report["mirrors"];
    assert_eq!(mirrors["rooms"], 1);
    assert_eq!(mirrors["captured"], 1);
    assert!(mirrors["bytes"].as_u64().unwrap() <= 2_800_000);
    assert!(report.get("probe_stats").is_none());
    let center = (60 * 160 + 80) * 4;
    assert!(lit.rgba[center] > lit.rgba[center + 2].saturating_add(40));
    host.session.state.game.world.with(lamp, Light::lamp(Color::WHITE, 0., 8.));
    let off = host.take(&shot)?;
    let report = host.painter()?.drawn();
    assert_eq!(report["mirrors"]["captured"], 0);
    assert_eq!(report["mirrors"]["lit"], 1);
    assert!(off.rgba[center] < lit.rgba[center]);
    // A new game can use the saved surfaces even with its lamp already off.
    #[cfg(not(feature = "packaged"))]
    {
        let mut again = Host::new(Session::<Room>::new(1, None, root.path().into())?);
        again.session.state.game.world = host.session.state.game.world.clone();
        assert!(again.take(&shot)?.rgba == off.rgba);
        let report = again.painter()?.drawn();
        assert_eq!(report["mirrors"]["loaded"], 1);
        assert_eq!(report["mirrors"]["masked"], 0);
    }
    Ok(())
}
