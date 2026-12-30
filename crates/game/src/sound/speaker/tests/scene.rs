//! The echo of the scene through the speaker, with real colliders and an offline mixer.
use super::responses::{WORKERS, files};
use super::*;
use crate::sound::Surface;
#[cfg(not(feature = "packaged"))]
use crate::sound::echo::table;
use crate::sound::space::{ABOVE, ASIDE};
#[cfg(not(feature = "packaged"))]
use crate::sound::trace::survey;
use crate::sound::trace::tests::{BOXES, enclosure, hall};
use crate::sound::trace::{MOST, allowance};
use agentengine_core::Vec2;

/// A dead booth beside a stone hall, and the panel in the door between them. Marked, both are rooms.
fn chambers(marked: bool, echo: EchoMode) -> (Stage, Entity) {
    let mut stage = Stage::new();
    let (ear, panel) = hall(&mut stage.world);
    stage.ear = ear;
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { echo, doors: marked, ..Hearing::default() });
    if marked {
        for (name, center, size) in [
            ("booth", Vec3::new(-2., 1.3, 2.5), Vec3::new(4., 2.6, 5.)),
            ("hall", Vec3::new(10., 4., 5.), Vec3::new(20., 8., 20.)),
        ] {
            let room = stage.at(center.x, center.y, center.z);
            stage.world.with(room, Room { size: Some(size), edge: 0., ..Room::default() });
            stage.world.rename(room, name);
        }
        let door = stage.world.spawn("entrance");
        stage.world.with(door, Transform::at(Vec3::new(0., 0., 2.6)).turned(Vec3::UP, 90.)).with(
            door,
            crate::Opening { size: Vec2::new(1.2, 2.1), rooms: vec!["booth".into(), "hall".into()], open: true },
        );
    }
    stage.physics.sync(&mut stage.world);
    (stage, panel)
}

fn slide(stage: &mut Stage, panel: Entity, z: f32) {
    stage.world.get_mut::<Transform>(panel).unwrap().position.z = z;
    stage.physics.sync(&mut stage.world);
}

const OPEN: f32 = 1.4;
const SHUT: f32 = 2.6;

fn picture(stage: &mut Stage) -> Vec<Frame> {
    picture_at(stage, 60)
}

/// As a session does it, with what inspection sees and so many pictures a second.
fn picture_at(stage: &mut Stage, rate: usize) -> Vec<Frame> {
    let seconds = 1. / rate as f32;
    stage.around(|speaker, around, wanted, library, now| {
        speaker.listen(&Around { now: Some(now), ..*around }, wanted, library, seconds);
    });
    assert!(stage.speaker.space.traced <= allowance(seconds) && allowance(seconds) <= MOST);
    if let Some(scene) = &mut stage.speaker.space.scene {
        scene.wait_for_workers();
    }
    stage.room.advance(RATE as usize / rate);
    std::mem::take(&mut stage.room.frames)
}

fn pictures(stage: &mut Stage, count: usize) -> Vec<Frame> {
    (0..count).flat_map(|_| picture(stage)).collect()
}

fn heard(stage: &Stage) -> Vec<Info> {
    stage.speaker.space.slots.iter().flatten().filter_map(|slot| slot.scene).collect()
}

fn exact(stage: &Stage) -> Vec<Info> {
    heard(stage).into_iter().filter(|info| info.plays == "scene").collect()
}

fn knock(stage: &mut Stage, at: Vec3) {
    stage.file("assets.toml", r#"sound = [{ files = ["knock.wav"], compress = false }]"#);
    let mut samples = vec![0; 960];
    samples[100] = 28000;
    stage.file("knock.wav", wav(RATE, &samples));
    stage.play(Sound::new("knock.wav", at));
}

#[test]
fn the_echo_is_there_while_bodies_the_ear_and_a_door_move() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for what in ["character", "body", "ear", "door"] {
        let (mut stage, panel) = chambers(false, EchoMode::Scene);
        let figure = stage.at(-1., 1., 4.);
        stage.world.with(figure, Collider::cuboid(Vec3::new(0.6, 1.8, 0.6)));
        if what == "character" {
            stage.world.with(figure, agentengine_physics::Character::default());
        }
        let (mut echoes, mut first) = (0, None);
        for i in 0..600 {
            let swing = (i as f32 / 40.).sin();
            match what {
                "ear" => stage.ear.x = -2. + 1.5 * swing,
                "door" => slide(&mut stage, panel, 2. + 0.6 * swing),
                _ => slide(&mut stage, figure, 3. + 1.5 * swing),
            }
            picture(&mut stage);
            if !exact(&stage).is_empty() {
                echoes += 1;
                first = first.or(Some(i));
            }
        }
        eprintln!("{what}: the echo of the scene in {echoes} of 600 pictures, first in {first:?}");
        assert!(echoes >= 590, "{what}: {echoes}, first {first:?}");
    }
}

#[test]
fn small_steps_and_a_scene_at_rest_keep_the_filter() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    pictures(&mut stage, 30);
    let plays = |stage: &Stage| stage.speaker.space.scene.as_ref().unwrap().choice(Whose::Measured(0)).unwrap().0;
    let first = plays(&stage);
    for i in 0..60 {
        stage.ear.y = 1.6 + 0.3 * (i as f32 / 5.).sin();
        picture(&mut stage);
        assert!(plays(&stage) == first, "picture {i}");
    }
    stage.ear.z += 1.5;
    pictures(&mut stage, 30);
    assert!(plays(&stage) != first);
}

