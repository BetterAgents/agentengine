//! The worker world contains neighbouring inputs even when the live world does not.
use super::*;
use crate::nav::{NoPath, Obstacle, WalkerState, navigate};
use agentengine_core::Vec2;
use agentengine_nav::{NavMap, PreparedTiles, TileResolver};
use agentengine_reflect::{Reader, copy_with, load_with, save, state_hash};
use std::sync::Arc;

const WEST: [i32; 2] = [0, 0];
const EAST: [i32; 2] = [1, 0];

fn at(x: f32) -> Vec3 {
    Vec3::new(x, 0., 8.)
}

#[test]
fn a_way_has_no_step_that_a_character_cannot_climb() {
    let character = agentengine_physics::Character::default();
    assert!(NavSettings::default().step <= character.step_height);
}

fn map() -> NavMap {
    let settings = NavSettings { cell: Some(0.25), ..NavSettings::default() };
    NavMap::new(settings, 32., [WEST, EAST]).unwrap()
}

fn owner(world: &World, id: Entity) -> Option<[i32; 2]> {
    match world.name(id)? {
        "east" => Some(EAST),
        "extra" | "visitor" => None,
        _ => Some(WEST),
    }
}

fn terrain() -> (World, Physics) {
    let mut world = World::new();
    let mut physics = Physics::new();
    physics.add_heights("level", Vec2::splat(32.), 33, &vec![0.0002; 33 * 33]);
    for (name, x) in [("west", 16.), ("east", 48.)] {
        let id = world.spawn(name);
        let shape = Shape::Model { name: "level".to_owned(), hull: false };
        world.with(id, Transform::at(Vec3::new(x, 0., 16.))).with(id, Collider::from(shape));
    }
    let block = world.spawn("passing");
    world
        .with(block, Transform::at(at(6.)))
        .with(block, Collider::cuboid(Vec3::splat(2.)))
        .with(block, Obstacle::default());
    physics.sync(&mut world);
    assert!(physics.problems().is_empty());
    (world, physics)
}

fn crossing() -> (World, Physics) {
    let (mut world, physics) = terrain();
    let id = world.spawn("gate");
    world
        .with(id, Transform::at(at(8.)))
        .with(id, WalkLink { to: at(52.) - at(8.), cost: Some(0.1), ..WalkLink::default() });
    (world, physics)
}

fn prepare(map: &NavMap, cell: [i32; 2], world: &World, physics: &Physics) -> PreparedTiles {
    Navigation::prepare(map, cell, world, physics, |id| owner(world, id) == Some(cell)).unwrap()
}

fn look(nav: &mut Navigation, world: &World, physics: &Physics, tick: u64) {
    let faults = nav.look_streamed(world, physics, tick, |id| owner(world, id));
    assert!(faults.is_empty(), "{faults:?}");
}

