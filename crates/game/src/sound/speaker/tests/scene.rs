//! The echo of the scene through the speaker, with real colliders and an offline mixer.
use super::responses::{WORKERS, files};
use super::*;
use crate::sound::Surface;
use crate::sound::trace::tests::{BOXES, enclosure, hall};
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

/// As a session does it, with what inspection sees.
fn picture(stage: &mut Stage) -> Vec<Frame> {
    stage.around(|speaker, around, wanted, library, now| {
        speaker.listen(&Around { now: Some(now), ..*around }, wanted, library, 1. / 60.);
    });
    assert!(stage.speaker.space.traced <= RAYS);
    if let Some(scene) = &mut stage.speaker.space.scene {
        scene.wait_for_workers();
    }
    stage.room.advance(PICTURE);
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
fn both_rooms_of_a_doorway_and_what_no_room_covers_are_measured() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, panel) = chambers(true, EchoMode::Scene);
    slide(&mut stage, panel, OPEN);
    let [booth, hall] = ["booth", "hall"].map(|name| stage.world.find(name).unwrap());
    for room in [booth, hall] {
        stage.world.get_mut::<Room>(room).unwrap().edge = 1.;
    }
    stage.ear = Vec3::new(-0.1, 1.6, 2.6);
    pictures(&mut stage, 40);
    let both = exact(&stage);
    assert!(both.len() == 2 && both.iter().all(|info| info.via.is_none()), "{both:?}");
    // At the edge of the only room the rest is the scene around it.
    stage.world.despawn(hall);
    pictures(&mut stage, 60);
    let both: Vec<_> = exact(&stage).iter().map(|info| info.whose).collect();
    assert!(both.contains(&Whose::Room(booth)) && both.contains(&Whose::Measured(0)), "{both:?}");
}

#[test]
fn a_room_has_its_kind_until_it_is_measured_and_an_ear_in_a_wall_changes_nothing() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(true, EchoMode::Scene);
    let outside = stage.ear;
    let pillar = stage.at(outside.x, outside.y, outside.z);
    stage.world.with(pillar, Collider::cuboid(Vec3::splat(1.5)));
    stage.physics.sync(&mut stage.world);
    let kind = |stage: &Stage| {
        let scene = stage.speaker.space.scene.as_ref().unwrap();
        let (place, info) = scene.choice(Whose::Room(stage.world.find("booth").unwrap())).unwrap();
        matches!(place, Some(agentengine_audio::Place::Network(_))) && info.plays == "measuring"
    };
    knock(&mut stage, outside);
    let start = pictures(&mut stage, 20);
    assert!(kind(&stage) && loud(&start[8 * PICTURE..]) > 1e-6);
    stage.world.despawn(pillar);
    stage.physics.sync(&mut stage.world);
    pictures(&mut stage, 30);
    let before = exact(&stage)[0];
    let pillar = stage.at(outside.x, outside.y, outside.z);
    stage.world.with(pillar, Collider::cuboid(Vec3::splat(1.5)));
    stage.physics.sync(&mut stage.world);
    // The pass that ran may still have seen the pillar from outside.
    pictures(&mut stage, 60);
    assert_eq!(exact(&stage)[0].lane, before.lane);
}

#[test]
fn a_marked_hall_joins_within_half_a_second_and_leaves_with_the_door() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, panel) = chambers(true, EchoMode::Scene);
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
}

#[test]
fn an_opened_door_is_heard_within_half_a_second() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // The door opens in any of the pictures of a pass. The hall answers to a knock from shortly before too.
    for wait in 60..64 {
        let tail = |open| {
            let (mut stage, panel) = chambers(false, EchoMode::Scene);
            pictures(&mut stage, wait);
            knock(&mut stage, Vec3::new(-2., 1.5, 2.));
            pictures(&mut stage, 18);
            slide(&mut stage, panel, if open { OPEN } else { SHUT });
            pictures(&mut stage, 60)
        };
        let (shut, open) = (tail(false), tail(true));
        let rms = |heard: &[Frame], from: usize, to: usize| loud(&heard[from * PICTURE..to * PICTURE]);
        let [early, late] = [(18, 24), (24, 30)].map(|(a, b)| (rms(&open, a, b), rms(&shut, a, b)));
        eprintln!("opened after {wait}, 0.3 to 0.4 s: {:.2e} open, {:.2e} shut", early.0, early.1);
        eprintln!("opened after {wait}, 0.4 to 0.5 s: {:.2e} open, {:.2e} shut", late.0, late.1);
        assert!(late.0 > 1e-6 && late.0 > 10. * late.1);
    }
}