#[test]
fn another_surface_is_heard_without_a_gap() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    pictures(&mut stage, 30);
    let before = exact(&stage)[0].decay[1];
    let walls: Vec<_> = stage.world.all::<Surface>().map(|(wall, _)| wall).collect();
    for wall in walls {
        stage.world.get_mut::<Surface>(wall).unwrap().0 = "stone".into();
    }
    for _ in 0..30 {
        picture(&mut stage);
        assert_eq!(exact(&stage).len(), 1);
    }
    assert!(exact(&stage)[0].decay[1] > 2. * before);
}

#[test]
fn the_ear_has_one_echo_across_rooms_and_the_loudest_gives_the_name() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, panel) = chambers(true, EchoMode::Scene);
    slide(&mut stage, panel, OPEN);
    let [booth, hall] = ["booth", "hall"].map(|name| stage.world.find(name).unwrap());
    for (room, level) in [(booth, 1.), (hall, 0.5)] {
        let room = stage.world.get_mut::<Room>(room).unwrap();
        (room.edge, room.level) = (1., level);
    }
    stage.world.get_mut::<Room>(booth).unwrap().kind = Echo::Underwater;
    let mut lanes = Vec::new();
    for (x, name, muffled) in [(-1., booth, 0.55..0.65), (0.1, hall, 0.1..0.5), (1., hall, 0.0..0.01)] {
        stage.ear = Vec3::new(x, 1.6, 2.6);
        pictures(&mut stage, 30);
        let own: Vec<_> = exact(&stage).into_iter().filter(|info| info.via.is_none()).collect();
        assert!(own.len() == 1 && own[0].whose == Whose::Room(name), "{x}: {own:?}");
        lanes.push(own[0].lane);
        let slot = stage.speaker.space.slots.iter().flatten().find(|slot| slot.answer.whose == Whose::Measured(0));
        let answer = slot.unwrap().answer;
        assert!((answer.part - 1.).abs() < 0.01, "{answer:?}");
        assert_eq!((answer.level < 1., answer.level > 0.5), (x > 0., x < 1.), "{x}: {answer:?}");
        // Under water everything is dull, as with the kinds of room.
        let place = Place::At(stage.ear);
        let dull = stage.around(|speaker, around, _, _, _| speaker.space.sends(around, &around.rooms(), place).1);
        assert!(muffled.contains(&dull), "{x}: {dull}");
    }
    assert!(lanes.iter().all(|lane| *lane == lanes[0]), "{lanes:?}");
}

/// Out of a marked hall the tail goes on, as it does without marks.
#[test]
fn a_mark_does_not_cut_the_tail_of_a_walk() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let rest = |marked: bool| {
        let (mut stage, _) = chambers(false, EchoMode::Scene);
        stage.ear = Vec3::new(10., 1.6, 5.);
        if marked {
            let room = stage.at(10., 4., 5.);
            stage.world.with(room, Room { size: Some(Vec3::new(4., 8., 4.)), edge: 0., ..Room::default() });
        }
        pictures(&mut stage, 60);
        knock(&mut stage, Vec3::new(9., 1.6, 5.));
        pictures(&mut stage, 12);
        // Half a metre outside of the mark, in the same hall.
        stage.ear.x = 12.5;
        pictures(&mut stage, 18);
        loud(&pictures(&mut stage, 12))
    };
    let (plain, marked) = (rest(false), rest(true));
    assert!(marked > 0.7 * plain && plain > 1e-5, "{marked} against {plain}");
}

#[test]
fn a_room_has_its_kind_at_first_and_an_ear_in_its_own_body_hears_the_place() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(true, EchoMode::Scene);
    picture(&mut stage);
    let scene = stage.speaker.space.scene.as_ref().unwrap();
    let (place, info) = scene.choice(Whose::Measured(0)).unwrap();
    assert!(matches!(place, Some(agentengine_audio::Place::Network(_))) && info.plays == "measuring");
    let mut decays = Vec::new();
    for hull in [None, Some(Vec3::new(1.8, 1.4, 4.))] {
        let (mut stage, _) = chambers(false, EchoMode::Scene);
        let car = stage.at(10., 1.6, 5.);
        if let Some(hull) = hull {
            stage.world.with(car, Collider::cuboid(hull));
        }
        let sky = stage.world.find("sky").unwrap();
        stage.world.get_mut::<Hearing>(sky).unwrap().ear = Some(car);
        stage.physics.sync(&mut stage.world);
        pictures(&mut stage, 60);
        decays.push(exact(&stage)[0].decay[1]);
    }
    assert!((decays[1] / decays[0] - 1.).abs() < 0.15, "{decays:?}");
}

/// Less than a metre through a wall is another place.
#[test]
fn half_a_metre_through_a_wall_is_the_other_room() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    stage.ear = Vec3::new(-0.4, 1.6, 4.5);
    pictures(&mut stage, 30);
    assert!(exact(&stage)[0].decay[1] < 0.5);
    stage.ear.x = 0.4;
    pictures(&mut stage, 60);
    assert!(exact(&stage)[0].decay[1] > 2., "{:?}", exact(&stage));
}

