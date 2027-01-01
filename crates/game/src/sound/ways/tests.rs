use super::paths::Paths;
use super::*;
use crate::Opening;
use crate::game::Sound;
use crate::sound::{Around, Ear, Hearing, Now, Room, SoundSource};
use agentengine_core::{Tick, Transform3D, Vec2};
use agentengine_physics::{Collider, Physics};
use agentengine_reflect::Reflect;
use agentengine_world::{Transform, World};
use std::cell::Cell;

const SOURCE: Vec3 = Vec3::new(0., 1.5, -4.);

fn ear(x: f32) -> Vec3 {
    Vec3::new(x, 1.5, 4.)
}

fn space(at: Vec3) -> Ear {
    Ear::Space(Transform3D { origin: at, ..Transform3D::IDENTITY })
}

fn scene<'a>(world: &'a World, ear: Ear) -> Around<'a> {
    Around {
        world: Some(world),
        ear,
        more: &[],
        walls: &|_, _, _| None,
        hits: &|_, _, _, _| None,
        motion: None,
        game: None,
        now: None,
        usual: Some(Hearing { doors: true, measure: false, ..Hearing::default() }),
    }
}

fn room(world: &mut World, name: &str, at: Vec3, size: Vec3) -> Entity {
    let entity = world.spawn(name);
    world.with(entity, Transform::at(at)).with(entity, Room { size: Some(size), ..Room::default() });
    entity
}

fn opening(world: &mut World, name: &str, at: Vec3, rooms: &[&str]) -> Entity {
    let entity = world.spawn(name);
    let rooms = rooms.iter().map(|name| name.to_string()).collect();
    world.with(entity, Transform::at(at)).with(entity, Opening { size: Vec2::new(1.2, 3.), rooms, open: true });
    entity
}

fn box_at(world: &mut World, at: Vec3, size: Vec3) -> Entity {
    let entity = world.spawn("wall");
    world.with(entity, Transform::at(at)).with(entity, Collider::cuboid(size));
    entity
}

fn door(marked: bool) -> (World, Physics) {
    doorway(marked, 0.6)
}

fn doorway(marked: bool, thickness: f32) -> (World, Physics) {
    let mut world = World::new();
    room(&mut world, "hall", SOURCE, Vec3::new(40., 3., 8.));
    room(&mut world, "court", ear(0.), Vec3::new(40., 3., 8.));
    if marked {
        opening(&mut world, "door", Vec3::ZERO, &[]);
    }
    for side in [-1., 1.] {
        box_at(&mut world, Vec3::new(side * 10.3, 1.5, 0.), Vec3::new(19.4, 3., thickness));
    }
    box_at(&mut world, Vec3::new(0., 6., 0.), Vec3::new(40., 6., thickness));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    (world, physics)
}

fn hear(paths: &mut Paths, around: &Around, sound: &Sound, glide: f32) -> (Option<Route>, Air, u32) {
    let count = Cell::new(0);
    let ask = Rays::limited(around, &count, around.hearing().unwrap().rays);
    paths.work(&ask, &around.rooms(), std::iter::once(sound), glide);
    let found = paths.get(sound).unwrap();
    (found.route, found.air, count.get())
}

fn here(paths: &mut Paths, world: &World, physics: &Physics, x: f32, glide: f32) -> (Option<Route>, Air, u32) {
    let walls = |from, to, flat| physics.wall_between(from, to, flat);
    let around = Around { game: Some(physics), walls: &walls, ..scene(world, space(ear(x))) };
    hear(paths, &around, &Sound::new("bell", SOURCE), glide)
}

#[test]
fn the_filter_reproduces_the_two_losses_and_a_closed_path_hands_over_to_the_wall() {
    let a = ear(3.);
    let path = |open| Route::through(a, &[Vec3::new(0.6, 1.5, 0.)], SOURCE, 1., open).unwrap();
    let route = path(1.);
    let air = route.air();
    let [low, high] = route.loss;
    assert!((low - 6.16).abs() < 0.02 && (high - 11.35).abs() < 0.05, "{route:?}");
    let four = air.gain.powi(2) / (1. + (4000. / air.cutoff_hz).powi(4));
    assert!((-10. * four.log10() - high).abs() < 0.001);
    let half = path(0.5).air();
    assert!((half.gain / air.gain - 0.5f32.sqrt()).abs() < 1e-5);
    let closed = path(1e-8).and_wall(1., 1.);
    let wall = Air::behind(1.);
    assert!((closed.air().gain - wall.gain).abs() < 1e-5);
    assert!((closed.air().cutoff_hz - wall.cutoff_hz).abs() < 0.1);
    assert!(closed.from.distance_to(SOURCE) < 1e-4);
    assert!(Route::through(a, &[], SOURCE, 1., 0.).is_none());
    assert!(Route::through(a, &[Vec3::INF], SOURCE, 1., 1.).is_none());
    assert!(Route::through(a, &[], SOURCE, f32::NAN, 1.).is_none());
}

#[test]
fn five_centimetres_past_the_edge_with_and_without_a_mark() {
    for marked in [true, false] {
        let (world, physics) = door(marked);
        let mut paths = Paths::default();
        let mut before = (0f32, Vec3::FORWARD);
        let (mut db, mut degrees, mut aim) = (0f32, 0f64, 0f64);
        for step in 0..=80 {
            let x = step as f32 * 0.05;
            let (route, air, count) = here(&mut paths, &world, &physics, x, 1. - (-1f32 / (60. * 0.09)).exp());
            let from = air.from.unwrap_or(SOURCE);
            let direction = ear(x).direction_to(from);
            let loss = -20. * air.gain.log10();
            db = db.max((loss - before.0).abs());
            degrees = degrees.max(before.1.angle_to(direction).to_degrees());
            before = (loss, direction);
            if x <= 1. {
                assert_eq!((route, air, count), (None, Air::default(), 1));
            }
            if x >= 1.3 {
                let route = route.expect("a way through the doorway");
                assert_eq!(route.via[0], world.find("door"));
                let gap = Vec3::new(0.6, 1.5, 0.);
                if marked {
                    assert!(route.points()[1].distance_to(gap) < 1e-4);
                }
                let target = ear(x).direction_to(gap);
                aim = aim.max(direction.angle_to(target).to_degrees()).max(route.first.angle_to(target).to_degrees());
                assert!((route.from.distance_to(ear(x)) - f64::from(route.length)).abs() < 1e-4);
                assert!(route.loss[1] >= route.loss[0] && route.detour >= 0.);
            }
        }
        eprintln!("marked {marked}, largest 5 cm step {db:.3} dB, {degrees:.3} degrees, gap error {aim:.3} degrees");
        assert!(db < 1. && degrees < 1. && aim < 3.);
        assert!(before.0 > 4., "walking into shadow must be audible");
    }
}

#[test]
fn sliding_panels_keep_the_edge_between_probes() {
    for width in [0.11, 0.13, 0.17, 0.21, 0.28, 0.34, 0.49, 0.55, 0.61, 0.75, 0.89, 1.05, 1.15] {
        let edge = width - 0.6;
        let x = edge * 8. / if edge < 0. { 3.7 } else { 4.3 };
        panel_steps(true, width, [x + 0.02, x - 0.03]);
    }
}

#[test]
fn a_nearly_open_panel_can_block_the_ideal_bend_between_clear_probes() {
    panel_steps(true, 1.10, [1., 1.05]);
}

#[test]
fn a_narrow_marked_gap_meets_the_straight_ray_smoothly() {
    panel_steps(true, 0.35, [-0.5, -0.55]);
}

#[test]
fn a_narrow_unmarked_gap_meets_the_straight_ray_smoothly() {
    panel_steps(false, 0.35, [-0.5, -0.55]);
}