#[test]
fn a_tail_goes_on_when_the_scene_is_measured_again_but_not_after_a_cut() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let heard = |change: &str| {
        let (mut stage, _) = chambers(false, EchoMode::Scene);
        stage.ear = Vec3::new(10., 1.6, 5.);
        pictures(&mut stage, 30);
        let lane = exact(&stage)[0].lane;
        knock(&mut stage, Vec3::new(9., 1.6, 5.));
        pictures(&mut stage, 6);
        match change {
            "a walk" => stage.ear.x += 1.5,
            // The same shapes, in a world that begins anew.
            "a load" => stage.now.leave_world(),
            // The same hall, far away from here.
            _ => {
                let all: Vec<_> = stage.world.all::<Collider>().map(|(wall, _)| wall).collect();
                for wall in all {
                    stage.world.get_mut::<Transform>(wall).unwrap().position.x += 1000.;
                }
                stage.physics.sync(&mut stage.world);
                stage.ear.x += 1000.;
            }
        }
        pictures(&mut stage, 24);
        assert_eq!(exact(&stage)[0].lane == lane, change == "a walk", "{change}");
        loud(&pictures(&mut stage, 12))
    };
    let walk = heard("a walk");
    assert!(walk > 1e-5, "{walk}");
    for change in ["a load", "a jump"] {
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
        stage.around(|_, around, _, library, now| Now::echo(&Around { now: Some(now), ..*around }, library))
    };
    // Without a loudspeaker: what one would play.
    let told = echo(&mut stage);
    assert_eq!((told.len(), &told[0]["room"], &told[0]["plays"]), (1, &"booth".into(), &"scene".into()));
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
    for echo in [EchoMode::Kinds, EchoMode::Scene] {
        let mut stage = house();
        let sky = stage.world.find("courtyard").unwrap();
        stage.world.get_mut::<Hearing>(sky).unwrap().echo = echo;
        for frame in 0..48 {
            stage.ear.x = (frame / 8) as f32 * 1.2;
            let cues = stage.tick(Vec::new());
            let (count, _) = house_picture(&mut stage, cues);
            let space = &stage.speaker.space;
            assert_eq!(stage.speaker.going.len(), 64);
            assert_eq!(count, space.rays + space.traced);
            assert!(space.rays <= 160 && space.traced <= RAYS);
            assert_eq!((space.traced > 0, space.scene.is_some()), (echo == EchoMode::Scene, echo == EchoMode::Scene));
            stage.room.advance(PICTURE);
            stage.room.frames.clear();
        }
    }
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
    assert_eq!(exact(&stage).len(), 1);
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
    let cases: [(&str, &dyn Fn() -> (Stage, Entity)); 4] = [
        ("a small room", &|| crowded(BOXES[0].1, 0)),
        ("a hall", &|| crowded(BOXES[1].1, 0)),
        ("2,000 large colliders", &|| crowded([100., 12., 100.], 2000)),
        ("two marked rooms and a door", &doors),
    ];
    for (name, make) in cases {
        for echo in [EchoMode::Kinds, EchoMode::Scene] {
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
                    speaker.listen(&Around { now: Some(now), ..*around }, wanted, library, 1. / 60.);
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
                "{name}, {echo:?}: mean {mean:.4} ms, p50 {half:.4}, p95 {p95:.4}, p99 {p99:.4}, max {most:.4}, {rays} rays"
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