/// What plays after one more picture in which the mixer has too much to do.
fn overloaded(stage: &mut Stage) -> Option<agentengine_audio::Place> {
    stage.around(|speaker, around, _, library, now| {
        let around = &Around { now: Some(now), ..*around };
        let (spent, rooms) = (Cell::new(0), around.rooms());
        let mut wanted = around.answers(&rooms, None);
        let ear = around.head().unwrap().0;
        let targets = around.scene_targets(&rooms, &mut wanted, None, ear, 1.);
        let scene = speaker.space.scene.get_or_insert_default();
        let rays = Rays::limited(around, &spent, allowance(1. / 60.));
        scene.work(&rays, ear, (targets, &mut wanted), library, 0.9, 1. / 60.);
        scene.choice(Whose::Measured(0)).unwrap().0
    })
}

/// Each new network begins silent, so a mixer that is too busy for filters gets few of them.
#[test]
fn a_busy_mixer_keeps_its_network_and_it_is_as_loud_as_the_filter() {
    use agentengine_audio::{Air, Clip, Place as Echo};
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    stage.ear = Vec3::new(5., 1.6, 5.);
    // One hall with two marks, and the second is quieter.
    for (x, level) in [(4., 1.), (14., 0.5)] {
        let room = stage.at(x, 4., 5.);
        let size = Some(Vec3::new(10., 8., 20.));
        stage.world.with(room, Room { size, level, edge: 2., ..Room::default() });
    }
    let (mut last, mut changes) = (None, 0);
    for i in 0..240 {
        stage.ear.x = 5. + i as f32 * 0.03;
        let place = overloaded(&mut stage);
        changes += usize::from(i > 30 && place != last);
        last = place;
    }
    assert!(matches!(last, Some(Echo::Network(_))));
    eprintln!("{changes} networks on a walk");
    assert!(changes <= 3, "{changes} networks in 3.5 s");

    let steady = |place: Option<Echo>| {
        let mut stage = Stage::new();
        stage.speaker.controller.room(0, place).unwrap();
        // Noise below 1 kHz. The network has nothing at the very top.
        let (mut seed, mut low) = (7_u32, 0.);
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            low += 0.12 * (((seed >> 16) as i32 - 32768) as f32 / 65536. - low);
            low
        };
        let noise: Vec<_> = (0..RATE * 2).map(|_| [noise(); 2]).collect();
        let own = Player { air: Air { rooms: [1., 0.], ..Air::default() }, ..Player::default() };
        stage.speaker.controller.play(own, Clip::generated(RATE, noise).unwrap()).unwrap();
        stage.room.advance(PICTURE * 110);
        loud(&stage.room.frames[RATE as usize..]).powi(2)
    };
    let dry = steady(None);
    for size in [BOXES[0].1, BOXES[1].1] {
        let (mut stage, _) = crowded(size, 0);
        pictures(&mut stage, 60);
        let scene = stage.speaker.space.scene.as_ref().unwrap();
        let filter = scene.choice(Whose::Measured(0)).unwrap().0;
        let network = overloaded(&mut stage);
        assert!(matches!((&filter, &network), (Some(Echo::Response(_)), Some(Echo::Network(_)))));
        let [filter, network] = [filter, network].map(|place| steady(place) - dry);
        let louder = 10. * (network / filter).log10();
        eprintln!("the network is {louder:.1} dB louder than the filter in {size:?}");
        assert!(louder.abs() < 3., "{louder} dB in {size:?}");
    }
}

#[test]
fn a_marked_hall_joins_within_half_a_second_and_leaves_with_the_door() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, panel) = chambers(true, EchoMode::Scene);
    // The middle of the hall, from where it is measured, is in a pillar.
    let pillar = stage.at(10., 4., 5.);
    stage.world.with(pillar, Collider::cuboid(Vec3::new(1.5, 8., 1.5)));
    stage.physics.sync(&mut stage.world);
    pictures(&mut stage, 30);
    assert_eq!(exact(&stage).len(), 1);
    let hall = stage.world.find("hall").unwrap();
    for _ in 0..2 {
        slide(&mut stage, panel, OPEN);
        pictures(&mut stage, 30);
        let rooms = exact(&stage);
        let next = rooms.iter().find(|room| room.whose == Whose::Room(hall)).unwrap();
        assert_eq!(next.via, stage.world.find("entrance"));
        assert!(next.turn.x > 0.8 && next.turn.z > 0.);
        assert!(next.decay[1] > 2. && next.length > 2., "{next:?}");
        assert!(rooms.iter().any(|room| room.via.is_none() && room.decay[1] < 0.5));
        slide(&mut stage, panel, SHUT);
        pictures(&mut stage, 30);
        assert_eq!(exact(&stage).len(), 1);
        assert!(!stage.speaker.space.slots.iter().flatten().any(|slot| slot.answer.whose == Whose::Room(hall)));
    }
    // Without rays for the doors nobody knows of the hall. It stays for a moment, but not for ever.
    slide(&mut stage, panel, OPEN);
    pictures(&mut stage, 30);
    let sky = stage.world.find("sky").unwrap();
    stage.world.get_mut::<Hearing>(sky).unwrap().rays = 0;
    for i in 0..30 {
        stage.ear.x += 0.01;
        picture(&mut stage);
        assert!(i >= 10 || exact(&stage).len() == 2, "picture {i}");
    }
    assert_eq!(exact(&stage).len(), 1);
}