fn panel_steps(marked: bool, opening: f32, positions: [f32; 2]) {
    let glide = 1. - (-1f32 / (60. * 0.09)).exp();
    let (mut db, mut turn, mut error) = (0f32, 0f64, 0f64);
    for side in [1., -1.] {
        let (mut world, mut physics) = door(marked);
        box_at(&mut world, Vec3::new(side * opening, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
        physics.sync(&mut world);
        for [start, end] in [positions, [positions[1], positions[0]]] {
            for warm in [1, 30] {
                let mut paths = Paths::default();
                let mut previous: Option<(f32, Vec3)> = None;
                for frame in 0..warm + 30 {
                    let x = side * if frame < warm { start } else { end };
                    let (route, air, rays) = here(&mut paths, &world, &physics, x, glide);
                    assert!(rays <= 160);
                    let direction = ear(x).direction_to(air.from.unwrap_or(SOURCE));
                    if let Some((gain, last)) = previous {
                        db = db.max((20. * (air.gain / gain).log10()).abs());
                        turn = turn.max(last.angle_to(direction).to_degrees());
                    }
                    if let Some(way) = route {
                        let gap = Vec3::new(side * (opening - 0.6), 1.5, 0.);
                        error = error.max(way.first.angle_to(ear(x).direction_to(gap)).to_degrees());
                    }
                    previous = Some((air.gain, direction));
                }
            }
        }
    }
    eprintln!("opening {opening}, marked {marked}, {db:.3} dB, {turn:.3} degrees, gap error {error:.3}");
    assert!(db < 1. && turn < 1. && error < 3.);
}

#[test]
fn closing_the_last_slit_cannot_give_it_the_power_of_a_wide_gap() {
    let (mut world, mut physics) = door(true);
    let panel = box_at(&mut world, Vec3::ZERO, Vec3::new(1.2, 3., 0.6));
    let mut paths = Paths::default();
    let mut levels = Vec::new();
    for width in [0.13, 0.11, 0.09, 0.06, 0.04, 0.02, 0.] {
        world.get_mut::<Transform>(panel).unwrap().position = Vec3::new(width, 1.5, 0.);
        physics.sync(&mut world);
        let (route, air, rays) = here(&mut paths, &world, &physics, 0., 1.);
        assert!(rays <= 160);
        levels.push((width, route, air.gain));
    }
    let gains = levels.iter().map(|&(_, _, gain)| gain).collect::<Vec<_>>();
    assert!(gains.windows(2).all(|pair| pair[1] <= pair[0] + 1e-5), "{gains:?}");
    for (width, route, gain) in levels {
        if width > 0. {
            let way = route.expect("the marked slit is still open");
            assert_eq!(way.via[0], world.find("door"));
            assert!((way.open - width / 1.2).abs() < 0.03, "width {width}, open {}", way.open);
        } else {
            assert!(route.is_none());
            assert_eq!(gain, Air::behind(1.).gain);
        }
    }
}

#[test]
fn a_nearly_open_panel_keeps_its_edge_with_three_approach_rays() {
    for budget in [9, 160] {
        crowded_panel(1.10, budget);
    }
}

#[test]
fn a_slit_still_reaches_a_moving_ear_with_two_approach_rays() {
    for budget in [8, 160] {
        crowded_panel(0.11, budget);
    }
}

#[test]
fn aperture_height_when_a_corner_also_passes() {
    crowded_panel(0.13, 8);
}

#[test]
fn aperture_height_when_a_corner_also_passes_in_a_full_picture() {
    crowded_panel(0.13, 160);
}

#[test]
fn aperture_height_tracks_both_sides_of_the_probe_positions() {
    for width in [0.04, 0.119, 0.121, 0.359, 0.361, 0.55] {
        for budget in [8, 160] {
            rising_ear(width, budget, 0.025);
        }
    }
}

fn crowded_panel(width: f32, budget: u32) {
    rising_ear(width, budget, 0.005);
}

fn rising_ear(width: f32, budget: u32, rise: f64) {
    let (mut world, mut physics) = door(true);
    let mark = world.find("door").unwrap();
    let narrow = width < 0.6;
    box_at(&mut world, Vec3::new(width, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    let mut sounds = vec![Sound::new("bell", SOURCE)];
    if budget == 160 {
        let court = world.find("court").unwrap();
        world.get_mut::<Room>(court).unwrap().size = Some(Vec3::new(200., 3., 8.));
        for i in 0..23 {
            let x = 18. + 3. * i as f32;
            let at = Vec3::new(x, 1.5, -4.);
            room(&mut world, "side", at, Vec3::new(2.5, 3., 8.));
            opening(&mut world, "sealed", Vec3::new(x, 0., 0.), &[]);
            sounds.push(Sound { range: Some(120.), ..Sound::new("bell", at) });
        }
        box_at(&mut world, Vec3::new(47., 1.5, 0.), Vec3::new(78., 3., 0.4));
        for i in 0..13 + usize::from(narrow) {
            sounds.push(Sound::new("bell", Vec3::new(i as f32, 1.5, 5.)));
        }
    }
    physics.sync(&mut world);
    let calls = Cell::new(0);
    let walls = |a: Vec3, b: Vec3, flat| {
        calls.set(calls.get() + 1);
        physics.wall_between(a, b, flat)
    };
    let glide = 1. - (-1f32 / (60. * 0.09)).exp();
    let mut paths = Paths::default();
    let mut previous: Option<(f32, Vec3)> = None;
    let mut worst = [0f64; 4];
    for frame in 0..80 {
        let moving = frame >= 32;
        let at = if narrow {
            ear(0.) + Vec3::UP * (rise * f64::from((frame - 31).max(0)))
        } else {
            ear(if moving { 1.05 } else { 1. })
        };
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(at)) };
        around.usual.as_mut().unwrap().rays = budget;
        let spent = Cell::new(0);
        calls.set(0);
        paths.work(&Rays::limited(&around, &spent, budget), &around.rooms(), sounds.iter(), glide);
        assert_eq!(spent.get(), calls.get());
        assert!(spent.get() <= budget);
        if frame == 32 {
            let probes = if budget == 160 { 120 } else { 5 };
            assert!(spent.get() >= sounds.len() as u32 + probes);
        }
        let track = paths.get(&sounds[0]).unwrap();
        let direction = at.direction_to(track.air.from.unwrap_or(SOURCE));
        if moving {
            let route = track.route.unwrap_or_else(|| panic!("width {width}, {budget} rays, frame {frame}"));
            assert_eq!(route.via[0], Some(mark));
            let gap = at.direction_to(Vec3::new(width - 0.6, (at.y + 1.5) * 0.5, 0.));
            let (gain, last) = previous.unwrap();
            worst[0] = worst[0].max(f64::from((20. * (track.air.gain / gain).log10()).abs()));
            worst[1] = worst[1].max(last.angle_to(direction).to_degrees());
            worst[2] = worst[2].max(route.first.angle_to(gap).to_degrees());
            worst[3] = worst[3].max(direction.angle_to(gap).to_degrees());
        }
        previous = Some((track.air.gain, direction));
    }
    eprintln!("width {width}, {budget} rays: {worst:.3?} dB, turn, measured and glided degrees");
    assert!(worst[0] < 1. && worst[1] < 1. && worst[2] < 3. && worst[3] < 3.);
}

#[test]
fn aperture_closing_past_a_corner_cannot_increase_the_level() {
    for side in [1., -1.] {
        let (mut world, mut physics) = door(true);
        let panel = box_at(&mut world, Vec3::ZERO, Vec3::new(1.2, 3., 0.6));
        let mut paths = Paths::default();
        let mut previous = None::<(f32, f32, Vec3)>;
        let mut error = 0f64;
        for width in [0.13, 0.11, 0.361, 0.359, 0.121, 0.119, 0.07, 0.04, 0.02, 0.005, 0.] {
            world.get_mut::<Transform>(panel).unwrap().position = Vec3::new(side * width, 1.5, 0.);
            physics.sync(&mut world);
            let walls = |a, b, flat| physics.wall_between(a, b, flat);
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
            around.usual.as_mut().unwrap().rays = 8;
            let (route, air, rays) = hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
            assert!(rays <= 8);
            if width == 0. {
                assert_eq!((route, air), (None, Air::behind(1.)));
                continue;
            }
            let way = route.unwrap();
            assert_eq!(way.via[0], world.find("door"));
            let gap = Vec3::new(side * (width - 0.6), 1.5, 0.);
            if let Some((old, gain, direction)) = previous
                && width < old
            {
                let db = 20. * (air.gain / gain).log10();
                assert!(db <= 1e-4, "{old} to {width}, {db:.3} dB");
                if old - width < 0.025 {
                    assert!(
                        db > -1. && direction.angle_to(way.first).to_degrees() < 1.,
                        "{old} to {width}, {db:.3} dB"
                    );
                }
            }
            error = error.max(way.first.angle_to(ear(0.).direction_to(gap)).to_degrees());
            previous = Some((width, air.gain, way.first));
        }
        assert!(error < 3., "{error:.3} degrees");
    }
}

#[test]
fn aperture_wider_gap_wins_on_either_side_of_a_post() {
    for side in [1., -1.] {
        let (mut world, mut physics) = door(true);
        // A stationary 6 cm gap and a second one on the far side of a post.
        box_at(&mut world, Vec3::new(-0.24 * side, 1.5, 0.), Vec3::new(0.6, 3., 0.6));
        let leaf = box_at(&mut world, Vec3::ZERO, Vec3::new(0.6, 3., 0.6));
        let mut paths = Paths::default();
        for width in [0.13, 0.121, 0.119, 0.08, 0.035, 0.08, 0.119, 0.121, 0.13] {
            world.get_mut::<Transform>(leaf).unwrap().position = Vec3::new((0.3 - width) * side, 1.5, 0.);
            physics.sync(&mut world);
            let walls = |a, b, flat| physics.wall_between(a, b, flat);
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
            for budget in [8, 160, 0] {
                around.usual.as_mut().unwrap().rays = budget;
                let (way, _, rays) = hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
                assert!(rays <= budget);
                let route = way.expect("the post divides two real openings");
                assert_eq!(route.via[0], world.find("door"));
                let p = route.points()[1];
                let sign = if width > 0.06 { side } else { -side };
                let gap = width.max(0.06);
                assert!(p.x * sign > 0.6 - gap && p.x.abs() < 0.6, "width {width}, point {p:?}");
                assert!((route.open - gap / 1.2).abs() < 0.001);
                let into = p + Vec3::BACK * 0.3;
                let out = p - Vec3::BACK * 0.3;
                for (a, b) in [(ear(0.), into), (into, out), (out, SOURCE)] {
                    assert!(physics.wall_between(a, b, false).is_none());
                }
            }
        }
    }
}

#[test]
fn aperture_bounds_cannot_replace_a_crossing_or_either_approach() {
    let (mut world, mut physics) = door(true);
    box_at(&mut world, Vec3::new(0.13, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    physics.sync(&mut world);
    // The bounds suggest a gap. The exact query sees another obstruction.
    for z in [-2., 0., 2.] {
        let walls = |a: Vec3, b: Vec3, flat| {
            physics.wall_between(a, b, flat).or_else(|| {
                ((a.z - z) * (b.z - z) <= 0.).then_some(agentengine_reflect::Wall {
                    entity: 123,
                    near: 0.1,
                    far: 0.1,
                    unit: 1.,
                })
            })
        };
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
        let mut paths = Paths::default();
        for budget in [8, 160, 0] {
            around.usual.as_mut().unwrap().rays = budget;
            let (route, air, rays) = hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
            assert!(rays <= budget);
            assert_eq!((route, air), (None, Air::behind(1.)), "z {z}, {budget} rays");
        }
    }
}

#[test]
fn aperture_under_a_lintel_or_above_a_sill_keeps_a_real_slit() {
    for (width, height, bottom) in [(1.30, 3.10, 0.), (1.30, 3.20, -0.2), (1.60, 3.6, -0.3)] {
        let (mut world, mut physics) = door(true);
        let mark = world.find("door").unwrap();
        world.get_mut::<Opening>(mark).unwrap().size = Vec2::new(width, height);
        world.get_mut::<Transform>(mark).unwrap().position.y = bottom;
        if bottom < 0. {
            box_at(&mut world, Vec3::new(0., -1.5, 0.), Vec3::new(40., 3., 0.6));
        }
        let panel = box_at(&mut world, Vec3::ZERO, Vec3::new(1.2, 3., 0.6));
        let mut paths = Paths::default();
        for x in [0.07, 0.04, 0.005, 0., -0.005, -0.04, -0.07] {
            world.get_mut::<Transform>(panel).unwrap().position = Vec3::new(x, 1.5, 0.);
            physics.sync(&mut world);
            for _ in 0..4 {
                let (way, air, rays) = here(&mut paths, &world, &physics, 0., 1.);
                assert!(rays <= 160);
                if x == 0. {
                    assert_eq!((way, air), (None, Air::behind(1.)));
                } else {
                    let way = way.unwrap_or_else(|| panic!("{width} by {height} at {bottom}, panel {x}"));
                    assert_eq!(way.via[0], Some(mark));
                    let target = ear(0.).direction_to(Vec3::new(x - x.signum() * 0.6, 1.5, 0.));
                    assert!(way.first.angle_to(target).to_degrees() < 3.);
                    assert!((way.open - x.abs() / width).abs() < 0.03, "{x} in {width}: {}", way.open);
                }
            }
        }
    }
}

#[test]
fn a_mark_that_includes_both_jambs_still_reports_a_closing_slit() {
    let (mut world, mut physics) = door(true);
    let mark = world.find("door").unwrap();
    world.get_mut::<Opening>(mark).unwrap().size.x = 1.30;
    let panel = box_at(&mut world, Vec3::ZERO, Vec3::new(1.2, 3., 0.6));
    let mut paths = Paths::default();
    for side in [1., -1.] {
        let mut previous = 1.;
        for width in [0.09, 0.07, 0.04, 0.02, 0.005, 0.] {
            world.get_mut::<Transform>(panel).unwrap().position = Vec3::new(side * width, 1.5, 0.);
            physics.sync(&mut world);
            let (route, air, rays) = here(&mut paths, &world, &physics, 0., 1.);
            eprintln!("framed panel at {}, gain {:.4}, {rays} rays", side * width, air.gain);
            assert!(rays <= 160 && air.gain <= previous + 1e-5, "width {width}, {previous} to {}, {route:?}", air.gain);
            if width > 0. {
                let x = side * (width * 0.5 - 0.6);
                assert!(physics.wall_between(ear(x), Vec3::new(x, 1.5, -4.), false).is_none());
                let way = route.expect("the slit is still open");
                assert_eq!(way.via[0], Some(mark));
                assert!((way.open - width / 1.3).abs() < 0.03, "{width}: {way:?}");
                assert!(air.gain > Air::behind(1.).gain);
            } else {
                assert!(route.is_none());
                assert_eq!(air, Air::behind(1.));
            }
            previous = air.gain;
        }
    }
}

#[test]
fn a_closed_mark_leaves_a_separate_unmarked_gap_alone() {
    let (mut world, physics) = door(true);
    let mark = world.find("door").unwrap();
    world.get_mut::<Transform>(mark).unwrap().position.x = 3.;
    let mut paths = Paths::default();
    let inside = Route::through(ear(3.), &[Vec3::new(3., 1.5, 0.)], SOURCE, 1., 1.).unwrap();
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
    around.usual.as_mut().unwrap().rays = 4;
    hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
    assert!(!paths.doors.crosses_closed(SOURCE, &inside), "an unfinished set says nothing about the crossing");
    let (way, _, rays) = here(&mut paths, &world, &physics, 3., 1.);
    assert!(rays <= 160 && paths.doors.crosses_closed(SOURCE, &inside));
    let way = way.expect("the unmarked doorway at the origin remains open");
    assert_eq!(way.via[0], None);
    assert!(!paths.doors.crosses_closed(SOURCE, &way));
}

#[test]
fn a_thin_partial_wall_still_points_at_the_gap() {
    partial_wall(true, 0.04, &[0.35, 0.11, 0.59, 1.10]);
}

#[test]
fn aperture_bearing_for_thin_walls_and_small_openings() {
    for thickness in [0.04, 0.01, 0.1, 0.6] {
        partial_wall(true, thickness, &[0.04, 0.005, 0.02, 0.07, 0.119, 0.121, 0.13]);
    }
}

#[test]
fn aperture_an_unmarked_slit_requires_three_clear_legs() {
    let (mut world, mut physics) = doorway(false, 0.04);
    let panel = box_at(&mut world, Vec3::ZERO, Vec3::new(1.2, 3., 0.04));
    let mut paths = Paths::default();
    for offset in [0.04, -0.04, 0., 0.04, -0.04] {
        world.get_mut::<Transform>(panel).unwrap().position = Vec3::new(offset, 1.5, 0.);
        physics.sync(&mut world);
        let x = 5.3 * offset.signum();
        let (route, _, rays) = here(&mut paths, &world, &physics, x, 1.);
        assert!(rays <= 160);
        if offset == 0. {
            assert!(route.is_none());
        } else {
            let route = route.expect("the slit is open");
            assert_eq!(route.points().len(), 4);
            for leg in route.points().windows(2) {
                assert!(physics.wall_between(leg[0], leg[1], false).is_none());
            }
        }
    }
    // A second, overlapping shutter closes the apparent gap.
    box_at(&mut world, Vec3::new(0.04, 1.5, 0.), Vec3::new(1.2, 3., 0.04));
    physics.sync(&mut world);
    for x in [-5.3, 0., 5.3] {
        assert!(here(&mut paths, &world, &physics, x, 1.).0.is_none());
    }
}

#[test]
fn aperture_changed_solid_on_any_leg_invalidates_a_proven_slit() {
    for leg in 0..3 {
        let (mut world, mut physics) = doorway(false, 0.04);
        box_at(&mut world, Vec3::new(0.04, 1.5, 0.), Vec3::new(1.2, 3., 0.04));
        physics.sync(&mut world);
        let mut paths = Paths::default();
        let at = ear(5.3);
        let check = |paths: &mut Paths, world: &World, physics: &Physics, budget| {
            let walls = |a, b, flat| physics.wall_between(a, b, flat);
            let mut around = Around { game: Some(physics), walls: &walls, ..scene(world, space(at)) };
            around.usual.as_mut().unwrap().rays = budget;
            let (way, _, rays) = hear(paths, &around, &Sound::new("bell", SOURCE), 1.);
            assert!(rays <= budget);
            way
        };
        let way = check(&mut paths, &world, &physics, 4).unwrap();
        assert_eq!(check(&mut paths, &world, &physics, 0), Some(way));
        let a = way.points()[leg];
        let b = way.points()[leg + 1];
        let middle = a.lerp(b, 0.5);
        let wall = box_at(&mut world, middle, Vec3::new(0.15, 3., 0.02));
        let straight = physics.wall_between(at, SOURCE, false);
        for position in [middle, middle + Vec3::RIGHT * 30., middle] {
            world.get_mut::<Transform>(wall).unwrap().position = position;
            physics.sync(&mut world);
            assert_eq!(physics.wall_between(at, SOURCE, false), straight);
            if position == middle {
                assert!(physics.wall_between(a, b, false).is_some());
                assert!(check(&mut paths, &world, &physics, 0).is_none(), "leg {leg}");
            } else {
                assert_eq!(check(&mut paths, &world, &physics, 4), Some(way));
            }
        }
    }
}

#[test]
fn aperture_bearing_at_an_unmarked_sliding_edge() {
    for thickness in [0.04, 0.01, 0.1] {
        partial_wall(false, thickness, &[0.35, 0.13, 0.121, 0.119, 0.07, 0.04]);
    }
}

fn partial_wall(marked: bool, thickness: f32, widths: &[f32]) {
    let mut worst = [0f64; 3];
    for &width in widths {
        for side in [1., -1.] {
            let (mut world, mut physics) = doorway(marked, thickness);
            box_at(&mut world, Vec3::new(side * width, 1.5, 0.), Vec3::new(1.2, 3., thickness));
            physics.sync(&mut world);
            let glide = 1. - (-1f32 / (60. * 0.09)).exp();
            let mut paths = Paths::default();
            let mut last = None::<Vec3>;
            for frame in 0..=24 {
                let x = side * (4.8 + 0.05 * frame as f32);
                let (route, air, rays) = here(&mut paths, &world, &physics, x, glide);
                assert!(rays <= 160);
                let target = ear(x).direction_to(Vec3::new(side * (width - 0.6), 1.5, 0.));
                let direction = ear(x).direction_to(air.from.unwrap_or(SOURCE));
                let way = route.unwrap_or_else(|| panic!("width {width}, depth {thickness}, ear {x}, marked {marked}"));
                assert_eq!(way.via[0], world.find("door"));
                worst[0] = worst[0].max(way.first.angle_to(target).to_degrees());
                worst[1] = worst[1].max(direction.angle_to(target).to_degrees());
                if let Some(old) = last {
                    worst[2] = worst[2].max(old.angle_to(direction).to_degrees());
                }
                last = Some(direction);
            }
        }
    }
    eprintln!("panel depth {thickness}, marked {marked}, measured, glided and step in degrees {worst:.3?}");
    assert!(worst[0] < 3. && worst[1] < 3. && worst[2] < 1.);
}

#[test]
fn the_edge_of_a_thin_unmarked_wall_is_still_the_bearing() {
    let mut largest = 0f64;
    for thickness in [0.04, 0.1, 0.3, 0.6] {
        let (world, physics) = doorway(false, thickness);
        for x in [4.8, -4.8, 3., -3., 6., -6.] {
            let (route, air, rays) = here(&mut Paths::default(), &world, &physics, x, 1.);
            let target = ear(x).direction_to(Vec3::new(0.6 * x.signum(), 1.5, 0.));
            assert!(rays <= 160);
            largest = largest.max(route.unwrap().first.angle_to(target).to_degrees());
            largest = largest.max(ear(x).direction_to(air.from.unwrap()).angle_to(target).to_degrees());
        }
    }
    eprintln!("thin unmarked gap error {largest:.3} degrees");
    assert!(largest < 3.);
}

#[test]
fn five_centimetres_across_the_edge_of_a_partly_open_panel() {
    let (mut world, mut physics) = door(true);
    box_at(&mut world, Vec3::new(0.59, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    physics.sync(&mut world);
    let glide = 1. - (-1f32 / (60. * 0.09)).exp();
    for sign in [1., -1.] {
        let mut paths = Paths::default();
        let (mut db, mut degrees) = (0f32, 0f64);
        let mut before: Option<(f32, Vec3)> = None;
        for i in 0..=60 {
            // Start just in shadow and cross into the clear on the first step.
            // Walk back through the same opening in the other direction too.
            let x = if sign > 0. { -0.05 * i as f32 } else { -3. + 0.05 * i as f32 };
            let (path, air, rays) = here(&mut paths, &world, &physics, x, glide);
            assert!(rays <= 160);
            if x == 0. {
                let path = path.unwrap();
                assert!((path.open - 0.59 / 1.2).abs() < 0.01);
                assert!(path.points()[1].x < -0.01);
            } else if x > -1. {
                assert_eq!(path, None);
            }
            let direction = ear(x).direction_to(air.from.unwrap_or(SOURCE));
            if let Some((gain, last)) = before {
                db = db.max((20. * (air.gain / gain).log10()).abs());
                degrees = degrees.max(last.angle_to(direction).to_degrees());
            }
            before = Some((air.gain, direction));
        }
        eprintln!("partial opening, largest 5 cm step {db:.3} dB, {degrees:.3} degrees");
        assert!(db < 1. && degrees < 1.);
    }
}

#[test]
fn a_partial_bend_can_reuse_its_checked_edge_until_the_panel_moves() {
    let (mut world, mut physics) = door(true);
    let panel = box_at(&mut world, Vec3::new(0.59, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    physics.sync(&mut world);
    let mut paths = Paths::default();
    let sample = |paths: &mut Paths, world: &World, physics: &Physics, budget| {
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let mut around = Around { game: Some(physics), walls: &walls, ..scene(world, space(ear(0.))) };
        around.usual.as_mut().unwrap().rays = budget;
        let (route, _, rays) = hear(paths, &around, &Sound::new("bell", SOURCE), 1.);
        assert!(rays <= budget);
        route
    };
    let edge = sample(&mut paths, &world, &physics, 160).unwrap();
    assert!((-0.04..-0.01).contains(&edge.points()[1].x));
    for _ in 0..8 {
        assert_eq!(sample(&mut paths, &world, &physics, 0), Some(edge));
    }
    world.get_mut::<Transform>(panel).unwrap().position.x = 0.;
    physics.sync(&mut world);
    assert_eq!(sample(&mut paths, &world, &physics, 0), None);
    assert_eq!(sample(&mut paths, &world, &physics, 160), None);
}

#[test]
fn an_opening_closes_and_reopens_within_half_a_second() {
    let (mut world, mut physics) = door(true);
    let panel = box_at(&mut world, Vec3::new(1.25, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    // A mark may still say closed after its panel has been knocked down.
    let mark = world.find("door").unwrap();
    world.get_mut::<Opening>(mark).unwrap().open = false;
    let mut paths = Paths::default();
    let mut levels = Vec::new();
    let mut partial = false;
    let mut generation = 0;
    let glide = 1. - (-1f32 / (60. * 0.09)).exp();
    for frame in 0..=60 {
        let x = (frame as f32 - 30.).abs() * (1.25 / 30.);
        world.get_mut::<Transform>(panel).unwrap().position.x = x;
        physics.sync(&mut world);
        let (route, air, count) = here(&mut paths, &world, &physics, 2.4, glide);
        levels.push(air.gain);
        if frame == 0 {
            assert_eq!(route.unwrap().open, 1.);
            generation = paths.doors.generation();
        } else if frame == 30 {
            assert!(route.is_none());
            assert!(paths.doors.generation() > generation);
            let direct = ear(2.4).direction_to(SOURCE);
            let mut previous = ear(2.4).direction_to(air.from.unwrap_or(SOURCE)).angle_to(direct);
            for _ in 0..30 {
                let (way, held, rays) = here(&mut paths, &world, &physics, 2.4, glide);
                levels.push(held.gain);
                assert!(way.is_none() && rays <= 160);
                let error = ear(2.4).direction_to(held.from.unwrap_or(SOURCE)).angle_to(direct);
                assert!(error <= previous + 1e-6);
                previous = error;
            }
            assert!(previous.to_degrees() < 1.);
        }
        partial |= route.is_some_and(|r| r.open > 0. && r.open < 1.);
        assert!(count <= 160);
    }
    assert!(partial && levels[30] < 0.6 * levels[0] && levels[90] > 1.5 * levels[30], "{levels:?}");
    assert!(levels.windows(2).all(|v| (v[0] - v[1]).abs() < 0.1), "{levels:?}");
}

#[test]
fn a_single_ray_can_finish_a_set_of_probes_over_several_pictures() {
    let (world, physics) = door(true);
    let calls = Cell::new(0);
    let walls = |from, to, flat| {
        calls.set(calls.get() + 1);
        physics.wall_between(from, to, flat)
    };
    let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
    let sound = Sound::new("bell", SOURCE);
    let mut paths = Paths::default();
    around.usual.as_mut().unwrap().rays = 0;
    assert_eq!(hear(&mut paths, &around, &sound, 1.), (None, Air::behind(1.), 0));
    assert_eq!(calls.get(), 0);
    around.usual.as_mut().unwrap().rays = 1;
    let mut way = None;
    for picture in 1..=24 {
        let (route, _, rays) = hear(&mut paths, &around, &sound, 1.);
        assert_eq!((rays, calls.get()), (1, picture));
        if route.is_some() {
            way = route;
            break;
        }
    }
    assert_eq!(way.unwrap().via[0], world.find("door"));
    assert!(calls.get() >= 8, "the two approaches must also have been tested");
}

#[test]
fn a_burst_with_too_few_rays_keeps_only_known_clear_lines_at_full_gain() {
    let (world, physics) = door(true);
    let walls = |from, to, flat| physics.wall_between(from, to, flat);
    let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
    let mut paths = Paths::default();
    let clear = Sound::new("clear", SOURCE);
    let blocked = Sound::new("blocked", Vec3::new(4., 1.5, -4.));
    let batch = |paths: &mut Paths, around: &Around, budget| {
        let spent = Cell::new(0);
        let ask = Rays::limited(around, &spent, budget);
        paths.work(&ask, &around.rooms(), [&clear, &blocked].into_iter(), 1.);
        assert_eq!(spent.get(), budget);
    };
    batch(&mut paths, &around, 1);
    assert_eq!(paths.get(&clear).unwrap().air, Air::default());
    assert_eq!(paths.get(&blocked).unwrap().air, Air::behind(1.));
    batch(&mut paths, &around, 0);
    assert_eq!(paths.get(&clear).unwrap().air, Air::default());
    assert_eq!(paths.get(&blocked).unwrap().air, Air::behind(1.));
    around.ear = space(ear(4.));
    batch(&mut paths, &around, 0);
    assert_eq!(paths.get(&clear).unwrap().air, Air::behind(1.));
    around.ear = space(ear(1.1));
    assert_eq!(hear(&mut paths, &around, &clear, 1.).1, Air::default());
    around.ear = space(ear(1.15));
    around.usual.as_mut().unwrap().rays = 0;
    assert_eq!(hear(&mut paths, &around, &clear, 1.).1, Air::behind(1.));
}

#[test]
fn one_blocked_voice_does_not_interrupt_sixty_three_clear_ones_on_a_walk() {
    let (world, physics) = door(true);
    let walls = |from, to, flat| physics.wall_between(from, to, flat);
    let mut sounds: Vec<_> = (0..63).map(|i| Sound::new("clear", Vec3::new(i as f32 * 0.1, 1.5, 1.))).collect();
    sounds.push(Sound::new("blocked", SOURCE));
    let glide = 1. - (-1f32 / (60. * 0.09)).exp();
    for allowance in [160, 64] {
        let mut paths = Paths::default();
        let mut routed = 0;
        for frame in 0..=24 {
            let around =
                Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(2. + frame as f32 * 0.05))) };
            let spent = Cell::new(0);
            let budget = if frame < 24 { allowance } else { 0 };
            let ask = Rays::limited(&around, &spent, budget);
            paths.work(&ask, &around.rooms(), sounds.iter(), glide);
            assert!(spent.get() <= budget);
            for sound in &sounds[..63] {
                let track = paths.get(sound).unwrap();
                if budget > 0 {
                    assert_eq!(track.air, Air::default(), "picture {frame} at {:?}", sound.place);
                } else {
                    assert_eq!(track.wall, 1., "a deferred line is no longer known to be clear");
                    assert!((track.air.gain - (1. + (Air::behind(1.).gain - 1.) * glide)).abs() < 1e-5);
                }
            }
            if budget > 0 {
                assert!(spent.get() >= 63);
                let found = paths.get(&sounds[63]).unwrap().route.is_some();
                if allowance == 160 {
                    assert!(spent.get() >= 64 && found);
                }
                routed += usize::from(found);
            }
        }
        assert!(routed > 0, "the blocked sound must also get a turn at {allowance} rays");
    }
}

#[test]
fn moving_an_irrelevant_collider_does_not_restart_a_partial_door_probe() {
    for radius in [0.1, 0.5] {
        let (mut world, mut physics) = door(true);
        let ball = world.spawn("ball");
        world.with(ball, Transform::default()).with(ball, Collider::ball(radius));
        let mut paths = Paths::default();
        let sound = Sound::new("bell", SOURCE);
        for picture in 0..16 {
            let x = if radius < 0.5 { 0. } else { -4. };
            world.get_mut::<Transform>(ball).unwrap().position = Vec3::new(x, 1.5, picture as f32 * 0.1);
            physics.sync(&mut world);
            let walls = |from, to, flat| physics.wall_between(from, to, flat);
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
            around.usual.as_mut().unwrap().rays = 8;
            let (route, _, rays) = hear(&mut paths, &around, &sound, 1.);
            assert!(rays <= 8);
            if picture >= 8 {
                assert_eq!(route.and_then(|way| way.via[0]), world.find("door"), "radius {radius}, picture {picture}");
            }
        }
    }
}

#[test]
fn a_fixed_cue_does_not_inherit_a_different_pose_of_its_entity() {
    let (mut world, physics) = door(true);
    let by = Some(world.spawn("player"));
    let a = Sound { by, ..Sound::new("click", SOURCE) };
    let b = Sound { by, ..Sound::new("click", Vec3::new(2., 1.5, 3.)) };
    let c = Sound { by, ..Sound::new("click", Vec3::new(3., 1.5, 2.)) };
    let walls = |from, to, flat| physics.wall_between(from, to, flat);
    let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
    let mut paths = Paths::default();
    let spent = Cell::new(0);
    let ask = Rays::limited(&around, &spent, 160);
    paths.work(&ask, &around.rooms(), [&a, &b].into_iter(), 1.);
    assert!(paths.get(&a).unwrap().air.from.is_some());
    assert_eq!(paths.get(&b).unwrap().air, Air::default());
    assert_eq!(hear(&mut paths, &around, &b, 0.1).1, Air::default());
    hear(&mut paths, &around, &a, 1.);
    assert_eq!(hear(&mut paths, &around, &c, 0.1).1, Air::default());
    let followed = Sound { follows: true, ..a };
    let moved = Sound { follows: true, ..b };
    hear(&mut paths, &around, &followed, 1.);
    assert!(hear(&mut paths, &around, &moved, 0.1).1.from.is_some(), "a follower keeps its glide");
}

#[test]
fn an_open_mark_cannot_carry_sound_through_another_wall() {
    for z in [-2., 2.] {
        let (mut world, mut physics) = door(true);
        let mut paths = Paths::default();
        let before = here(&mut paths, &world, &physics, 3., 1.).0.unwrap();
        assert_eq!(before.via[0], world.find("door"));
        let barrier = box_at(&mut world, Vec3::new(0., 1.5, z), Vec3::new(40., 15., 0.6));
        physics.sync(&mut world);
        for x in [0., 3., 2.5, 0.] {
            let (route, air, count) = here(&mut paths, &world, &physics, x, 1.);
            assert!(route.is_none(), "an extra wall at {z} blocks an otherwise open mark, {route:?}");
            assert_eq!(air, Air::behind(1.));
            assert!(count <= 160);
        }
        world.get_mut::<Transform>(barrier).unwrap().position.x = 50.;
        physics.sync(&mut world);
        assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_some());
        world.get_mut::<Transform>(barrier).unwrap().position.x = 0.;
        physics.sync(&mut world);
        assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_none());
    }
}

#[test]
fn a_sliding_panel_moves_the_way_into_the_clear_part_of_the_opening() {
    let (mut world, mut physics) = door(true);
    let panel = box_at(&mut world, Vec3::new(0.6, 1.5, 0.), Vec3::new(1.3, 3., 0.6));
    let mut paths = Paths::default();
    let mut generation = 0;
    for side in [1., -1., 1., -1.] {
        world.get_mut::<Transform>(panel).unwrap().position.x = 0.6 * side;
        physics.sync(&mut world);
        let (route, _, count) = here(&mut paths, &world, &physics, 3., 1.);
        let route = route.unwrap();
        assert_eq!(route.via[0], world.find("door"));
        assert!(route.open > 0. && route.open < 1.);
        assert!(route.points()[1].x * side < -0.05, "way cuts through the panel, {route:?}");
        assert!(paths.doors.generation() > generation, "the clear side changed at the same open fraction");
        generation = paths.doors.generation();
        assert!(count <= 160);
    }
}

#[test]
fn renewals_leave_room_for_a_new_bend_as_the_ear_moves() {
    let (world, physics) = door(true);
    let sound = Sound::new("bell", SOURCE);
    let mut paths = Paths::default();
    for picture in 0..24 {
        let at = ear(3.) + Vec3::UP * (0.01 * f64::from(picture));
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(at)) };
        // Once warm even a fresh direct ray and exactly three approach
        // checks are enough. A renewal must never take their place.
        let budget = if picture < 12 { 8 } else { 4 };
        around.usual.as_mut().unwrap().rays = budget;
        let (route, _, rays) = hear(&mut paths, &around, &sound, 1.);
        assert!(rays <= budget);
        if picture != 0 {
            assert_eq!(route.and_then(|way| way.via[0]), world.find("door"), "picture {picture}");
        }
    }
}

#[test]
fn changing_both_apertures_gets_a_complete_measurement_at_every_sufficient_budget() {
    for partial in 0..=2 {
        let (mut world, mut physics) = door(true);
        let front = world.find("door").unwrap();
        let at = Vec3::new(0., 1.5, -10.);
        room(&mut world, "back", at, Vec3::new(20., 3., 4.));
        let back = opening(&mut world, "back door", Vec3::new(0., 0., -8.), &[]);
        if partial == 2 {
            box_at(&mut world, Vec3::new(0.6, 1.5, -8.), Vec3::new(1.2, 3., 0.4));
            physics.sync(&mut world);
        }
        let bell = Sound::new("bell", at);
        // One straight check, ten aperture probes, three legs, plus a
        // crossing for each bend that can fall between the probes.
        let fits = 16 - partial;
        for budget in fits..=20 {
            let mut paths = Paths::default();
            for picture in 0..12 {
                let shift = if picture % 2 == 0 { 0.02 } else { -0.02 };
                world.get_mut::<Transform>(front).unwrap().position.x =
                    if partial == 0 { -0.04 + shift } else { 0.3 + shift };
                world.get_mut::<Transform>(back).unwrap().position.x = shift;
                let head = ear(3.) + Vec3::UP * (0.01 * f64::from(picture + 1));
                let probes = Cell::new(0);
                let walls = |a: Vec3, b: Vec3, flat| {
                    if (a.z - b.z).abs() < 0.61 {
                        probes.set(probes.get() + 1);
                    }
                    physics.wall_between(a, b, flat)
                };
                let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
                around.usual.as_mut().unwrap().rays = budget;
                let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
                let way = route.unwrap_or_else(|| panic!("{partial} partial, {budget} rays, picture {picture}"));
                assert_eq!(way.via, [Some(front), Some(back), None, None]);
                assert_eq!(way.open < 1., partial > 0);
                assert!((10..=12 - partial).contains(&probes.get()));
                assert!(rays <= fits);
                if picture == 0 {
                    // Later pictures can reuse exact legs between two
                    // previously measured points when the marks return.
                    assert_eq!(probes.get(), 12 - partial);
                    assert_eq!(rays, fits);
                }
            }
        }
    }
}

#[test]
fn renewing_two_openings_leaves_room_for_both_moving_bends() {
    let (mut world, physics) = door(true);
    let at = Vec3::new(0., 1.5, -10.);
    room(&mut world, "back", at, Vec3::new(20., 3., 4.));
    let back = opening(&mut world, "back door", Vec3::new(0., 0., -8.), &[]);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    for budget in [14, 15] {
        let mut paths = Paths::default();
        for picture in 0..24 {
            if budget == 15 {
                // The second aperture loses its measurement every picture.
                // It can still be fully open and need an unsampled crossing.
                world.get_mut::<Transform>(back).unwrap().position.x = if picture % 2 == 0 { 0.02 } else { -0.02 };
            }
            let head = ear(3.) + Vec3::UP * (0.01 * f64::from(picture));
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
            around.usual.as_mut().unwrap().rays = budget;
            let (route, _, rays) = hear(&mut paths, &around, &Sound::new("bell", at), 1.);
            assert!(rays <= budget);
            if picture > 0 {
                let way =
                    route.unwrap_or_else(|| panic!("both bends need a turn in picture {picture} with {budget} rays"));
                assert_eq!(way.via, [world.find("door"), Some(back), None, None]);
                assert_eq!(paths.doors.approach(), 5);
            }
        }
    }
}

fn parallel_openings(first: f32, second: f32) -> (World, Physics) {
    let mut world = World::new();
    room(&mut world, "hall", SOURCE, Vec3::new(30., 3., 8.));
    opening(&mut world, "first", Vec3::new(first, 0., 0.), &[]);
    opening(&mut world, "second", Vec3::new(second, 0., 0.), &[]);
    box_at(&mut world, Vec3::new(0., 1.5, 2.), Vec3::new(2.4, 3., 0.3));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    (world, physics)
}

#[test]
fn changing_competing_openings_get_whole_turns_at_small_budgets() {
    for (exits, x) in [(0, 0.), (1, 0.), (2, 0.), (2, -5.)] {
        let (mut world, mut physics) = parallel_openings(x, 5.);
        let first = world.find("first").unwrap();
        let clear = world.find("second").unwrap();
        let mut marks = vec![(first, x), (clear, 5.)];
        if x < 0. {
            box_at(&mut world, Vec3::new(-2.5, 1.5, 2.), Vec3::new(2.4, 3., 0.3));
        }
        let mut exit = None;
        let at = if exits == 0 {
            SOURCE
        } else {
            let at = Vec3::new(0., 1.5, -10.);
            room(&mut world, "back", at, Vec3::new(20., 3., 4.));
            marks.push((opening(&mut world, "exit", Vec3::new(0., 0., -8.), &[]), 0.));
            if exits == 1 {
                // A direct entrance must get a turn even when the other
                // way needs two completely new sets of probes.
                world.get_mut::<Opening>(clear).unwrap().rooms.push("back".into());
            } else {
                let mark = opening(&mut world, "clear exit", Vec3::new(5., 0., -8.), &[]);
                marks.push((mark, 5.));
                exit = Some(mark);
                box_at(&mut world, Vec3::new(0., 1.5, -9.), Vec3::new(2.4, 3., 0.3));
                physics.sync(&mut world);
            }
            at
        };
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let bell = Sound::new("bell", at);
        // One straight check plus five probes per mark and all changing
        // approaches. Only the second entrance can reach the source.
        let fits = if exits == 2 { 16 } else { 9 };
        for budget in fits..=26 {
            let mut paths = Paths::default();
            let mut reached = false;
            for picture in 0..32 {
                // With symmetric entrances, the nearer one changes after
                // each pair of exits. A turn by distance rank would always
                // select the same blocked entrance.
                let shifts = if x < 0. { [0.02, 0.01, -0.02, -0.01] } else { [0.02, -0.02, 0.02, -0.02] };
                let shift = shifts[picture as usize % 4];
                for &(mark, x) in &marks {
                    world.get_mut::<Transform>(mark).unwrap().position.x = x + shift;
                }
                let head = ear(0.) + Vec3::UP * (0.01 * f64::from(picture + 1));
                let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
                around.usual.as_mut().unwrap().rays = budget;
                let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
                assert!(rays <= budget);
                if let Some(way) = route {
                    assert_eq!(way.via, [Some(clear), exit, None, None]);
                    reached = true;
                }
                if picture % 8 == 7 {
                    assert!(reached, "entrance {x}, {exits} exits, no route by picture {picture} at {budget} rays");
                    reached = false;
                }
            }
        }
    }
}

#[test]
fn a_moving_shortcut_cannot_prevent_a_longer_route_from_warming_up() {
    let (mut world, physics) = parallel_openings(0., 5.);
    let first = world.find("first").unwrap();
    let second = world.find("second").unwrap();
    let at = Vec3::new(0., 1.5, -10.);
    room(&mut world, "back", at, Vec3::new(20., 3., 4.));
    world.get_mut::<Opening>(first).unwrap().rooms.push("back".into());
    let exit = opening(&mut world, "exit", Vec3::new(0., 0., -8.), &[]);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", at);
    // At twelve rays the blocked shortcut fits from cold, but the two
    // stationary openings must accumulate their probes across pictures.
    for moving_exit in [false, true] {
        let fits = if moving_exit { 11 } else { 6 };
        for budget in fits..=21 {
            let mut paths = Paths::default();
            let mut reached = false;
            for picture in 0..64 {
                let shift = if picture % 2 == 0 { 0.02 } else { -0.02 };
                world.get_mut::<Transform>(first).unwrap().position.x = shift;
                if moving_exit {
                    world.get_mut::<Transform>(exit).unwrap().position.x = shift;
                }
                let head = ear(0.) + Vec3::UP * (0.01 * f64::from(picture + 1));
                let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
                around.usual.as_mut().unwrap().rays = budget;
                let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
                assert!(rays <= budget);
                if let Some(way) = route.filter(|way| way.via[0].is_some()) {
                    assert_eq!(way.via, [Some(second), Some(exit), None, None]);
                    reached = true;
                }
                if picture % 16 == 15 {
                    if picture >= 16 {
                        assert!(reached, "moving exit {moving_exit}, {budget} rays, picture {picture}");
                    }
                    reached = false;
                }
            }
        }
    }
}

#[test]
fn a_moving_blocked_approach_cannot_starve_the_other_opening() {
    let (world, physics) = parallel_openings(0., 5.);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let mut paths = Paths::default();
    let mut reached = false;
    for picture in 0..48 {
        let head = ear(0.) + Vec3::UP * (0.01 * f64::from(picture));
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
        around.usual.as_mut().unwrap().rays = 8;
        let (route, _, rays) = hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
        assert!(rays <= 8);
        if let Some(way) = route {
            assert_eq!(way.via[0], world.find("second"));
            reached = true;
        }
        if picture % 8 == 7 {
            assert!(reached, "the second approach never finished by picture {picture}");
            reached = false;
        }
    }
}

#[test]
fn a_partial_turn_after_a_costly_approach_keeps_the_next_full_turn() {
    let (world, physics) = parallel_openings(0., 5.);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", SOURCE);
    for budget in [20, 21] {
        let mut paths = Paths::default();
        let mut reached = false;
        for picture in 0..=32 {
            let head = ear(0.) + Vec3::UP * (0.01 * f64::from(picture));
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
            let limit = if picture == 0 { 160 } else { budget };
            around.usual.as_mut().unwrap().rays = limit;
            let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
            assert!(rays <= limit);
            if let Some(way) = route {
                assert_eq!(way.via[0], world.find("second"));
                reached = true;
            }
            // The blocked approach can use eight checks, leaving only
            // one or two for the three changed legs of the clear way.
            if picture % 2 == 0 {
                assert!(reached, "no complete turn by picture {picture} with {budget} rays");
                reached = false;
            }
        }
    }
}

#[test]
fn partial_voice_turn_keeps_the_clear_entrance_with_21_rays() {
    // Four straight lines and ten probes leave seven approach checks.
    following_voices(false, false, false, 0, &[7]);
}

#[test]
fn partial_voice_turn_keeps_the_clear_entrance_with_160_rays() {
    // Twenty-eight straight lines and 125 probes leave the same seven.
    following_voices(true, false, false, 0, &[7]);
}

#[test]
fn partial_voice_turns_with_changing_approach_budgets() {
    for reverse in [false, true] {
        for swap in [false, true] {
            for checks in 3..=14 {
                following_voices(false, reverse, swap, 0, &[checks]);
            }
            for phase in 0..8 {
                for checks in [&[6, 7][..], &[7, 8], &[3, 7, 4, 8], &[3, 4, 5, 6, 7, 8, 9, 10]] {
                    following_voices(false, reverse, swap, phase, checks);
                }
            }
        }
    }
}

fn following_voices(large: bool, reverse: bool, swap: bool, phase: usize, checks: &[u32]) {
    let (mut world, mut physics) = if reverse { parallel_openings(5., -5.) } else { parallel_openings(-5., 5.) };
    let right = world.find(if reverse { "first" } else { "second" }).unwrap();
    // Only the first source's approach through the left opening is blocked.
    box_at(&mut world, Vec3::new(-2.5, 1.5, -2.), Vec3::new(2., 3., 0.3));
    let mut places =
        vec![Vec3::new(0., 1.7, -4.), Vec3::new(4., 2.1, -4.), Vec3::new(1., 1.5, 5.), Vec3::new(2., 1.5, 5.)];
    if swap {
        places.swap(0, 1);
    }
    if large {
        for i in 0..23 {
            let x = 18. + 3. * i as f32;
            let at = Vec3::new(x, 1.5, -4.);
            room(&mut world, "side", at, Vec3::new(2.5, 3., 8.));
            opening(&mut world, "sealed", Vec3::new(x, 0., 0.), &[]);
            places.push(at);
        }
        box_at(&mut world, Vec3::new(47., 1.5, 0.), Vec3::new(78., 3., 0.4));
        places.push(Vec3::new(3., 1.5, 5.));
    }
    let voices: Vec<_> = places.iter().map(|_| world.spawn("voice")).collect();
    physics.sync(&mut world);
    let straight = places.len() as u32;
    let fixed = straight + if large { 125 } else { 10 };
    let calls = Cell::new(0);
    let walls = |a: Vec3, b: Vec3, flat| {
        if calls.get() < straight {
            assert_eq!(a, ear(0.));
            assert!(b.z == -4. || b.z == 5.);
        } else if calls.get() < fixed {
            assert!(a.z * b.z < 0. && (a.z - b.z).abs() < 0.61);
        }
        calls.set(calls.get() + 1);
        physics.wall_between(a, b, flat)
    };
    let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
    let mut paths = Paths::default();
    let mut waiting = [0; 2];
    for picture in 0..48 {
        let h = Vec3::UP * (0.005 * (picture % 8) as f64);
        let sounds: Vec<_> = places
            .iter()
            .zip(&voices)
            .map(|(&at, &by)| Sound {
                by: Some(by),
                follows: true,
                range: (at.x >= 18.).then_some(120.),
                ..Sound::new("bell", at + h)
            })
            .collect();
        let budget = fixed + checks[(picture + phase) % checks.len()];
        around.usual.as_mut().unwrap().rays = budget;
        let spent = Cell::new(0);
        calls.set(0);
        paths.work(&Rays::limited(&around, &spent, budget), &around.rooms(), sounds.iter(), 1.);
        assert_eq!(spent.get(), calls.get());
        assert!((fixed..=budget).contains(&spent.get()) && paths.doors.attempts <= voices.len() + 256);
        for i in 0..2 {
            let via = paths.get(&sounds[i]).unwrap().route.and_then(|way| way.via[0]);
            if let Some(mark) = via {
                if places[i].x == 0. {
                    assert_eq!(mark, right);
                }
                waiting[i] = 0;
            } else {
                waiting[i] += 1;
                assert!(
                    waiting[i] < 8,
                    "{budget} rays, checks {checks:?}, phase {phase}, reverse {reverse}, swap {swap}, picture {picture}: {waiting:?}"
                );
            }
        }
    }
}

#[test]
fn a_single_ray_keeps_both_known_ways_but_never_an_invalidated_one() {
    for first in [0., -5.] {
        let (mut world, mut physics) = parallel_openings(first, 5.);
        if first == 0. {
            box_at(&mut world, Vec3::new(0., 1.5, 0.), Vec3::new(1.5, 3., 0.6));
            physics.sync(&mut world);
        }
        let mut paths = Paths::default();
        let sample = |paths: &mut Paths, world: &World, physics: &Physics, budget| {
            let walls = |a, b, flat| physics.wall_between(a, b, flat);
            let mut around = Around { game: Some(physics), walls: &walls, ..scene(world, space(ear(0.))) };
            around.usual.as_mut().unwrap().rays = budget;
            let (route, _, rays) = hear(paths, &around, &Sound::new("bell", SOURCE), 1.);
            assert!(rays <= budget);
            route
        };
        let both = sample(&mut paths, &world, &physics, 160).unwrap();
        if first == 0. {
            assert_eq!(both.via[0], world.find("second"));
        } else {
            assert!(both.first.x.abs() < 1e-5, "equal ways mix");
        }
        for picture in 1..=24 {
            assert_eq!(sample(&mut paths, &world, &physics, 1), Some(both), "picture {picture}, first {first}");
        }
        // Closing just the second aperture invalidates only that proof.
        box_at(&mut world, Vec3::new(5., 1.5, 0.), Vec3::new(1.5, 3., 0.6));
        physics.sync(&mut world);
        let after = sample(&mut paths, &world, &physics, 0);
        if first == 0. {
            assert!(after.is_none());
        } else {
            let one = after.unwrap();
            assert_eq!(one.via[0], world.find("first"));
            assert!(one.first.x < -0.2 && one.loss[0] > both.loss[0]);
            let mark = world.find("first").unwrap();
            world.despawn(mark);
            assert!(sample(&mut paths, &world, &physics, 0).is_none());
        }
    }
}

#[test]
fn two_moving_bends_take_turns_when_only_one_fits() {
    let (mut world, physics) = door(true);
    let low = world.spawn("low");
    let high = world.spawn("high");
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
    for budget in [11, 12] {
        let mut paths = Paths::default();
        let mut heard = [false; 2];
        for picture in 0..24 {
            // Two straight lines and five probes leave four or five rays.
            // Each unsampled bend needs three and changes every picture.
            let sounds = [(low, -0.3), (high, 0.3)].map(|(entity, y)| Sound {
                by: Some(entity),
                follows: true,
                ..Sound::new("bell", SOURCE + Vec3::UP * (y + 0.01 * f64::from(picture)))
            });
            let spent = Cell::new(0);
            paths.work(&Rays::limited(&around, &spent, budget), &around.rooms(), sounds.iter(), 1.);
            assert!(spent.get() <= budget);
            for (i, sound) in sounds.iter().enumerate() {
                heard[i] |= paths.get(sound).unwrap().route.and_then(|way| way.via[0]) == world.find("door");
            }
            if picture % 2 == 1 {
                assert_eq!(heard, [true; 2], "picture {picture} with {budget} rays");
                heard.fill(false);
            }
        }
    }
}

#[test]
fn losing_a_partial_probe_gives_the_next_opening_a_turn() {
    for move_mark in [true, false] {
        let (mut world, mut physics) = door(false);
        let blind = opening(&mut world, "blind", Vec3::new(3., 0., 0.), &[]);
        let real = opening(&mut world, "door", Vec3::ZERO, &[]);
        let panel = box_at(&mut world, Vec3::new(3., 1.5, 0.), Vec3::new(1.2, 3., 0.4));
        let mut paths = Paths::default();
        let mut probes = 0;
        for picture in 0..32 {
            let shift = (picture % 2) as f32 * 0.02;
            if move_mark {
                world.get_mut::<Transform>(blind).unwrap().position.y = shift;
            } else {
                world.get_mut::<Transform>(panel).unwrap().position.y = 1.5 + shift;
            }
            physics.sync(&mut world);
            let calls = Cell::new(0);
            let walls = |a: Vec3, b: Vec3, flat| {
                if a.x.abs() < 0.6 && (a.z - b.z).abs() < 0.61 && a.z * b.z < 0. {
                    calls.set(calls.get() + 1);
                }
                physics.wall_between(a, b, flat)
            };
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
            around.usual.as_mut().unwrap().rays = 6;
            let (route, _, rays) = hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
            assert!(rays <= 6);
            probes += calls.get();
            if picture >= 12 {
                assert_eq!(route.and_then(|way| way.via[0]), Some(real), "moving mark {move_mark}, picture {picture}");
            }
        }
        assert!(probes >= 10, "the real opening needs more than its first measurement");
    }
}

#[test]
fn eight_rays_follow_a_moving_shutter_on_every_picture() {
    let (mut world, mut physics) = door(true);
    let panel = box_at(&mut world, Vec3::new(0.3, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    let mut paths = Paths::default();
    for x in [0.3, 0.5, 0.3, 0.5, 0.361, 0.359, 0.121, 0.119, -0.119, -0.121, -0.359, -0.361, -0.5, -0.3, 0.3] {
        world.get_mut::<Transform>(panel).unwrap().position.x = x;
        physics.sync(&mut world);
        let calls = Cell::new(0);
        let walls = |a, b, flat| {
            calls.set(calls.get() + 1);
            physics.wall_between(a, b, flat)
        };
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
        around.usual.as_mut().unwrap().rays = 8;
        let (route, _, rays) = hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.);
        assert_eq!(rays, calls.get());
        assert!(rays <= 8);
        let route = route.expect("one straight line, five probes and two approaches fit");
        assert_eq!(route.via[0], world.find("door"));
        assert!((route.open - x.abs() / 1.2).abs() < 0.001, "gap {x}, fraction {}", route.open);
        assert!(route.points()[1].x * x.signum() < x.abs() - 0.6);
    }
}

#[test]
fn a_shutter_and_an_unmarked_gap_both_make_progress_with_nine_rays() {
    let (mut world, mut physics) = door(true);
    let panel = box_at(&mut world, Vec3::new(0.3, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    box_at(&mut world, Vec3::new(-2., 1.5, 4.), Vec3::new(0.6, 3., 1.2));
    let outside = world.spawn("outside");
    let inside = world.spawn("inside");
    let mut paths = Paths::default();
    let mut marked = 0;
    let mut gaps = 0;
    for picture in 0..144 {
        let x = if picture % 2 == 0 { 0.3 } else { 0.5 };
        world.get_mut::<Transform>(panel).unwrap().position.x = x;
        physics.sync(&mut world);
        let shift = Vec3::UP * (0.002 * f64::from(picture));
        let bell = Sound { by: Some(outside), follows: true, ..Sound::new("bell", SOURCE + shift) };
        let still = Vec3::UP * (0.002 * f64::from(picture.min(95)));
        let key = Sound { by: Some(inside), follows: true, ..Sound::new("key", ear(-4.) + still) };
        let calls = Cell::new(0);
        let walls = |a, b, flat| {
            calls.set(calls.get() + 1);
            physics.wall_between(a, b, flat)
        };
        let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
        let spent = Cell::new(0);
        let ask = Rays::limited(&around, &spent, 9);
        paths.work(&ask, &around.rooms(), [&bell, &key].into_iter(), 1.);
        assert_eq!(calls.get(), spent.get());
        assert!(spent.get() <= 9);
        if let Some(route) = paths.get(&bell).unwrap().route {
            assert_eq!(route.via[0], world.find("door"));
            assert!(route.points()[1].x < x - 0.6);
            marked += 1;
        }
        if let Some(route) = paths.get(&key).unwrap().route {
            assert!(route.via[0].is_none());
            gaps += 1;
        }
        if picture >= 96 {
            assert!(paths.get(&key).unwrap().route.is_some(), "the gap is now stationary");
            assert!(paths.get(&bell).unwrap().route.is_some(), "picture {picture} left {} rays", ask.remaining());
        }
        if picture % 12 == 11 {
            assert!(marked > 0, "no complete approach in the stretch ending at picture {picture}");
            marked = 0;
        }
    }
    assert!(gaps > 0, "a complete approach must still leave turns for the gap search");
}

#[test]
fn a_neighbor_behind_a_second_wall_cannot_send_an_echo() {
    let (mut world, mut physics) = door(true);
    let partition = box_at(&mut world, Vec3::new(0., 1.5, 2.), Vec3::new(40., 15., 0.6));
    let mut paths = Paths::default();
    for x in [0., 50., 0.] {
        world.get_mut::<Transform>(partition).unwrap().position.x = x;
        physics.sync(&mut world);
        let walls = |from, to, flat| physics.wall_between(from, to, flat);
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(3.))) };
        around.usual.as_mut().unwrap().echo = crate::sound::EchoMode::Scene;
        let spent = Cell::new(0);
        let ask = Rays::limited(&around, &spent, 10);
        paths.work(&ask, &around.rooms(), std::iter::empty(), 1.);
        assert_eq!(paths.doors.neighbor(ear(3.)).is_some(), x > 0.);
        assert!((6..=10).contains(&spent.get()));
    }
}

#[test]
fn a_changed_collider_invalidates_a_gap_even_when_the_straight_ray_hits_the_same_wall() {
    let (mut world, mut physics) = door(false);
    let mut paths = Paths::default();
    assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_some());
    let panel = box_at(&mut world, Vec3::new(0., 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    physics.sync(&mut world);
    let (route, air, _) = here(&mut paths, &world, &physics, 3., 1.);
    assert!(route.is_none());
    assert_eq!(air, Air::behind(1.));
    world.despawn(panel);
    physics.sync(&mut world);
    assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_some());
}

#[test]
fn moving_a_follower_can_put_a_stationary_post_across_the_last_gap_leg() {
    let (mut world, mut physics) = door(false);
    let from = ear(3.);
    let moved = SOURCE - Vec3::RIGHT * 0.24;
    let out = here(&mut Paths::default(), &world, &physics, 3., 1.).0.unwrap().points()[2];
    // The post stays here for the entire walk. Only the endpoint changes.
    box_at(&mut world, out.lerp(moved, 0.8), Vec3::new(0.04, 3., 0.04));
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    assert_eq!(walls(from, SOURCE, false).unwrap().entity, walls(from, moved, false).unwrap().entity);
    let by = Some(world.spawn("bell"));
    let mut paths = Paths::default();
    let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(from)) };
    let sound = |at: Vec3| Sound { by, follows: true, ..Sound::new("bell", at) };
    let initial = hear(&mut paths, &around, &sound(SOURCE), 1.).0.unwrap();
    let exit = initial.points()[2];
    assert!(walls(exit, SOURCE, false).is_none());
    assert!(walls(exit, moved, false).is_some());
    let (near, _, rays) = hear(&mut paths, &around, &sound(SOURCE + Vec3::RIGHT * 0.1), 1.);
    assert_eq!(&near.unwrap().points()[1..3], &initial.points()[1..3]);
    assert_eq!(rays, 1, "a clear last leg keeps the refined edge and needs only the straight query");
    for budget in [1, 2, 160, 160] {
        around.usual.as_mut().unwrap().rays = budget;
        let (route, _, rays) = hear(&mut paths, &around, &sound(moved), 1.);
        assert!(rays <= budget);
        if let Some(route) = route {
            let line = route.points();
            assert!(walls(line[line.len() - 2], moved, false).is_none(), "stale clearance, {route:?}");
        }
    }
    assert!(hear(&mut paths, &around, &sound(SOURCE), 1.).0.is_some(), "a step back clears the post");
}

#[test]
fn attaching_a_parked_panel_into_the_gap_changes_no_component_but_closes_the_way() {
    let (mut world, mut physics) = door(false);
    let panel = box_at(&mut world, Vec3::new(90., 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    let frame = world.spawn("frame");
    world.with(frame, Transform::at(Vec3::new(-90., 0., 0.)));
    let bell = world.spawn("bell");
    world.with(bell, Transform::at(SOURCE)).with(bell, SoundSource::new("click"));
    let folder = tempfile::tempdir().unwrap();
    let library = crate::library::Library::new(folder.path().to_owned());
    let now = Now::default();
    let preview = |world: &World, physics: &Physics| {
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let around = Around { game: Some(physics), walls: &walls, ..scene(world, space(ear(3.))) };
        now.list(&around, Tick(1), &library, [1.; 4], 1)[0]["via"] == "gap"
    };
    physics.sync(&mut world);
    let mut paths = Paths::default();
    assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_some());
    assert!(preview(&world, &physics));
    let versions = (world.version::<Transform>(), world.version::<Collider>());
    for parent in [Some(frame), None, Some(frame)] {
        world.attach(panel, parent).unwrap();
        physics.sync(&mut world);
        assert_eq!(versions, (world.version::<Transform>(), world.version::<Collider>()));
        let (route, air, _) = here(&mut paths, &world, &physics, 3., 1.);
        assert_eq!(route.is_some(), parent.is_none());
        assert_eq!(preview(&world, &physics), parent.is_none());
        if parent.is_some() {
            assert_eq!(air, Air::behind(1.));
        }
    }
    world.despawn(panel);
    physics.sync(&mut world);
    assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_some());
    assert!(preview(&world, &physics));
    let replacement = box_at(&mut world, Vec3::new(0., 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    assert_ne!(panel, replacement);
    physics.sync(&mut world);
    assert!(here(&mut paths, &world, &physics, 3., 1.).0.is_none());
    assert!(!preview(&world, &physics));
}

#[test]
fn a_detached_ear_returns_to_the_camera_even_when_its_slot_is_reused() {
    let (mut world, physics) = door(true);
    let listener = world.spawn("listener");
    world.with(listener, Transform::at(ear(3.)));
    let walls = |from, to, flat| physics.wall_between(from, to, flat);
    let mut paths = Paths::default();
    let mut listen = |world: &World| {
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(world, space(ear(0.))) };
        around.usual.as_mut().unwrap().ear = Some(listener);
        hear(&mut paths, &around, &Sound::new("bell", SOURCE), 1.)
    };
    assert!(listen(&world).0.is_some());
    world.despawn(listener);
    let other = world.spawn("other");
    world.with(other, Transform::at(ear(-3.)));
    assert_eq!(listen(&world), (None, Air::default(), 1));
}

#[test]
fn scaled_overlapping_rooms_keep_the_same_shares_without_doors() {
    let mut world = World::new();
    let inside = room(&mut world, "inside", Vec3::ZERO, Vec3::new(4., 4., 4.));
    world.get_mut::<Transform>(inside).unwrap().scale.x = 2.;
    room(&mut world, "middle", Vec3::new(-1., 0., 0.), Vec3::new(10., 10., 10.));
    room(&mut world, "outside", Vec3::ZERO, Vec3::new(20., 20., 20.));
    let mut around = scene(&world, space(ear(0.)));
    around.usual.as_mut().unwrap().doors = false;
    let rooms = around.rooms();
    assert_eq!(around.parts(&rooms, Vec3::ZERO), [(0, 1.)]);
    // Two edges at x=4, one scaled. Each takes a share of what is left.
    for (x, part) in [(3.5, 0.84375), (4., 0.5), (4.5, 0.15625)] {
        let at = Vec3::new(x, 0., 0.);
        let second = (1. - part) * part;
        assert_eq!(around.room_parts(&rooms, at).next(), Some((0, part)));
        assert_eq!(around.parts(&rooms, at), [(0, part), (1, second), (2, 1. - part - second)]);
    }
}

#[test]
fn the_smallest_box_places_an_opening_and_the_largest_open_neighbor_gets_the_echo() {
    let mut world = World::new();
    let large = room(&mut world, "hall", SOURCE, Vec3::new(30., 3., 8.));
    let small = room(&mut world, "stall", SOURCE, Vec3::new(4., 3., 8.));
    let narrow = opening(&mut world, "near", Vec3::ZERO, &[]);
    let wide = opening(&mut world, "far", Vec3::new(5., 0., 0.), &[]);
    let mut paths = Paths::default();
    let sound = Sound::new("chime", SOURCE);
    let ask = |paths: &mut Paths, world: &World| hear(paths, &scene(world, space(ear(0.))), &sound, 1.).0.unwrap();
    assert_eq!(ask(&mut paths, &world).via[0], Some(narrow));
    let next = paths.doors.neighbor(ear(0.)).unwrap();
    assert_eq!((next.room, next.opening), (large, wide));
    let generation = paths.doors.generation();
    let actor = world.spawn("actor");
    world.with(actor, Transform::at(ear(3.)));
    ask(&mut paths, &world);
    assert_eq!(paths.doors.generation(), generation);
    world.get_mut::<Opening>(wide).unwrap().open = false;
    ask(&mut paths, &world);
    assert_eq!(paths.doors.neighbor(ear(0.)).unwrap().room, small);
}

#[test]
fn equal_ways_mix_and_only_a_change_of_geometry_rebuilds_the_graph() {
    let mut world = World::new();
    let hall = room(&mut world, "hall", SOURCE, Vec3::new(30., 3., 8.));
    let a = opening(&mut world, "left", Vec3::new(-2., 0., 0.), &["hall"]);
    let b = opening(&mut world, "right", Vec3::new(2., 0., 0.), &["hall"]);
    let mut paths = Paths::default();
    let sound = Sound::new("chime", SOURCE);
    let ask = |paths: &mut Paths, world: &World, x| hear(paths, &scene(world, space(ear(x))), &sound, 1.).0.unwrap();
    let both = ask(&mut paths, &world, 0.);
    assert!(both.first.x.abs() < 1e-5 && both.last.x.abs() < 1e-5);
    let generation = paths.doors.generation();
    let left = ask(&mut paths, &world, -0.001);
    let right = ask(&mut paths, &world, 0.001);
    assert!(left.first.angle_to(right.first).to_degrees() < 0.1);
    assert_eq!(paths.doors.generation(), generation);
    world.get_mut::<Opening>(b).unwrap().open = false;
    let one = ask(&mut paths, &world, 0.);
    assert_eq!(one.via[0], Some(a));
    assert!(one.first.x < -0.15 && one.last.x > 0.15 && one.loss[0] > both.loss[0]);
    let neighbor = paths.doors.neighbor(ear(0.)).unwrap();
    assert_eq!((neighbor.room, neighbor.opening), (hall, a));
    let parent = world.spawn("frame");
    world.with(parent, Transform::at(Vec3::RIGHT * 4.));
    world.attach(a, Some(parent)).unwrap();
    assert!(ask(&mut paths, &world, 0.).first.x > 0.15);
    world.despawn(a);
    let (route, air, _) = hear(&mut paths, &scene(&world, space(ear(0.))), &sound, 1.);
    assert!(route.is_none());
    assert_eq!(air, Air::behind(1.));
}

#[test]
fn follow_all_the_openings_but_never_more_than_eight_or_beyond_range() {
    let mut world = World::new();
    let mut ids = Vec::new();
    for i in 0..=9 {
        let z = -4. * i as f32;
        room(&mut world, &format!("r{i}"), Vec3::new(0., 1.5, z), Vec3::new(12., 3., 4.));
        if i > 0 {
            let x = if i % 2 == 0 { 2. } else { -2. };
            ids.push(opening(&mut world, "passage", Vec3::new(x, 0., z + 2.), &[]));
        }
    }
    let mut paths = Paths::default();
    let around = scene(&world, space(Vec3::new(0., 1.5, 0.)));
    let ask = |paths: &mut Paths, i: usize, range| {
        let sound = Sound { range: Some(range), ..Sound::new("note", Vec3::new(0., 1.5, -4. * i as f32)) };
        hear(paths, &around, &sound, 1.).0
    };
    let way = ask(&mut paths, 8, 70.).unwrap();
    assert_eq!(way.via, [Some(ids[0]), Some(ids[1]), Some(ids[2]), Some(ids[3])]);
    assert_eq!(way.points().len(), 10);
    assert!(way.first.x < 0. && way.last.x < 0. && way.detour > 0.1);
    assert!(ask(&mut paths, 9, 70.).is_none());
    assert!(ask(&mut paths, 2, 8.5).is_none());
}

#[test]
fn a_closed_middle_door_keeps_its_turn_at_the_probes() {
    let mut world = World::new();
    for i in 0..4 {
        let z = -4. * i as f32;
        room(&mut world, "room", Vec3::new(0., 1.5, z), Vec3::new(12., 3., 4.));
        if i > 0 {
            opening(&mut world, "passage", Vec3::new(0., 0., z + 2.), &[]);
        }
    }
    let ear = Vec3::new(0., 1.5, 0.);
    let sound = Vec3::new(0., 1.5, -12.);
    let physics = Physics::new();
    let closed = Cell::new(true);
    let walls = |a: Vec3, b: Vec3, _| {
        (closed.get() && (a.z + b.z + 12.).abs() < 0.1).then_some(agentengine_reflect::Wall {
            entity: 1,
            unit: 1.,
            near: 0.1,
            far: 0.1,
        })
    };
    let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear)) };
    let mut doors = Doors::default();
    for picture in 1..=3 {
        let spent = Cell::new(0);
        let rays = Rays::limited(&around, &spent, 160);
        doors.refresh(&rays, &around.rooms());
        doors.start(ear, 30., false);
        assert!(doors.want(sound));
        doors.measure(&rays, picture);
        assert_eq!(spent.get(), 15);
        assert_eq!(doors.routes(&rays, ear, sound, 30.).is_none(), closed.get());
        if picture == 2 {
            closed.set(false);
        }
    }
}

