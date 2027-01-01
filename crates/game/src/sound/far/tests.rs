use super::*;
use crate::Navigation;
use crate::game::Sound;
use crate::sound::ways::Paths;
use crate::sound::{Around, Ear, Hearing, Now, SoundSource};
use agentengine_core::{Tick, Transform3D};
use agentengine_nav::{NavSettings, Piece};
use agentengine_physics::{Collider, Physics};
use agentengine_reflect::{Reflect, Value};
use agentengine_world::{Entity, Transform, World};
use std::cell::Cell;

#[derive(Reflect)]
pub(in crate::sound) struct Hall {
    pub(in crate::sound) physics: Physics,
    navigation: Navigation,
}

fn wall(world: &mut World, at: Vec3, size: Vec3) -> Entity {
    let id = world.spawn("partition");
    world.with(id, Transform::at(at)).with(id, Collider::cuboid(size));
    id
}

/// Boxes from one corner to the other, and a ramp from its lower edge, both
/// for the physics and the mesh.
fn hall(boxes: &[[f32; 6]], ramp: Option<[Vec3; 4]>) -> (World, Hall) {
    let mut world = World::new();
    let mut pieces = Vec::new();
    for (i, &[x, y, z, right, top, back]) in boxes.iter().enumerate() {
        let (from, to) = (Vec3::new(x, y, z), Vec3::new(right, top, back));
        wall(&mut world, from.lerp(to, 0.5), to - from);
        pieces.push((format!("box{i}"), Piece::block(Aabb::new(from, to - from))));
    }
    if let Some(slope) = ramp {
        let below = [slope[2], slope[3]].map(|at| Vec3 { y: slope[0].y, ..at });
        let id = world.spawn("ramp");
        world.with(id, Transform::default()).with(id, Collider::hull([&slope[..], &below].concat()));
        pieces.push(("ramp".to_string(), Piece::triangles(&slope, &[0, 1, 2, 0, 2, 3]).two_sided()));
    }
    let mut navigation = Navigation::default();
    navigation.mesh = NavMesh::build(NavSettings::default(), pieces).unwrap();
    let mut physics = Physics::new();
    physics.sync(&mut world);
    (world, Hall { physics, navigation })
}

fn sound(at: Vec3) -> Sound {
    Sound { range: Some(500.), ..Sound::new("bell", at) }
}

fn with_rays<T>(hall: &Hall, world: &World, ear: Vec3, limit: u32, ask: impl FnOnce(&Rays) -> T) -> (T, u32) {
    with_game(hall, hall, world, ear, limit, ask)
}

fn with_game<T>(
    game: &dyn Reflect,
    hall: &Hall,
    world: &World,
    ear: Vec3,
    limit: u32,
    ask: impl FnOnce(&Rays) -> T,
) -> (T, u32) {
    let actual = Cell::new(0);
    let walls = |from, to, flat| {
        actual.set(actual.get() + 1);
        hall.physics.wall_between(from, to, flat)
    };
    let around = Around {
        world: Some(world),
        ear: Ear::Space(Transform3D { origin: ear, ..Transform3D::IDENTITY }),
        walls: &walls,
        more: &[],
        hits: &|_, _, _, _| None,
        motion: None,
        game: Some(game),
        now: None,
        usual: Some(Hearing { doors: true, measure: false, rays: limit, ..Hearing::default() }),
    };
    let spent = Cell::new(0);
    let answer = ask(&Rays::limited(&around, &spent, limit));
    assert_eq!(actual.get(), spent.get());
    assert!(actual.get() <= limit);
    (answer, actual.get())
}

/// One picture. How often it searched the mesh.
fn listen(paths: &mut Paths, hall: &Hall, world: &World, ear: Vec3, sounds: &[Sound], limit: u32) -> u8 {
    with_rays(hall, world, ear, limit, |ask| paths.work(ask, &[], sounds.iter(), 1.));
    assert!(paths.mesh.searches <= 2);
    paths.mesh.searches
}

/// The mesh alone, without gaps or marks. Its answer, the searches and the rays.
fn alone(hall: &Hall, world: &World, trail: &mut Trail, ear: Vec3, sound: Vec3) -> (Option<Route>, u8, u32) {
    let mut mesh = Mesh::default();
    let (way, rays) = with_rays(hall, world, ear, 160, |ask| mesh.route(ask, trail, ear, sound, 500.));
    (way, mesh.searches, rays)
}

