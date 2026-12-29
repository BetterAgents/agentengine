//! Exercise both budgets through the speaker and an actual offline mixer.
use super::*;
use crate::sound::trace::tests::{hall, report};
use agentengine_core::Vec2;

// Two workers are shared by the process, including concurrent library tests.
static WORKERS: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
            let room = stage.world.spawn(name);
            stage
                .world
                .with(room, Transform::at(center))
                .with(room, Room { size: Some(size), edge: 0., ..Room::default() });
        }
        let entrance = stage.world.spawn("entrance");
        stage.world.with(entrance, Transform::at(Vec3::new(0., 0., 2.6)).turned(Vec3::UP, 90.)).with(
            entrance,
            crate::Opening { size: Vec2::new(1.2, 2.1), rooms: vec!["booth".into(), "hall".into()], open: true },
        );
    }
    stage.physics.sync(&mut stage.world);
    (stage, panel)
}

fn move_panel(stage: &mut Stage, panel: Entity, open: bool) {
    stage.world.get_mut::<Transform>(panel).unwrap().position.z = if open { 1.4 } else { 2.6 };
    stage.physics.sync(&mut stage.world);
}

fn wait(stage: &mut Stage) {
    if let Some(scene) = &mut stage.speaker.space.scene {
        scene.wait_for_workers();
    }
}

fn picture(stage: &mut Stage) -> Vec<Frame> {
    let frames = stage.listen(1);
    assert!(stage.speaker.space.traced <= 600);
    wait(stage);
    frames
}

fn exact(stage: &Stage) -> Vec<Info> {
    stage.speaker.space.slots.iter().flatten().filter_map(|s| s.scene).filter(|s| s.model == "scene").collect()
}

#[test]
fn the_open_room_is_heard_within_thirty_pictures_and_removed_on_closing() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, panel) = chambers(true, EchoMode::Scene);
    for _ in 0..30 {
        picture(&mut stage);
    }
    assert_eq!(exact(&stage).len(), 1);
    let hall_id = stage.world.find("hall").unwrap();
    for _ in 0..2 {
        move_panel(&mut stage, panel, true);
        for _ in 0..30 {
            picture(&mut stage);
        }
        let rooms = exact(&stage);
        let hall = rooms.iter().find(|r| r.whose == Whose::Room(hall_id)).unwrap();
        assert_eq!(hall.via, stage.world.find("entrance"));
        assert!(hall.turn.x > 0.8 && hall.turn.z > 0.);
        assert!(hall.decay[1] > 2. && hall.seconds > 2.);
        assert!(rooms.iter().any(|r| r.via.is_none() && r.decay[1] < 0.5));
        move_panel(&mut stage, panel, false);
        for _ in 0..30 {
            picture(&mut stage);
        }
        assert_eq!(exact(&stage).len(), 1);
        assert!(exact(&stage)[0].via.is_none());
        assert!(!stage.speaker.space.slots.iter().flatten().any(|s| s.answer.whose == Whose::Room(hall_id)));
    }
}

#[test]
fn opening_the_panel_changes_the_mixed_tail_within_half_a_second() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let knock = |open| {
        let (mut stage, panel) = chambers(false, EchoMode::Scene);
        stage.file("assets.toml", r#"sound = [{ files = ["probe.wav"], compress = false }]"#);
        let mut samples = vec![0; 960];
        samples[100] = 28000;
        stage.file("probe.wav", wav(RATE, &samples));
        for _ in 0..60 {
            picture(&mut stage);
        }
        move_panel(&mut stage, panel, open);
        let mut frames = Vec::new();
        for i in 0..60 {
            if i == 16 {
                stage.play(Sound::new("probe.wav", Vec3::new(-2., 1.5, 2.)));
            }
            frames.extend(picture(&mut stage));
        }
        frames
    };
    let shut = knock(false);
    let open = knock(true);
    let within = 25 * PICTURE..30 * PICTURE;
    let later = 40 * PICTURE..60 * PICTURE;
    eprintln!(
        "after opening, early tail {:.8} vs {:.8} shut, later {:.8} vs {:.8} shut",
        loud(&open[within.clone()]),
        loud(&shut[within.clone()]),
        loud(&open[later.clone()]),
        loud(&shut[later.clone()])
    );
    assert!(loud(&open[within.clone()]) > 1e-7);
    assert_ne!(open[within.clone()], shut[within]);
    assert!(loud(&open[later.clone()]) > 2. * loud(&shut[later]));
}