fn shared_doorways() -> (World, Physics) {
    // Block just the approaches to the first two entrances.
    shared_with_partition(-0.5, 3.5)
}

fn shared_with_partition(x: f32, width: f32) -> (World, Physics) {
    let mut world = World::new();
    let sound = Vec3::new(0., 1.5, -6.);
    let farther = Vec3::new(0., 1.5, -10.);
    let beyond = Vec3::new(0., 1.5, -14.);
    room(&mut world, "middle", Vec3::new(0., 1.5, -2.), Vec3::new(20., 3., 4.));
    room(&mut world, "end", sound, Vec3::new(20., 3., 4.));
    room(&mut world, "annex", farther, Vec3::new(20., 3., 4.));
    room(&mut world, "back", beyond, Vec3::new(20., 3., 4.));
    opening(&mut world, "first", Vec3::ZERO, &[]);
    opening(&mut world, "second", Vec3::new(-2., 0., 0.), &[]);
    opening(&mut world, "third", Vec3::new(5., 0., 0.), &[]);
    opening(&mut world, "last", Vec3::new(0., 0., -4.), &[]);
    opening(&mut world, "extra", Vec3::new(0., 0., -8.), &[]);
    opening(&mut world, "blind", Vec3::new(0., 0., -12.), &[]);
    opening(&mut world, "exit", Vec3::new(5., 0., -12.), &[]);
    box_at(&mut world, Vec3::new(x, 1.5, 2.), Vec3::new(width, 3., 0.3));
    // Beyond the two shared doors only the second exit can reach the source.
    box_at(&mut world, Vec3::new(0., 1.5, -13.), Vec3::new(2.4, 3., 0.3));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    (world, physics)
}