/// Two halves of a room, open only at one far end of the wall between them.
pub(in crate::sound) fn corner() -> (World, Hall) {
    hall(&[[-24., -1., -12., 24., 0., 12.], [-24., 0., -0.5, 18., 24., 0.5]], None)
}

pub(in crate::sound) const EAR: Vec3 = Vec3::new(0., 1.5, 9.);
pub(in crate::sound) const SOURCE: Vec3 = Vec3::new(0., 1.5, -9.);

/// Five by four rooms. The rows meet only in the middle column, so there is
/// one way between two rooms. The doors are not in line.
fn maze(up: f32) -> (World, Hall) {
    let mut boxes = Vec::new();
    for column in 0..5 {
        for row in 0..4 {
            let (x, z) = (column as f32 * 8., row as f32 * 8.);
            if column < 4 {
                let door = z + 4. + shift(column, row);
                boxes.push([x + 7.75, -1., z, x + 8.25, 12., door - 1.]);
                boxes.push([x + 7.75, -1., door + 1., x + 8.25, 12., z + 8.]);
            }
            if row < 3 && column == 2 {
                let door = x + 4. + shift(column, row);
                boxes.push([x, -1., z + 7.75, door - 1., 12., z + 8.25]);
                boxes.push([door + 1., -1., z + 7.75, x + 8., 12., z + 8.25]);
            } else if row < 3 {
                boxes.push([x, -1., z + 7.75, x + 8., 12., z + 8.25]);
            }
        }
    }
    // Otherwise a sound could go around the outside.
    boxes.extend([[-0.5, -1., 0., 0., 12., 32.], [40., -1., 0., 40.5, 12., 32.]]);
    boxes.extend([[0., -1., -0.5, 40., 12., 0.], [0., -1., 32., 40., 12., 32.5]]);
    boxes.push([0., -1., 0., 40., 0., 16.]);
    if up == 0. {
        boxes.push([0., -1., 16., 40., 0., 32.]);
        return hall(&boxes, None);
    }
    // The two rows at the back are higher. A ramp begins behind the door.
    boxes.push([0., -1., 16., 16.25, up, 32.]);
    boxes.push([23.75, -1., 16., 40., up, 32.]);
    boxes.push([16.25, -1., 22., 23.75, up, 32.]);
    let slope = [[23.75, 0., 16.], [16.25, 0., 16.], [16.25, up, 22.], [23.75, up, 22.]];
    hall(&boxes, Some(slope.map(|[x, y, z]| Vec3::new(x, y, z))))
}

fn shift(column: i32, row: i32) -> f32 {
    // Not beside the ramp.
    if (column + row) % 2 == 0 || (column, row) == (1, 2) { 1.5 } else { -1.5 }
}

