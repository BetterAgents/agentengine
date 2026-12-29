//! Independent loads of the same inputs, with no shared game, files or physics.
use super::*;
use crate::{Navigation, physics::Physics};

#[derive(Clone, Reflect)]
struct Crossing {
    // Exercise both resolvers before the reader has seen the map.
    physics: Physics,
    navigation: Navigation,
    map: Map,
}

impl Game for Crossing {
    const NAME: &str = "crossing";
    type Command = i32;

    fn settings(settings: &mut Settings) {
        settings.map_navigation = Some(Default::default());
    }

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("coast")?, physics: Physics::new(), navigation: Navigation::default() })
    }

    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }

    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }

    fn step(&mut self, step: &mut Step<i32>) {
        let world = &mut self.map.world;
        match step.commands.last() {
            // Open the wall, and spoil or mend the cost of its link.
            Some(&cost) if cost < 0 => {
                let wall = world.find("wall").unwrap();
                world.get_mut::<Transform>(wall).unwrap().position.z = 40.;
                let link = crate::WalkLink { to: Vec3::new(0., 0., 4.), ..Default::default() };
                world.insert(wall, crate::WalkLink { cost: Some(if cost == -1 { -1. } else { 0.5 }), ..link });
            }
            Some(&x) => {
                let runner = world.find("runner").unwrap();
                world.get_mut::<Transform>(runner).unwrap().position.x = x as f32;
            }
            None => {}
        }
        step.navigate(world, &mut self.navigation, &mut self.physics);
        step.physics(world, &mut self.physics);
    }
}

fn coast() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(
        root,
        "maps/coast.toml",
        r#"
cell = 64
near = 2
ahead = 2
always = ["view"]
cells = "row/*"
budget = { entities = 2, colliders = 1, tiles = 1 }
"#,
    );
    write(root, "scenes/view.toml", "[entities.runner]\nat = [32, 12, 32]\nanchor = {}\ncamera = {}");
    write(
        root,
        ROW,
        r#"
[entities.beach]
at = [32, 0, 32]
terrain = { size = [64, 64], cell = 0.5, kind = "hills", height = 3, seed = 17 }
terrain_tile = {}
[entities.wall]
at = [8, 1, 8]
mesh.box.size = [2, 2, 2]
solid = {}
"#,
    );
    write(
        root,
        "scenes/row/1_0.toml",
        r#"
[entities.dunes]
at = [96, 0, 32]
terrain = { size = [64, 64], cell = 0.5, kind = "hills", height = 3, seed = 17 }
terrain_tile = {}
"#,
    );
    folder
}

fn checked(session: &mut Session<Crossing>) {
    session.step();
    assert!(session.broken.is_none(), "{:?}", session.broken);
    assert!(session.state.map_fault().is_none(), "{:?}", session.state.map_fault());
    assert!(session.state.told.faults.is_empty(), "{:?}", session.state.told.faults);
    let game = &session.state.game;
    for x in 0..2 {
        assert_eq!(game.navigation.mesh.installed([x, 0]), game.map.installed(&Cell::Grid(x, 0)).tiles as usize);
    }
}

#[test]
fn partial_tiles_and_shapes_restore_from_the_files_and_depart_together() -> Result {
    let root = coast();
    let open = || Session::<Crossing>::new(9, None, root.path().to_owned());
    let mut first = open()?;
    checked(&mut first);
    let end = first.state.game.map.arrival(&GRID).unwrap();
    assert!(end.0 > 3);
    checked(&mut first);
    assert_eq!(first.state.game.navigation.mesh.installed([0, 0]), 0);
    checked(&mut first);
    let game = &first.state.game;
    assert!(!game.map.is_live(&GRID));
    assert_eq!(game.navigation.mesh.installed([0, 0]), 1);
    assert_eq!(game.physics.model_sources().count(), 1);
    let saved = first.save();
    assert!(saved.len() < 20_000, "a 128 by 128 height field was saved in {} bytes", saved.len());
    let mut second = open()?;
    second.load(&saved)?;
    let mut copy = first.copy()?;
    for _ in 0..end.0 + 2 {
        assert_eq!(first.hash(), second.hash(), "load at tick {}", first.tick.0);
        assert_eq!(first.hash(), copy.hash(), "copy at tick {}", first.tick.0);
        for session in [&mut first, &mut second, &mut copy] {
            checked(session);
        }
    }
    assert!(first.state.game.map.is_live(&GRID));
    assert!(first.state.game.navigation.mesh.pieces().is_empty());
    let handle = first.world().unwrap().find("beach").unwrap();
    for x in [240, 32] {
        first.send(x);
        second.send(x);
        for _ in 0..end.0 + 3 {
            checked(&mut first);
            checked(&mut second);
            assert_eq!(first.hash(), second.hash(), "tick {}", first.tick.0);
        }
        if x == 240 {
            assert_eq!(first.state.game.physics.model_sources().count(), 0);
            assert_eq!(first.state.game.navigation.mesh.tile_count(), 0);
            assert!(!first.world().unwrap().contains(handle));
        }
    }
    assert_eq!(first.world().unwrap().find("beach"), Some(handle));
    Ok(())
}

