//! The wet layer changes roughness in the shader. Both the mark and the view must opt in.
use super::check;
use crate::{
    Finish, Game, Material, Mesh, Mood, Reflections, Sight, Sky, Start, Step,
    host::Host,
    library::Library,
    picture::{Pixels, Shot},
    session::Session,
};
use agentengine_core::{Color, Result, Vec3};
use agentengine_reflect::Reflect;
use agentengine_world::{Transform, World};

#[derive(Clone, Reflect)]
struct Hall {
    world: World,
}

impl Game for Hall {
    const NAME: &str = "hall";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

#[test]
fn rain_makes_the_floor_smooth_enough_to_reflect_the_post() -> Result<()> {
    agentengine_testkit::at_night!();
    let root = tempfile::tempdir()?;
    std::fs::create_dir_all(root.path().join("assets"))?;
    let mut host = Host::<Hall>::new(Session::new(1, None, root.path().into())?);
    let world = &mut host.session.state.game.world;
    let sky = world.spawn("sky");
    world.with(
        sky,
        Sky {
            sun_energy: 0.,
            shadows: false,
            fog: Some(0.),
            glow: Some(0.),
            contrast: Some(1.),
            vignette: Some(0.),
            occlusion: 0.,
            reflections: Some(Reflections { screen: true, fine: true }),
            ..Sky::new(Mood::Day)
        },
    );
    let post = world.spawn("post");
    world
        .with(post, Mesh::cuboid(0.84, 1.6, 0.4))
        .with(post, Transform::at(Vec3::new(0., 0.8, 0.)))
        .with(post, Material::unshaded(Color::rgb(1., 0., 0.)));
    let floor = world.spawn("floor");
    world
        .with(floor, Mesh::cuboid(10., 0.2, 12.))
        .with(floor, Transform::at(Vec3::new(0., -0.1, 0.)))
        .with(floor, Material { roughness: 0.55, ..Material::color(Color::rgb(0.28, 0.29, 0.32)) });
    let shot = Shot {
        sight: Sight::Free { eye: Vec3::new(0., 1., 4.), target: Vec3::UP, fov: 60. },
        grain: false,
        ..Shot::new([240, 160])
    };
    let mut draw = |wet, polish| -> Result<Pixels> {
        let stone = host.session.state.game.world.get_mut::<Material>(floor).unwrap();
        stone.wet = wet;
        stone.polish = polish;
        let image = host.take(&shot)?;
        let report = host.painter()?.drawn();
        assert_eq!(report.get("polish").is_some(), polish, "{report}");
        if polish {
            assert_eq!(report["polish"]["draws"], 1);
            assert_eq!(report["polish"]["fine"], true);
        }
        Ok(image)
    };
    let dry = draw(0., false)?;
    assert_eq!(dry.mismatches(&draw(0., true)?)?, 0);
    let wet = draw(0.94, false)?;
    let marked = draw(0.94, true)?;
    let red = wet
        .rgba
        .chunks_exact(4)
        .zip(marked.rgba.chunks_exact(4))
        .enumerate()
        .filter(|(i, (a, b))| i / 240 > 117 && b[0] > a[0].saturating_add(10))
        .count();
    assert!(red > 100, "{red} extra red pixels below the post");
    assert_eq!(wet.mismatches(&draw(0.94, false)?)?, 0);
    assert_eq!(dry.mismatches(&draw(0., true)?)?, 0);
    Ok(())
}

#[test]
fn polish_on_what_is_not_lit_is_told_with_the_way_out() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/materials");
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("marble.toml"), "roughness = 0.1\npolish = true\n")?;
    let library = Library::new(root.path().into());
    let mut world = World::new();
    let marble = Material::like("marble");
    for (name, look) in [
        ("floor", marble.clone()),
        ("pane", Material { finish: Finish::Glass, ..marble }),
        ("sign", Material { polish: true, ..Material::unshaded(Color::WHITE) }),
        ("ice", Material { polish: true, finish: Finish::Tinted, ..Material::default() }),
        ("fall", Material { polish: true, finish: Finish::Film, ..Material::default() }),
        ("window", Material { finish: Finish::Glass, ..Material::default() }),
    ] {
        let entity = world.spawn(name);
        world.with(entity, look);
    }
    // Without `screen` as well. The floor waits for it in silence.
    let mut faults = vec![];
    check(&world, &Sky::default(), Some(&library), &mut faults);
    let told = faults.iter().map(|f| f.cause.as_str()).collect::<Vec<_>>();
    let expected = [("pane", "glass"), ("sign", "unshaded"), ("ice", "tinted"), ("fall", "film")];
    assert_eq!(
        told,
        expected.map(|(name, finish)| format!("`{name}` has `material.polish` on `finish = \"{finish}\"`"))
    );
    assert!(faults.iter().all(|f| f.fix.contains("finish = \"lit\"") && f.fix.contains("leave out `polish`")));
    faults.clear();
    // The kinds of blocks are materials too.
    let mut lake = World::new();
    let mut blocks = crate::Blocks::default();
    blocks.kinds.insert("ice".into(), Material { polish: true, finish: Finish::Glass, ..Material::default() });
    blocks.sides.insert("ice".into(), Material::like("marble"));
    let ground = lake.spawn("lake");
    lake.with(ground, blocks);
    check(&lake, &Sky::default(), Some(&library), &mut faults);
    assert!(faults.len() == 1 && faults[0].cause.contains("`lake` has `blocks.kinds.*.polish` on"), "{faults:?}");
    faults.clear();
    check(&world, &Sky::default(), None, &mut faults);
    assert!(faults.is_empty());
    Ok(())
}