#[test]
fn stable_entrances_when_another_mark_needs_fresh_probes() {
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -10.));
    for clear in [2, 0, 1] {
        let (mut world, physics) = shared_doorways();
        let marks = ["first", "second", "third"].map(|name| world.find(name).unwrap());
        let mut positions = [0., -2., 5.];
        positions.swap(clear, 2);
        for (mark, x) in marks.into_iter().zip(positions) {
            world.get_mut::<Transform>(mark).unwrap().position.x = x;
        }
        let fourth = opening(&mut world, "fourth", Vec3::new(-3.5, 0., 0.), &[]);
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        // At 21 rays a single moving mark leaves a full turn for one
        // blocked approach. Its two changes in four pictures used to
        // keep skipping the third prefix at the shared door.
        for budget in [21, 13, 20, 22, 37] {
            for period in [4, 3, 5, 6, 8] {
                for phase in 0..period {
                    let mut paths = Paths::default();
                    let mut wait = 0;
                    for picture in 0..64 {
                        let shift = if (picture + phase) % period == 0 { 0.02 } else { -0.02 };
                        world.get_mut::<Transform>(fourth).unwrap().position.x = -3.5 + shift;
                        let head = ear(0.) + Vec3::UP * (0.005 * f64::from(picture));
                        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
                        around.usual.as_mut().unwrap().rays = budget;
                        let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
                        assert!(rays <= budget && paths.doors.attempts <= 33 && paths.doors.retries <= 32);
                        if let Some(way) = route.filter(|way| way.via[0].is_some()) {
                            assert_eq!(way.via, [Some(marks[clear]), world.find("last"), world.find("extra"), None]);
                            wait = 0;
                        } else if picture >= 16 {
                            wait += 1;
                            assert!(
                                wait < 12,
                                "{budget} rays, clear {clear}, period {period}, phase {phase}, picture {picture}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn stable_entrances_keep_the_best_pair_while_the_listener_moves() {
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -10.));
    let glide = 1. - (-1f32 / (60. * 0.09)).exp();
    for side in [1., -1.] {
        for width in [6., 5., 7.] {
            for budget in [160, 64] {
                let (mut world, mut physics) = shared_with_partition(0., 1.);
                let marks = ["first", "second", "third"].map(|name| world.find(name).unwrap());
                for (mark, x) in marks.into_iter().zip([-3., -5., 6.]) {
                    world.get_mut::<Transform>(mark).unwrap().position.x = side * x;
                }
                // The wide mark comes third by centre distance but its near
                // edge gives a shorter path than the second mark.
                world.get_mut::<Opening>(marks[2]).unwrap().size.x = width;
                physics.sync(&mut world);
                let mut pair = world.clone();
                pair.remove::<Opening>(marks[1]);
                let mut paths = Paths::default();
                let mut reference = Paths::default();
                let mut before = None::<(Vec3, Vec3)>;
                let (mut raw, mut smoothed) = (0f64, 0f64);
                let mut same_pair = true;
                for picture in 0..36 {
                    let head = ear(0.) + Vec3::UP * (0.005 * f64::from(picture));
                    let walls = |a, b, flat| physics.wall_between(a, b, flat);
                    let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
                    around.usual.as_mut().unwrap().rays = budget;
                    let (route, air, rays) = hear(&mut paths, &around, &bell, glide);
                    assert!(rays <= budget && paths.doors.attempts <= 33 && paths.doors.retries <= 32);
                    let (expected, mix, _) =
                        hear(&mut reference, &Around { world: Some(&pair), ..around }, &bell, glide);
                    same_pair &= route == expected && air == mix;
                    let direction = route.unwrap().first;
                    let heard = head.direction_to(air.from.unwrap());
                    if let Some((old, last)) = before {
                        raw = raw.max(old.angle_to(direction).to_degrees());
                        smoothed = smoothed.max(last.angle_to(heard).to_degrees());
                    }
                    before = Some((direction, heard));
                }
                assert!(
                    raw < 1. && smoothed < 1. && same_pair,
                    "{budget} rays, side {side}, width {width}, direction {raw:.2}°, glide {smoothed:.2}°, same pair {same_pair}"
                );

                // A new partition on the approach must replace the wide
                // entrance immediately, even though its aperture is clear.
                box_at(&mut world, Vec3::new(3.5 * side, 1.5, 2.), Vec3::new(5., 3., 0.3));
                physics.sync(&mut world);
                let mut left = world.clone();
                left.remove::<Opening>(marks[2]);
                let walls = |a, b, flat| physics.wall_between(a, b, flat);
                let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
                around.usual.as_mut().unwrap().rays = budget;
                let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
                let (expected, _, _) = hear(&mut Paths::default(), &Around { world: Some(&left), ..around }, &bell, 1.);
                assert!(rays <= budget && expected.is_some());
                assert_eq!(route, expected);
            }
        }
    }
}

#[test]
fn stable_entrances_recheck_a_winner_outside_the_retry_window() {
    let (mut world, physics) = shared_with_partition(0., 1.);
    let [first, wide, third] = ["first", "second", "third"].map(|name| world.find(name).unwrap());
    world.get_mut::<Transform>(first).unwrap().position.x = -3.;
    world.get_mut::<Transform>(wide).unwrap().position.x = 6.;
    world.get_mut::<Opening>(wide).unwrap().size.x = 6.;
    world.remove::<Opening>(third);
    let pair = world.clone();
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -10.));
    let mut paths = Paths::default();
    let mut reference = Paths::default();
    for picture in 0..48 {
        if picture == 1 {
            // All these centres rank ahead of the wide entrance. Its
            // nearer edge still beats them, even beyond the 32 retries.
            for _ in 0..35 {
                opening(&mut world, "narrow", Vec3::new(-5., 0., 0.), &[]);
            }
        }
        let head = ear(0.) + Vec3::UP * (0.005 * f64::from((picture - 16).max(0)));
        let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
        let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
        let (expected, _, _) = hear(&mut reference, &Around { world: Some(&pair), ..around }, &bell, 1.);
        assert!(rays <= 160 && paths.doors.attempts <= 33 && paths.doors.retries <= 32);
        assert!(expected.is_some());
        assert_eq!(route, expected, "picture {picture}");
    }
}

#[test]
fn fair_turns_when_the_entrance_changes_between_primary_and_deferred() {
    let (mut world, mut physics) = shared_doorways();
    let second = world.find("second").unwrap();
    world.get_mut::<Transform>(second).unwrap().position.x = -5.;
    box_at(&mut world, Vec3::new(-2.5, 1.5, 2.), Vec3::new(2.4, 3., 0.3));
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -10.));
    // Two expanded continuations and three possible incoming prefixes.
    // Try all four starts and bound the whole wait, including across sweeps.
    for phase in 0..4 {
        let mut paths = Paths::default();
        let mut wait = 0;
        for picture in 0..48 {
            let step = picture + phase;
            let head = Vec3::new([-0.1, 0.1][step % 2], [1.55, 1.60, 1.65, 1.70][step % 4], 4.);
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
            around.usual.as_mut().unwrap().rays = 33;
            let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
            assert!(rays <= 33 && paths.doors.attempts <= 33 && paths.doors.retries <= 32);
            if let Some(way) = route.filter(|way| way.via[0].is_some()) {
                assert_eq!(way.via, [world.find("third"), world.find("last"), world.find("extra"), None]);
                wait = 0;
            } else {
                wait += 1;
                assert!(wait < 6, "phase {phase}, picture {picture}");
            }
        }
    }
}

