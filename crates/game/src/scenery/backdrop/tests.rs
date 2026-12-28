use super::*;
use crate::host::Host;
use crate::library::Library;
use crate::picture::Shot;
use crate::places::Places;
use crate::session::Session;
use crate::stage::Stage;
use crate::{Game, Mesh, Mood, Movable, Sight, Start, Step};
use agentengine_reflect::Reflect;
use agentengine_render::Fog;
use agentengine_world::Transform;

#[test]
fn trees_on_the_same_entity_and_distant_props_do_not_move_the_field() {
    let mut world = World::new();
    let ground = world.spawn("ground");
    let rock = world.spawn("rock");
    let terrain = agentengine_land::Terrain {
        size: agentengine_core::Vec2::new(60., 80.),
        ..agentengine_land::Terrain::default()
    };
    world.with(ground, terrain).with(rock, Mesh::cube(5.));
    let place = Transform3D { origin: Vec3::new(12., 40., 81.), ..Transform3D::IDENTITY };
    let field = Aabb::new(Vec3::new(-30., -2., -40.), Vec3::new(60., 8., 80.));
    let trees = Aabb::new(Vec3::splat(-45.), Vec3::splat(90.));
    let prop = Aabb::new(Vec3::splat(450.), Vec3::splat(5.));
    let items = [
        Item::new(ground, place, field, false),
        Item::new(ground, place, trees, false),
        Item::new(rock, place, prop, false),
    ];
    let area = layout(&world, &items, [0].into_iter(), 1..2).unwrap();
    // The fallback for a modelled floor must ignore its trees too.
    world.with(ground, Mesh::plane(60., 80.));
    let floor = layout(&world, &items[..2], std::iter::empty(), 1..2).unwrap();
    assert_eq!(floor.scale, area.scale);
    assert_eq!(floor.center.y, place.origin.y + 6.);
    assert_eq!(area.center, place.origin);
    assert_eq!(area.scale, 50.);
}

#[test]
fn the_field_sets_the_scale_and_only_the_seed_changes_the_mesh() {
    let mut world = World::new();
    let [sky, ground, walker] = ["sky", "ground", "walker"].map(|name| world.spawn(name));
    world.with(sky, Sky::new(Mood::Day));
    world.with(ground, Mesh::plane(80., 60.)).with(ground, Transform::at(Vec3::UP * 13.));
    world.with(walker, Mesh::cube(1.)).with(walker, Movable).with(walker, Transform::at(Vec3::RIGHT * 320.));
    let mut stage = Stage::default();
    let library = Library::new(Default::default());
    let sync = |stage: &mut Stage, world: &World| {
        stage.sync((world, world.get::<Sky>(sky).unwrap()), &Places::default(), 1., &[], &library, true);
        assert!(stage.faults.is_empty());
    };
    sync(&mut stage, &world);
    let before = (stage.bounds(), stage.items.len(), stage.scene.len());
    assert!(stage.backdrop.horizon.is_none());
    let mut day = Sky { backdrop: Some(true), ..Sky::new(Mood::Day) };
    world.insert(sky, day.clone());
    sync(&mut stage, &world);
    let now = stage.backdrop.horizon.as_ref().unwrap();
    assert!(now.layout.center.distance_to(Vec3::UP * 13.) < 1e-4);
    assert!((now.layout.scale - 50.).abs() < 1e-4);
    let node = now.node.unwrap();
    assert_eq!(stage.scene[node].shadow, Shadow::Off);
    assert_eq!(stage.scene[node].layers & crate::probes::LAYER, 0);
    assert_eq!((stage.bounds(), stage.items.len()), (before.0, before.1));
    let mesh = now.mesh.clone();
    day.sun = Some([15., 95.]);
    world.with(sky, day.clone()).with(ground, Mesh::plane(40., 30.));
    sync(&mut stage, &world);
    let now = stage.backdrop.horizon.as_ref().unwrap();
    assert!((now.layout.scale - 25.).abs() < 1e-4);
    assert!(now.mesh.same(&mesh));
    let mut environment = Environment { fog: Some(Fog::default()), ..Environment::default() };
    stage.backdrop.haze(&day, &mut environment, false, 100.);
    assert_eq!(environment.fog.unwrap().end, 95.);
    day.haze = Some(0.);
    stage.backdrop.haze(&day, &mut environment, false, 100.);
    assert!(environment.fog.is_none());
    environment.fog = Some(Fog::default());
    day.fog = Some(42.);
    environment.fog.as_mut().unwrap().end = 42.;
    stage.backdrop.haze(&day, &mut environment, false, 100.);
    assert_eq!(environment.fog.unwrap().end, 42.);
    day.backdrop_seed = 193;
    world.insert(sky, day.clone());
    sync(&mut stage, &world);
    let updated = &stage.backdrop.horizon.as_ref().unwrap().mesh;
    assert!(!updated.same(&mesh));
    for (before, after) in mesh.surfaces().iter().zip(updated.surfaces()) {
        assert!(before.material.as_ref().unwrap().same(after.material.as_ref().unwrap()));
    }
    day.backdrop = Some(false);
    world.insert(sky, day);
    sync(&mut stage, &world);
    assert!(stage.backdrop.horizon.is_none());
    assert_eq!(stage.scene.len(), before.2);
}

#[derive(Clone, Reflect)]
struct Clearing {
    world: World,
}

impl Game for Clearing {
    const NAME: &str = "clearing";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let ground = world.spawn("ground");
        world.with(ground, Mesh::plane(34., 28.));
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

#[test]
fn the_ridges_return_after_an_overview_and_disappear_when_off() -> Result<()> {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::<Clearing>::new(Session::new(1, None, root.path().into())?);
    let sky = host.session.state.game.world.spawn("sky");
    let draw = |host: &mut Host<Clearing>, backdrop, sight| {
        host.session.state.game.world.insert(sky, Sky { backdrop, ..Sky::new(Mood::Day) });
        host.take(&Shot { sight, ..Shot::new([320, 180]) })
    };
    let ahead = || Sight::Free { eye: Vec3::UP * 1.6, target: Vec3::new(0., 2.4, -12.), fov: 45. };
    let bare = draw(&mut host, None, ahead())?;
    let hills = draw(&mut host, Some(true), ahead())?;
    assert!(hills.mismatches(&bare)? > 1000);
    if let Some(path) = std::env::var_os("AGENTENGINE_BACKDROP_PICTURE") {
        host.take(&Shot { sight: ahead(), ..Shot::new([1280, 720]) })?.write_png(path)?;
    }
    let overview = draw(&mut host, Some(true), Sight::All)?;
    assert!(hills == draw(&mut host, Some(true), ahead())?);
    assert!(overview == draw(&mut host, Some(false), Sight::All)?);
    assert!(bare == draw(&mut host, Some(false), ahead())?);
    Ok(())
}