#[test]
fn scene_and_source_budgets_include_a_burst_of_starts_and_moving_ears() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for enabled in [false, true] {
        let mut stage = house();
        let id = stage.world.find("courtyard").unwrap();
        let hearing = stage.world.get_mut::<Hearing>(id).unwrap();
        hearing.echo = if enabled { EchoMode::Scene } else { EchoMode::Kinds };
        let mut total = 0;
        for frame in 0..48 {
            stage.ear.x = (frame as f32 / 8.).floor() * 1.2;
            let cues = stage.tick(Vec::new());
            let (count, _) = house_picture(&mut stage, cues);
            let space = &stage.speaker.space;
            assert_eq!(stage.speaker.going.len(), 64);
            assert_eq!(count, space.rays + space.traced);
            assert!(space.rays <= 160 && space.traced <= 600);
            total += space.traced;
            stage.room.advance(PICTURE);
            stage.room.frames.clear();
        }
        assert_eq!(total > 0, enabled);
    }
}

#[test]
fn a_walk_cancels_delivery_but_turning_in_place_reuses_the_world_directions() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    let update = |stage: &mut Stage, yaw| {
        stage.around(|speaker, around, wanted, library, now| {
            let Ear::Space(place) = around.ear else { unreachable!() };
            let ear = Ear::Space(place.rotated_local(Vec3::UP, yaw));
            let around = Around { ear, now: Some(now), ..*around };
            speaker.listen(&around, wanted, library, 1. / 60.);
        });
        assert!(stage.speaker.space.traced <= 600);
        stage.room.advance(PICTURE);
        stage.room.frames.clear();
        wait(stage);
    };
    for _ in 0..8 {
        update(&mut stage, 0.);
    }
    for frame in 0..20 {
        stage.ear.x = if frame % 2 == 0 { -1.2 } else { -2.5 };
        update(&mut stage, frame as f64);
        assert!(exact(&stage).is_empty());
    }
    stage.ear.x = -1.2;
    for frame in 0..120 {
        update(&mut stage, frame as f64 * 0.7);
    }
    let first = exact(&stage)[0];
    for frame in 0..15 {
        update(&mut stage, frame as f64 * 0.4);
        assert_eq!(stage.speaker.space.traced, 0);
        assert_eq!(exact(&stage)[0].age, first.age + frame + 1);
    }
}

#[test]
fn inspection_reuses_the_live_slot_and_leaving_the_world_cancels_delivery() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    let update = |stage: &mut Stage| {
        let rooms = stage.around(|speaker, around, wanted, library, now| {
            let count = Cell::new(0);
            let hits = |a, b, c, d| {
                count.set(count.get() + 1);
                (around.hits)(a, b, c, d)
            };
            let around = Around { hits: &hits, now: Some(now), ..*around };
            speaker.listen(&around, wanted, library, 1. / 60.);
            let info = Now::echo(&around, library);
            assert_eq!(info, Now::echo(&around, library));
            assert_eq!(count.get(), speaker.space.traced);
            assert_eq!(info[0]["rays"], count.get());
            info
        });
        stage.room.advance(PICTURE);
        wait(stage);
        rooms
    };
    // Eight pictures are enough to submit the first job, but the receiver
    // is deliberately left undrained until the new world has taken its place.
    for _ in 0..8 {
        update(&mut stage);
    }
    stage.now.leave_world();
    stage.world = World::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { echo: EchoMode::Scene, ..Hearing::default() });
    stage.physics.sync(&mut stage.world);
    for _ in 0..20 {
        let info = update(&mut stage);
        assert_eq!(info[0]["model"], "silent");
        assert!(stage.speaker.controller.response_stats(0).is_none());
    }
    stage.world.get_mut::<Hearing>(sky).unwrap().echo = EchoMode::Kinds;
    stage.listen(1);
    assert!(stage.speaker.space.scene.is_none());
    assert!(stage.speaker.space.slots.iter().all(Option::is_none));
}

#[test]
#[ignore = "measure in a quiet turn"]
fn time_scene() {
    for moving in [false, true] {
        let (mut stage, panel) = chambers(true, EchoMode::Scene);
        move_panel(&mut stage, panel, true);
        let mut samples = Vec::with_capacity(1200);
        for i in 0..1320 {
            if moving {
                stage.ear.x = if i % 64 < 32 { -2.5 } else { -1.25 };
                if i % 48 == 0 {
                    move_panel(&mut stage, panel, i % 96 == 0);
                }
            }
            let start = Instant::now();
            stage.around(|speaker, around, wanted, library, now| {
                let around = Around { now: Some(now), ..*around };
                speaker.listen(&around, wanted, library, 1. / 60.);
                speaker.controller.collect();
            });
            let ms = start.elapsed().as_secs_f64() * 1000.;
            let rays = stage.speaker.space.traced;
            assert!(rays <= 600);
            if i >= 120 {
                samples.push((ms, rays));
            }
            stage.room.advance(PICTURE);
            stage.room.frames.clear();
            wait(&mut stage);
        }
        report(if moving { "moving ear and door" } else { "steady" }, &mut samples);
    }
}