#[test]
fn fair_turns_for_two_voices_with_incomplete_moving_probes() {
    // Two straight lines and two complete sets leave five checks. The
    // third pair of measured openings need not give either voice a way.
    moving_voices(2, 17, 0b111, 1, 0);
}

#[test]
fn every_voice_gets_the_moving_entrance_at_each_sufficient_budget() {
    for voices in 2..=4 {
        for clear in 0..2 {
            for moving in 0u32..8 {
                // Once stationary sets are complete, allow all straight
                // lines, each moving mark on the clear way and five checks.
                let fits = voices as u32 + 5 * (moving & ((1 << clear) | 4)).count_ones() + 5;
                for budget in fits..=voices as u32 + 20 {
                    moving_voices(voices, budget, moving, clear, 32);
                }
            }
        }
    }
}

fn moving_voices(voices: usize, budget: u32, moving: u32, clear: usize, warm: usize) {
    let [a, b] = if clear == 1 { [0., 5.] } else { [5., 0.] };
    let (mut world, physics) = parallel_openings(a, b);
    room(&mut world, "back", Vec3::new(0., 1.5, -10.), Vec3::new(20., 3., 4.));
    let exit = opening(&mut world, "exit", Vec3::new(0., 0., -8.), &[]);
    let marks = [world.find("first").unwrap(), world.find("second").unwrap(), exit];
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let sounds = [1.7, 1.9, 2.1, 2.3].map(|y| Sound::new("bell", Vec3::new(0., y, -10.)));
    let sounds = &sounds[..voices];
    let mut paths = Paths::default();
    let mut waiting = vec![0; voices];
    // Two sweeps of the two entrances and the ordinary probe turn.
    let window = 6 * voices;
    for picture in 0..warm + 4 * window {
        let shift = if picture % 2 == 0 { 0.02 } else { -0.02 };
        for (i, x) in [a, b, 0.].into_iter().enumerate() {
            if moving & (1 << i) != 0 {
                world.get_mut::<Transform>(marks[i]).unwrap().position.x = x + shift;
            }
        }
        let head = ear(0.) + Vec3::UP * (0.005 * picture as f64);
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
        around.usual.as_mut().unwrap().rays = budget;
        let spent = Cell::new(0);
        paths.work(&Rays::limited(&around, &spent, budget), &around.rooms(), sounds.iter(), 1.);
        assert!(spent.get() <= budget && paths.doors.attempts <= 33 * voices && paths.doors.retries <= 32 * voices);
        for (voice, sound) in sounds.iter().enumerate() {
            if let Some(way) = paths.get(sound).unwrap().route.filter(|way| way.via[0].is_some()) {
                assert_eq!(way.via, [Some(marks[clear]), Some(exit), None, None]);
                waiting[voice] = 0;
            } else if picture >= warm {
                waiting[voice] += 1;
                assert!(
                    waiting[voice] < window,
                    "{budget} rays, moving {moving:03b}, clear {clear}, picture {picture}: {waiting:?}"
                );
            }
        }
    }
}