#[test]
fn twenty_rooms_without_marks_lead_to_the_right_first_door() {
    for up in [0., 2.] {
        let (world, hall) = maze(up);
        let before = (state_hash(&world), state_hash(&hall.navigation.mesh));
        let (mut right, mut all) = (0, 0);
        let place = |(column, row): (i32, i32), above: f32| {
            let floor = if row < 2 { 0. } else { up };
            let z = if (column, row) == (2, 2) { 23. } else { row as f32 * 8. + 4. };
            Vec3::new(column as f32 * 8. + 4., floor + above, z)
        };
        for room in [(0, 0), (2, 1), (4, 3), (1, 2)] {
            let ear = place(room, 1.6);
            let others = (0..20).map(|i| (i % 5, i / 5)).filter(|&other| other != room).collect::<Vec<_>>();
            let sounds = others.iter().map(|&other| sound(place(other, 1.2))).collect::<Vec<_>>();
            let mut paths = Paths::default();
            let mut searches = 0;
            for _ in 0..60 {
                searches += listen(&mut paths, &hall, &world, ear, &sounds, 160);
            }
            assert!(searches <= 19);
            assert_eq!(listen(&mut paths, &hall, &world, ear, &sounds, 160), 0);
            let mut misses = Vec::new();
            let mut mesh = 0;
            for (&other, sound) in others.iter().zip(&sounds) {
                let track = paths.get(sound).unwrap();
                let crate::game::Place::At(at) = sound.place else { unreachable!() };
                // Along the own row first, then along the middle column.
                let aimed = track.air.from.unwrap_or(at) - ear;
                let to = if other.1 == room.1 { other.0 } else { 2 };
                let off = if to == room.0 {
                    let row = if other.1 > room.1 { room.1 } else { room.1 - 1 };
                    let part = ((row + 1) as f32 * 8. - ear.z) / aimed.z;
                    if part > 0. { ear.x + aimed.x * part - 20. - shift(2, row) } else { f32::INFINITY }
                } else {
                    let column = if to > room.0 { room.0 } else { room.0 - 1 };
                    let part = ((column + 1) as f32 * 8. - ear.x) / aimed.x;
                    let door = room.1 as f32 * 8. + 4. + shift(column, room.1);
                    if part > 0. { ear.z + aimed.z * part - door } else { f32::INFINITY }
                };
                if track.wall > 0. && track.route.is_none() || off.abs() > 1.1 {
                    // A step aside past two walls at once aims between them.
                    assert!(!track.via_mesh, "the mesh leads to {other:?} beside the door by {off} m");
                    misses.push((other, off));
                }
                mesh += usize::from(track.via_mesh);
                if let Some(route) = track.route {
                    assert!(route.via.iter().all(Option::is_none));
                    for leg in route.points().windows(2) {
                        assert!(hall.physics.wall_between(leg[0], leg[1], false).is_none());
                    }
                }
            }
            eprintln!("up {up}, ear in {room:?}: {mesh} of 19 over the mesh, wrong {misses:?}");
            assert!(mesh >= 5);
            right += sounds.len() - misses.len();
            all += sounds.len();
        }
        eprintln!("up {up}: {right} of {all} sounds through the right door");
        assert!(right * 10 >= all * 9);
        assert_eq!(before, (state_hash(&world), state_hash(&hall.navigation.mesh)));
    }
}

#[test]
fn a_ramp_through_the_floor_needs_a_turn_at_its_top() {
    let boxes = [[0., -1., 0., 10., 0., 20.], [0., 2.75, 0., 10., 3., 12.], [0., 0., 11.75, 6., 2.75, 12.]];
    let slope = [[7., 0., 19.], [10., 0., 19.], [10., 3., 12.], [7., 3., 12.]];
    let (world, hall) = hall(&boxes, Some(slope.map(|[x, y, z]| Vec3::new(x, y, z))));
    let (ear, sound) = (Vec3::new(3., 1.6, 17.), Vec3::new(8., 4., 2.));
    assert!(hall.physics.wall_between(ear, sound, false).is_some());
    let route = alone(&hall, &world, &mut Trail::default(), ear, sound).0.unwrap();
    assert!(route.points()[1..].iter().all(|at| at.y > 3.9), "{:?}", route.points());
}

#[test]
fn small_moves_and_bodies_nearby_do_not_prove_the_whole_way_again() {
    let (world, hall) = maze(0.);
    let (ear, sound) = (Vec3::new(4., 1.6, 4.), Vec3::new(36., 1.2, 20.));
    let mut trail = Trail::default();
    let (way, searches, rays) = alone(&hall, &world, &mut trail, ear, sound);
    assert!(way.unwrap().points().len() > 4 && searches == 1 && rays > 5);
    for (move_ear, move_sound, most) in [
        (Vec3::ZERO, Vec3::ZERO, 0),
        (Vec3::UP * 0.35, Vec3::ZERO, 1),
        (Vec3::DOWN * 0.3, Vec3::ZERO, 1),
        (Vec3::RIGHT * 0.2, Vec3::RIGHT * 0.2, 2),
    ] {
        let (way, searches, rays) = alone(&hall, &world, &mut trail, ear + move_ear, sound + move_sound);
        assert!(way.is_some() && searches == 0 && rays <= most, "{rays} rays for {move_ear:?}, {move_sound:?}");
    }
    let body = |x, z| Aabb::new(Vec3::new(x, 0., z), Vec3::new(1., 2., 2.));
    trail.invalidate(&[body(1., 0.5), body(6., 0.5)]);
    assert!(trail.is_open());
    // In the first door.
    trail.invalidate(&[body(7.5, 4.5)]);
    assert!(!trail.is_open());
}