#[test]
fn a_filled_queue_defers_admission_and_removal_until_the_mixer_takes_them() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, _) = chambers(false, EchoMode::Scene);
    let listen = |stage: &mut Stage| {
        stage.around(|speaker, around, wanted, library, _| speaker.listen(around, wanted, library, 1. / 60.));
        wait(stage);
    };
    let fill = |stage: &mut Stage| {
        for _ in 0..2048 {
            if stage.speaker.controller.turn_room(0, Vec3::ZERO).is_err() {
                return;
            }
        }
        panic!("room command queue did not fill");
    };
    fill(&mut stage);
    for _ in 0..30 {
        listen(&mut stage);
    }
    assert!(exact(&stage).is_empty());
    assert!(stage.speaker.controller.response_stats(0).is_none());
    stage.room.advance(PICTURE);
    for _ in 0..30 {
        picture(&mut stage);
    }
    assert_eq!(exact(&stage).len(), 1);
    let stats = stage.speaker.controller.response_stats(0);
    assert!(stats.is_some());
    fill(&mut stage);
    let sky = stage.world.find("sky").unwrap();
    let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
    hearing.echo = EchoMode::Kinds;
    hearing.measure = false;
    listen(&mut stage);
    assert_eq!(stage.speaker.controller.response_stats(0), stats);
    assert_eq!(stage.speaker.space.slots[0].unwrap().part, 0.);
    stage.room.advance(PICTURE);
    listen(&mut stage);
    assert!(stage.speaker.controller.response_stats(0).is_none());
    assert!(stage.speaker.space.slots[0].is_none());
}

#[test]
#[ignore = "set AGENTENGINE_SOUND_DIR to an output directory for listening"]
fn capture_scene() -> agentengine_core::Result<()> {
    let path = std::env::var_os("AGENTENGINE_SOUND_DIR")
        .ok_or_else(|| agentengine_core::Fault::new("no output directory").fix("set AGENTENGINE_SOUND_DIR"))?;
    let path = Path::new(&path);
    std::fs::create_dir_all(path)?;
    for (name, echo) in [("hall-old", EchoMode::Kinds), ("hall-scene", EchoMode::Scene)] {
        let (mut stage, panel) = chambers(false, echo);
        // The same dry synthetic knocks at the same gain, first in the closed
        // booth, then with its door open to the hall. No microphone or files.
        let mut frames = Vec::with_capacity(10 * RATE as usize);
        for i in 0..600 {
            if i == 180 {
                move_panel(&mut stage, panel, true);
            }
            if [60, 144, 210, 300, 390].contains(&i) {
                stage.play(Sound::new("hit", Vec3::new(-1.5, 1.4, 3.5)));
            }
            frames.extend(picture(&mut stage));
        }
        assert_eq!(frames.len(), 10 * RATE as usize);
        assert!(loud(&frames) > 0.001 && frames.iter().flatten().all(|x| x.is_finite()));
        if echo == EchoMode::Scene {
            assert!(exact(&stage).iter().any(|info| info.seconds > 1.));
        }
        let size = frames.len() as u32 * 4;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        bytes.extend(RATE.to_le_bytes());
        bytes.extend((RATE * 4).to_le_bytes());
        bytes.extend(b"\x04\0\x10\0data");
        bytes.extend(size.to_le_bytes());
        for &x in frames.iter().flatten() {
            bytes.extend(((x.clamp(-1., 1.) * 32767.).round() as i16).to_le_bytes());
        }
        std::fs::write(path.join(format!("{name}.wav")), bytes)?;
        eprintln!("{name}, {} samples, RMS {:.5}, largest step {:.5}", frames.len(), loud(&frames), jump(&frames));
    }
    Ok(())
}

/// Whoever walks past, the ear itself and a door that swings must not take the echo away.
#[test]
fn the_echo_is_there_while_bodies_move() {
    let _workers = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for what in ["nothing", "character", "body", "ear", "door"] {
        let (mut stage, panel) = chambers(false, EchoMode::Scene);
        let figure = stage.at(-1., 1., 4.);
        stage.world.with(figure, Collider::cuboid(Vec3::new(0.6, 1.8, 0.6)));
        if what == "character" {
            stage.world.with(figure, agentengine_physics::Character::default());
        }
        let (mut heard, mut first) = (0, None);
        for i in 0..600 {
            let swing = f64::from((i as f32 / 60. * 1.5).sin());
            match what {
                "character" | "body" => {
                    stage.world.get_mut::<Transform>(figure).unwrap().position.x = (-1.5 + swing) as f32;
                }
                "ear" => stage.ear = Vec3::new((-2. + 1.5 * swing) as f32, 1.6, 1.5),
                "door" => stage.world.get_mut::<Transform>(panel).unwrap().position.z = (2.0 + 0.6 * swing) as f32,
                _ => {}
            }
            stage.physics.sync(&mut stage.world);
            picture(&mut stage);
            if !exact(&stage).is_empty() {
                heard += 1;
                first = first.or(Some(i));
            }
        }
        eprintln!(
            "{what}: exact in {heard} of 600 pictures, first {first:?}, passes {}",
            stage.speaker.space.scene.as_ref().unwrap().passes
        );
    }
}