/// With a hall behind one door and a closet behind the other, the hall is heard, also if the rays do for only one.
#[test]
fn the_larger_of_two_rooms_stays_the_next_one() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut lost = Vec::new();
    for rays in [4, 5, 9] {
        let (mut stage, panel) = chambers(true, EchoMode::Scene);
        slide(&mut stage, panel, OPEN);
        // The far side of the booth is open to a closet, and its door is the first in the scene.
        let side = Vec3::new(-2., 1.3, 5.05);
        let side = stage.world.all::<Transform>().find(|(_, at)| at.position.distance_to(side) < 0.01).unwrap().0;
        slide(&mut stage, side, 50.);
        let closet = stage.at(-2., 1.3, 6.);
        stage.world.with(closet, Room { size: Some(Vec3::new(4., 2.6, 2.)), edge: 0., ..Room::default() });
        stage.world.rename(closet, "closet");
        let first = stage.world.find("entrance").unwrap();
        let second = stage.world.spawn("second");
        let mut opening = stage.world.get::<crate::Opening>(first).unwrap().clone();
        let at = *stage.world.get::<Transform>(first).unwrap();
        stage.world.with(second, at).with(second, opening.clone());
        opening.rooms[1] = "closet".into();
        stage.world.with(first, Transform::at(Vec3::new(-2., 0., 5.))).with(first, opening);
        let body = stage.at(0.3, 1., 9.);
        stage.world.with(body, Collider::cuboid(Vec3::new(0.6, 1.8, 0.6)));
        let hall = Whose::Room(stage.world.find("hall").unwrap());
        let lane = |stage: &Stage| {
            exact(stage).iter().find(|info| info.via.is_some() && info.whose == hall).map(|info| info.lane)
        };
        slide(&mut stage, panel, SHUT);
        pictures(&mut stage, 30);
        assert!(heard(&stage).iter().any(|info| info.whose == Whose::Room(closet)), "{:?}", heard(&stage));
        slide(&mut stage, panel, OPEN);
        pictures(&mut stage, 60);
        let own = lane(&stage);
        assert!(own.is_some(), "{:?}", heard(&stage));
        // What plays in the closet asks for its door, and before the echo does.
        stage.file("long.wav", wav(RATE, &vec![0; 5 * RATE as usize]));
        for x in [-3., -2., -1.] {
            stage.play(Sound::new("long.wav", Vec3::new(x, 1.6, 6.)));
        }
        picture(&mut stage);
        let sky = stage.world.find("sky").unwrap();
        stage.world.get_mut::<Hearing>(sky).unwrap().rays = rays;
        let mut stays = |stage: &mut Stage, what, step| {
            let gone = (0..60).find(|_| {
                stage.ear.x += step;
                picture(stage);
                lane(stage) != own
            });
            lost.extend(gone.map(|i| (rays, what, i)));
        };
        stays(&mut stage, "on a walk", 0.01);
        // Somebody steps into the door of the hall, so for a moment only that of the closet is known.
        slide(&mut stage, body, 3.3);
        stays(&mut stage, "at a body", 0.);
        // In the hall it is no next room any more.
        stage.ear = Vec3::new(3., 1.6, 5.);
        picture(&mut stage);
        if lane(&stage).is_some() {
            lost.push((rays, "inside it", 0));
        }
    }
    eprintln!("lost the hall: {lost:?}");
    assert!(lost.is_empty(), "{lost:?}");
}

#[test]
fn an_opened_door_is_heard_within_half_a_second() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // The door opens in any of the pictures of a pass. The hall answers to a knock from shortly before too.
    for (rate, wait) in [(60, 60), (60, 61), (60, 62), (60, 63), (20, 20), (20, 21)] {
        let tail = |open| {
            let (mut stage, panel) = chambers(false, EchoMode::Scene);
            let pictures =
                |stage: &mut Stage, count| -> Vec<Frame> { (0..count).flat_map(|_| picture_at(stage, rate)).collect() };
            pictures(&mut stage, wait);
            knock(&mut stage, Vec3::new(-2., 1.5, 2.));
            pictures(&mut stage, rate * 3 / 10);
            slide(&mut stage, panel, if open { OPEN } else { SHUT });
            pictures(&mut stage, rate)
        };
        let (shut, open) = (tail(false), tail(true));
        let rms = |heard: &[Frame], tenth: usize| loud(&heard[tenth * RATE as usize / 10..][..RATE as usize / 10]);
        for tenth in [3, 4] {
            let (open, shut) = (rms(&open, tenth), rms(&shut, tenth));
            eprintln!("opened after {wait} of {rate}, {tenth} tenths: {open:.2e} open, {shut:.2e} shut");
            assert!(tenth == 3 || open > 1e-6 && open > 10. * shut);
        }
    }
}