#[test]
fn a_walk_keeps_the_way_and_searches_once_a_metre() {
    let (world, hall) = maze(0.);
    let sounds = [sound(Vec3::new(36., 1.2, 20.))];
    let mut paths = Paths::default();
    let mut searches = 0;
    // Four metres across the first room.
    for picture in 0..=50 {
        let ear = Vec3::new(2. + 0.08 * picture as f32, 1.6, 4.);
        searches += listen(&mut paths, &hall, &world, ear, &sounds, 160);
        assert!(paths.get(&sounds[0]).unwrap().via_mesh, "no way in picture {picture}");
    }
    assert!((4..=5).contains(&searches), "{searches} searches");
}

#[test]
fn a_fence_below_the_ear_stays_open_and_a_closed_door_does_not() {
    let (mut world, mut hall) = corner();
    let fence = wall(&mut world, Vec3::new(21., 0.5, 0.), Vec3::new(6., 1., 0.25));
    hall.physics.sync(&mut world);
    assert!(hall.physics.wall_between(Vec3::new(21., 0.5, 3.), Vec3::new(21., 0.5, -3.), false).is_some());
    let mut trail = Trail::default();
    assert!(alone(&hall, &world, &mut trail, EAR, SOURCE).0.is_some());
    world.get_mut::<Transform>(fence).unwrap().scale.y = 24.;
    hall.physics.sync(&mut world);
    assert!(alone(&hall, &world, &mut Trail::default(), EAR, SOURCE).0.is_none());
}

#[test]
fn a_camera_above_the_head_still_hears_through_a_door() {
    // The door is two metres high.
    let (mut world, mut hall) = corner();
    wall(&mut world, Vec3::new(21., 13., 0.), Vec3::new(6., 22., 1.));
    hall.physics.sync(&mut world);
    for above in [1.6, 4.] {
        let ear = Vec3 { y: above, ..EAR };
        assert!(alone(&hall, &world, &mut Trail::default(), ear, SOURCE).0.is_some(), "{above} m above the ground");
    }
}

#[test]
fn a_panel_outside_the_gap_search_closes_and_opens_without_a_mesh_edit() {
    let (mut world, mut hall) = corner();
    let sounds = [sound(SOURCE)];
    let mut paths = Paths::default();
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds, 160), 1);
    assert!(paths.get(&sounds[0]).unwrap().via_mesh);
    let panel = wall(&mut world, Vec3::new(21., 12., 0.), Vec3::new(6., 24., 0.25));
    hall.physics.sync(&mut world);
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds, 0), 0);
    assert!(paths.get(&sounds[0]).unwrap().route.is_none());
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds, 160), 0);
    assert!(paths.get(&sounds[0]).unwrap().route.is_none());
    world.get_mut::<Transform>(panel).unwrap().position.x = 40.;
    hall.physics.sync(&mut world);
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds, 160), 0);
    assert!(paths.get(&sounds[0]).unwrap().via_mesh);
}

#[test]
fn even_one_ray_at_a_time_finishes_a_route_and_never_publishes_half_of_it() {
    let (world, hall) = corner();
    let mut paths = Paths::default();
    let sounds = [sound(SOURCE)];
    let mut calls = 0;
    for _ in 0..160 {
        calls += listen(&mut paths, &hall, &world, EAR, &sounds, 1);
        let track = paths.get(&sounds[0]).unwrap();
        if let Some(route) = track.route {
            assert!(track.via_mesh);
            assert!(route.points().iter().any(|p| p.x > 18.));
            assert_eq!(calls, 1);
            return;
        }
        assert!(track.wall > 0.);
    }
    panic!("the walking path never finished");
}

#[test]
fn movement_is_counted_from_the_last_search_in_physical_metres() {
    let (mut world, mut hall) = corner();
    let id = world.spawn("bell");
    for unit in [1., 2.] {
        hall.physics = Physics::with_unit(unit);
        hall.physics.sync(&mut world);
        let mut paths = Paths::default();
        for (ear, at, calls) in [(0., 0., 1), (0., 0.4, 0), (0., 0.8, 0), (0., 1., 1), (0.7, 1., 0), (1., 1., 1)] {
            let ear = EAR + Vec3::RIGHT * f64::from(ear * unit);
            let at = SOURCE + Vec3::RIGHT * f64::from(at * unit);
            let bell = Sound { by: Some(id), follows: true, ..sound(at) };
            assert_eq!(listen(&mut paths, &hall, &world, ear, std::slice::from_ref(&bell), 160), calls);
            let route = paths.get(&bell).unwrap().route.unwrap();
            assert_eq!(route.points().first(), Some(&ear));
            assert_eq!(route.points().last(), Some(&at));
            for leg in route.points().windows(2) {
                assert!(hall.physics.wall_between(leg[0], leg[1], false).is_none());
            }
        }
    }
}