#[test]
fn a_reload_replaces_the_derived_terrain_and_the_save_source() -> Result {
    let root = coast();
    let open = || Session::<Crossing>::new(9, None, root.path().to_owned());
    let mut session = open()?;
    checked(&mut session);
    let end = session.state.game.map.arrival(&GRID).unwrap();
    for _ in 1..end.0 {
        checked(&mut session);
    }
    let before = session.state.game.physics.model_sources().next().unwrap().to_owned();
    let ground = |session: &Session<Crossing>| {
        let library = &session.state.base.library;
        library.land().grounds(&session.state.game.map.world, library).0[0].hash
    };
    let hash = ground(&session);
    let prepared = crate::cell_jobs::terrain(&session.state.game.map, hash).unwrap();
    let copy = session.copy()?;
    let other = crate::cell_jobs::terrain(&copy.state.game.map, hash).unwrap();
    assert!(std::sync::Arc::ptr_eq(&prepared, &other));
    let name = root.path().join("assets").join(ROW);
    let text = std::fs::read_to_string(&name).unwrap();
    write(root.path(), ROW, &text.replace("height = 3", "height = 4"));
    session.reload_scenes().map_err(|mut faults| faults.remove(0))?;
    checked(&mut session);
    let sources: Vec<_> = session.state.game.physics.model_sources().collect();
    assert_eq!(sources.len(), 1);
    assert_ne!(sources[0], before);
    let changed = &session.state.game.map;
    assert_ne!(ground(&session), hash);
    assert!(crate::cell_jobs::terrain(changed, hash).is_none());
    assert!(crate::cell_jobs::terrain(changed, ground(&session)).is_some());
    assert!(crate::cell_jobs::terrain(&copy.state.game.map, hash).is_some());
    let mut second = open()?;
    second.load(&session.save())?;
    checked(&mut session);
    checked(&mut second);
    assert_eq!(session.hash(), second.hash());
    Ok(())
}

/// A failed edit that waits for the next tick, long after the last tile has arrived.
fn failing(root: &tempfile::TempDir) -> Result<Session<Crossing>> {
    let mut session = Session::<Crossing>::new(9, None, root.path().to_owned())?;
    let whole = |session: &Session<Crossing>| session.state.game.map.is_live(&Cell::Grid(1, 0));
    while !session.state.game.map.is_live(&GRID) {
        checked(&mut session);
    }
    session.send(63);
    while session.state.game.navigation.mesh.installed([1, 0]) == 0 {
        checked(&mut session);
    }
    assert!(!whole(&session), "tiles have to arrive after the fault");
    session.send(-1);
    while !whole(&session) || session.tick.0 % 15 != 3 {
        checked(&mut session);
        assert!(session.tick.0 < 200);
    }
    // The session takes the faults of a step into its log.
    let log = session.log(Tick(0));
    assert!(log.iter().any(|(_, event)| event.to_string().contains("link `wall` has a bad end or cost")), "{log:?}");
    Ok(session)
}

#[test]
fn a_failed_edit_goes_on_the_same_after_every_way_back() -> Result {
    let root = coast();
    let mut first = failing(&root)?;
    let moment = first.moment();
    let mut others = vec![first.copy()?, first.saved()?, first.copy()?];
    others[2].send(240);
    others[2].step();
    others[2].back_to(&moment)?;
    first.record()?;
    for session in others.iter_mut().chain([&mut first]) {
        session.send(-2);
    }
    let version = first.state.game.navigation.mesh.version();
    for _ in 0..70 {
        checked(&mut first);
        assert_ne!(first.state.game.navigation.mesh.version(), version);
        for (way, session) in ["copy", "save", "back"].iter().zip(&mut others) {
            checked(session);
            assert_eq!(session.hash(), first.hash(), "{way}, tick {}", first.tick.0);
        }
    }
    let check = agentengine_sim::check::<State<Crossing>>(&first.finish()?)?;
    assert!(check.compared > 2 && check.difference.is_none(), "{check:?}");
    Ok(())
}