#[test]
fn a_tail_goes_on_when_the_scene_is_measured_again_but_not_after_a_cut() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let heard = |change: &str| {
        let (mut stage, _) = chambers(false, EchoMode::Scene);
        stage.ear = Vec3::new(10., 1.6, 5.);
        let [ear, camera] = [0, 1].map(|_| stage.at(10., 1.6, 5.));
        stage.world.with(camera, crate::prelude::Camera::default());
        let sky = stage.world.find("sky").unwrap();
        stage.world.get_mut::<Hearing>(sky).unwrap().ear = Some(ear);
        pictures(&mut stage, 30);
        let lane = exact(&stage)[0].lane;
        let mut told = crate::game::Told::default();
        knock(&mut stage, Vec3::new(9., 1.6, 5.));
        pictures(&mut stage, 6);
        match change {
            "a walk" => {
                stage.world.get_mut::<Transform>(ear).unwrap().position.x += 1.5;
                // Another view of the same place, and a jump of something else.
                stage.world.with(camera, Transform::at(stage.ear).turned(Vec3::UP, 90.));
                told.cuts.push(sky);
            }
            "a cut of the ear" => told.cuts.push(ear),
            "a cut of the camera" => told.cuts.push(camera),
            // The same shapes, in a world that begins anew.
            "a load" => stage.now.leave_world(),
            // The same hall, far away from here.
            _ => {
                let all: Vec<_> = stage.world.all::<Collider>().map(|(wall, _)| wall).collect();
                for wall in all {
                    stage.world.get_mut::<Transform>(wall).unwrap().position.x += 1000.;
                }
                stage.physics.sync(&mut stage.world);
                stage.world.get_mut::<Transform>(ear).unwrap().position.x += 1000.;
            }
        }
        let hearing = stage.world.get::<Hearing>(sky).copied();
        stage.now.follow_cuts(&stage.world, hearing, &told);
        pictures(&mut stage, 24);
        assert_eq!(exact(&stage)[0].lane == lane, change == "a walk", "{change}");
        loud(&pictures(&mut stage, 12))
    };
    let walk = heard("a walk");
    assert!(walk > 1e-5, "{walk}");
    for change in ["a load", "a jump", "a cut of the ear", "a cut of the camera"] {
        let rest = heard(change);
        assert!(rest < walk * 1e-3, "{change}: {rest} against {walk}");
    }
}

/// Two named rooms hold both slots, so the filter of the scene is ready before one of them is free.
#[test]
fn the_scene_does_not_answer_to_what_a_named_room_has_heard() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    files(&mut stage);
    stage.ear = Vec3::new(10., 1.6, 5.);
    for x in [8., 12.] {
        let room = stage.at(x, 1.6, 5.);
        let named = Room { response: Some("stone".into()), size: Some(Vec3::splat(4.)), ..Room::default() };
        stage.world.with(room, named);
    }
    pictures(&mut stage, 1);
    stage.speaker.space.responses.finish();
    pictures(&mut stage, 20);
    stage.play(Sound::new("click.wav", Vec3::new(9., 1.6, 5.)));
    pictures(&mut stage, 6);
    assert!(stage.speaker.responses.iter().all(|held| matches!(held, Some((_, Model::Exact { .. })))));
    stage.ear.z = 9.;
    let mut waited = false;
    for _ in 0..90 {
        picture(&mut stage);
        let ready = stage.speaker.space.scene.as_ref().unwrap().choice(Whose::Measured(0));
        let ready = ready.is_some_and(|(_, info)| info.plays == "scene");
        waited |= ready && exact(&stage).is_empty();
    }
    assert!(waited && exact(&stage).len() == 1);
    let rest = loud(&pictures(&mut stage, 12));
    assert!(rest < 1e-9, "{rest}");
}

#[test]
fn a_named_response_wins_and_inspection_tells_both() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, panel) = chambers(true, EchoMode::Scene);
    slide(&mut stage, panel, OPEN);
    let echo = |stage: &mut Stage| {
        stage.around(|_, around, _, library, now| {
            let around = &Around { now: Some(now), ..*around };
            now.list(around, Tick(1), library, [1.; 4], 10);
            Now::echo(around, library)
        })
    };
    // Without a loudspeaker: what one would play.
    let told = echo(&mut stage);
    assert_eq!((told.len(), &told[0]["room"], &told[0]["plays"]), (2, &"booth".into(), &"scene".into()));
    assert_eq!((&told[1]["room"], &told[1]["via"]), (&"hall".into(), &"entrance".into()));
    assert!(told[0]["seconds"].as_f64() > Some(0.05) && told[0]["length"].as_f64() > Some(0.), "{told:?}");
    let booth = stage.world.find("booth").unwrap();
    stage.world.get_mut::<Room>(booth).unwrap().response = Some("nothing-like-this".into());
    pictures(&mut stage, 30);
    let told = echo(&mut stage);
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!((&told[0]["room"], &told[0]["plays"]), (&"booth".into(), &"nothing".into()));
    assert_eq!((&told[1]["room"], &told[1]["plays"]), (&"hall".into(), &"scene".into()));
    assert_eq!(told[1]["via"], "entrance");
    assert!(told[1]["seconds"].as_f64() > Some(2.), "{told:?}");
}

#[test]
fn the_echo_has_its_own_rays_and_costs_none_when_it_is_off() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for (echo, doors) in [(EchoMode::Kinds, true), (EchoMode::Scene, true), (EchoMode::Scene, false)] {
        let mut stage = house();
        let sky = stage.world.find("courtyard").unwrap();
        let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
        (hearing.echo, hearing.doors) = (echo, doors);
        // Somebody speaks, and has the walls and the echo of all the others.
        #[cfg(feature = "voice")]
        stage.speaker.voices(Some(speech(stage.ear)));
        // Walls without doors finish the last question they began, unless somebody speaks: the wall, and three
        // rays for each way around it.
        let last = if doors || cfg!(feature = "voice") { 0 } else { 3 * (2 * ASIDE.len() + ABOVE.len()) as u32 };
        for frame in 0..48 {
            stage.ear.x = (frame / 8) as f32 * 1.2;
            let cues = stage.tick(Vec::new());
            let (count, _) = house_picture(&mut stage, cues);
            let space = &stage.speaker.space;
            assert_eq!(stage.speaker.going.len(), 64);
            // The first walls of loops without doors have no limit.
            assert!(count == space.rays + space.traced || !doors && frame == 0, "picture {frame}");
            assert!(space.rays <= 160 + last && space.traced <= allowance(1. / 60.));
            assert!(echo == EchoMode::Kinds || space.measured_at.is_none());
            assert_eq!((space.traced > 0, space.scene.is_some()), (echo == EchoMode::Scene, echo == EchoMode::Scene));
            if let Some(scene) = &mut stage.speaker.space.scene {
                scene.wait_for_workers();
            }
            stage.room.advance(PICTURE);
            stage.room.frames.clear();
        }
        let place = Place::At(stage.ear);
        let sends = stage.around(|speaker, around, _, _, _| speaker.space.sends(around, &[], place).0);
        let accepted = stage.speaker.space.slots.map(|slot| slot.is_some_and(|slot| slot.scene.is_some()));
        // No room is marked here, so only the scene can have an echo.
        assert_eq!(
            (sends.iter().any(|send| *send > 0.9), accepted.contains(&true)),
            (echo == EchoMode::Scene, echo == EchoMode::Scene)
        );
    }
}