#[test]
fn each_voice_gets_the_clear_entrance_with_27_rays() {
    // Two straight lines and four sets of probes leave just five checks.
    voice_turns(2, 27, 3, false, [1, 0, 2]);
}

#[test]
fn each_voice_gets_the_clear_entrance_with_160_rays() {
    // Five straight lines and thirty sets leave the same five checks.
    voice_turns(5, 160, 29, false, [2, 1, 28]);
}

#[test]
fn each_voice_gets_the_clear_entrance_beyond_a_shared_door() {
    // The clear prefix may be deferred at the first shared doorway.
    voice_turns(3, 35, 3, true, [2, 0, 1]);
}

fn voice_turns(voices: usize, budget: u32, entrances: usize, farther: bool, positions: [usize; 3]) {
    for (delay, clear) in positions.into_iter().enumerate() {
        let (mut world, physics) = shared_doorways();
        let mut marks = ["first", "second", "third"].map(|name| world.find(name).unwrap()).to_vec();
        for _ in 3..entrances {
            marks.push(opening(&mut world, "blocked", Vec3::ZERO, &[]));
        }
        let blocked = world.get::<Transform>(marks[clear]).unwrap().position.x;
        world.get_mut::<Transform>(marks[2]).unwrap().position.x = blocked;
        world.get_mut::<Transform>(marks[clear]).unwrap().position.x = 5.;
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let sounds =
            [1.7, 1.9, 2.1, 2.3, 2.5].map(|y| Sound::new("bell", Vec3::new(0., y, if farther { -10. } else { -6. })));
        let mut paths = Paths::default();
        let mut heard = vec![false; voices];
        let round = voices * entrances * if farther { 2 } else { 1 };
        for picture in 0..delay + 2 * round {
            let head = ear([0., -0.1, 0.1][delay]) + Vec3::UP * (0.005 * picture as f64);
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
            around.usual.as_mut().unwrap().rays = budget;
            let spent = Cell::new(0);
            let count = if picture < delay { voices - 1 } else { voices };
            paths.work(&Rays::limited(&around, &spent, budget), &around.rooms(), sounds[..count].iter(), 1.);
            assert!(spent.get() <= budget && paths.doors.attempts <= count + 256);
            if picture < delay {
                continue;
            }
            if picture == 0 {
                assert_eq!(spent.get(), budget);
            }
            for (heard, sound) in heard.iter_mut().zip(&sounds) {
                let track = paths.get(sound).unwrap();
                if let Some(way) = track.route.filter(|way| way.via[0].is_some()) {
                    assert_eq!(way.via[0], Some(marks[clear]));
                    assert_eq!(way.via[1], world.find("last"));
                    assert_eq!(way.via[2], if farther { world.find("extra") } else { None });
                    *heard = true;
                }
            }
            if (picture + 1 - delay).is_multiple_of(round) {
                assert!(heard.iter().all(|&ok| ok), "{budget} rays, clear {clear}, picture {picture}: {heard:?}");
                heard.fill(false);
            }
        }
    }
}

#[test]
fn changing_shared_doors_and_entrances_leave_a_turn_for_the_third_approach() {
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -10.));
    // Include the cold start at 23 rays where only the last shared door
    // moves, and repeat with every subset of the five marks in motion.
    for moving in 0u32..32 {
        let (mut world, physics) = shared_doorways();
        let marks = ["first", "second", "third", "last", "extra"].map(|name| world.find(name).unwrap());
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        // A straight line, seven approach checks, and one complete set
        // for each moving mark along the only reachable way.
        let fits = 8 + 5 * (moving >> 2).count_ones();
        for budget in fits..=33 {
            let mut paths = Paths::default();
            let mut reached = false;
            for picture in 0..64 {
                let shift = if picture % 2 == 0 { 0.02 } else { -0.02 };
                for (i, &mark) in marks.iter().enumerate() {
                    if moving & (1 << i) != 0 {
                        world.get_mut::<Transform>(mark).unwrap().position.x = [0., -2., 5., 0., 0.][i] + shift;
                    }
                }
                let head = ear(0.) + Vec3::UP * (0.01 * f64::from((picture - 31).max(0)));
                let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(head)) };
                around.usual.as_mut().unwrap().rays = budget;
                let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
                assert!(rays <= budget && paths.doors.retries <= 32 && paths.doors.attempts <= 33);
                if let Some(way) = route.filter(|way| way.via[0].is_some()) {
                    assert_eq!(way.via, [Some(marks[2]), Some(marks[3]), Some(marks[4]), None]);
                    reached = true;
                }
                if picture % 16 == 15 {
                    if picture >= 16 {
                        assert!(reached, "moving {moving:05b}, {budget} rays, picture {picture}");
                    }
                    reached = false;
                }
            }
        }
    }
}

