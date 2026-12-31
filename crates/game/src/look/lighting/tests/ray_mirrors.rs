//! Screen reflections are enough to ask for rays, before the first picture opens the card. Wetting happens in the material.
use super::check;
use crate::{
    Game, Material, Mesh, Mood, Rays, Reflections, Sight, Sky, Start, Step, host::Host, picture::Shot, session::Session,
};
use agentengine_core::{Color, Result, Vec3};
use agentengine_reflect::{Reflect, json, parse};
use agentengine_world::{Transform, World};

#[test]
fn screen_reflections_bring_rays_until_somebody_says_no() -> Result<()> {
    let ask = |mirrors, probes| Some(agentengine_render::Rays { mirrors, probes, sun: false });
    for (sky, rays) in [
        (json!({}), None),
        (json!({"reflections": {"fine": true}}), None),
        (json!({"rays": {"mirrors": false}}), None),
        (json!({"rays": {}}), ask(false, false)),
        (json!({"rays": {"probes": true}}), ask(false, true)),
        (json!({"reflections": {"screen": true}}), ask(true, false)),
        (json!({"reflections": {"screen": true}, "rays": {"mirrors": true}}), ask(true, false)),
        (json!({"reflections": {"screen": true}, "rays": {"probes": true}}), ask(true, true)),
        (json!({"reflections": {"screen": true}, "rays": {"mirrors": false}}), None),
        (json!({"reflections": {"screen": true}, "rays": {"mirrors": false, "probes": true}}), ask(false, true)),
    ] {
        let own = parse::<Sky>(&sky)?;
        assert_eq!(super::super::rays(own.rays, own.reflections), rays, "{sky}");
        let mut world = World::new();
        let id = world.spawn("sky");
        world.with(id, own);
        assert_eq!(crate::overlays::rays::requested(Some(&world)), rays.is_some(), "{sky}");
    }
    Ok(())
}

#[test]
fn mirror_rays_need_the_search_of_the_screen() -> Result<()> {
    let both = parse::<Sky>(&json!({"rays": {"mirrors": true}, "reflections": {"screen": true}}))?;
    assert!(both.reflections.unwrap().screen && both.rays.unwrap().mirrors == Some(true));
    assert_eq!(both, parse::<Sky>(&both.to_save())?);
    for sky in
        [json!({"rays": {"mirrors": true}}), json!({"rays": {"mirrors": true}, "reflections": {"screen": false}})]
    {
        let fault = parse::<Sky>(&sky).unwrap_err();
        assert!(fault.cause.contains("sky.rays.mirrors") && fault.fix.contains("screen = true"), "{fault}");
    }
    // The same when a game sets it.
    let sky = Sky { rays: Some(Rays { mirrors: Some(true), ..Default::default() }), ..Default::default() };
    let mut faults = Vec::new();
    check(&World::new(), &sky, None, &mut faults);
    assert!(faults.len() == 1 && faults[0].fix.contains("screen = true"), "{faults:?}");
    Ok(())
}

#[derive(Clone, Reflect)]
struct Plate {
    world: World,
}

impl Game for Plate {
    const NAME: &str = "plate";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let sky = world.spawn("sky");
        world.with(
            sky,
            Sky {
                reflections: Some(Reflections { screen: true, fine: false }),
                sun_energy: 0.,
                shadows: false,
                fog: Some(0.),
                glow: Some(0.),
                contrast: Some(1.),
                vignette: Some(0.),
                occlusion: 0.,
                ..Sky::new(Mood::Day)
            },
        );
        let plate = world.spawn("plate");
        world
            .with(plate, Mesh::cuboid(9., 0.2, 8.))
            .with(plate, Transform::at(Vec3::new(0., -0.1, 0.)))
            .with(plate, Material { polish: true, roughness: 0.55, ..Material::color(Color::rgb(0.42, 0.43, 0.47)) });
        let lamp = world.spawn("lamp");
        world
            .with(lamp, Mesh::cuboid(2., 0.3, 1.6))
            .with(lamp, Transform::at(Vec3::new(0., 5.2, -1.4)))
            .with(lamp, Material::unshaded(Color::rgb(1., 0., 0.)));
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

#[test]
fn wet_pixels_can_ask_for_a_ray_and_a_missing_device_keeps_the_picture() -> Result<()> {
    agentengine_testkit::at_night!();
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(root.path().join("assets"))?;
    let mut host = Host::<Plate>::new(Session::new(1, None, root.path().into())?);
    host.warm_later();
    let shot = Shot {
        sight: Sight::Free { eye: Vec3::new(0., 3., 0.8), target: Vec3::ZERO, fov: 60. },
        grain: false,
        ..Shot::new([240, 160])
    };
    let mut draw = |wet| -> Result<_> {
        let world = &mut host.session.state.game.world;
        let plate = world.find("plate").unwrap();
        world.get_mut::<Material>(plate).unwrap().wet = wet;
        Ok((host.take(&shot)?, host.painter()?.drawn()))
    };
    let (dry, _) = draw(0.)?;
    let (wet, report) = draw(0.94)?;
    // Now both are known. Going back and forth makes nothing new.
    assert_eq!(dry.mismatches(&draw(0.)?.0)?, 0);
    let (again, later) = draw(0.94)?;
    assert_eq!(wet.mismatches(&again)?, 0);
    assert_eq!(report["pipelines"], later["pipelines"]);
    assert_eq!(report["polish"]["draws"], 1);
    // Stone reflects only a little from above, so compare with the same floor without rays.
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<Sky>(sky).unwrap().rays = Some(Rays { mirrors: Some(false), ..Default::default() });
    let plain = host.take(&shot)?;
    assert!(host.painter()?.drawn().get("rays").is_none());
    let pairs = wet.rgba.chunks_exact(4).zip(plain.rgba.chunks_exact(4));
    let red = pairs.filter(|(a, b)| a[0] > b[0].saturating_add(10) && a[2] <= b[2]).count();
    if host.painter()?.gpu.can_trace().is_ok() {
        let mirrors = &report["rays"]["mirrors"];
        assert_eq!((&mirrors["ready"], &mirrors["draws"]), (&json!(true), &json!(1)), "{report}");
        assert!(mirrors["texture_bytes"].as_u64().unwrap() > 0);
        assert!(red > 100, "{red} wet pixels show the red lamp");
    } else {
        assert_eq!(wet.mismatches(&plain)?, 0);
        // Nobody wrote the setting, so nobody hears about the card. Whoever does write it gets the reason.
        assert!(report.get("rays").is_none(), "{report}");
        let world = &mut host.session.state.game.world;
        world.get_mut::<Sky>(sky).unwrap().rays = Some(Rays { mirrors: Some(true), ..Default::default() });
        assert_eq!(wet.mismatches(&host.take(&shot)?)?, 0);
        let report = host.painter()?.drawn();
        assert_eq!(report["rays"]["ready"], false, "{report}");
        assert!(!report["rays"]["fault"]["fix"].as_str().unwrap().is_empty());
    }
    Ok(())
}