#[test]
fn a_path_longer_than_the_range_leaves_nothing_behind() {
    let (world, hall) = corner();
    for (range, open) in [(25., false), (100., true)] {
        let mut trail = Trail::default();
        let mut mesh = Mesh::default();
        let (way, _) = with_rays(&hall, &world, EAR, 160, |ask| mesh.route(ask, &mut trail, EAR, SOURCE, range));
        assert_eq!((way.is_some(), trail.area().is_some(), mesh.searches), (open, open, 1), "range {range}");
        assert!(!mesh.waits(&trail));
    }
}

#[test]
fn a_walk_without_any_way_asks_the_mesh_only_every_four_metres() {
    let (world, mut hall) = corner();
    hall.navigation.mesh = divided();
    let mut trail = Trail::default();
    let mut searches = 0;
    for step in 0..=48 {
        let ear = EAR + Vec3::LEFT * (0.25 * f64::from(step));
        searches += alone(&hall, &world, &mut trail, ear, SOURCE).1;
    }
    assert_eq!(searches, 4);
}

#[test]
fn a_mesh_inside_a_level_of_the_game_is_found() {
    #[derive(Reflect)]
    struct Campaign {
        level: Hall,
    }
    let (world, hall) = corner();
    let game = Campaign { level: hall };
    let mut trail = Trail::default();
    let route = |ask: &Rays| Mesh::default().route(ask, &mut trail, EAR, SOURCE, 100.);
    assert!(with_game(&game, &game.level, &world, EAR, 160, route).0.is_some());
}

/// A wall with a door at each end.
fn two_doors() -> (World, Hall) {
    hall(&[[-24., -1., -12., 24., 0., 12.], [-18., 0., -0.5, 18., 24., 0.5]], None)
}

#[test]
fn a_fire_in_the_nearest_door_does_not_send_the_sound_to_the_other() {
    let (world, mut hall) = two_doors();
    let ear = EAR + Vec3::RIGHT * 6.;
    let fire = Aabb::new(Vec3::new(18., -1., -2.), Vec3::new(6., 3., 4.));
    hall.navigation.mesh.put("fire", Piece::zone(fire, "fire")).unwrap();
    for cost in [1000., f32::INFINITY] {
        hall.navigation.mesh.set_area_cost("fire", cost);
        assert!(hall.navigation.mesh.path(ear, SOURCE).unwrap().points().any(|at| at.x < -18.));
        let way = alone(&hall, &world, &mut Trail::default(), ear, SOURCE).0.unwrap();
        assert!(way.points()[1..way.points().len() - 1].iter().all(|at| at.x > 17.), "{:?}", way.points());
    }
}

#[test]
fn between_two_equal_doors_the_old_way_stays_until_the_new_one_is_proven() {
    let (world, hall) = two_doors();
    let mut trail = Trail::default();
    let mut sides = Vec::new();
    for step in 0..=60 {
        let ear = EAR + Vec3::RIGHT * (0.1 * f64::from(step) - 3.);
        // One ray looks after the old way, and only two are left for the new one.
        let rays = if step == 0 { 160 } else { 3 };
        let mut mesh = Mesh::default();
        let (way, _) = with_rays(&hall, &world, ear, rays, |ask| mesh.route(ask, &mut trail, ear, SOURCE, 500.));
        let way = way.unwrap_or_else(|| panic!("no way in step {step}"));
        sides.push(way.points()[1].x > 0.);
    }
    sides.dedup();
    assert_eq!(sides, [false, true]);
}

fn divided() -> NavMesh {
    let slab = |z| Piece::block(Aabb::new(Vec3::new(-24., -1., z), Vec3::new(48., 1., 9.)));
    NavMesh::build(NavSettings::default(), [("north", slab(3.)), ("south", slab(-12.))]).unwrap()
}