#[test]
fn an_entrance_keeps_its_turn_when_it_changes_between_primary_and_deferred() {
    let (mut world, mut physics) = shared_doorways();
    let marks = ["first", "second", "third", "last", "extra"].map(|name| world.find(name).unwrap());
    box_at(&mut world, Vec3::new(-2.5, 1.5, 2.), Vec3::new(2.4, 3., 0.3));
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -10.));
    for phase in 0..6 {
        let mut paths = Paths::default();
        let mut reached = false;
        for picture in 0..48 {
            // Three pictures with the clear entrance farther than the
            // blocked pair, then three where it is nearer.
            let shift = [0.02, 0.01, 0.02, -0.02, -0.01, -0.02][(picture + phase) % 6];
            for (mark, x) in marks.into_iter().zip([-5., -5., 5., 0., 0.]) {
                world.get_mut::<Transform>(mark).unwrap().position.x = x + shift;
            }
            let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
            around.usual.as_mut().unwrap().rays = 23;
            let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
            assert!(rays <= 23);
            if let Some(way) = route.filter(|way| way.via[0].is_some()) {
                assert_eq!(way.via, [Some(marks[2]), Some(marks[3]), Some(marks[4]), None]);
                reached = true;
            }
            if picture % 16 == 15 {
                assert!(reached, "phase {phase}, picture {picture}");
                reached = false;
            }
        }
    }
}

#[test]
fn the_third_entrance_stays_reachable_beyond_a_shared_doorway() {
    use agentengine_reflect::Wall;
    let (world, physics) = shared_doorways();
    let sound = Vec3::new(0., 1.5, -6.);
    let farther = Vec3::new(0., 1.5, -10.);
    let beyond = Vec3::new(0., 1.5, -14.);
    let [third, last, extra, exit] = ["third", "last", "extra", "exit"].map(|name| world.find(name).unwrap());
    let shut = Cell::new(true);
    let middle = Cell::new(false);
    let partition = Cell::new(false);
    let walls = |a: Vec3, b: Vec3, _| {
        if partition.get() {
            return physics.wall_between(a, b, false);
        }
        let entry = a.z * b.z < 0. && (shut.get() || (a.x + b.x) * 0.5 < 4.);
        let between = middle.get() && (a.z + 2.) * (b.z + 2.) < 0.;
        (entry || between).then_some(Wall { entity: 1, unit: 1., near: 0.1, far: 0.1 })
    };
    let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
    let mut doors = Doors::default();
    let mut ask = |picture, changed, sound| {
        let spent = Cell::new(0);
        let rays = Rays::limited(&around, &spent, 64);
        doors.refresh(&rays, &around.rooms());
        if changed {
            doors.invalidate(&[agentengine_core::Aabb::default().grow(30.)]);
        }
        doors.start(ear(0.), 30., false);
        assert!(doors.want(sound));
        doors.measure(&rays, picture);
        let route = doors.routes(&rays, ear(0.), sound, 30.);
        assert!(spent.get() <= 64);
        route
    };
    for picture in 1..=5 {
        assert!(ask(picture, false, sound).is_none());
    }
    shut.set(false);
    let route = (6..=10).find_map(|picture| ask(picture, false, sound)).expect("the far entrance opened");
    assert_eq!(route.via, [Some(third), Some(last), None, None]);
    middle.set(true);
    assert!(ask(11, true, sound).is_none(), "a wall between two doors blocks the whole chain");
    partition.set(true);
    for picture in 12..=15 {
        let route =
            ask(picture, picture == 12, sound).expect("two open but unreachable entrances do not exclude the third");
        assert_eq!(route.via, [Some(third), Some(last), None, None]);
    }
    for picture in 16..=19 {
        let route = ask(picture, picture == 16, farther).expect("the first two approaches are still blocked");
        assert_eq!(route.via, [Some(third), Some(last), Some(extra), None]);
    }
    let route = (20..=24).find_map(|picture| ask(picture, picture == 20, beyond)).expect("third entrance, second exit");
    assert_eq!(route.via, [Some(third), Some(last), Some(extra), Some(exit)]);
}

#[test]
fn successive_blocked_approaches_keep_both_exits_on_nested_retries() {
    let mut world = World::new();
    let mut expected = [None; 4];
    let groups: [&[f32]; 5] = [&[0., -2., 5.], &[0.], &[0., 5.], &[0.], &[0., 5.]];
    for (i, group) in groups.iter().enumerate() {
        let z = -4. * i as f32;
        room(&mut world, "room", Vec3::new(0., 1.5, z - 2.), Vec3::new(20., 3., 4.));
        for &x in *group {
            let mark = opening(&mut world, "door", Vec3::new(x, 0., z), &[]);
            if i < expected.len() {
                expected[i] = Some(mark);
            }
        }
    }
    box_at(&mut world, Vec3::new(-0.5, 1.5, 2.), Vec3::new(3.5, 3., 0.3));
    for z in [-6., -17.] {
        box_at(&mut world, Vec3::new(0., 1.5, z), Vec3::new(2.4, 3., 0.3));
    }
    let mut physics = Physics::new();
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -18.));
    for budget in [160, 64] {
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
        around.usual.as_mut().unwrap().rays = budget;
        let mut paths = Paths::default();
        let mut reached = false;
        for picture in 0..24 {
            let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
            assert!(rays <= budget);
            if let Some(route) = route {
                assert_eq!(route.via, expected, "picture {picture} with {budget} rays");
                assert_eq!(route.points().len(), 7);
                assert!(route.points()[5].x > 4., "the first exit is blocked");
                reached = true;
            }
        }
        assert!(reached, "no way through the third, second and second openings with {budget} rays");
    }
}

#[test]
fn a_long_list_at_the_exit_cannot_starve_an_earlier_join() {
    let mut world = World::new();
    for z in [-2., -6., -10., -14., -18.] {
        room(&mut world, "room", Vec3::new(0., 1.5, z), Vec3::new(20., 3., 4.));
    }
    for _ in 0..2 {
        opening(&mut world, "blocked", Vec3::ZERO, &[]);
    }
    let clear = opening(&mut world, "clear", Vec3::new(5., 0., 0.), &[]);
    let early = opening(&mut world, "early", Vec3::new(0., 0., -4.), &[]);
    // The first two prefixes through each mark produce 32 deferred
    // approaches at the late join, enough to fill a whole voice's turn.
    for _ in 0..17 {
        opening(&mut world, "middle", Vec3::new(0., 0., -8.), &[]);
    }
    let late = opening(&mut world, "late", Vec3::new(0., 0., -12.), &[]);
    opening(&mut world, "exit", Vec3::new(0., 0., -16.), &[]);
    box_at(&mut world, Vec3::new(0., 1.5, 2.), Vec3::new(2.4, 3., 0.3));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let bell = Sound::new("bell", Vec3::new(0., 1.5, -18.));
    for budget in [160, 64] {
        let mut around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
        around.usual.as_mut().unwrap().rays = budget;
        let mut paths = Paths::default();
        let mut reached = false;
        for picture in 0..24 {
            let (route, _, rays) = hear(&mut paths, &around, &bell, 1.);
            assert!(rays <= budget && paths.doors.retries <= 32);
            if let Some(way) = route {
                assert_eq!((way.via[0], way.via[1], way.via[3]), (Some(clear), Some(early), Some(late)));
                assert_eq!(way.points().len(), 7);
                reached = true;
            } else {
                assert!(!reached, "lost a stationary route in picture {picture}");
            }
        }
        assert!(reached, "the early join never got a turn with {budget} rays");
    }
}

#[test]
fn a_long_list_of_deferred_entrances_gets_more_than_its_first_window() {
    let mut world = World::new();
    for z in [-2., -6., -10.] {
        room(&mut world, "room", Vec3::new(0., 1.5, z), Vec3::new(20., 3., 4.));
    }
    // More than a whole turn's worth of nearer entrances, all behind the
    // same partition. The one clear approach is last in the shared list.
    for _ in 0..35 {
        opening(&mut world, "near", Vec3::ZERO, &[]);
    }
    let clear = opening(&mut world, "far", Vec3::new(5., 0., 0.), &[]);
    let shared = opening(&mut world, "shared", Vec3::new(0., 0., -4.), &[]);
    let exit = opening(&mut world, "exit", Vec3::new(0., 0., -8.), &[]);
    box_at(&mut world, Vec3::new(0., 1.5, 2.), Vec3::new(2.4, 3., 0.3));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
    let mut doors = Doors::default();
    let sound = Vec3::new(0., 1.5, -10.);
    let mut reached = false;
    for picture in 1..=24 {
        let spent = Cell::new(0);
        let rays = Rays::limited(&around, &spent, 160);
        doors.refresh(&rays, &around.rooms());
        doors.start(ear(0.), 30., false);
        assert!(doors.want(sound));
        doors.measure(&rays, picture);
        let route = doors.routes(&rays, ear(0.), sound, 30.);
        assert!(spent.get() <= 160 && doors.retries <= 32);
        if let Some(route) = route {
            assert_eq!(route.via, [Some(clear), Some(shared), Some(exit), None]);
            reached = true;
        } else {
            assert!(!reached, "a proven, stationary path disappeared in picture {picture}");
        }
    }
    assert!(reached, "the far entrance never got a turn");
}

#[test]
fn an_unmeasured_or_exhausted_approach_does_not_expand_its_alternatives() {
    let mut world = World::new();
    for z in [0., -4., -8.] {
        room(&mut world, "room", Vec3::new(0., 1.5, z - 2.), Vec3::new(40., 3., 4.));
        for index in 0..10 {
            opening(&mut world, "door", Vec3::new(index as f32 * 2., 0., z), &[]);
        }
    }
    let physics = Physics::new();
    let around = Around { game: Some(&physics), ..scene(&world, space(ear(0.))) };
    let mut doors = Doors::default();
    let spent = Cell::new(0);
    let rays = Rays::limited(&around, &spent, 160);
    doors.refresh(&rays, &around.rooms());
    let sources = (0..64).map(|i| Vec3::new(0.01 * i as f32, 1.5, -10.));
    for probes in [5, 150] {
        doors.start(ear(0.), 40., false);
        for source in sources.clone() {
            assert!(doors.want(source));
        }
        spent.set(0);
        doors.measure(&rays.share(probes), if probes == 5 { 1 } else { 2 });
        assert_eq!(spent.get(), probes);
        // A thousand possible chains per voice, but at most one attempt
        // can reach the first untested approach on this allowance.
        let legs = rays.share(1);
        for source in sources.clone() {
            assert!(doors.routes(&legs, ear(0.), source, 40.).is_none());
        }
        assert!(spent.get() <= probes + 1);
        assert!(doors.attempts <= 64, "{} attempts with {probes} probes", doors.attempts);
        assert_eq!(doors.retries, 0);
    }
}

fn partitions(zigzag: bool) -> World {
    let mut world = World::new();
    for (i, count) in [4, 4, 4, 4, 4, 4, 3, 3].into_iter().enumerate() {
        let z = -4. * i as f32;
        room(&mut world, "room", Vec3::new(0., 1.5, z - 2.), Vec3::new(40., 3., 4.));
        for index in 0..count {
            let x = if zigzag {
                (3. + 0.4 * index as f32) * if i % 2 == 0 { 1. } else { -1. }
            } else {
                8. + 2. * index as f32
            };
            opening(&mut world, "door", Vec3::new(x, 0., z), &[]);
        }
    }
    world
}

#[test]
fn range_rejections_cannot_multiply_every_prefix_by_every_exit() {
    // The first layout misses the range even through its nearest exit.
    // In the second one, each opening alone is in reach, but the detours
    // through eight alternating groups add up to more than the range.
    for (zigzag, range) in [(false, 35.), (true, 39.)] {
        let world = partitions(zigzag);
        let physics = Physics::new();
        let around = Around { game: Some(&physics), ..scene(&world, space(ear(0.))) };
        let mut doors = Doors::default();
        let spent = Cell::new(0);
        let rays = Rays::limited(&around, &spent, 160);
        doors.refresh(&rays, &around.rooms());
        doors.start(ear(0.), range, false);
        let sources = (0..64).map(|i| Vec3::new(0.01 * i as f32, 1.5, -30.));
        for source in sources.clone() {
            assert!(doors.want(source));
        }
        doors.measure(&rays, 1);
        assert_eq!(spent.get(), 150);
        for source in sources {
            assert!(doors.routes(&rays, ear(0.), source, range).is_none());
        }
        assert_eq!(spent.get(), 150, "an overlong route needs no approach rays");
        assert!(doors.attempts <= 64 + 256, "{} attempted paths", doors.attempts);
        assert!(doors.retries <= 256, "{} queued paths", doors.retries);
        if !zigzag {
            assert_eq!(doors.retries, 0, "no prefix can help an unreachable exit");
        }
    }
}

/// Time the whole path pass, including the shared graph and the gap
/// fallback. A real wall forces all 64 voices to ask for the distant room.
#[test]
#[ignore = "for a quiet turn"]
fn time_partitions() {
    use std::time::Instant;
    for (zigzag, range, label) in [(false, 35., "distant exits"), (true, 39., "alternating openings")] {
        let mut world = partitions(zigzag);
        box_at(&mut world, Vec3::new(0., 1.5, 2.), Vec3::new(80., 80., 0.3));
        let mut physics = Physics::new();
        physics.sync(&mut world);
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
        let sounds: Vec<_> = (0..64)
            .map(|i| Sound { range: Some(range), ..Sound::new("bell", Vec3::new(0.01 * i as f32, 1.5, -30.)) })
            .collect();
        let mut paths = Paths::default();
        let mut samples = Vec::with_capacity(600);
        let (mut rays, mut attempts, mut retries) = (0, 0, 0);
        for picture in 0..660 {
            let spent = Cell::new(0);
            let ask = Rays::limited(&around, &spent, 160);
            let start = Instant::now();
            paths.work(&ask, &around.rooms(), sounds.iter(), 1.);
            let ms = start.elapsed().as_secs_f64() * 1000.;
            assert!(spent.get() <= 160);
            if picture >= 60 {
                assert!((64..=320).contains(&paths.doors.attempts));
                samples.push(ms);
                rays = rays.max(spent.get());
                attempts = attempts.max(paths.doors.attempts);
                retries = retries.max(paths.doors.retries);
            }
        }
        samples.sort_by(f64::total_cmp);
        let pct = |p: usize| samples[(samples.len() - 1) * p / 100];
        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        eprintln!(
            "{label} ({} pictures), mean {mean:.4} ms, p50 {:.4}, p95 {:.4}, p99 {:.4}, max {:.4}, at most {rays} rays, {attempts} attempts, {retries} retries",
            samples.len(),
            pct(50),
            pct(95),
            pct(99),
            pct(100)
        );
    }
}

#[test]
fn faults_name_the_mark_the_closest_room_and_the_orientation() {
    let mut world = World::new();
    let hall = room(&mut world, "kitchen", SOURCE, Vec3::new(12., 3., 8.));
    let mark = opening(&mut world, "hatch", Vec3::ZERO, &["kichen"]);
    let now = Now::default();
    let faults = |world: &World| now.openings(&scene(world, space(ear(0.))), None);
    let first = faults(&world);
    assert_eq!(first.len(), 1);
    assert!(first[0].cause.contains("hatch") && first[0].cause.contains("kichen") && first[0].fix.contains("kitchen"));
    assert!(faults(&world).is_empty(), "report an unchanged problem only once");
    world.get_mut::<Opening>(mark).unwrap().rooms = vec!["kitchen".into(), "kitchen".into()];
    assert!(faults(&world)[0].fix.contains("local X"));
    world.get_mut::<Opening>(mark).unwrap().rooms = vec!["kitchen".into()];
    assert!(faults(&world).is_empty());
    world.rename(hall, "Kitchen");
    assert!(faults(&world)[0].fix.contains("Kitchen"));
    world.despawn(hall);
    assert!(!faults(&world)[0].fix.is_empty());
    world.get_mut::<Opening>(mark).unwrap().rooms.clear();
    assert!(faults(&world)[0].fix.contains("local X"));
    world.get_mut::<Opening>(mark).unwrap().size.x = f32::NAN;
    assert!(faults(&world)[0].cause.contains("size"));
}

