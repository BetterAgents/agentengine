//! The game requests the device before opening the first picture. Wetting happens in the material.
use crate::{
    Game, Material, Mesh, Mood, Rays, Reflections, Sight, Sky, Start, Step, host::Host, picture::Shot, session::Session,
};
use agentengine_core::{Color, Result, Vec3};
use agentengine_reflect::{Reflect, json, parse};
use agentengine_world::{Transform, World};

#[test]
fn a_sky_can_request_mirrors_with_or_without_the_screen() -> Result<()> {
    let sky = parse::<Sky>(&json!({"rays": {"mirrors": true}}))?;
    assert!(sky.reflections.is_none());
    assert!(sky.rays.unwrap().mirrors);
    assert_eq!(sky, parse::<Sky>(&sky.to_save())?);
    let both = parse::<Sky>(&json!({"rays": {"mirrors": true}, "reflections": {"screen": true}}))?;
    assert!(both.reflections.unwrap().screen && both.rays.unwrap().mirrors);
    let error = parse::<Sky>(&json!({"rays": {"mirrors": true, "sun": true}})).unwrap_err();
    assert!(error.cause.contains("sky.rays.sun") && !error.cause.contains("mirrors"), "{error}");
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
                rays: Some(Rays { mirrors: true, ..Default::default() }),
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
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(root.path().join("assets"))?;
    let mut host = Host::<Plate>::new(Session::new(1, None, root.path().into())?);
    host.warm_later();
    let shot = Shot {
        sight: Sight::Free { eye: Vec3::new(0., 3., 0.8), target: Vec3::ZERO, fov: 60. },
        grain: false,
        ..Shot::new([240, 160])
    };
    let inspect = Shot { overlays: vec!["ray-mirrors".into()], ..shot.clone() };
    let dry = host.take(&inspect)?;
    let before = host.painter()?.drawn();
    let world = &mut host.session.state.game.world;
    let plate = world.find("plate").unwrap();
    world.get_mut::<Material>(plate).unwrap().wet = 0.94;
    let wet = host.take(&inspect)?;
    let report = host.painter()?.drawn();
    assert_eq!(before["pipelines"], report["pipelines"]);
    assert_eq!(report["polish"]["draws"], 1);
    assert_eq!(report["rays"]["queries"], 0);
    let ordinary = host.take(&shot)?;
    if host.painter()?.gpu.can_trace().is_ok() {
        let mirror = &report["rays"]["mirrors"];
        assert_eq!(mirror["ready"], true, "{report}");
        assert_eq!(mirror["inspection"], true);
        assert_eq!(mirror["screen"], true);
        assert_eq!(mirror["draws"], 1);
        assert!(mirror["texture_bytes"].as_u64().unwrap() > 0);
        let hits = dry
            .rgba
            .chunks_exact(4)
            .zip(wet.rgba.chunks_exact(4))
            .filter(|(old, new)| old[0] < 20 && new[0] > 150 && new[2] < 20)
            .count();
        assert!(hits > 40, "{hits} newly wet pixels hit the red lamp");
        assert_eq!(host.painter()?.drawn()["rays"]["mirrors"]["inspection"], false);
        assert!(wet != ordinary);
    } else {
        assert_eq!(report["rays"]["ready"], false, "{report}");
        assert!(!report["rays"]["fault"]["fix"].as_str().unwrap().is_empty());
        assert!(report["rays"].get("mirrors").is_none());
        assert_eq!(wet.mismatches(&ordinary)?, 0);
    }
    Ok(())
}