#[test]
fn failed_searches_take_turns_too_and_a_walking_link_cannot_open_a_wall() {
    let (world, mut hall) = corner();
    let mut paths = Paths::default();
    hall.navigation.mesh = divided();
    let sounds = [-2., -1., 0., 1., 2.].map(|x| sound(SOURCE + Vec3::RIGHT * x));
    let mut calls = Vec::new();
    for _ in 0..12 {
        calls.push(listen(&mut paths, &hall, &world, EAR, &sounds, 160));
        assert!(sounds.iter().all(|s| paths.get(s).unwrap().route.is_none()));
    }
    assert_eq!(calls.iter().sum::<u8>(), 5);
    assert_eq!(calls.last(), Some(&0));
    let link = agentengine_nav::Link::new(Vec3::new(0., 0., 4.), Vec3::new(0., 0., -4.));
    hall.navigation.mesh.put_link("cross", link).unwrap();
    assert!(hall.navigation.mesh.path(EAR, SOURCE).is_ok());
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds[2..3], 160), 1);
    assert!(paths.get(&sounds[2]).unwrap().route.is_none());
}

/// What `inspect` tells of the only sound, and the rays for it.
fn inspect(hall: &Hall, world: &World, now: &Now, ear: Vec3) -> (Value, u32) {
    let folder = tempfile::tempdir().unwrap();
    let library = crate::library::Library::new(folder.path().to_owned());
    let rays = Cell::new(0);
    let walls = |from, to, flat| {
        rays.set(rays.get() + 1);
        hall.physics.wall_between(from, to, flat)
    };
    let around = Around {
        world: Some(world),
        ear: Ear::Space(Transform3D { origin: ear, ..Transform3D::IDENTITY }),
        walls: &walls,
        more: &[],
        hits: &|_, _, _, _| None,
        motion: None,
        game: Some(hall),
        now: Some(now),
        usual: Some(Hearing { doors: true, measure: false, ..Hearing::default() }),
    };
    (now.list(&around, Tick(1), &library, [1.; 4], 10).remove(0), rays.get())
}

fn click(world: &mut World, at: Vec3) {
    let id = world.spawn("click");
    let own = SoundSource { range: Some(150.), ..SoundSource::new("click") };
    world.with(id, Transform::at(at)).with(id, own);
}

#[test]
fn a_way_with_more_than_eight_turns_is_told_as_a_wall() {
    // Each baffle has two corners.
    for (baffles, open) in [(3, true), (6, false)] {
        let end = (baffles + 1) as f32 * 4.;
        let mut boxes =
            vec![[0., -1., 0., end, 0., 8.], [-0.5, -1., 0., 0., 12., 8.], [end, -1., 0., end + 0.5, 12., 8.]];
        boxes.extend([[0., -1., -0.5, end, 12., 0.], [0., -1., 8., end, 12., 8.5]]);
        for i in 1..=baffles {
            let (x, z) = (i as f32 * 4., if i % 2 == 0 { 2. } else { 0. });
            boxes.push([x - 0.25, 0., z, x + 0.25, 12., z + 6.]);
        }
        let (mut world, hall) = hall(&boxes, None);
        let (ear, at) = (Vec3::new(2., 1.6, 4.), Vec3::new(end - 2., 1.2, 4.));
        assert!(hall.navigation.mesh.path(ear, at).is_ok());
        click(&mut world, at);
        let (heard, _) = inspect(&hall, &world, &Now::default(), ear);
        assert_eq!(heard.get("via").is_some_and(|via| *via == "mesh"), open, "{heard}");
        assert_eq!(heard.get("way").is_some(), open);
        assert_eq!(heard.get("muffled").is_some_and(|wall| *wall == 1.), !open, "{heard}");
    }
}

#[test]
fn inspection_reuses_a_mesh_route_until_the_ground_changes_even_at_the_same_version() {
    let (mut world, mut hall) = corner();
    click(&mut world, SOURCE);
    let now = Now::default();
    let (first, rays) = inspect(&hall, &world, &now, EAR);
    assert_eq!(first["via"], "mesh");
    assert!(rays > 0 && rays <= 160);
    assert_eq!(inspect(&hall, &world, &now, EAR), (first, 0));
    let other = divided();
    assert_eq!(hall.navigation.mesh.version(), other.version());
    hall.navigation.mesh = other;
    let (next, _) = inspect(&hall, &world, &now, EAR);
    assert!(next.get("via").is_none());
    assert!(next.get("muffled").is_some());
}