/// The house is there before its kitchen, which comes one entity at a tick.
#[test]
fn a_door_waits_for_the_rooms_of_a_streamed_map() -> agentengine_core::Result {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use crate::{Game, Map, Start, Step};
    use agentengine_core::Result;
    use agentengine_reflect::Value;

    #[derive(Clone, Reflect)]
    struct Street {
        map: Map,
        physics: Physics,
    }
    impl Game for Street {
        const NAME: &str = "street";
        type Command = f32;
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { map: start.map("street")?, physics: Physics::new() })
        }
        fn step(&mut self, step: &mut Step<f32>) {
            if let Some(&z) = step.commands.last() {
                let runner = self.map.world.find("runner").unwrap();
                self.map.world.get_mut::<Transform>(runner).unwrap().position.z = z;
            }
            step.physics(&mut self.map.world, &mut self.physics);
        }
        fn map(&self) -> Option<&Map> {
            Some(&self.map)
        }
        fn map_mut(&mut self) -> Option<&mut Map> {
            Some(&mut self.map)
        }
    }

    let root = tempfile::tempdir()?;
    let write = |file: &str, text: &str| {
        let path = root.path().join("assets").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "maps/street.toml",
        r#"
cell = 100
near = 4
ahead = 1
always = ["house"]
cells = "row/*"
budget.entities = 1
[places.kitchen]
scene = "kitchen"
doors = ["door", "hatch"]
"#,
    );
    write("scenes/row/9_9.toml", "");
    // The hatch is turned wrongly.
    write(
        "scenes/house.toml",
        r#"
[entities.runner]
at = [0, 0, 30]
anchor = {}
[entities.eye]
at = [2.4, 1.5, 4]
camera = {}
hearing = { doors = true, measure = false }
[entities.left]
at = [-10.3, 1.5, 0]
collider.shape.box.size = [19.4, 3, 0.6]
[entities.right]
at = [10.3, 1.5, 0]
collider.shape.box.size = [19.4, 3, 0.6]
[entities.above]
at = [0, 6, 0]
collider.shape.box.size = [40, 6, 0.6]
[entities.door]
at = [0, 0, 0]
opening.size = [1.2, 3]
[entities.hatch]
at = [10, 1, 0]
transform.rotation = [0, 90, 0]
opening.size = [1, 1]
[entities.fire]
at = [0, 1.5, -4]
sound.file = "fire"
"#,
    );
    write(
        "scenes/kitchen.toml",
        r#"
[entities.kitchen]
at = [0, 1.5, -4]
room.size = [40, 3, 8]
[entities.table]
at = [5, 0, -4]
[entities.chair]
at = [6, 0, -4]
"#,
    );
    let mut host = Host::<Street>::new(Session::new(1, None, root.path().into())?);
    let mut go = |z: f32| {
        host.session.send(z);
        let mut came = Vec::new();
        for _ in 0..30 {
            host.session.step();
            came.push(host.session.world().unwrap().len());
        }
        let log = host.session.log(Tick(0)).into_iter();
        let told = log.filter(|(_, event)| event["text"].is_string() && event["level"] != "info");
        let faults: Vec<_> = told.map(|(tick, event)| (tick.0 as usize, event["text"].to_string())).collect();
        let seen = host.inspect(&Shot::new([64, 36]), 10).unwrap();
        let mut fire = seen["sounds"].as_array().unwrap().iter().find(|one| one["by"] == "fire").unwrap().clone();
        // What it cost to ask depends on what was asked before.
        fire.as_object_mut().unwrap().remove("rays");
        (fire, faults, came)
    };
    let via = |fire: &Value| fire.get("via").cloned().unwrap_or_default();

    let (before, faults, _) = go(30.);
    assert!(faults.is_empty() && via(&before) != "door", "{faults:?} {before}");

    let (inside, faults, came) = go(3.);
    assert_eq!(via(&inside), "door", "{inside}");
    // Told once, and not before the last chair is there.
    assert_eq!(faults.len(), 1, "{faults:?}");
    let whole = 31 + came.iter().position(|count| count == came.last().unwrap()).unwrap();
    assert!(faults[0].0 >= whole && faults[0].1.contains("hatch") && came[0] + 1 < came[29], "{faults:?} {came:?}");

    let (after, faults, came) = go(100.);
    assert!(came[29] < came[0], "the kitchen has gone: {came:?}");
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(after, before);
    Ok(())
}

#[test]
fn headless_inspect_follows_a_waterfall_when_only_its_flow_or_width_changes() {
    use crate::Water;
    let mut world = World::new();
    let upper = world.spawn("upper");
    let lower = world.spawn("lower");
    let water = Water { size: Vec2::splat(2.), contact: Some(true), flow: [1., 90.], ..Water::default() };
    world.with(upper, water).with(upper, Transform::at(Vec3::UP));
    world.with(lower, water).with(lower, Transform::at(Vec3::RIGHT * 2.));
    let folder = tempfile::tempdir().unwrap();
    let library = crate::library::Library::new(folder.path().into());
    let physics = Physics::new();
    let now = Now::default();
    let calls = Cell::new(0);
    let walls = |a, b, flat| {
        calls.set(calls.get() + 1);
        physics.wall_between(a, b, flat)
    };
    let inspect = |world: &World| {
        let around = Around { game: Some(&physics), walls: &walls, ..scene(world, space(Vec3::ZERO)) };
        now.list(&around, Tick(1), &library, [1.; 4], 1)
    };
    let versions = (world.version::<Transform>(), world.version::<SoundSource>());
    for (speed, width, distance) in [(1., 2., 1.45), (2., 2., 1.9), (2., 1., 1.9), (1., 2., 1.45)] {
        let water = world.get_mut::<Water>(upper).unwrap();
        water.flow[0] = speed;
        water.size.y = width;
        assert_eq!(versions, (world.version::<Transform>(), world.version::<SoundSource>()));
        let rows = inspect(&world);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["sound"], "water");
        assert_eq!(rows[0]["distance"], distance);
        assert!(rows[0].get("pending").is_none(), "{rows:?}");
        let spent = calls.get();
        assert_eq!(rows, inspect(&world));
        assert_eq!(calls.get(), spent, "reading the same fall again spent rays");
    }
    world.get_mut::<Water>(upper).unwrap().flow[0] = 0.;
    assert!(inspect(&world).is_empty());
}

#[test]
fn headless_inspect_follows_a_reparented_loop_in_the_same_tick() {
    inspect_reparenting(false);
}

#[test]
fn headless_inspect_follows_a_reparented_short_cue_in_the_same_tick() {
    inspect_reparenting(true);
}

fn inspect_reparenting(cue: bool) {
    let (mut world, physics) = door(true);
    let bell = world.spawn("bell");
    world.with(bell, Transform::at(SOURCE));
    let near = world.spawn("near");
    world.with(near, Transform::at(Vec3::new(0., 0., 7.)));
    let distant = world.spawn("distant");
    world.with(distant, Transform::at(Vec3::new(0., 0., -60.)));
    let folder = tempfile::tempdir().unwrap();
    let library = crate::library::Library::new(folder.path().to_owned());
    let calls = Cell::new(0);
    let walls = |a, b, flat| {
        calls.set(calls.get() + 1);
        physics.wall_between(a, b, flat)
    };
    let mut now = Now::default();
    if cue {
        let sound = Sound { by: Some(bell), follows: true, ..Sound::new("click", SOURCE) };
        now.hear(Some(&world), Tick(1), vec![sound], crate::sound::Asked::default(), &library);
    } else {
        world.with(bell, SoundSource::new("click"));
    }
    let inspect = |world: &World| {
        now.refresh_followers(Some(world));
        let around = Around { game: Some(&physics), walls: &walls, ..scene(world, space(ear(3.))) };
        now.list(&around, Tick(1), &library, [1.; 4], 1).remove(0)
    };
    let versions = (world.version::<Transform>(), world.version::<SoundSource>());
    assert_eq!(inspect(&world)["via"], "door");
    for parent in [Some(near), Some(distant), None, Some(near), None] {
        world.attach(bell, parent).unwrap();
        assert_eq!(versions, (world.version::<Transform>(), world.version::<SoundSource>()));
        let row = inspect(&world);
        assert!(row.get("pending").is_none(), "{row}");
        assert_eq!(row.get("via").is_some(), parent.is_none());
        assert_eq!(row["loud"].as_f64().unwrap() == 0., parent == Some(distant));
        if parent == Some(near) {
            assert_eq!(row["distance"], 3.16);
        }
        let spent = calls.get();
        assert_eq!(row, inspect(&world));
        assert_eq!(calls.get(), spent, "a second read of the same pose spent more rays");
    }
}

#[test]
fn inspect_reuses_the_same_answers_and_a_world_cut_forgets_them() {
    let (mut world, physics) = door(true);
    let who = world.spawn("bell");
    world.with(who, Transform::at(SOURCE)).with(who, SoundSource::new("click"));
    let folder = tempfile::tempdir().unwrap();
    let library = crate::library::Library::new(folder.path().to_owned());
    let calls = Cell::new(0);
    let walls = |from, to, flat| {
        calls.set(calls.get() + 1);
        physics.wall_between(from, to, flat)
    };
    let mut now = Now::default();
    let inspect = |now: &Now, world: &World| {
        let around = Around { game: Some(&physics), walls: &walls, now: Some(now), ..scene(world, space(ear(3.))) };
        let list = now.list(&around, Tick(1), &library, [1.; 4], 10);
        let _ = Now::echo(&around, &library);
        (list, now.cost(&around).unwrap())
    };
    let (first, cost) = inspect(&now, &world);
    assert_eq!(first[0]["via"], "door");
    // Straight, five probes, and entry, crossing and exit at the tight point.
    assert_eq!((&cost["rays"], cost.get("echo_rays")), (&9.into(), None));
    assert!(first[0]["from"].is_array() && first[0]["way"].as_f64().unwrap() > 8.);
    assert!(first[0]["loss"].is_array() && first[0]["detour"].as_f64().unwrap() > 0.);
    assert_eq!((first, cost), inspect(&now, &world));
    assert_eq!(calls.get(), 9);
    assert!(now.paths.borrow().is_none(), "headless inspection must never create a live picture");
    let mut around = Around { game: Some(&physics), walls: &walls, now: Some(&now), ..scene(&world, space(ear(3.))) };
    around.usual.as_mut().unwrap().rays = 0;
    let _ = now.list(&around, Tick(1), &library, [1.; 4], 10);
    assert_eq!(now.cost(&around).unwrap()["rays"], 0, "the current settings supersede a cached allowance");
    assert_eq!(calls.get(), 9);
    now.jump(None);
    let mut next = World::new();
    let other = next.spawn("bell");
    next.with(other, Transform::at(SOURCE)).with(other, SoundSource::new("click"));
    let next_ear = scene(&next, space(ear(3.)));
    let list = now.list(&next_ear, Tick(2), &library, [1.; 4], 10);
    assert!(list[0].get("via").is_none());
}

#[test]
fn aperture_proof_survives_reuse_on_a_skewed_mark() {
    let (mut world, mut physics) = door(true);
    let mark = world.find("door").unwrap();
    let parent = world.spawn("frame");
    world.with(parent, Transform::default().scaled(Vec3::new(1.4, 1., 1.)));
    world.attach(mark, Some(parent)).unwrap();
    *world.get_mut::<Transform>(mark).unwrap() = Transform::at(Vec3::new(0.1, 0., 0.)).turned(Vec3::BACK, 4.);
    let basis = world.global(mark).basis;
    assert!(basis.x().dot(basis.y()).abs() > 0.01);
    box_at(&mut world, Vec3::new(0.07, 1.5, 0.), Vec3::new(1.2, 3., 0.6));
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let around = Around { game: Some(&physics), walls: &walls, ..scene(&world, space(ear(0.))) };
    let sound = Sound::new("bell", SOURCE);
    same_aperture_proof(around, sound, mark, 1.);
}

fn same_aperture_proof(mut around: Around, sound: Sound, mark: Entity, unit: f32) {
    let mut paths = Paths::default();
    let mut first = None;
    for budget in [8, 0, 0] {
        around.usual.as_mut().unwrap().rays = budget;
        let (way, _, rays) = hear(&mut paths, &around, &sound, 1.);
        assert!(rays <= budget);
        let route = way.expect("five probes and both approach legs prove the narrow crossing");
        assert_eq!(route.via[0], Some(mark));
        assert!((-0.6..-0.53).contains(&(route.points()[1].x / unit)));
        assert_eq!(route, *first.get_or_insert(route));
    }
}

#[cfg(feature = "physics-flat")]
#[test]
fn aperture_proof_survives_reuse_on_a_scaled_flat_segment() {
    use agentengine_physics::{Collider2, Physics2};
    use agentengine_world::Transform2;
    let mut world = World::new();
    let room = world.spawn("box");
    world
        .with(room, Transform2::at(Vec2::new(0., -400.)))
        .with(room, Room { size: Some(Vec3::new(4000., 800., 0.)), ..Room::default() });
    let mark = world.spawn("door");
    world.with(mark, Transform2::default()).with(mark, Opening { size: Vec2::new(130., 1.), ..Opening::default() });
    for (x, size) in [(-1030., 1940.), (1030., 1940.), (7., 120.)] {
        let solid = world.spawn("wall");
        world.with(solid, Transform2::at(Vec2::new(x, 0.))).with(solid, Collider2::rect(Vec2::new(size, 60.)));
    }
    let mut physics = Physics2::with_unit(100.);
    physics.sync(&mut world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let flat = Ear::Flat { center: Vec2::new(0., 400.), height: 800. };
    let around = Around { walls: &walls, game: Some(&physics), ..scene(&world, flat) };
    same_aperture_proof(around, Sound::new("bell", Vec2::new(0., -400.)), mark, 100.);
}

#[cfg(feature = "physics-flat")]
#[test]
fn a_flat_segment_uses_the_physics_scale_even_when_the_camera_zooms() {
    use agentengine_physics::{Collider2, Physics2};
    use agentengine_world::Transform2;
    let mut world = World::new();
    let room = world.spawn("box");
    world
        .with(room, Transform2::at(Vec2::new(0., -400.)))
        .with(room, Room { size: Some(Vec3::new(4000., 800., 0.)), ..Room::default() });
    let mark = world.spawn("door");
    world.with(mark, Transform2::default()).with(mark, Opening { size: Vec2::new(120., 1.), ..Opening::default() });
    for sign in [-1., 1.] {
        let wall = world.spawn("partition");
        world
            .with(wall, Transform2::at(Vec2::new(sign * 1030., 0.)))
            .with(wall, Collider2::rect(Vec2::new(1940., 60.)));
    }
    let mut physics = Physics2::with_unit(100.);
    physics.sync(&mut world);
    let walls = |from, to, flat| physics.wall_between(from, to, flat);
    let mut paths = Paths::default();
    for height in [800., 2000.] {
        let flat = Ear::Flat { center: Vec2::new(300., 400.), height };
        let around = Around { walls: &walls, game: Some(&physics), ..scene(&world, flat) };
        let sound = Sound::new("key", Vec2::new(0., -400.));
        let way = hear(&mut paths, &around, &sound, 1.).0.unwrap();
        assert_eq!(way.via[0], Some(mark));
        assert!(way.points()[1].distance_to(Vec3::new(60., 0., 0.)) < 0.01);
        assert!((8.54..8.72).contains(&way.length), "{way:?}");
        assert_eq!(way.from.z, 0.);
    }
    // Even a flat mark uses the real physics bounds when a panel slides in.
    let panel = world.spawn("panel");
    world.with(panel, Transform2::default()).with(panel, Collider2::rect(Vec2::new(120., 60.)));
    for x in [0., 9000., 0.] {
        world.get_mut::<Transform2>(panel).unwrap().position.x = x;
        physics.sync(&mut world);
        let walls = |a, b, flat| physics.wall_between(a, b, flat);
        let flat = Ear::Flat { center: Vec2::new(300., 400.), height: 800. };
        let around = Around { walls: &walls, game: Some(&physics), ..scene(&world, flat) };
        let sound = Sound::new("key", Vec2::new(0., -400.));
        let (route, _, _) = hear(&mut paths, &around, &sound, 1.);
        assert_eq!(route.is_some(), x != 0.);
    }
}