#[cfg(feature = "voice")]
fn speech(ear: Vec3) -> crate::net::voice::Voices {
    use crate::net::voice::{Hearing, Output, Voices};
    let (mut peers, mut sources) = ([0; crate::net::PLAYERS], [None; crate::net::PLAYERS]);
    (peers[1], sources[1]) = (300, Some(Place::At(ear + Vec3::RIGHT)));
    let hearing = Hearing { ear: Some(Place::At(ear)), sources, metre: 1., range: 20., ..Hearing::default() };
    Voices { peers, output: Output::new(480), active: 2, gain: 1., duck_db: 0., peak: 0., talk_db: 0., hearing }
}

#[test]
fn a_full_queue_defers_the_echo_and_its_end() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    let fill = |stage: &mut Stage| assert!((0..10_000).any(|_| stage.speaker.controller.stop(999).is_err()));
    let listen = |stage: &mut Stage| {
        stage.around(|speaker, around, wanted, library, _| speaker.listen(around, wanted, library, 1. / 60.));
        stage.speaker.space.scene.iter_mut().for_each(|scene| scene.wait_for_workers());
    };
    fill(&mut stage);
    (0..30).for_each(|_| listen(&mut stage));
    assert!(stage.speaker.controller.response_stats(0).is_none());
    stage.room.advance(PICTURE);
    pictures(&mut stage, 30);
    let stats = stage.speaker.controller.response_stats(0);
    assert!(stats.is_some() && exact(&stage).len() == 1);
    fill(&mut stage);
    let sky = stage.world.find("sky").unwrap();
    let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
    (hearing.echo, hearing.measure) = (EchoMode::Kinds, false);
    listen(&mut stage);
    assert_eq!(stage.speaker.controller.response_stats(0), stats);
    stage.room.advance(PICTURE);
    listen(&mut stage);
    assert!(stage.speaker.controller.response_stats(0).is_none());
    assert!(stage.speaker.space.slots[0].is_none() && stage.speaker.space.scene.is_none());
}

/// A closed room, with a body that never rests and `many` more of a metre on its floor.
fn crowded(size: [f32; 3], many: usize) -> (Stage, Entity) {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { echo: EchoMode::Scene, ..Hearing::default() });
    enclosure(&mut stage.world, Vec3::ZERO, size.into(), None, "plaster", 1.);
    let row = (many as f32).sqrt().ceil() as usize;
    for i in 0..many {
        let [x, z] = [i % row, i / row].map(|n| (n as f32 + 0.5) / row as f32);
        stage.wall([x * size[0], 0.5, z * size[2]], [1.; 3]);
    }
    let figure = stage.at(size[0] * 0.3, 1.5, size[2] * 0.7);
    stage.world.with(figure, Collider::cuboid(Vec3::new(0.6, 1.8, 0.6)));
    stage.ear = Vec3::new(size[0] * 0.6, 1.7, size[2] * 0.3);
    stage.physics.sync(&mut stage.world);
    (stage, figure)
}

#[test]
fn two_thousand_colliders_leave_the_echo_and_the_allowance_as_they_are() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, figure) = crowded([100., 12., 100.], 2000);
    for i in 0..30 {
        slide(&mut stage, figure, 60. + i as f32 * 0.05);
        picture(&mut stage);
    }
    // As a hall with so much more to hit in it. The floor below them counts for nothing.
    let (volume, area) = (120_000. - 2000., 20_000. + 4800. + 4. * 2000.);
    let expected = 0.161 * volume / (-area * (1_f32 - 0.16).ln() + 4. * 0.001 * 0.2303 * volume);
    let decay = exact(&stage)[0].decay[1];
    eprintln!("among 2,000 colliders {decay:.2} s, Eyring {expected:.2} s");
    assert!((decay / expected - 1.).abs() < 0.25, "{decay} against {expected}");
}