#[test]
fn straight_and_gap_answers_cost_no_search_and_a_longer_way_must_be_in_range() {
    let (world, hall) = corner();
    let mut paths = Paths::default();
    let clear = sound(Vec3::new(5., 1.5, 9.));
    assert_eq!(listen(&mut paths, &hall, &world, EAR, std::slice::from_ref(&clear), 160), 0);
    assert_eq!(paths.get(&clear).unwrap().wall, 0.);
    let near = sound(Vec3::new(17., 1.5, -9.));
    let ear = Vec3::new(17., 1.5, 9.);
    assert_eq!(listen(&mut paths, &hall, &world, ear, std::slice::from_ref(&near), 160), 0);
    let gap = paths.get(&near).unwrap();
    assert!(gap.route.is_some() && !gap.via_mesh);
    let short = Sound { range: Some(25.), ..sound(SOURCE) };
    assert_eq!(listen(&mut paths, &hall, &world, EAR, std::slice::from_ref(&short), 160), 1);
    let track = paths.get(&short).unwrap();
    assert!(track.route.is_none() && track.wall > 0.99);
}

#[test]
fn cached_ways_are_still_available_after_the_two_searches_are_spent() {
    let (world, hall) = corner();
    let sounds = [sound(SOURCE), sound(SOURCE + Vec3::LEFT), sound(SOURCE + Vec3::RIGHT)];
    let mut paths = Paths::default();
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds[..1], 160), 1);
    assert_eq!(listen(&mut paths, &hall, &world, EAR, &sounds, 160), 2);
    for sound in &sounds {
        assert!(paths.get(sound).unwrap().via_mesh);
    }
}

#[test]
fn a_small_move_still_needs_a_clear_first_and_last_leg() {
    for listener in [false, true] {
        let (mut world, mut hall) = corner();
        let mut paths = Paths::default();
        let id = world.spawn("bell");
        let mut bell = Sound { by: Some(id), follows: true, ..sound(SOURCE) };
        let mut ear = EAR;
        assert_eq!(listen(&mut paths, &hall, &world, ear, std::slice::from_ref(&bell), 160), 1);
        let route = paths.get(&bell).unwrap().route.unwrap();
        let line = route.points();
        let (end, turn) = if listener { (EAR, line[1]) } else { (SOURCE, line[line.len() - 2]) };
        let across = end.direction_to(turn).cross(Vec3::UP).normalized();
        let moved = end + across * 0.8;
        // The post misses the checked leg, but cuts the one after the move.
        wall(&mut world, moved.lerp(turn, 0.5), Vec3::new(0.12, 4., 0.12));
        hall.physics.sync(&mut world);
        assert!(hall.physics.wall_between(end, turn, false).is_none());
        assert!(hall.physics.wall_between(moved, turn, false).is_some());
        assert_eq!(listen(&mut paths, &hall, &world, ear, std::slice::from_ref(&bell), 160), 0);
        assert!(paths.get(&bell).unwrap().via_mesh);
        if listener {
            ear = moved;
        } else {
            bell.place = crate::game::Place::At(moved);
        }
        assert_eq!(listen(&mut paths, &hall, &world, ear, std::slice::from_ref(&bell), 160), 0);
        if let Some(other) = paths.get(&bell).unwrap().route {
            for leg in other.points().windows(2) {
                assert!(hall.physics.wall_between(leg[0], leg[1], false).is_none());
            }
        }
    }
}

#[test]
fn a_mesh_alone_is_no_evidence_that_any_leg_is_clear() {
    let (world, hall) = corner();
    let around = Around {
        world: Some(&world),
        game: Some(&hall.navigation.mesh),
        ear: Ear::Space(Transform3D { origin: EAR, ..Transform3D::IDENTITY }),
        walls: &|_, _, _| panic!("no physics"),
        more: &[],
        hits: &|_, _, _, _| None,
        motion: None,
        now: None,
        usual: Some(Hearing { doors: true, ..Hearing::default() }),
    };
    let spent = Cell::new(0);
    let ask = Rays::limited(&around, &spent, 160);
    let mut mesh = Mesh::default();
    assert!(mesh.route(&ask, &mut Trail::default(), EAR, SOURCE, 100.).is_none());
    assert_eq!((mesh.searches, spent.get()), (0, 0));
}
