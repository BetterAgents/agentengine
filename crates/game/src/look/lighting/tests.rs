use super::super::SkyAir;
use super::*;
use crate::{Camera, Eye, Hidden, library::Library, places::Places, sky::Weather};
use agentengine_core::Result;
use agentengine_reflect::{json, parse};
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
fn a_cloud_that_casts_a_shadow_needs_the_maps_of_the_sky() -> Result<()> {
    let sky: Sky = parse(&json!({"air":{"shadows":true,"density":0.03,"sun":0.4}}))?;
    let cloud: Air = parse(&json!({"shadow":0.75,"density":0.1}))?;
    assert_eq!(sky.air.unwrap().sun, 0.4);
    assert_eq!(cloud.shadow, 0.75);
    let mut world = World::new();
    let mist = world.spawn("mist");
    world.with(mist, cloud);
    let mut faults = vec![];
    check(&world, &sky, false, &mut faults);
    assert!(faults.is_empty());
    check(&world, &Sky::default(), false, &mut faults);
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
upscale = "auto"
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
    let pending = [
        (3, "sky.cover"),
        (4, "sky.reflections"),
        (5, "sky.rays.mirrors"),
        (5, "sky.rays.probes"),
        (6, "sky.upscale"),
        (10, "mirror_room"),
        (13, "blocks_light"),
        (15, "material.polish"),
    ];
    for (line, field) in pending {
        let cause = format!("`{field}` is not built yet");
        assert!(
            faults.iter().any(|f| f.line == line && f.cause.contains(&cause) && !f.fix.is_empty()),
            "{field}: {faults:?}"
        );
    }
    assert_eq!(faults.len(), pending.len(), "{faults:?}");
    for name in ["auto", "fsr", "metalfx", "dlss"] {
        let fault = parse::<Sky>(&json!({"upscale": name})).unwrap_err();
        assert!(fault.cause.contains("`sky.upscale` is not built yet"), "{name}: {fault}");
    }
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
    check(&world, &sky, true, &mut faults);
    assert!(faults.iter().any(|f| f.cause.contains("sky.cover")));
    assert!(faults.iter().any(|f| f.cause.contains("sky.rays.probes")));
    assert!(faults.iter().any(|f| f.cause.contains("panel") && f.cause.contains("material.polish")));
    assert!(faults.iter().all(|f| f.cause.contains("not built yet") && !f.fix.is_empty()));

    let library = Library::from_origin(Default::default(), crate::library::Origin::Cooked(None));
    let eye = Eye::looking(Vec3::BACK, Vec3::ZERO, Camera::default());
    let mut env = Weather::default().light(&sky, &eye, None, true, None, &library).environment;
    let places = Places::default();
    crate::stage::lighting::boxes(&mut env, &world, &places, 1.);
    crate::sky::add_air(&mut env, &world, &places, 1., true);
    assert!(env.cloud_shadows);
    let air = env.air.as_ref().unwrap();
    assert_eq!((air.sun, air.clouds[0].shadow), (0.75, 0.5));
    assert!(env.rays.unwrap().probes);
    assert_eq!(env.cover.unwrap().amount, 0.5);
    let mirrors = env.mirrors.as_ref().unwrap();
    assert!(mirrors.screen);
    assert_eq!(mirrors.rooms[0].eye, [0., 1., 0.]);
    assert_eq!(mirrors.rooms[0].bounds, [[-6., -1., -4.], [6., 3., 4.]]);
    let block = env.blockers.as_ref().unwrap()[0];
    assert_eq!(block.key, panel.to_bits());
    assert_eq!(block.half, [0.5, 1., 0.25]);
    assert_eq!(block.color, paint.srgb_to_linear().to_array()[..3]);
    assert!(crate::stage::coating(world.get::<Material>(panel).unwrap(), None, &library).polish);

    world.with(panel, Hidden);
    let mut empty = render::Environment::default();
    crate::stage::lighting::boxes(&mut empty, &world, &places, 1.);
    assert!(empty.blockers.unwrap().is_empty());
}

#[test]
fn the_new_overlays_leave_a_picture_alone() {
    let mut marks = crate::Marks::default();
    let (world, places, stage) = (World::new(), Places::default(), crate::stage::Stage::default());
    for name in ["soft-shadows", "mirrors", "polish", "blockers", "motion", "rays"] {
        assert!(crate::picture::OVERLAYS.contains(&name));
        crate::overlays::draw(name, &world, &places, 1., &stage, &mut marks);
    }
    assert_eq!(marks, crate::Marks::default());
}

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
    for key in ["mirrors", "probes", "sun"] {
        let fault = parse::<Sky>(&json!({"rays":{(key):true}})).unwrap_err();
        assert!(fault.cause.contains(&format!("sky.rays.{key}")), "{fault}");
        assert!(!fault.fix.is_empty());
    }
    Ok(())
}