/// Time the whole of `listen` on the game thread, in release. The workers are not in it.
#[test]
#[ignore = "for a quiet turn"]
fn time_scene() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let doors = || {
        let (mut stage, panel) = chambers(true, EchoMode::Scene);
        slide(&mut stage, panel, OPEN);
        (stage, panel)
    };
    let car = || {
        let (mut stage, mover) = crowded(BOXES[1].1, 0);
        let hull = stage.at(stage.ear.x, 1.7, stage.ear.z);
        stage.world.with(hull, Collider::cuboid(Vec3::new(4., 1.6, 2.)));
        (stage, mover)
    };
    let cases: [(&str, &dyn Fn() -> (Stage, Entity)); 5] = [
        ("a small room", &|| crowded(BOXES[0].1, 0)),
        ("a hall", &|| crowded(BOXES[1].1, 0)),
        ("2,000 large colliders", &|| crowded([100., 12., 100.], 2000)),
        ("two marked rooms and a door", &doors),
        ("a hall from inside a car", &car),
    ];
    for (name, make) in cases {
        for (echo, rate) in [(EchoMode::Kinds, 60.), (EchoMode::Scene, 60.), (EchoMode::Scene, 20.)] {
            let full = if echo == EchoMode::Scene { allowance(1. / rate) } else { 0 };
            let (mut stage, mover) = make();
            let sky = stage.world.find("sky").unwrap();
            let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
            // Without the old measurement, what is left is the price of asking for an echo at all.
            (hearing.echo, hearing.measure) = (echo, false);
            let (z, x) = (stage.world.get::<Transform>(mover).unwrap().position.z, stage.ear.x);
            let mut samples = Vec::with_capacity(1200);
            for i in 0..1320 {
                let swing = (i as f32 / 20.).sin();
                slide(&mut stage, mover, z + 0.3 * swing);
                stage.ear.x = x + 0.9 * swing;
                let start = Instant::now();
                stage.around(|speaker, around, wanted, library, now| {
                    speaker.listen(&Around { now: Some(now), ..*around }, wanted, library, 1. / rate);
                    speaker.controller.collect();
                });
                let ms = start.elapsed().as_secs_f64() * 1000.;
                if i >= 120 {
                    samples.push((ms, stage.speaker.space.traced));
                }
                stage.speaker.space.scene.iter_mut().for_each(|scene| scene.wait_for_workers());
                stage.room.advance(PICTURE);
                stage.room.frames.clear();
            }
            samples.sort_by(|a, b| a.0.total_cmp(&b.0));
            let count = samples.len();
            let mean = samples.iter().map(|one| one.0).sum::<f64>() / count as f64;
            let rays = samples.iter().map(|one| one.1).sum::<u32>() / count as u32;
            let [half, p95, p99, most] = [50, 95, 99, 100].map(|p| samples[(count - 1) * p / 100].0);
            println!(
                "{name}, {echo:?} at {rate}: mean {mean:.4} ms, p50 {half:.4}, p95 {p95:.4}, p99 {p99:.4}, max {most:.4}, {rays} rays"
            );
            // The end of a pass leaves some rays. These pictures sent all they may, 768 at 20 a second.
            let all: Vec<_> = samples.iter().filter(|one| one.1 == full).map(|one| one.0).collect();
            println!(
                "  {} pictures with {full} rays: mean {:.4} ms",
                all.len(),
                all.iter().sum::<f64>() / all.len() as f64
            );
        }
    }
}

#[test]
#[ignore = "set AGENTENGINE_SOUND_DIR to an output directory for listening"]
fn capture_scene() -> agentengine_core::Result<()> {
    let path = std::env::var_os("AGENTENGINE_SOUND_DIR")
        .ok_or_else(|| agentengine_core::Fault::new("no output directory").fix("set AGENTENGINE_SOUND_DIR"))?;
    std::fs::create_dir_all(&path)?;
    for (name, echo) in [("hall-old", EchoMode::Kinds), ("hall-scene", EchoMode::Scene)] {
        let (mut stage, panel) = chambers(false, echo);
        // The same knocks, first in the closed booth, then with its door open to the hall.
        let mut frames = Vec::with_capacity(10 * RATE as usize);
        for i in 0..600 {
            if i == 180 {
                slide(&mut stage, panel, OPEN);
            }
            if [60, 144, 210, 300, 390].contains(&i) {
                stage.play(Sound::new("hit", Vec3::new(-1.5, 1.4, 3.5)));
            }
            frames.extend(picture(&mut stage));
        }
        let samples: Vec<_> = frames.iter().map(|&[a, b]| (a + b) * 0.5).collect();
        let samples: Vec<_> = samples.iter().map(|x| (x.clamp(-1., 1.) * 32767.).round() as i16).collect();
        std::fs::write(Path::new(&path).join(format!("{name}.wav")), wav(RATE, &samples))?;
        eprintln!("{name}: RMS {:.5}, largest step {:.5}", loud(&frames), jump(&frames));
    }
    Ok(())
}