#[test]
fn ordinary_navigation_keeps_its_save_and_hands_scene_links_to_their_cells() {
    #[derive(Reflect)]
    struct Ordinary {
        mesh: NavMesh,
        #[reflect(memory)]
        made: BTreeMap<String, u64>,
        links: BTreeSet<String>,
    }
    let map = map();
    let (world, physics) = crossing();
    let mut nav = Navigation::new(map.settings().clone()).unwrap();
    assert!(nav.look(&world, &physics, 1).is_empty());
    nav.mesh.put_link("extra", Link::new(at(3.), at(8.))).unwrap();
    nav.mesh.set_area_cost("road", 0.5);
    let old = Ordinary { mesh: nav.mesh.clone(), made: nav.made.clone(), links: nav.links.clone() };
    assert_eq!(state_hash(&nav), state_hash(&old));
    assert_eq!(save(&nav), save(&old));

    let [one, two] = [WEST, EAST].map(|cell| prepare(&map, cell, &world, &physics));
    assert!(nav.stream("field", &map, [(&one, 0, true)]).is_err());
    assert_eq!(save(&nav), save(&old));
    nav.stream("field", &map, [(&one, 4, true), (&two, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 2);
    assert_eq!(nav.mesh.links().len(), 2);
    assert!(nav.mesh.pieces().is_empty());
    nav.stream("field", &map, [(&two, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 3);
    assert_eq!(nav.mesh.links().keys().collect::<Vec<_>>(), ["extra"]);
    assert_eq!(nav.mesh.settings().areas["road"], 0.5);
}

#[test]
fn partial_ground_approaches_and_resumes_from_a_small_save_without_a_warm_cache() {
    let (bytes, hash) = {
        let map = map();
        let (world, physics) = crossing();
        let one = prepare(&map, WEST, &world, &physics);
        assert_eq!(one.tile_count(), map.tile_count(WEST).unwrap());
        assert!(one.owned().contains_key("west") && !one.owned().contains_key("passing"));
        let mut nav = Navigation::default();
        nav.stream("field", &map, [(&one, 1, false)]).unwrap();
        // Neither its own entities nor the neighbour from the worker are present yet.
        look(&mut nav, &World::new(), &Physics::new(), 1);
        assert!(!nav.is_new());
        assert_eq!(nav.mesh.installed(WEST), 1);
        assert_eq!(nav.mesh.nearest(at(6.)), Some(at(6.)));
        assert_eq!(nav.mesh.nearest(at(22.)), None);
        assert_eq!(nav.mesh.coarse_path(at(3.), at(52.)).unwrap(), [WEST, EAST]);
        assert!(nav.mesh.links().contains_key("gate"));
        let saved = save(&nav);
        let text = String::from_utf8(saved.clone()).unwrap();
        assert!(
            saved.len() < 700 && !text.contains("west") && !text.contains("gate") && !text.contains("heights"),
            "{text}"
        );
        (saved, state_hash(&nav))
    };
    let resolver = TileResolver::new(|key, map, cell, expected| {
        assert_eq!((key, cell), ("field", WEST));
        assert_eq!(map.cells().collect::<Vec<_>>(), [WEST, EAST]);
        assert_eq!(map.width(), 32.);
        assert_eq!(map.settings().cell, Some(0.25));
        let (world, physics) = crossing();
        let ready = prepare(map, cell, &world, &physics);
        assert_eq!(ready.hash(), expected);
        Ok(ready)
    });
    let (mut nav, notes): (Navigation, _) = load_with(&bytes, Reader::tolerant().give(Arc::new(resolver))).unwrap();
    assert!(notes.is_empty());
    assert_eq!(state_hash(&nav), hash);
    assert_eq!(save(&nav), bytes);
    let mut walkers = World::new();
    let id = walkers.spawn("traveller");
    walkers.with(id, Transform::at(at(3.))).with(id, Walker::default().with_goal(at(52.)));
    for _ in 0..240 {
        assert!(navigate(&mut walkers, &nav.mesh, 1. / 30.).is_empty());
        assert_eq!(walkers.get::<Walker>(id).unwrap().state, WalkerState::Approaching(NoPath::Unloaded));
    }
    assert!(walkers.get::<Transform>(id).unwrap().position.x > 15.5);
    let map = map();
    let (world, physics) = crossing();
    let [one, two] = [WEST, EAST].map(|cell| prepare(&map, cell, &world, &physics));
    nav.stream("field", &map, [(&two, 4, true), (&one, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 2);
    assert!(nav.mesh.pieces().is_empty());
    for _ in 0..750 {
        navigate(&mut walkers, &nav.mesh, 1. / 30.);
    }
    assert!(walkers.get::<Walker>(id).unwrap().has_arrived());
}

#[test]
fn links_survive_neighbour_changes_and_copies_but_leave_with_their_owner() {
    let map = map();
    let (mut world, physics) = crossing();
    let [one, two] = [WEST, EAST].map(|cell| prepare(&map, cell, &world, &physics));
    assert!(one.links().contains_key("gate") && two.links().is_empty());
    let mut nav = Navigation::default();
    let both = [(&one, 4, true), (&two, 4, true)];
    let takes_gate = |nav: &Navigation| {
        nav.mesh.path(at(3.), at(58.)).unwrap().stops.iter().any(|s| s.link.as_deref() == Some("gate"))
    };
    nav.stream("field", &map, both).unwrap();
    look(&mut nav, &world, &physics, 1);
    assert!(takes_gate(&nav));
    let copy = copy_with(&nav, Reader::tolerant()).unwrap().0;
    let gate = world.find("gate").unwrap();
    world.get_mut::<WalkLink>(gate).unwrap().open = false;
    look(&mut nav, &world, &physics, 2);
    assert!(!takes_gate(&nav) && takes_gate(&copy));
    nav.stream("field", &map, [(&one, 4, true), (&two, 1, false)]).unwrap();
    look(&mut nav, &world, &physics, 3);
    assert_eq!(nav.mesh.installed(EAST), 1);
    assert!(nav.mesh.problems().is_empty());
    nav.stream("field", &map, [(&one, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 4);
    world.get_mut::<WalkLink>(gate).unwrap().to = at(54.) - at(8.);
    world.get_mut::<WalkLink>(gate).unwrap().open = true;
    look(&mut nav, &world, &physics, 5);
    assert_eq!(nav.mesh.links()["gate"].to, at(54.));
    assert!(nav.mesh.pieces().is_empty());
    nav.stream("field", &map, both).unwrap();
    look(&mut nav, &world, &physics, 6);
    assert!(takes_gate(&nav));
    nav.mesh.put_link("own", Link::new(at(2.), at(4.))).unwrap();
    world.remove::<WalkLink>(gate);
    look(&mut nav, &world, &physics, 7);
    assert!(!nav.mesh.links().contains_key("gate"));
    world.with(gate, WalkLink { to: at(52.) - at(8.), cost: Some(0.1), ..WalkLink::default() });
    look(&mut nav, &world, &physics, 8);
    assert!(takes_gate(&nav));
    nav.stream("field", &map, [(&two, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 9);
    assert!(nav.mesh.links().contains_key("own") && !nav.mesh.links().contains_key("gate"));
    assert!(takes_gate(&copy));
    nav.stream("field", &map, []).unwrap();
    look(&mut nav, &world, &physics, 10);
    assert_eq!(nav.mesh.tile_count(), 0);
    assert!(nav.mesh.pieces().is_empty());
}

#[test]
fn a_wall_changes_both_margins_and_only_live_edits_need_saving() {
    let map = Arc::new(map());
    let (mut world, mut physics) = terrain();
    let wall = world.spawn("wall");
    let closed = Transform::at(Vec3::new(32., 1., 16.));
    world.with(wall, closed).with(wall, Collider::cuboid(Vec3::new(2., 3., 34.)));
    physics.sync(&mut world);
    let [one, two] = [WEST, EAST].map(|cell| prepare(&map, cell, &world, &physics));
    let mut nav = Navigation::default();
    let both = [(&one, 4, true), (&two, 4, true)];
    let blocked = |nav: &Navigation| nav.mesh.path(at(3.), at(58.)).is_err();
    nav.stream("field", &map, both).unwrap();
    look(&mut nav, &world, &physics, 1);
    assert!(blocked(&nav));
    assert!(nav.mesh.pieces().is_empty());
    let initial = nav.clone();
    world.with(wall, Transform::at(Vec3::new(32., 1., 60.)));
    physics.sync(&mut world);
    look(&mut nav, &world, &physics, OFTEN);
    assert!(!blocked(&nav) && blocked(&initial));
    assert_eq!(nav.mesh.pieces().len(), 1);
    let bytes = save(&nav);
    assert!(!String::from_utf8_lossy(&bytes).contains("heights"));
    let (mut restored, _): (Navigation, _) = load_with(&bytes, Reader::tolerant().give(map.clone())).unwrap();
    assert_eq!(state_hash(&nav), state_hash(&restored));
    assert!(!blocked(&restored));
    world.with(wall, closed);
    physics.sync(&mut world);
    for n in [&mut nav, &mut restored] {
        n.stream("field", &map, both).unwrap();
        look(n, &world, &physics, 2 * OFTEN);
        assert!(blocked(n) && n.mesh.pieces().is_empty());
    }
    assert_eq!(save(&nav), save(&restored));
    world.despawn(wall);
    physics.sync(&mut world);
    look(&mut nav, &world, &physics, 3 * OFTEN);
    assert!(!blocked(&nav));
    assert_eq!(nav.mesh.hidden_pieces().collect::<Vec<_>>(), ["wall"]);
    let (mut again, _): (Navigation, _) = load_with(&save(&nav), Reader::tolerant().give(map)).unwrap();
    assert!(!blocked(&again));
    let extra = world.spawn("extra");
    world.with(extra, closed).with(extra, Collider::cuboid(Vec3::new(2., 3., 34.)));
    physics.sync(&mut world);
    look(&mut again, &world, &physics, 4 * OFTEN);
    assert!(blocked(&again));
    world.despawn(extra);
    physics.sync(&mut world);
    look(&mut again, &world, &physics, 5 * OFTEN);
    assert!(!blocked(&again) && again.mesh.pieces().is_empty());
}

#[test]
fn areas_apply_on_the_first_prefix_and_live_costs_leave_custom_costs_intact() {
    let map = map();
    let (mut world, physics) = terrain();
    let id = world.spawn("strip");
    let area = WalkArea { name: "mud".into(), size: Vec3::new(3., 2., 34.), cost: Some(f32::INFINITY) };
    world.with(id, Transform::at(Vec3::new(8., 0., 16.))).with(id, area);
    let one = prepare(&map, WEST, &world, &physics);
    let mut nav = Navigation::default();
    nav.mesh.set_area_cost("mud", 0.5);
    let path = |nav: &Navigation| nav.mesh.path(at(3.), at(13.));
    nav.stream("field", &map, [(&one, 1, false)]).unwrap();
    look(&mut nav, &World::new(), &Physics::new(), 1);
    assert_eq!(path(&nav), Err(NoPath::Forbidden));
    nav.stream("field", &map, [(&one, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 2);
    assert_eq!(path(&nav), Err(NoPath::Forbidden));
    world.get_mut::<WalkArea>(id).unwrap().cost = None;
    look(&mut nav, &world, &physics, 3);
    assert!(path(&nav).is_ok());
    assert_eq!(nav.mesh.settings().areas["mud"], 0.5);
    assert!(nav.mesh.pieces().is_empty());
    world.get_mut::<WalkArea>(id).unwrap().cost = Some(f32::INFINITY);
    world.with(id, Transform::at(Vec3::new(23., 0., 16.)));
    look(&mut nav, &world, &physics, OFTEN);
    assert!(path(&nav).is_ok());
    assert_eq!(nav.mesh.path(at(18.), at(29.)), Err(NoPath::Forbidden));
}

#[test]
fn an_area_in_a_margin_uses_its_own_cost_until_its_owner_arrives() {
    let map = map();
    let (mut world, physics) = terrain();
    let id = world.spawn("strip");
    let area = WalkArea { name: "mud".into(), size: Vec3::new(3., 2., 34.), cost: Some(f32::INFINITY) };
    world.with(id, Transform::at(Vec3::new(36., 0., 16.))).with(id, area);
    let [one, two] = [WEST, EAST].map(|cell| prepare(&map, cell, &world, &physics));
    let mut nav = Navigation::default();
    nav.stream("field", &map, [(&two, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 1);
    assert_eq!(nav.mesh.path(at(33.), at(43.)), Err(NoPath::Forbidden));
    world.get_mut::<WalkArea>(id).unwrap().cost = None;
    nav.stream("field", &map, [(&one, 1, false), (&two, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 2);
    assert!(nav.mesh.path(at(33.), at(43.)).is_ok());
    world.remove::<WalkArea>(id);
    nav.stream("field", &map, [(&one, 4, true), (&two, 4, true)]).unwrap();
    look(&mut nav, &world, &physics, 3);
    assert!(nav.mesh.path(at(33.), at(43.)).is_ok());
    assert_eq!(nav.mesh.hidden_pieces().collect::<Vec<_>>(), ["strip (area)"]);
}

#[test]
fn a_failed_edit_is_tried_again_on_the_next_tick_also_after_a_restore() {
    let map = Arc::new(map());
    let (mut world, mut physics) = terrain();
    let gate = world.spawn("gate");
    world.with(gate, Transform::at(at(20.))).with(gate, WalkLink { to: at(4.), ..WalkLink::default() });
    let wall = world.spawn("wall");
    world.with(wall, Transform::at(Vec3::new(32., 1., 16.))).with(wall, Collider::cuboid(Vec3::new(2., 3., 34.)));
    physics.sync(&mut world);
    let [one, two] = [WEST, EAST].map(|cell| prepare(&map, cell, &world, &physics));
    let both = [(&one, 4, true), (&two, 4, true)];
    // The game has opened the wall since the cells were prepared.
    world.with(wall, Transform::at(Vec3::new(32., 1., 60.)));
    physics.sync(&mut world);

    // First without a fault: nothing is left to repeat. Then the cost goes back to that of the file, or to a new one.
    for (bad, good) in [(None, None), (Some(-1.), None), (Some(-1.), Some(0.5))] {
        let case = format!("cost {bad:?}, then {good:?}");
        let mut nav = Navigation::default();
        nav.stream("field", &map, both).unwrap();
        world.get_mut::<WalkLink>(gate).unwrap().cost = bad;
        let faults = nav.look_streamed(&world, &physics, 1, |id| owner(&world, id));
        assert_eq!(faults.len(), usize::from(bad.is_some()), "{faults:?}");
        assert!(faults.iter().all(|fault| fault.cause.contains("`gate`")), "{faults:?}");
        let path = |nav: &Navigation| nav.mesh.path(at(3.), at(58.));
        assert_eq!(path(&nav).is_err(), bad.is_some());

        let reader = || Reader::tolerant().give(map.clone());
        let (loaded, notes): (Navigation, _) = load_with(&save(&nav), reader()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let mut others = [loaded, copy_with(&nav, reader()).unwrap().0];
        world.get_mut::<WalkLink>(gate).unwrap().cost = good;
        for tick in 2..3 * OFTEN {
            for nav in others.iter_mut().chain([&mut nav]) {
                nav.stream("field", &map, both).unwrap();
                look(nav, &world, &physics, tick);
            }
            assert!(path(&nav).is_ok(), "{case}, tick {tick}");
            for other in &others {
                assert_eq!(path(other), path(&nav), "{case}, tick {tick}");
                assert_eq!(other.mesh.version(), nav.mesh.version(), "{case}, tick {tick}");
                assert_eq!(state_hash(other), state_hash(&nav), "{case}, tick {tick}");
            }
        }
    }
}