/// What the command prints, what a room plays of its file, and what the scene plays there are one echo.
#[cfg(not(feature = "packaged"))]
#[test]
fn a_baked_room_decays_as_it_was_told_and_as_the_scene_does() {
    // The echo is noise, so one short tone can be 18 % off. Those around the middle of a band together are not.
    let tones = [125., 500., 2000., 8000.].map(|hertz: f32| [0.86, 0.93, 1., 1.07, 1.15].map(|m| (hertz * m).round()));
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let prepared = || {
        let (mut stage, _) = crowded(BOXES[1].1, 0);
        stage.file("assets.toml", r#"sound = [{ files = ["*.wav"], compress = false }]"#);
        for hertz in tones.into_iter().flatten() {
            stage.file(&format!("tone{hertz}.wav"), wav(RATE, &tone(0.06, hertz, 0.9)));
        }
        stage
    };
    // Seconds for 60 dB, from the energy that is still to come after 0.2 s.
    let falls = |stage: &mut Stage, hertz: f32| {
        let name = format!("tone{hertz}.wav");
        stage.play(Sound::new(&name, stage.ear + Vec3::RIGHT));
        let mut left = 0.;
        let mut rest: Vec<f64> = Vec::new();
        for [a, b] in pictures(stage, 240).into_iter().skip(RATE as usize / 5).rev() {
            left += f64::from(a * a + b * b);
            rest.push(left);
        }
        rest.reverse();
        let at = |db: f64| rest.iter().position(|e| *e < rest[0] * 10_f64.powf(db / 10.)).unwrap() as f32;
        (at(-25.) - at(-5.)) / RATE as f32 * 3.
    };
    let mut stage = prepared();
    pictures(&mut stage, 60);
    assert_eq!(exact(&stage).len(), 1);
    let scene = tones.map(|band| band.map(|hertz| falls(&mut stage, hertz)).iter().sum::<f32>() / 5.);

    let mut stage = prepared();
    let at = stage.ear;
    let told = stage.around(|_, around, _, library, _| survey(around, library, at, true)).unwrap();
    stage.file("echo/hall.echo", table(&told).encode().unwrap());
    let file = stage.library.echo("hall").unwrap().fit.decay;
    let sky = stage.world.find("sky").unwrap();
    stage.world.get_mut::<Hearing>(sky).unwrap().echo = EchoMode::Kinds;
    stage.world.with(sky, Room { response: Some("hall".into()), ..Room::default() });
    pictures(&mut stage, 1);
    stage.speaker.space.responses.finish();
    pictures(&mut stage, 30);
    assert!(matches!(stage.speaker.responses[0], Some((_, Model::Exact { source: "baked", .. }))));
    let baked = tones.map(|band| band.map(|hertz| falls(&mut stage, hertz)).iter().sum::<f32>() / 5.);
    eprintln!("told {:.2?}, the file {file:.2?}, played {baked:.2?}, scene {scene:.2?}", told.decay);
    // A file has one time for the two bands in the middle.
    let [low, a, b, high] = told.decay;
    for (file, told) in file.into_iter().zip([low, (a * b).sqrt(), high]) {
        assert!((file / told - 1.).abs() < 0.1, "{file} against {told}");
    }
    for band in 0..4 {
        assert!((baked[band] / scene[band] - 1.).abs() < 0.1, "{baked:?} against {scene:?}");
        assert!((baked[band] / told.decay[band] - 1.).abs() < 0.1, "{baked:?} against {:?}", told.decay);
    }
}

/// The same knocks in one stone room, whose echo is that of the scene, of its bake, and of a balloon that bursts there.
#[cfg(not(feature = "packaged"))]
#[test]
#[ignore = "set AGENTENGINE_SOUND_DIR to an output directory for listening"]
fn capture_echoes() -> agentengine_core::Result<()> {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let chamber = || {
        let mut stage = Stage::new();
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, Hearing { echo: EchoMode::Scene, ..Hearing::default() });
        enclosure(&mut stage.world, Vec3::ZERO, Vec3::new(8., 4., 10.), None, "stone", 1.);
        stage.ear = Vec3::new(4., 1.5, 8.);
        stage.physics.sync(&mut stage.world);
        stage
    };
    let mut stage = chamber();
    let at = stage.ear;
    let told = stage.around(|_, around, _, library, _| survey(around, library, at, true)).unwrap();
    let baked = table(&told).encode().unwrap();
    // The balloon is a metre away, where a sound of the game is as loud as its file.
    pictures(&mut stage, 60);
    knock(&mut stage, at + Vec3::FORWARD);
    let heard = pictures(&mut stage, 180);
    let most = heard.iter().flatten().fold(0f32, |most, x| most.max(x.abs()));
    let recording = stereo(&heard.iter().map(|two| two.map(|x| x / most * 0.9)).collect::<Vec<_>>());

    for (name, source) in [("echo-scene", None), ("echo-baked", Some("baked")), ("echo-recorded", Some("recording"))] {
        let mut stage = chamber();
        stage.file("echo/baked.echo", &baked);
        stage.file("echo/recording.wav", &recording);
        if let Some(source) = source {
            let sky = stage.world.find("sky").unwrap();
            stage.world.get_mut::<Hearing>(sky).unwrap().echo = EchoMode::Kinds;
            stage.world.with(sky, Room { response: Some(source.into()), ..Room::default() });
            pictures(&mut stage, 1);
            stage.speaker.space.responses.finish();
        }
        pictures(&mut stage, 60);
        match source {
            None => assert_eq!(exact(&stage).len(), 1),
            Some(wanted) => {
                let plays = stage.speaker.responses[0].unwrap().1;
                assert!(matches!(plays, Model::Exact { source, .. } if source == wanted), "{plays:?}");
            }
        }
        let mut frames = Vec::with_capacity(10 * RATE as usize);
        for i in 0..600 {
            if i % 120 == 15 {
                stage.play(Sound::new("hit", Vec3::new(4., 0.75, 5.)));
            }
            frames.extend(picture(&mut stage));
        }
        capture(name, &frames)?;
        // From a quarter of a second after a knock until the next one there is only the echo.
        let echo: Vec<_> = frames.chunks(120 * PICTURE).flat_map(|two| two[30 * PICTURE..].to_vec()).collect();
        eprintln!("  its echo alone: RMS {:.5}", loud(&echo));
    }
    Ok(())
}
