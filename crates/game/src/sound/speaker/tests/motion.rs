//! The same ticks, speaker and mixer used for play, without a device.
use super::*;
use crate::game::Told;
use crate::prelude::{Camera, Game, Play, Start, Step};
use agentengine_reflect::Value;

fn hearing(late: bool) -> Hearing {
    Hearing { walls: false, measure: false, doppler: 1., late, ..Hearing::default() }
}

#[derive(Clone, Reflect)]
struct Pass {
    world: World,
    source: Entity,
}

#[derive(Clone, Copy, Reflect)]
enum Action {
    Move(f32),
    Ear(f32),
    Cut,
    CutCamera,
    Pause,
    On(bool),
    Click,
    Shot,
    Rattle(u32),
    Splash(Entity),
}

impl Game for Pass {
    const NAME: &str = "pass";
    type Command = Action;

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let camera = world.spawn("camera");
        world.with(camera, Transform::default()).with(camera, Camera::default());
        let source = world.spawn("car");
        world.with(source, Transform::at(Vec3::LEFT * 30.));
        world.with(source, SoundSource { range: Some(2000.), ..SoundSource::new("note.wav") });
        Ok(Self { world, source })
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }

    fn step(&mut self, step: &mut Step<Action>) {
        for &action in step.commands {
            match action {
                Action::Move(dx) => self.world.get_mut::<Transform>(self.source).unwrap().position.x += dx,
                Action::Ear(dx) => {
                    let camera = self.world.first::<Camera>().unwrap().0;
                    self.world.get_mut::<Transform>(camera).unwrap().position.x += dx;
                }
                Action::Cut => step.cut(self.source),
                Action::CutCamera => step.cut(self.world.first::<Camera>().unwrap().0),
                Action::Pause => step.waits(),
                Action::On(on) => self.world.get_mut::<SoundSource>(self.source).unwrap().on = on,
                Action::Click => {
                    step.sound("click", Vec3::RIGHT * 34.3);
                }
                Action::Shot => {
                    step.sound("note.wav", Vec3::RIGHT * 343.).range = Some(2000.);
                }
                // Too far away for anybody to hear.
                Action::Rattle(count) => {
                    for _ in 0..count {
                        step.sound("click", Vec3::LEFT * 343.).range = Some(20.);
                    }
                }
                Action::Splash(water) => {
                    step.sound("click", Vec3::RIGHT).by = Some(water);
                }
            }
        }
    }
}

fn pass(late: bool, x: f32) -> (Stage, Play<Pass>) {
    let mut stage = Stage::new();
    stage.file("assets.toml", r#"sound = [{ files = ["note.wav"], compress = false }]"#);
    stage.file("note.wav", wav(RATE, &tone(1., 1000., 0.25)));
    let mut play = Play::<Pass>::in_folder(stage.folder.path(), 1, None).unwrap().still();
    play.host.session.settings.hearing = Some(hearing(late));
    let game = play.game_mut();
    let source = game.source;
    game.world.get_mut::<Transform>(source).unwrap().position.x = x;
    // The loop begins with the next tick. One that is there from the start is heard at once.
    game.world.get_mut::<SoundSource>(source).unwrap().on = false;
    play.host.step();
    play.game_mut().world.get_mut::<SoundSource>(source).unwrap().on = true;
    (stage, play)
}

fn picture(stage: &mut Stage, play: &mut Play<Pass>) -> Vec<Frame> {
    play.host.step();
    let session = &mut play.host.session;
    let cues = std::mem::take(&mut session.sounds);
    session.heard_from(Ear::Space(Transform3D::IDENTITY), |around| {
        stage.speaker.play(cues, around, &stage.library);
        stage.speaker.listen(around, &stage.wanted, &stage.library, 1. / 60.);
    });
    stage.room.advance(PICTURE);
    std::mem::take(&mut stage.room.frames)
}

fn inspect(stage: &Stage, play: &Play<Pass>) -> Value {
    let session = &play.host.session;
    session.heard_from(Ear::Space(Transform3D::IDENTITY), |around| {
        session.now.list(around, session.tick, &stage.library, [1.; 4], 1).remove(0)
    })
}

fn hertz(heard: &[Frame]) -> f32 {
    let sum = |f: Frame| f[0] + f[1];
    let crossings: Vec<_> = heard
        .windows(2)
        .enumerate()
        .filter_map(|(i, pair)| (sum(pair[0]) <= 0. && sum(pair[1]) > 0.).then_some(i))
        .collect();
    assert!(crossings.len() > 10);
    (crossings.len() - 1) as f32 * RATE as f32 / (crossings.last().unwrap() - crossings[0]) as f32
}

#[test]
fn only_a_loop_that_begins_is_late_and_not_one_after_loading_or_coming_near() -> Result<()> {
    for case in ["begins", "loaded", "comes near"] {
        let (mut stage, mut play) = pass(true, if case == "comes near" { 2400. } else { 343. });
        if case != "begins" {
            picture(&mut stage, &mut play);
        }
        if case == "loaded" {
            let save = play.save_bytes();
            picture(&mut stage, &mut play);
            play.load_bytes(&save)?;
        } else if case == "comes near" {
            assert!(stage.speaker.going.is_empty());
            play.send(Action::Move(-2057.));
        }
        let mut heard = picture(&mut stage, &mut play);
        assert_eq!(stage.speaker.going.len(), 1);
        let one = &stage.speaker.going[0];
        // The end of it is late in any case.
        assert!(one.way.flight.is_some() && one.way.after == 1., "{case}");
        let id = one.id;
        for _ in 1..62 {
            heard.extend(picture(&mut stage, &mut play));
            assert_eq!(stage.speaker.going[0].id, id);
        }
        assert_eq!(loud(&heard[..RATE as usize]) > 0., case != "begins", "{case}");
        assert!(loud(&heard[RATE as usize..]) > 0.01, "{case}");
    }
    Ok(())
}

#[test]
fn a_camera_cut_lets_a_delayed_click_arrive_and_a_load_does_not() -> Result<()> {
    for load in [false, true] {
        let (mut stage, mut play) = pass(true, 0.);
        let game = play.game_mut();
        game.world.get_mut::<SoundSource>(game.source).unwrap().on = false;
        let save = play.save_bytes();
        play.send(Action::Click);
        let mut heard = picture(&mut stage, &mut play);
        assert_eq!(stage.speaker.starting.len(), 1);
        // The rooms forget what they have heard, but not when only the source jumps.
        let echo = play.host.session.now.room_world();
        play.send(Action::Cut);
        heard.extend(picture(&mut stage, &mut play));
        assert!(play.host.session.now.room_world().ptr_eq(&echo));
        if load {
            play.load_bytes(&save)?;
        } else {
            play.send(Action::CutCamera);
        }
        for _ in 2..12 {
            heard.extend(picture(&mut stage, &mut play));
        }
        assert!(!play.host.session.now.room_world().ptr_eq(&echo));
        assert_eq!(loud(&heard[..6 * PICTURE]), 0.);
        assert_eq!(loud(&heard[6 * PICTURE..]) > 0., !load);
    }
    Ok(())
}

#[test]
fn a_passing_tone_matches_inspect_on_both_sides() {
    let (mut stage, mut play) = pass(false, -30.);
    let mut heard = Vec::new();
    for tick in 0..120 {
        if tick != 0 {
            play.send(Action::Move(0.5));
        }
        heard.extend(picture(&mut stage, &mut play));
        if tick == 20 || tick == 100 {
            let entry = inspect(&stage, &play);
            let (speed, pitch) = if tick < 60 { (30., 1.096) } else { (-30., 0.920) };
            assert_eq!(entry["speed"], speed);
            assert_eq!(entry["pitch"], pitch);
            assert_eq!(entry["late"], 0.);
        }
    }
    for (start, expected) in [(16, 1096.), (76, 920.)] {
        let hz = hertz(&heard[start * PICTURE..(start + 36) * PICTURE]);
        assert!((hz / expected - 1.).abs() < 0.002, "{hz} Hz, expected {expected}");
    }
    play.send(Action::Pause);
    picture(&mut stage, &mut play);
    assert_eq!(inspect(&stage, &play)["pitch"], 1.);
    play.send(Action::Move(100.));
    picture(&mut stage, &mut play);
    assert_eq!(inspect(&stage, &play)["pitch"], 1.);
}

#[test]
fn an_individual_source_can_request_motion_without_global_hearing() {
    let (mut stage, mut play) = pass(false, -30.);
    play.host.session.settings.hearing = None;
    picture(&mut stage, &mut play);
    assert!(play.host.session.now.motion.is_none());
    assert!(inspect(&stage, &play).get("pitch").is_none());
    let car = play.game().source;
    play.game_mut().world.get_mut::<SoundSource>(car).unwrap().doppler = Some(1.);
    picture(&mut stage, &mut play);
    play.send(Action::Move(0.5));
    picture(&mut stage, &mut play);
    assert_eq!(inspect(&stage, &play)["pitch"], 1.096);
    play.send(Action::On(false));
    picture(&mut stage, &mut play);
    assert!(play.host.session.now.motion.is_none());
}

#[test]
fn a_loop_stops_by_the_distance_at_its_last_tick() {
    let (mut stage, mut play) = pass(true, 34.3);
    let mut heard = picture(&mut stage, &mut play);
    let first = stage.speaker.going[0].play.clone();
    // One picture of emission. The start takes six pictures to get here,
    // the stop twelve from now, then the ordinary fifteen-picture fade.
    play.send(Action::Move(34.3)).send(Action::On(false));
    for _ in 1..30 {
        heard.extend(picture(&mut stage, &mut play));
    }
    assert!(stage.speaker.going.is_empty() && !first.playing());
    assert_eq!(loud(&heard[..6 * PICTURE - 1]), 0.);
    let level = loud(&heard[7 * PICTURE..12 * PICTURE]);
    assert!(level > 0.001);
    assert!(loud(&heard[12 * PICTURE..13 * PICTURE]) > 0.95 * level);
    assert!(loud(&heard[24 * PICTURE..25 * PICTURE]) > 0.1 * level);
    assert_eq!(loud(&heard[29 * PICTURE..]), 0.);
}

#[test]
fn an_edited_loop_far_away_fades_at_once_for_the_new_one() {
    let (mut stage, mut play) = pass(true, 343.);
    for _ in 0..90 {
        picture(&mut stage, &mut play);
    }
    let first = stage.speaker.going[0].play.clone();
    stage.file("note.wav", wav(RATE, &tone(1., 500., 0.25)));
    stage.library.cook_now();
    stage.library.refresh();
    for _ in 0..20 {
        picture(&mut stage, &mut play);
    }
    assert!(!first.playing());
    assert_eq!(stage.speaker.going.len(), 1);
    let heard: Vec<_> = (0..10).flat_map(|_| picture(&mut stage, &mut play)).collect();
    assert!(loud(&heard) > 0.001);
    assert!((hertz(&heard) - 500.).abs() < 10., "{}", hertz(&heard));
}

#[test]
fn a_stop_between_pictures_keeps_the_motion_at_the_last_emission() {
    stopped_pass(false);
    stopped_pass(true);
}

/// Leave one more step of the approach for the change on the final tick.
fn approaching(late: bool, doors: bool, near: bool) -> (Stage, Play<Pass>) {
    let (start, steps) = if near { (46.3, 24) } else { (403., 120) };
    let (mut stage, mut play) = pass(late, start);
    if doors {
        play.host.session.settings.hearing = Some(Hearing { walls: true, doors, ..hearing(late) });
    }
    picture(&mut stage, &mut play);
    for _ in 1..steps {
        play.send(Action::Move(-0.5));
        picture(&mut stage, &mut play);
    }
    (stage, play)
}

fn stopped_pass(between_pictures: bool) {
    let (mut stage, mut play) = approaching(true, false, false);
    let id = stage.speaker.going[0].id;
    play.send(Action::Move(-0.5)).send(Action::On(false));
    if between_pictures {
        // The next picture sees the car at 342 m. The last emission was at 343 m.
        play.step(1);
        play.send(Action::Move(-0.5)).step(1);
        play.send(Action::Move(-0.5));
    }
    let mut tail = Vec::new();
    let mut positions = Vec::new();
    for frame in 0..60 {
        if frame == 30 {
            // Start the same file again while its old play is still arriving.
            play.send(Action::On(true));
        }
        tail.extend(picture(&mut stage, &mut play));
        let old = stage.speaker.going.iter().find(|one| one.id == id).unwrap();
        assert!(old.ends);
        positions.push(at(old.sound.place).x);
    }
    assert_eq!(stage.speaker.going.len(), 2);
    let hz = hertz(&tail);
    assert!((hz / 1096. - 1.).abs() < 0.002, "tail at {hz} Hz");
    for (frame, x) in positions.into_iter().enumerate() {
        assert!((x - (373. - 0.5 * frame as f32)).abs() < 0.001, "frame {frame} at {x}");
    }
    for _ in 0..18 {
        picture(&mut stage, &mut play);
    }
    assert_eq!(stage.speaker.going.len(), 1);
    assert_ne!(stage.speaker.going[0].id, id);
}

#[test]
fn a_near_loop_keeps_its_pitch_until_the_stop_arrives_with_or_without_doors() {
    for doors in [false, true] {
        let (mut stage, mut play) = approaching(true, doors, true);
        play.send(Action::Move(-0.5)).send(Action::On(false));
        let mut tail = Vec::new();
        for _ in 0..6 {
            tail.extend(picture(&mut stage, &mut play));
        }
        let hz = hertz(&tail[2 * PICTURE..]);
        assert!((hz / 1096. - 1.).abs() < 0.002, "near tail at {hz} Hz with doors={doors}");
    }
}

#[test]
fn restarting_one_file_between_pictures_keeps_both_plays_independent() {
    for doors in [false, true] {
        let (mut stage, mut play) = approaching(true, doors, false);
        let first = stage.speaker.going[0].id;
        play.send(Action::Move(-0.5)).send(Action::On(false)).step(1);
        let game = play.game_mut();
        let car = game.world.get_mut::<SoundSource>(game.source).unwrap();
        car.pitch = 1.5;
        car.doppler = Some(0.);
        play.send(Action::On(true));
        let mut heard = Vec::new();
        for frame in 0..96 {
            heard.extend(picture(&mut stage, &mut play));
            if frame == 0 {
                assert_eq!(stage.speaker.going.len(), 2);
                let old = stage.speaker.going.iter().find(|one| one.id == first).unwrap();
                assert!(old.ends && old.sound.pitch == 1.);
                assert_eq!(old.way.after, 1.);
                let new = stage.speaker.going.iter().find(|one| !one.ends).unwrap();
                assert!(new.id != first && new.sound.pitch == 1.5);
                assert_eq!(new.way.after, 1.);
            }
        }
        let old = hertz(&heard[..30 * PICTURE]);
        let new = hertz(&heard[80 * PICTURE..]);
        assert!((old / 1096. - 1.).abs() < 0.002, "old tone at {old} Hz");
        assert!((new / 1500. - 1.).abs() < 0.002, "new tone at {new} Hz");
    }
}

#[test]
fn an_uninterrupted_pitch_edit_keeps_the_player_and_only_a_late_stop_has_travel() {
    for doors in [false, true] {
        for (late, near) in [(false, true), (false, false), (true, true), (true, false)] {
            let (mut stage, mut play) = approaching(late, doors, near);
            let first = stage.speaker.going[0].id;
            let game = play.game_mut();
            let car = game.world.get_mut::<SoundSource>(game.source).unwrap();
            car.pitch = 1.5;
            car.doppler = Some(0.);
            let mut heard = Vec::new();
            for _ in 0..10 {
                play.send(Action::Move(-0.5));
                heard.extend(picture(&mut stage, &mut play));
                assert_eq!(stage.speaker.going.len(), 1);
                assert_eq!(stage.speaker.going[0].id, first);
            }
            let hz = hertz(&heard[4 * PICTURE..]);
            assert!((hz / 1500. - 1.).abs() < 0.002, "edited tone at {hz} Hz");
            play.send(Action::On(false));
            for _ in 0..18 {
                picture(&mut stage, &mut play);
            }
            assert_eq!(stage.speaker.going.is_empty(), !late);
        }
    }
}

#[test]
fn a_stopped_stationary_source_keeps_its_own_delay_while_the_ear_moves() {
    for doors in [false, true] {
        let (mut stage, mut play) = pass(true, 403.);
        let camera = play.game().world.first::<Camera>().unwrap().0;
        play.host.session.settings.hearing = Some(Hearing { ear: Some(camera), walls: true, doors, ..hearing(true) });
        picture(&mut stage, &mut play);
        for _ in 1..120 {
            play.send(Action::Ear(0.5));
            picture(&mut stage, &mut play);
        }
        let first = stage.speaker.going[0].play.clone();
        play.send(Action::Ear(0.5)).send(Action::On(false));
        let mut tail = picture(&mut stage, &mut play);
        assert_eq!(stage.speaker.going[0].way.after, 1.);
        let game = play.game_mut();
        game.world.get_mut::<SoundSource>(game.source).unwrap().doppler = Some(0.);
        play.send(Action::On(true));
        for step in 1..80 {
            // The listener turns back before either the old stop or the new start arrives.
            play.send(Action::Ear(if step < 30 { 0.5 } else { -0.5 }));
            tail.extend(picture(&mut stage, &mut play));
            if step == 72 {
                assert!(first.playing());
            }
        }
        assert!(!first.playing());
        for (start, end, velocity) in [(6, 28, 30.), (37, 56, -30.)] {
            let hz = hertz(&tail[start * PICTURE..end * PICTURE]);
            let expected = 1000. * (343. + velocity) / 343.;
            assert!((hz / expected - 1.).abs() < 0.002, "{hz} Hz, expected {expected} with doors={doors}");
        }
    }
}

#[test]
fn only_another_world_stops_a_loop_that_is_still_on_its_way() -> Result<()> {
    for ending in [false, true] {
        for action in ["cut", "jump", "camera", "dash", "mute", "load"] {
            let case = format!("{action}, ending={ending}");
            let (mut stage, mut play) = pass(true, 343.);
            let game = play.game_mut();
            let source = game.source;
            game.world.get_mut::<SoundSource>(source).unwrap().on = false;
            let saved = play.save_bytes();
            play.game_mut().world.get_mut::<SoundSource>(source).unwrap().on = true;
            let mut heard = picture(&mut stage, &mut play);
            let (old, id) = (stage.speaker.going[0].play.clone(), stage.speaker.going[0].id);
            if ending {
                play.send(Action::On(false));
                heard.extend(picture(&mut stage, &mut play));
            }
            let act = |play: &mut Play<Pass>, action| {
                play.send(action);
            };
            match action {
                "cut" => act(&mut play, Action::Cut),
                "jump" => act(&mut play, Action::Move(100.)),
                "camera" => act(&mut play, Action::CutCamera),
                "dash" => act(&mut play, Action::Ear(5.)),
                "mute" => stage.wanted.sounds = 0.,
                _ => play.load_bytes(&saved)?,
            }
            heard.extend(picture(&mut stage, &mut play));
            assert_eq!(old.playing(), action != "load", "{case}");
            while heard.len() < 61 * PICTURE {
                if heard.len() == 30 * PICTURE {
                    stage.wanted.sounds = 1.;
                }
                heard.extend(picture(&mut stage, &mut play));
            }
            // It arrives after the second it needs, as if nothing had happened.
            assert_eq!(loud(&heard[..60 * PICTURE]), 0., "{case}");
            assert_eq!(loud(&heard[60 * PICTURE..]) > 0., action != "load", "{case}");
            let left: Vec<_> = stage.speaker.going.iter().map(|one| one.id).collect();
            assert_eq!(left, if action == "load" { vec![] } else { vec![id] }, "{case}");
        }
    }
    Ok(())
}

fn observe(stage: &mut Stage, told: Told) -> Vec<Cue> {
    let mut motion = stage.now.motion.take().unwrap_or_default();
    stage.around(|_, around, _, _, now| motion.tick(&Around { now: Some(now), ..*around }, &told));
    stage.now.motion = Some(motion);
    stage.tick(told.sounds)
}

fn listen(stage: &mut Stage, cues: Vec<Cue>) -> Vec<Frame> {
    listen_at(stage, cues, 60)
}

/// One picture of so many in a second.
fn listen_at(stage: &mut Stage, cues: Vec<Cue>, rate: usize) -> Vec<Frame> {
    let samples = RATE as usize / rate;
    stage.around(|speaker, around, wanted, library, now| {
        let live = Around { now: Some(now), motion: now.motion.as_deref(), ..*around };
        let ear = if speaker.ear == Ear::Nowhere { Ear::Nowhere } else { live.ear };
        speaker.play(cues, &Around { ear, ..live }, library);
        speaker.listen(&live, wanted, library, samples as f32 / RATE as f32);
    });
    stage.room.advance(samples);
    std::mem::take(&mut stage.room.frames)
}

fn live_entry(stage: &mut Stage) -> Value {
    let tick = stage.tick;
    stage.around(|_, around, _, library, now| {
        let live = Around { now: Some(now), motion: now.motion.as_deref(), ..*around };
        now.list(&live, tick, library, [1.; 4], 1).remove(0)
    })
}

#[test]
fn the_first_picture_back_in_range_keeps_the_velocity_of_a_playing_loop() {
    use crate::{Rig, RigKind};

    let mut stage = Stage::new();
    let body = stage.at(0., 0., 0.);
    let camera = stage.at(15., 0., 0.);
    stage.world.with(camera, Camera::default()).with(camera, Rig::new(RigKind::Orbit, body));
    stage.world.with(camera, hearing(false));
    let car = stage.at(30., 0., 0.);
    stage.world.with(car, SoundSource { range: Some(40.), ..SoundSource::new("hum") });
    let mut id = None;
    for (step, x) in [15., -15., 15.].into_iter().enumerate() {
        stage.ear.x = x;
        stage.world.get_mut::<Transform>(camera).unwrap().position.x = x;
        stage.world.get_mut::<Transform>(car).unwrap().position.x = 30. - 0.5 * step as f32;
        let cues = observe(&mut stage, Told::default());
        listen(&mut stage, cues);
        let one = &stage.speaker.going[0];
        assert_eq!(one.id, *id.get_or_insert(one.id));
        assert_eq!(stage.speaker.ear.hears(&one.sound).loud > 0., step != 1);
    }
    let entry = live_entry(&mut stage);
    assert_eq!(entry["pitch"], 1.096);
    assert_eq!(entry["speed"], 30.);
}

/// Enlarge the marked hall, keeping the same opening and its sliding panel.
fn deep_hall(end_z: f32) -> (Stage, Entity, Entity) {
    let (mut stage, sky, panel) = passage(true);
    let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
    hearing.doppler = 1.;
    hearing.late = true;
    let hall = stage.world.first::<Room>().unwrap().0;
    stage.world.get_mut::<Room>(hall).unwrap().size = Some(Vec3::new(40., 3., 100.));
    stage.world.get_mut::<Transform>(hall).unwrap().position.z = -50.;
    let source = stage.world.first::<SoundSource>().unwrap().0;
    stage.world.get_mut::<SoundSource>(source).unwrap().range = Some(120.);
    stage.file("notes.wav", wav(RATE, &tone(1., 1000., 0.25)));
    for step in 0..=36 {
        stage.world.get_mut::<Transform>(source).unwrap().position.z = end_z + 0.5 * (36 - step) as f32;
        let cues = observe(&mut stage, Told::default());
        listen(&mut stage, cues);
    }
    (stage, source, panel)
}

#[test]
fn a_route_to_the_earlier_position_does_not_drop_the_speed_at_emission() {
    // Some 74 metres away, where half of the delay counts.
    let (mut stage, ..) = deep_hall(-70.);
    let mut heard = Vec::new();
    for _ in 0..3 {
        let cues = observe(&mut stage, Told::default());
        heard = listen(&mut stage, cues);
    }
    let entry = live_entry(&mut stage);
    assert_eq!(entry["via"], "hall-door");
    let hz = hertz(&heard);
    assert!((hz / 920. - 1.).abs() < 0.002, "{hz} Hz, {entry}");
    assert!((entry["speed"].as_f64().unwrap() + 30.).abs() < 0.1, "{entry}");
    assert!((entry["pitch"].as_f64().unwrap() - 0.92).abs() < 0.002, "{entry}");
}

#[test]
fn closing_a_door_on_the_stop_tick_keeps_the_last_known_way_of_the_stop() {
    let (mut stage, source, panel) = deep_hall(-70.);
    let old = &stage.speaker.going[0];
    let (id, detour) = (old.id, old.way.detour);
    assert!(detour > 0.01);
    let distance = stage.ear.distance_to(stage.world.global(source).origin) as f32;
    stage.world.get_mut::<Transform>(panel).unwrap().position.x = 0.;
    stage.physics.sync(&mut stage.world);
    stage.world.get_mut::<SoundSource>(source).unwrap().on = false;
    let cues = observe(&mut stage, Told::default());
    listen(&mut stage, cues);
    let one = &stage.speaker.going[0];
    assert!(one.ends && one.way.departure.is_some());
    assert_eq!(one.id, id);
    let paths = stage.now.paths.borrow();
    let path = paths.as_ref().unwrap().get(&one.sound).unwrap();
    assert!(path.route.is_none() && path.wall > 0.99);
    let expected = (distance + detour) / 343.;
    assert!((one.way.after - expected).abs() < 1. / RATE as f32, "{} s instead of {expected}", one.way.after);
}

#[derive(Clone, Copy, PartialEq)]
enum Crossing {
    Stationary,
    Stop,
    Replace,
    /// A short sound of the thing while its loop goes on.
    Cue,
}

fn crossing(change: Crossing) -> Stage {
    let (mut stage, sky, _) = passage(true);
    stage.file("assets.toml", r#"sound = [{ files = ["notes.wav", "quiet.wav"], compress = false }]"#);
    stage.file("notes.wav", wav(RATE, &tone(1., 1000., 0.25)));
    stage.file("quiet.wav", wav(RATE, &[0; PICTURE]));
    stage.ear = Vec3::new(4., 1.5, 100.);
    let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
    hearing.late = true;
    hearing.doppler = 1.;
    hearing.rays = 160;
    let source = stage.world.first::<SoundSource>().unwrap().0;
    let own = stage.world.get_mut::<SoundSource>(source).unwrap();
    own.range = Some(150.);
    if matches!(change, Crossing::Replace | Crossing::Cue) {
        // Then only the new play can be heard.
        own.file = "quiet.wav".into();
    }
    // Traverse the doorway at x = 0, then turn right inside the hall.
    // The last emitted sample and the one arriving now are in different rooms.
    let start = if change == Crossing::Stationary { 56 } else { 0_i32 };
    for step in start..=56 {
        let z = 20. - 0.5 * step.min(48) as f32;
        let x = 0.5 * (step - 48).max(0) as f32;
        stage.world.get_mut::<Transform>(source).unwrap().position = Vec3::new(x, 1.5, z);
        let mut told = Told::default();
        if step == 56 {
            let own = stage.world.get_mut::<SoundSource>(source).unwrap();
            own.on = change != Crossing::Stop;
            if change == Crossing::Cue {
                let place = Sound::new("notes.wav", ());
                told.sounds.push(Sound { by: Some(source), follows: true, range: Some(150.), ..place });
            } else {
                own.file = "notes.wav".into();
            }
        }
        let cues = observe(&mut stage, told);
        stage.around(|speaker, around, wanted, library, now| {
            let rays = Cell::new(0);
            let walls = |from, to, flat| {
                rays.set(rays.get() + 1);
                (around.walls)(from, to, flat)
            };
            let live = Around { walls: &walls, now: Some(now), motion: now.motion.as_deref(), ..*around };
            speaker.play(cues, &live, library);
            speaker.listen(&live, wanted, library, 1. / 60.);
            assert_eq!(speaker.space.rays, rays.get());
            assert!(rays.get() <= 160);
        });
        stage.room.advance(PICTURE);
    }
    stage
}

#[test]
fn a_stop_after_crossing_a_door_keeps_the_tone_and_the_way_from_outside() {
    let stage = crossing(Crossing::Stop);
    let one = &stage.speaker.going[0];
    let paths = stage.now.paths.borrow();
    assert!(one.ends && at(one.sound.place).z > 0.);
    assert!(paths.as_ref().unwrap().get(&one.sound).unwrap().route.is_none(), "still on the side of the ear");
    let hz = hertz(&stage.room.frames[56 * PICTURE..]);
    assert!((hz / 920. - 1.).abs() < 0.002, "the outside tone was {hz} Hz");
    // No way through the door was known before the stop.
    assert!((one.way.after - 104. / 343.).abs() < 1. / RATE as f32, "stop {} s", one.way.after);
}

#[test]
fn a_new_play_after_crossing_a_door_starts_with_the_path_of_its_first_emission() {
    let reference = crossing(Crossing::Stationary).speaker.going[0].way.after;
    assert!(reference > 104. / 343. + 0.0001);
    for change in [Crossing::Replace, Crossing::Cue] {
        let mut stage = crossing(change);
        if change == Crossing::Cue {
            // It takes no voice before it arrives.
            assert!(stage.speaker.short.is_empty() && stage.speaker.starting.len() == 1);
        } else {
            let Going { id, sound, way, .. } = stage.speaker.going.iter().find(|one| !one.ends).unwrap();
            let delay = way.after;
            assert!((delay - reference).abs() < 1. / RATE as f32, "start {delay} s, final room {reference} s");
            let paths = stage.now.paths.borrow();
            let paths = paths.as_ref().unwrap();
            // The loop of the same thing has another way.
            let route = paths.get_play(sound, own_play(*id, &way.flight), &mut 0).unwrap().route.as_ref().unwrap();
            assert_eq!(route.length / 343., delay);
            assert_eq!(route.points().last(), Some(&Vec3::new(4., 1.5, -4.)));
            if let Some(old) = stage.speaker.going.iter().find(|one| one.ends) {
                assert!(at(old.sound.place).z > 0.);
                assert!(paths.get(&old.sound).unwrap().route.is_none());
            }
        }
        let mut frames = std::mem::take(&mut stage.room.frames);
        for _ in 0..21 {
            let cues = observe(&mut stage, Told::default());
            frames.extend(listen(&mut stage, cues));
        }
        let first = frames.iter().position(|&f| f != [0.; 2]).unwrap();
        let expected = 56 * PICTURE + (reference * RATE as f32).round() as usize;
        assert!(first.abs_diff(expected) < 8, "frame {first} instead of {expected}");
    }
}

#[test]
fn a_moving_tail_keeps_the_door_glide_across_pictures() {
    let (mut stage, source, panel) = deep_hall(-70.);
    let live = &stage.speaker.going[0].sound;
    let prior = stage.now.paths.borrow().as_ref().unwrap().get(live).unwrap().air.gain;
    stage.world.get_mut::<SoundSource>(source).unwrap().on = false;
    let cues = observe(&mut stage, Told::default());
    listen(&mut stage, cues);
    let old = &stage.speaker.going[0];
    assert!(old.ends && old.way.departure.is_some());
    let before = stage.now.paths.borrow().as_ref().unwrap().get(&old.sound).unwrap().air;
    let delta = before.from.unwrap() - at(old.sound.place);
    stage.world.get_mut::<Transform>(panel).unwrap().position.x = 0.;
    stage.physics.sync(&mut stage.world);
    let cues = observe(&mut stage, Told::default());
    listen(&mut stage, cues);
    let one = &stage.speaker.going[0];
    let paths = stage.now.paths.borrow();
    let track = paths.as_ref().unwrap().get(&one.sound).unwrap();
    assert!(track.route.is_none() && track.wall > 0.99);
    let wall = Air::behind(track.wall);
    let left = (-1. / (60. * OPENS)).exp();
    // Two 90 ms poles in dB. The previous two outputs also tell us
    // the level inside the first pole when the panel closed.
    let level = (before.gain.ln() - left * prior.ln()) / (1. - left);
    let closed = left * level + (1. - left) * wall.gain.ln();
    let gain = (left * before.gain.ln() + (1. - left) * closed).exp();
    assert!((track.air.gain - gain).abs() < 1e-5, "gain {} instead of {gain}", track.air.gain);
    let aimed = track.air.from.expect("the direction must glide back with the gain");
    assert!(aimed.distance_to(at(one.sound.place) + delta * f64::from(left)) < 0.001);
}

#[test]
fn a_source_leaving_range_is_still_heard_through_the_wall_at_its_earlier_place() {
    for doors in [false, true] {
        let mut stage = Stage::new();
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, Hearing { walls: true, doors, rays: 160, ..hearing(true) });
        let car = stage.at(90., 0., 0.);
        stage.world.with(car, SoundSource { range: Some(100.), ..SoundSource::new("hum") });
        stage.wall([45., 0., 0.], [2., 40., 40.]);
        stage.physics.sync(&mut stage.world);
        let mut last_query = 0.;
        for frame in 0..=24 {
            let x = 90. + frame as f32 * 0.5;
            stage.world.get_mut::<Transform>(car).unwrap().position.x = x;
            let cues = observe(&mut stage, Told::default());
            stage.around(|speaker, around, wanted, library, now| {
                let count = Cell::new(0);
                let direct = Cell::new(None);
                let walls = |from: Vec3, to: Vec3, flat| {
                    count.set(count.get() + 1);
                    if from == Vec3::ZERO && to.y == 0. && to.z == 0. {
                        direct.set(Some(to.x));
                    }
                    (around.walls)(from, to, flat)
                };
                let live = Around { walls: &walls, now: Some(now), motion: now.motion.as_deref(), ..*around };
                speaker.play(cues, &live, library);
                speaker.listen(&live, wanted, library, 1. / 60.);
                assert!(count.get() <= 160);
                if x >= 100.
                    && let Some(at) = direct.get()
                {
                    last_query = at;
                    assert!((at - (x - 30. * x / 343.)).abs() < 0.001, "queried {at} at {x}");
                }
                let one = &speaker.going[0];
                if doors {
                    assert_eq!(speaker.space.rays, count.get());
                    let paths = now.paths.borrow();
                    let track = paths.as_ref().unwrap().get(&one.sound).expect("the delayed position is in range");
                    assert!(track.route.is_none() && track.wall > 0.99 && track.air.gain < 0.21);
                } else {
                    assert!(one.way.wall > 0.99);
                }
            });
            stage.room.advance(PICTURE);
        }
        assert!((90. ..94.).contains(&last_query), "doors={doors}, last query at {last_query}");
        assert!(loud(&stage.room.frames[20 * PICTURE..]) > 0.);
    }
}

#[test]
fn routed_and_ordinary_walls_start_at_the_camera_or_the_explicit_ear() {
    use crate::{Rig, RigKind};

    for doors in [false, true] {
        for explicit in [false, true] {
            let mut stage = Stage::new();
            let body = stage.at(0., 0., 0.);
            let other = stage.at(5., 0., 0.);
            let camera = stage.at(10., 0., 0.);
            stage.ear.x = 10.;
            stage.world.with(camera, Camera::default()).with(camera, Rig::new(RigKind::Orbit, body));
            let ear = explicit.then_some(other);
            let origin = Vec3::RIGHT * if explicit { 5. } else { 10. };
            stage.world.with(camera, Hearing { walls: true, doors, rays: 160, ear, ..hearing(true) });
            let source = stage.at(80., 0., 0.);
            stage.world.with(source, SoundSource { range: Some(200.), ..SoundSource::new("hum") });
            let cues = observe(&mut stage, Told::default());
            stage.around(|speaker, around, wanted, library, now| {
                let count = Cell::new(0);
                let walls = |from, to, flat| {
                    assert_eq!(from, origin);
                    count.set(count.get() + 1);
                    (around.walls)(from, to, flat)
                };
                let live = Around { walls: &walls, now: Some(now), motion: now.motion.as_deref(), ..*around };
                speaker.play(cues, &live, library);
                speaker.listen(&live, wanted, library, 1. / 60.);
                assert!((1..=160).contains(&count.get()));
                let delay = (80. - origin.x) / 343.;
                assert!((speaker.going[0].way.after - delay).abs() < 1e-5);
            });
        }
    }
}

#[test]
#[cfg(feature = "physics-flat")]
fn a_delayed_flat_cue_uses_the_zoom_when_it_arrives() {
    use crate::prelude::{Physics2, Vec2};

    for height in [40., 10.] {
        let mut stage = Stage::new();
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, hearing(true));
        let physics = Physics2::with_unit(1.);
        let ear = Ear::Flat { center: Vec2::ZERO, height: 40. };
        let sound = Sound::new("click", Vec2::RIGHT * 34.3);
        let told = Told { sounds: vec![sound], ..Told::default() };
        let mut motion = Box::<Motion>::default();
        stage.around(|_, around, _, _, _| motion.tick(&Around { ear, game: Some(&physics), ..*around }, &told));
        stage.now.motion = Some(motion);
        let cues = stage.tick(told.sounds);
        stage.around(|speaker, around, wanted, library, now| {
            let live = Around { ear, game: Some(&physics), now: Some(now), motion: now.motion.as_deref(), ..*around };
            speaker.play(cues, &live, library);
            speaker.listen(&live, wanted, library, 1. / 60.);
        });
        assert!((stage.speaker.starting[0].coming.as_ref().unwrap().late - 0.1).abs() < 1e-5);
        stage.room.advance(PICTURE);
        let tick = stage.tick;
        let mut audible = false;
        for _ in 0..9 {
            audible = stage.around(|speaker, around, wanted, library, now| {
                let ear = Ear::Flat { center: Vec2::ZERO, height };
                let motion = now.motion.as_deref();
                let live = Around { ear, game: Some(&physics), now: Some(now), motion, ..*around };
                speaker.listen(&live, wanted, library, 1. / 60.);
                let entry = now.list(&live, tick, library, [1.; 4], 1).remove(0);
                entry["loud"].as_f64().unwrap() > 0.
            });
            stage.room.advance(PICTURE);
        }
        assert_eq!(audible, height == 40.);
        assert_eq!(loud(&stage.room.frames[..6 * PICTURE]), 0.);
        assert_eq!(loud(&stage.room.frames[6 * PICTURE..]) > 0., audible, "height {height}");
    }
}

#[test]
#[cfg(feature = "physics-flat")]
fn the_first_flat_cue_after_a_scene_change_uses_the_new_plane() {
    use crate::prelude::{Camera2, Physics2, Transform2, Vec2};

    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(true));
    let camera = stage.world.spawn("camera");
    stage.world.with(camera, Camera2::new(1200.)).with(camera, Transform2::default());
    let physics = Physics2::with_unit(100.);
    let mut motion = Box::<Motion>::default();
    let sound = Sound { range: Some(5000.), ..Sound::new("click", Vec2::new(3430., 0.)) };
    let told = Told { cut_all: true, sounds: vec![sound], ..Told::default() };
    stage.around(|_, around, _, _, _| {
        // The previous picture still supplies a space camera at tick time.
        assert!(matches!(around.ear, Ear::Space(_)));
        motion.tick(&Around { game: Some(&physics), ..*around }, &told);
    });
    assert!(motion.problem().is_none());
    stage.now.motion = Some(motion);
    let cues = stage.tick(told.sounds);
    assert!(cues[0].flight.is_some());
    let mut cues = Some(cues);
    for _ in 0..8 {
        stage.around(|speaker, around, wanted, library, now| {
            let live = Around { now: Some(now), motion: now.motion.as_deref(), game: Some(&physics), ..*around };
            speaker.play(cues.take().unwrap_or_default(), &live, library);
            let ear = Ear::Flat { center: Vec2::ZERO, height: 1200. };
            speaker.listen(&Around { ear, ..live }, wanted, library, 1. / 60.);
        });
        stage.room.advance(PICTURE);
    }
    let start = stage.room.frames.iter().position(|&f| f != [0.; 2]).unwrap();
    assert!(start.abs_diff(6 * PICTURE) < 8, "frame {start}");
}

#[test]
fn a_first_cue_without_an_entity_waits_a_kilometre_at_any_rate_of_pictures() {
    for rate in [30, 60, 144] {
        let mut stage = Stage::new();
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, hearing(true));
        stage.file("assets.toml", r#"sound = [{ files = ["bang.wav"], compress = false }]"#);
        let mut samples = vec![0; PICTURE];
        samples[240] = 16000;
        stage.file("bang.wav", wav(RATE, &samples));
        let sound = Sound { from: 0.005, range: Some(2000.), ..Sound::new("bang.wav", Vec3::RIGHT * 1000.) };
        let cues = observe(&mut stage, Told { sounds: vec![sound], ..Told::default() });
        let mut frames = listen_at(&mut stage, cues, rate);
        for _ in 1..3 * rate {
            frames.extend(listen_at(&mut stage, Vec::new(), rate));
        }
        let first = frames.iter().position(|&frame| frame != [0.; 2]).unwrap();
        let expected = (1000. / 343. * f64::from(RATE)).round() as usize;
        assert!(first.abs_diff(expected) < 8, "frame {first} instead of {expected} at {rate} pictures");
    }
}

#[test]
fn after_a_long_picture_only_what_is_due_arrives_and_in_its_order() {
    // The seconds of the long picture, and how many of twelve are handed over after it. Nine are due after the
    // second one, but a file has eight voices.
    for (long, due) in [(0.1, 7), (5., 8)] {
        let mut stage = Stage::new();
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, hearing(true));
        // One arrives after 0.32 seconds, and one more each 0.02 seconds. The last is told first.
        let shot = |i: u32| Vec3::RIGHT * (343. * (0.32 + 0.02 * f64::from(i)));
        let sounds = (0..12).rev().map(|i| Sound { range: Some(2000.), ..Sound::new("click", shot(i)) }).collect();
        let cues = observe(&mut stage, Told { sounds, ..Told::default() });
        listen(&mut stage, cues);
        for _ in 0..9 {
            listen(&mut stage, Vec::new());
        }
        assert_eq!(stage.speaker.starting.len(), 12);
        stage.around(|speaker, around, wanted, library, now| {
            let live = Around { now: Some(now), motion: now.motion.as_deref(), ..*around };
            speaker.listen(&live, wanted, library, long);
        });
        let places: Vec<_> = stage.speaker.short.iter().map(|one| one.sound.place).collect();
        assert_eq!(places, (0..due).map(|i| Place::At(shot(i))).collect::<Vec<_>>(), "after {long} seconds");
        assert_eq!(stage.speaker.starting.len(), 12 - due as usize);
    }
}

#[test]
fn a_delayed_cue_without_a_compatible_listener_is_not_played_now_or_later() {
    for doors in [false, true] {
        for ear in [Ear::Nowhere, Ear::Flat { center: agentengine_core::Vec2::ZERO, height: 100. }] {
            let mut stage = Stage::new();
            let sky = stage.world.spawn("sky");
            stage.world.with(sky, Hearing { walls: true, doors, ..hearing(true) });
            stage.file("assets.toml", r#"sound = [{ files = ["bang.wav"], compress = false }]"#);
            let mut samples = vec![0; PICTURE];
            samples[240] = 16000;
            stage.file("bang.wav", wav(RATE, &samples));
            let bang = Sound { from: 0.005, range: Some(2000.), ..Sound::new("bang.wav", Vec3::RIGHT * 1000.) };
            let cues = observe(&mut stage, Told { sounds: vec![bang], ..Told::default() });
            assert!(cues[0].flight.is_some());
            stage.around(|speaker, around, wanted, library, now| {
                let live = Around { ear, motion: now.motion.as_deref(), now: Some(now), ..*around };
                speaker.play(cues, &live, library);
                speaker.listen(&live, wanted, library, 1. / 60.);
            });
            stage.room.advance(PICTURE);
            assert_eq!(loud(&stage.room.frames), 0., "no distance for {ear:?}, doors={doors}");
            assert!(stage.speaker.short.is_empty() && stage.speaker.starting.is_empty());
            // A new camera must not replay an old cue.
            for _ in 0..180 {
                assert_eq!(loud(&listen(&mut stage, vec![])), 0.);
            }
        }
    }
}

#[test]
fn a_cut_before_the_first_picture_keeps_every_cue() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(true));
    let who = stage.at(17.15, 0., 0.);
    let sound = Sound { by: Some(who), follows: true, ..Sound::new("click", ()) };
    let mut cues = observe(&mut stage, Told { sounds: vec![sound.clone()], ..Told::default() });
    cues.extend(observe(&mut stage, Told { cuts: vec![who], sounds: vec![sound], ..Told::default() }));
    assert_eq!(loud(&listen(&mut stage, cues)), 0.);
    assert_eq!(stage.speaker.starting.len(), 2);
    let mut heard = Vec::new();
    for _ in 0..6 {
        heard.extend(listen(&mut stage, vec![]));
    }
    assert!(loud(&heard) > 0.001);
}

#[test]
fn a_following_clip_keeps_moving_after_it_leaves_the_recent_list() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(false));
    stage.file("note.wav", wav(RATE, &tone(2., 1000., 0.25)));
    let who = stage.at(-80., 0., 0.);
    let sound = Sound { by: Some(who), follows: true, range: Some(200.), ..Sound::new("note.wav", ()) };
    let mut sounds = vec![sound];
    let mut frames = Vec::new();
    for _ in 0..100 {
        stage.world.get_mut::<Transform>(who).unwrap().position.x += 0.5;
        let cues = observe(&mut stage, Told { sounds: std::mem::take(&mut sounds), ..Told::default() });
        frames.extend(listen(&mut stage, cues));
    }
    assert!(stage.inspect().is_empty());
    assert!((hertz(&frames[70 * PICTURE..]) / 1096. - 1.).abs() < 0.002);
}

fn quiet_followers(stage: &mut Stage, count: usize, range: f32, volume: f32) -> Vec<Sound> {
    (0..count)
        .map(|_| {
            let who = stage.at(5., 0., 0.);
            Sound { by: Some(who), follows: true, range: Some(range), volume, ..Sound::new("quiet.wav", ()) }
        })
        .collect()
}

fn after_many_cues(range: f32, volume: f32) {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(false));
    stage.file("quiet.wav", wav(RATE, &vec![0; RATE as usize]));
    stage.file("note.wav", wav(RATE, &tone(1., 1000., 0.25)));
    let sounds = quiet_followers(&mut stage, 256, range, volume);
    let cues = observe(&mut stage, Told { sounds, ..Told::default() });
    assert_eq!(cues.len(), 256);
    listen(&mut stage, cues);
    assert_eq!(stage.speaker.short.len(), AT_ONCE);
    let car = stage.at(30., 0., 0.);
    stage.world.with(car, SoundSource::new("note.wav"));
    let mut heard = Vec::new();
    for _ in 0..24 {
        stage.world.get_mut::<Transform>(car).unwrap().position.x -= 0.5;
        let cues = observe(&mut stage, Told::default());
        heard.extend(listen(&mut stage, cues));
    }
    let hz = hertz(&heard[8 * PICTURE..]);
    assert!((hz / 1096. - 1.).abs() < 0.002, "new loop at {hz} Hz after range={range}, volume={volume}");
}

#[test]
fn many_followers_leave_motion_available_for_a_new_loop() {
    // Without a place, silent, and more than the speaker takes.
    for (range, volume) in [(0., 1.), (100., 0.), (100., 1.)] {
        after_many_cues(range, volume);
    }
}

#[test]
fn headless_inspection_preserves_the_motion_of_a_placed_follower_among_unplaced_cues() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(false));
    let sounds = quiet_followers(&mut stage, 256, 0., 1.);
    observe(&mut stage, Told { sounds, ..Told::default() });
    let who = stage.at(30., 0., 0.);
    let mut sounds = vec![Sound { by: Some(who), follows: true, ..Sound::new("click", ()) }];
    for _ in 0..12 {
        stage.world.get_mut::<Transform>(who).unwrap().position.x -= 0.5;
        observe(&mut stage, Told { sounds: std::mem::take(&mut sounds), ..Told::default() });
    }
    let tick = stage.tick;
    stage.around(|speaker, around, _, library, now| {
        assert!(speaker.short.is_empty());
        let live = Around { motion: now.motion.as_deref(), now: Some(now), ..*around };
        let list = now.list(&live, tick, library, [1.; 4], 257);
        let entry = list.iter().find(|entry| entry["sound"] == "click").unwrap();
        assert_eq!(entry["pitch"], 1.096);
        assert_eq!(entry["speed"], 30.);
    });
}

#[test]
fn switching_doors_off_checks_a_new_wall_on_the_very_next_picture_without_motion() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { measure: false, ..Hearing::default() });
    let car = stage.at(0., 0., -5.);
    stage.world.with(car, SoundSource::new("hum"));
    stage.file("note.wav", wav(RATE, &tone(1., 1000., 0.25)));
    stage.play(Sound::new("note.wav", Vec3::new(0., 0., -5.)));
    stage.listen(3);
    assert!(stage.now.motion.is_none());
    assert_eq!(stage.speaker.going[0].way.asked, 3);
    stage.world.get_mut::<Hearing>(sky).unwrap().doors = true;
    stage.listen(1);
    stage.wall([0., 0., -2.], [20., 20., 1.]);
    stage.physics.sync(&mut stage.world);
    stage.world.get_mut::<Hearing>(sky).unwrap().doors = false;
    stage.listen(1);
    let first = 1. - (-1. / (60. * OPENS)).exp();
    for way in [&stage.speaker.going[0].way, &stage.speaker.short[0].way] {
        assert!((way.wall - first).abs() < 1e-5, "wall {}, last asked {}", way.wall, way.asked);
        assert_eq!(way.asked, 5);
    }
}

#[test]
fn a_crowd_of_short_sounds_leaves_a_loop_its_voice() {
    let mut stage = Stage::new();
    let car = stage.at(1., 0., 0.);
    stage.file("quiet.wav", wav(RATE, &vec![0; RATE as usize]));
    stage.file("note.wav", wav(RATE, &tone(1., 1000., 0.25)));
    stage.world.with(car, SoundSource::new("note.wav"));
    assert!(loud(&stage.listen(20)) > 0.01);
    let old = stage.speaker.going[0].play.clone();
    let id = stage.speaker.going[0].id;
    // Each following cue has a separate player. Together they fill the mixer.
    let cues = quiet_followers(&mut stage, 256, 0., 1.);
    for batch in cues.chunks(AT_ONCE) {
        let cues = stage.tick(batch.to_vec());
        stage.begin(cues);
        stage.listen(1);
    }
    assert_eq!(stage.speaker.short.len(), 256);
    let heard = stage.listen(20);
    assert!(old.playing());
    assert_eq!((stage.speaker.going.len(), stage.speaker.going[0].id), (1, id));
    let hz = hertz(&heard);
    assert!((hz - 1000.).abs() < 2., "the loop is at {hz} Hz");
}

#[test]
fn the_speaker_and_inspect_use_the_same_way_around_a_wall() {
    let (mut stage, sky, _) = passage(true);
    stage.world.get_mut::<Hearing>(sky).unwrap().late = true;
    let cues = observe(&mut stage, Told::default());
    listen(&mut stage, cues);
    let one = &stage.speaker.going[0];
    let route = stage.now.paths.borrow().as_ref().unwrap().get(&one.sound).unwrap().route.unwrap();
    assert!(route.length > stage.ear.distance_to(at(one.sound.place)) as f32);
    assert!(one.way.flight.is_some());
    assert_eq!(one.way.detour, route.detour);
    assert_eq!(one.way.after, route.length / 343.);
    let id = one.id;
    let rays = stage.speaker.space.rays;
    let tick = stage.tick;
    stage.around(|_, around, _, library, now| {
        let live = Around { now: Some(now), motion: now.motion.as_deref(), ..*around };
        let entry = now.list(&live, tick, library, [1.; 4], 1).remove(0);
        assert_eq!(entry["via"], "hall-door");
        assert_eq!(entry["late"], crate::inspect::round(f64::from(route.length / 343.), 3));
        assert_eq!(now.cost(&live).unwrap()["rays"], rays);
    });
    // Updating the wall controls on a routed play must not drop its pending stop.
    let cues = observe(&mut stage, Told::default());
    listen(&mut stage, cues);
    let one = &stage.speaker.going[0];
    assert_eq!(one.id, id);
    assert!(one.way.flight.is_some());
}

#[test]
fn a_disabled_scene_and_sounds_without_a_place_keep_the_same_samples() {
    let render = |option: Option<Hearing>, everywhere| {
        let (mut stage, mut play) = pass(false, -30.);
        play.host.session.settings.hearing = option;
        if everywhere {
            let game = play.game_mut();
            game.world.get_mut::<SoundSource>(game.source).unwrap().range = Some(0.);
        }
        let mut frames = Vec::new();
        for _ in 0..30 {
            play.send(Action::Move(0.5));
            frames.extend(picture(&mut stage, &mut play));
        }
        assert!(loud(&frames) > 0.01);
        frames
    };
    let disabled = Hearing { doppler: 0., ..hearing(false) };
    assert_eq!(render(None, false), render(Some(disabled), false));
    assert_eq!(render(None, true), render(Some(hearing(true)), true));
}

/// One picture of a hall that has a mesh.
#[cfg(feature = "physics")]
fn behind_a_wall(stage: &mut Stage, hall: &crate::sound::far::tests::Hall, told: Told) -> Vec<Frame> {
    let cues = observe(stage, told);
    stage.around(|speaker, around, wanted, library, now| {
        let actual = Cell::new(0);
        let walls = |from, to, flat| {
            actual.set(actual.get() + 1);
            hall.physics.wall_between(from, to, flat)
        };
        let live = Around { game: Some(hall), motion: now.motion.as_deref(), now: Some(now), walls: &walls, ..*around };
        speaker.play(cues, &live, library);
        speaker.listen(&live, wanted, library, 1. / 60.);
        assert_eq!(speaker.space.rays, actual.get());
        assert!(actual.get() <= live.hearing().unwrap().rays);
    });
    stage.room.advance(PICTURE);
    std::mem::take(&mut stage.room.frames)
}

#[test]
#[cfg(feature = "physics")]
fn a_mesh_turn_sets_the_onset_the_pitch_and_the_stop() {
    use crate::sound::far::tests::{EAR, SOURCE, corner};

    let mut stage = Stage::new();
    let (world, mut hall) = corner();
    stage.world = world;
    stage.ear = EAR;
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { walls: true, doors: true, ..hearing(true) });
    stage.file("assets.toml", r#"sound = [{ files = ["note.wav"], compress = false }]"#);
    stage.file("note.wav", wav(RATE, &tone(1., 1000., 0.25)));
    let who = stage.at(SOURCE.x, SOURCE.y, SOURCE.z);
    observe(&mut stage, Told::default());
    stage.world.with(who, SoundSource { range: Some(150.), ..SoundSource::new("note.wav") });
    let mut frames = behind_a_wall(&mut stage, &hall, Told::default());
    let delay = stage.speaker.going[0].way.after;
    {
        let paths = stage.now.paths.borrow();
        let path = paths.as_ref().unwrap().get(&stage.speaker.going[0].sound).unwrap();
        assert!(path.via_mesh);
        assert_eq!(delay, path.route.unwrap().length / 343.);
        assert!(delay > EAR.distance_to(SOURCE) as f32 / 343.);
    }
    for _ in 1..18 {
        frames.extend(behind_a_wall(&mut stage, &hall, Told::default()));
    }
    let first = frames.iter().position(|&sample| sample != [0.; 2]).unwrap();
    assert!(first.abs_diff((delay * RATE as f32).round() as usize) < 8, "first frame {first}, delay {delay}");

    // Travel towards the last turn, nearly across the direct line of sight.
    let mut moving = Vec::new();
    let mut expected = 0.;
    for frame in 0..10 {
        stage.world.get_mut::<Transform>(who).unwrap().position.x += 0.5;
        let samples = behind_a_wall(&mut stage, &hall, Told::default());
        if frame >= 4 {
            let paths = stage.now.paths.borrow();
            let path = paths.as_ref().unwrap().get(&stage.speaker.going[0].sound).unwrap();
            assert!(path.via_mesh);
            let last = path.route.unwrap().last;
            expected += 1000. * 343. / (343. + 30. * last.x);
            moving.extend(samples);
        }
    }
    let expected = expected / 6.;
    let measured = hertz(&moving);
    assert!(expected > 1060. && (measured / expected - 1.).abs() < 0.003, "{measured} Hz, expected {expected}");

    // The door shuts as the loop stops. The end still takes the way it knew.
    let detour = stage.speaker.going[0].way.detour;
    assert!(detour > 1.);
    stage.wall([21., 12., 0.], [6., 24., 0.25]);
    hall.physics.sync(&mut stage.world);
    stage.world.get_mut::<SoundSource>(who).unwrap().on = false;
    let mut tail = behind_a_wall(&mut stage, &hall, Told::default());
    let after = (EAR.distance_to(stage.world.global(who).origin) as f32 + detour) / 343.;
    {
        let one = &stage.speaker.going[0];
        let paths = stage.now.paths.borrow();
        let path = paths.as_ref().unwrap().get(&one.sound).unwrap();
        assert!(!path.via_mesh && path.route.is_none() && path.wall > 0.99);
        assert!((one.way.after - after).abs() < 1. / RATE as f32);
    }
    for _ in 1..24 {
        tail.extend(behind_a_wall(&mut stage, &hall, Told::default()));
    }
    let last = tail.iter().rposition(|&frame| frame != [0.; 2]).unwrap();
    let expected = ((after + FADE) * RATE as f32).round() as usize;
    assert!(last.abs_diff(expected) < 8, "last frame {last}, expected {expected}");
    assert!(stage.speaker.going.is_empty());
}

#[test]
#[cfg(feature = "physics")]
fn each_of_many_hidden_shots_waits_for_its_way_over_the_mesh() {
    use crate::sound::far::tests::{EAR, SOURCE, corner};

    // When the last of so many shots is heard. A picture searches the mesh for two of them.
    let arrival = |count: usize| {
        let mut stage = Stage::new();
        let (world, hall) = corner();
        stage.world = world;
        stage.ear = EAR;
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, Hearing { walls: true, doors: true, rays: 400, ..hearing(true) });
        stage.file("assets.toml", r#"sound = [{ files = ["note.wav", "quiet.wav"], compress = false }]"#);
        stage.file("note.wav", wav(RATE, &tone(0.1, 1000., 0.25)));
        stage.file("quiet.wav", wav(RATE, &[0; PICTURE]));
        let shot = |i: usize| {
            let file = if i == 0 { "note.wav" } else { "quiet.wav" };
            Sound { range: Some(150.), ..Sound::new(file, SOURCE + Vec3::RIGHT * (i as f64 * 0.5)) }
        };
        let mut told = Told { sounds: (0..count).rev().map(shot).collect(), ..Told::default() };
        let mut frames = Vec::new();
        for _ in 0..20 {
            frames.extend(behind_a_wall(&mut stage, &hall, std::mem::take(&mut told)));
        }
        frames.iter().position(|&frame| frame != [0.; 2]).unwrap()
    };
    let alone = arrival(1);
    let straight = EAR.distance_to(SOURCE) as f32 / 343.;
    assert!(alone as f32 > 1.5 * straight * RATE as f32, "frame {alone}");
    for count in [3, 8] {
        assert!(arrival(count).abs_diff(alone) < 8, "frame {} among {count}, {alone} alone", arrival(count));
    }
}

#[test]
fn sounds_out_of_range_leave_a_distant_shot_its_voice() {
    for rattle in [0, 20] {
        let (mut stage, mut play) = pass(true, 0.);
        let game = play.game_mut();
        game.world.get_mut::<SoundSource>(game.source).unwrap().on = false;
        play.send(Action::Shot);
        let mut heard = picture(&mut stage, &mut play);
        for _ in 0..15 {
            play.send(Action::Rattle(rattle));
            heard.extend(picture(&mut stage, &mut play));
            // The shot, and nothing that nobody can hear.
            assert_eq!(stage.speaker.starting.len(), 1);
        }
        for _ in 0..64 {
            heard.extend(picture(&mut stage, &mut play));
        }
        assert!(loud(&heard[62 * PICTURE..]) > 0., "the shot never came with {rattle} others in a tick");
    }
}

#[test]
fn steady_fire_a_kilometre_away_is_heard_and_takes_no_voice_from_a_near_line() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(true));
    stage.file("line.wav", wav(RATE, &tone(1., 1000., 0.25)));
    let shot = Sound { range: Some(2000.), ..Sound::new("click", Vec3::RIGHT * 1000.) };
    let line = Sound { speech: true, ..Sound::new("line.wav", Vec3::LEFT) };
    let mut heard = Vec::new();
    for tick in 0..230 {
        let mut sounds = vec![shot.clone(); 2];
        if tick == 200 {
            sounds.push(line.clone());
        }
        let cues = observe(&mut stage, Told { sounds, ..Told::default() });
        heard.extend(listen(&mut stage, cues));
        let clicks = stage.speaker.short.iter().filter(|one| !one.sound.speech).count();
        assert!(clicks <= 16, "{clicks} clicks have a voice");
    }
    assert_eq!(loud(&heard[..174 * PICTURE]), 0.);
    for picture in [176, 185, 199] {
        assert!(loud(&heard[picture * PICTURE..][..PICTURE]) > 0., "no fire in picture {picture}");
    }
    assert!(stage.speaker.short.iter().any(|one| one.sound.speech && one.play.playing()));
}

#[test]
fn more_shots_than_a_file_has_voices_do_not_silence_each_other() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(true));
    let shot = Sound { range: Some(200.), ..Sound::new("click", Vec3::RIGHT * 34.3) };
    for picture in 0..40 {
        let cues = observe(&mut stage, Told { sounds: vec![shot.clone(); 12], ..Told::default() });
        let heard = listen_at(&mut stage, cues, 30);
        assert_eq!(loud(&heard) > 0., picture >= 3, "in picture {picture}");
        // Those that find no voice when they arrive do not come later either.
        assert!(stage.speaker.starting.len() <= 5 * 12);
    }
}

#[test]
fn a_sound_on_its_way_arrives_as_loud_as_the_player_wants_it_by_then() {
    for sounds in [1., 0.] {
        let mut stage = Stage::new();
        let sky = stage.world.spawn("sky");
        stage.world.with(sky, hearing(true));
        let shot = Sound { range: Some(200.), ..Sound::new("click", Vec3::RIGHT * 34.3) };
        let cues = observe(&mut stage, Told { sounds: vec![shot], ..Told::default() });
        listen(&mut stage, cues);
        stage.wanted.sounds = sounds;
        let heard: Vec<_> = (0..12).flat_map(|_| listen(&mut stage, Vec::new())).collect();
        assert_eq!(loud(&heard) > 0., sounds > 0.);
    }
}

#[test]
fn a_late_sound_stays_in_the_list_until_it_was_heard() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(true));
    let far = Sound { range: Some(2000.), ..Sound::new("bell", Vec3::RIGHT * 1000.) };
    let near = Sound::new("click", Vec3::RIGHT);
    let mut sounds = vec![far, near];
    for tick in 0..240 {
        observe(&mut stage, Told { sounds: std::mem::take(&mut sounds), ..Told::default() });
        let names: Vec<_> = stage.inspect().iter().map(|one| one["sound"].clone()).collect();
        // It arrives in tick 175.
        assert_eq!(names.iter().any(|name| *name == "bell"), tick < 235, "in tick {tick}");
        assert_eq!(names.iter().any(|name| *name == "click"), tick < 61, "in tick {tick}");
    }
}

#[test]
fn a_short_sound_behind_a_marked_door_waits_for_its_way_too() {
    let (mut stage, sky, _) = passage(true);
    let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
    (hearing.late, hearing.rays) = (true, 12);
    let sounds = (0..8).map(|i| Sound::new("click", Vec3::new(0.25 * i as f32, 1.5, -4.))).collect();
    let mut cues = observe(&mut stage, Told { sounds, ..Told::default() });
    let mut heard = 0;
    for _ in 0..12 {
        listen(&mut stage, std::mem::take(&mut cues));
        for one in &stage.speaker.short {
            assert!(one.way.detour > 0., "{:?} came through the wall", one.sound.place);
        }
        heard = heard.max(stage.speaker.short.len());
    }
    assert_eq!((heard, stage.speaker.starting.len()), (8, 0));
}

#[test]
fn a_full_list_leaves_out_what_would_arrive_last() {
    let mut stage = Stage::new();
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(true));
    stage.file("line.wav", wav(RATE, &tone(1., 1000., 0.25)));
    let shot = Sound { range: Some(2000.), ..Sound::new("click", Vec3::RIGHT * 1000.) };
    let line = Sound { speech: true, ..Sound::new("line.wav", Vec3::LEFT * 20.) };
    for tick in 0..50 {
        let sounds = if tick == 40 { vec![line.clone()] } else { vec![shot.clone(); AT_ONCE] };
        let cues = observe(&mut stage, Told { sounds, ..Told::default() });
        listen(&mut stage, cues);
        assert!(stage.speaker.starting.len() <= COMING);
    }
    assert_eq!(stage.speaker.starting.len(), COMING);
    assert!(stage.speaker.short.iter().any(|one| one.sound.speech && one.play.playing()));
}

#[test]
fn a_splash_does_not_start_a_waterfall_again() {
    use crate::Water;
    use agentengine_core::Vec2;
    for late in [false, true] {
        let (mut stage, mut play) = pass(late, 0.);
        let game = play.game_mut();
        game.world.get_mut::<SoundSource>(game.source).unwrap().on = false;
        let water = Water { size: Vec2::splat(2.), contact: Some(true), flow: [1., 90.], ..Water::default() };
        let upper = game.world.spawn("upper");
        let lower = game.world.spawn("lower");
        game.world.with(upper, water).with(upper, Transform::at(Vec3::UP));
        game.world.with(lower, water).with(lower, Transform::at(Vec3::RIGHT * 2.));
        for _ in 0..10 {
            picture(&mut stage, &mut play);
        }
        let voices = |stage: &Stage| -> Vec<u32> {
            stage.speaker.going.iter().filter(|one| one.entity == upper && !one.ends).map(|one| one.id).collect()
        };
        let before = voices(&stage);
        assert_eq!(before.len(), 1, "no waterfall to test");
        play.send(Action::Splash(upper));
        for _ in 0..5 {
            picture(&mut stage, &mut play);
            assert_eq!(voices(&stage), before, "late = {late}");
        }
    }
}

#[test]
fn a_tail_on_its_way_ends_as_before_when_the_scene_switches_the_delay_off() {
    let (mut stage, mut play) = approaching(true, false, false);
    play.send(Action::Move(-0.5)).send(Action::On(false));
    picture(&mut stage, &mut play);
    play.host.session.settings.hearing = None;
    let mut tail = Vec::new();
    for _ in 0..50 {
        tail.extend(picture(&mut stage, &mut play));
        assert_eq!(stage.speaker.going.len(), 1);
    }
    let hz = hertz(&tail[2 * PICTURE..]);
    assert!((hz / 1096. - 1.).abs() < 0.002, "tail at {hz} Hz");
    for _ in 0..30 {
        picture(&mut stage, &mut play);
    }
    assert!(stage.speaker.going.is_empty());
}

/// Somebody to the right begins a line of so many ticks, with a recording of the same length.
fn saying(late: bool, x: f32, ticks: u64) -> (Stage, Entity) {
    let mut stage = Stage::new();
    stage.file("assets.toml", r#"sound = [{ files = ["word.wav"], compress = false }]"#);
    stage.file("word.wav", wav(RATE, &tone(ticks as f32 / 60., 1000., 0.25)));
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, hearing(late));
    let who = stage.at(x, 0., 0.);
    let last = Spoken { line: "word.wav".into(), began: 1, until: 1 + ticks };
    stage.world.insert(who, SpokenLine { last, before: None });
    (stage, who)
}

/// So many ticks with a picture each, in which somebody moves.
fn walk(stage: &mut Stage, who: Entity, ticks: usize, step: f32) -> Vec<Frame> {
    let mut heard = Vec::new();
    for _ in 0..ticks {
        stage.world.get_mut::<Transform>(who).unwrap().position.x += step;
        let cues = observe(stage, Told::default());
        heard.extend(listen(stage, cues));
    }
    heard
}

/// How many seconds the only voice is behind the mouth, and how many it should be.
fn behind(stage: &Stage) -> (f64, f64) {
    let [one] = &stage.speaker.short[..] else { panic!("{} voices", stage.speaker.short.len()) };
    (stage.tick.0 as f64 / 60. - one.play.position().unwrap(), one.line.as_ref().unwrap().late)
}

#[test]
fn what_was_said_before_a_line_ended_still_arrives_unless_another_world_begins() {
    for case in ["ends", "hushed", "ends and loads", "hushed and loads"] {
        // The way takes six pictures.
        let (mut stage, who) = saying(true, 34.3, 60);
        let last = if case.starts_with("ends") { 60 } else { 30 };
        let mut heard = walk(&mut stage, who, last, 0.);
        assert_eq!(loud(&heard[..6 * PICTURE]), 0., "{case}");
        let level = loud(&heard[8 * PICTURE..]);
        assert!(level > 0.0001, "{case}: {level}");
        stage.world.remove::<SpokenLine>(who);
        heard = walk(&mut stage, who, 2, 0.);
        assert!(loud(&heard) > 0.9 * level, "{case}");
        let loads = case.ends_with("loads");
        if loads {
            stage.now.jump(Some(&stage.world));
            stage.now.end_lines();
        }
        heard = walk(&mut stage, who, 8, 0.);
        assert_eq!(loud(&heard[PICTURE..3 * PICTURE]) > 0.9 * level, !loads, "{case}");
        assert_eq!(loud(&heard[6 * PICTURE..]), 0., "{case}");
        assert!(stage.speaker.short.is_empty(), "{case}");
    }
}

#[test]
fn a_line_on_its_way_has_no_voice_and_is_not_heard_once_it_has_ended() {
    for hushed in [false, true] {
        let (mut stage, who) = saying(true, 686., 60);
        walk(&mut stage, who, 30, 0.);
        assert!(stage.speaker.short.is_empty() && stage.speaker.starting.is_empty());
        assert_eq!(stage.speaker.pending_lines.len(), 1);
        if hushed {
            stage.world.remove::<SpokenLine>(who);
        }
        for _ in 0..120 {
            walk(&mut stage, who, 1, 0.);
            assert!(stage.speaker.short.is_empty(), "hushed: {hushed}");
        }
        assert!(stage.speaker.pending_lines.is_empty());
    }
}

#[test]
fn neither_motion_nor_another_way_makes_the_voice_of_a_line_jump() {
    let (mut stage, who) = saying(true, 343., 480);
    walk(&mut stage, who, 90, 0.);
    let (lag, late) = behind(&stage);
    assert!((lag - 1.).abs() < 0.002 && (late - 1.).abs() < 1e-6, "{lag}, {late}");

    // A way that is suddenly shorter by 0.29 seconds, as when a door opens. Then towards the ear at 30 metres a second.
    for (ticks, first, step) in [(30, -100., 0.), (180, 0., -0.5), (30, 0., 0.)] {
        stage.world.get_mut::<Transform>(who).unwrap().position.x += first;
        for _ in 0..ticks {
            let before = stage.speaker.short[0].play.position().unwrap();
            walk(&mut stage, who, 1, step);
            let pitch = 60. * (stage.speaker.short[0].play.position().unwrap() - before);
            assert!((0.99..1.11).contains(&pitch), "pitch {pitch} at {:?}", stage.tick);
            let (lag, late) = behind(&stage);
            assert!((lag - late).abs() < 0.01, "{lag} and not {late} at {:?}", stage.tick);
        }
    }
    let (lag, _) = behind(&stage);
    assert!((0.7..0.85).contains(&lag), "the pitch has to make up for more than the voice may be off: {lag}");

    // After a hold it goes on from where the way of 153 metres is.
    stage.speaker.pace(0.);
    for _ in 0..10 {
        listen(&mut stage, Vec::new());
    }
    stage.speaker.pace(1.);
    walk(&mut stage, who, 3, 0.);
    let (lag, late) = behind(&stage);
    assert!((lag - 153. / 343.).abs() < 0.02 && (late - 153. / 343.).abs() < 0.001, "{lag}, {late}");
}

#[test]
fn the_way_of_a_line_counts_once_at_any_speed_of_the_game() {
    // In the middle of the line there are two seconds of it before the first picture.
    for since in [0, 120] {
        for (pace, ticks, pictures) in [(0.5, 1, 2), (1., 1, 1), (2., 2, 1)] {
            let case = format!("{since} ticks in, {pace} times as fast");
            let (mut stage, _) = saying(true, 171.5, 480);
            stage.tick = Tick(since);
            stage.speaker.pace(pace);
            for _ in 0..80 {
                let mut cues = Vec::new();
                for _ in 0..ticks {
                    cues.extend(observe(&mut stage, Told::default()));
                }
                for _ in 0..pictures {
                    listen(&mut stage, std::mem::take(&mut cues));
                }
            }
            let (lag, late) = behind(&stage);
            // Half a second of the player, and the last picture can have two ticks.
            let expected = 0.5 * f64::from(pace);
            assert!((lag - expected).abs() < 0.02 && (late - expected).abs() < 0.001, "{case}: {lag}, {late}");
            assert_eq!(stage.speaker.short[0].line.as_ref().unwrap().slack, SLACK, "{case}: it never had to jump");
        }
    }
}

#[test]
fn a_line_without_motion_has_no_way() {
    let (mut stage, who) = saying(true, 34.3, 60);
    let sky = stage.world.find("sky").unwrap();
    stage.world.remove::<Hearing>(sky);
    let heard = stage.pass(20);
    assert!(loud(&heard[..PICTURE]) > 0. && behind(&stage).0.abs() < 0.002);
    let level = loud(&heard[10 * PICTURE..]);
    stage.world.remove::<SpokenLine>(who);
    let heard = stage.pass(4);
    assert!(loud(&heard[2 * PICTURE..]) < 0.01 * level && stage.speaker.short.is_empty());
}

#[test]
fn the_speed_of_the_game_changes_no_sound_but_a_line() {
    let hear = |pace: f32| {
        let (mut stage, who) = saying(true, 34.3, 60);
        stage.world.remove::<SpokenLine>(who);
        stage.speaker.pace(pace);
        let sound = Sound { by: Some(who), follows: true, ..Sound::new("word.wav", ()) };
        let cues = observe(&mut stage, Told { sounds: vec![sound], ..Told::default() });
        let mut heard = listen(&mut stage, cues);
        heard.extend(walk(&mut stage, who, 80, -0.25));
        heard
    };
    let usual = hear(1.);
    assert!(loud(&usual[..6 * PICTURE]) == 0. && loud(&usual[8 * PICTURE..]) > 0.);
    assert!(usual == hear(0.5) && usual == hear(0.));
}

#[test]
fn the_speed_of_the_game_and_the_motion_both_change_the_pitch_of_a_line() {
    for (pace, pictures) in [(1., 1), (0.5, 2)] {
        let (mut stage, who) = saying(false, -30., 120);
        stage.speaker.pace(pace);
        let mut heard = Vec::new();
        for _ in 0..50 {
            heard.extend(walk(&mut stage, who, 1, 0.5));
            for _ in 1..pictures {
                heard.extend(listen(&mut stage, Vec::new()));
            }
        }
        let hz = hertz(&heard[10 * pictures * PICTURE..]);
        let expected = 1096. * pace;
        assert!((hz / expected - 1.).abs() < 0.003, "{hz} Hz, expected {expected}");
    }
}

#[test]
fn a_resumed_line_has_the_motion_of_its_speaker() {
    let (mut stage, who) = saying(false, 30., 120);
    walk(&mut stage, who, 10, 0.);
    stage.now.jump(Some(&stage.world));
    stage.now.end_lines();
    let cues = stage.speak(stage.tick.0);
    assert_eq!(cues.len(), 1);
    listen(&mut stage, cues);
    walk(&mut stage, who, 5, -0.5);
    let entry = live_entry(&mut stage);
    assert_eq!((&entry["pitch"], &entry["speed"]), (&1.096.into(), &30.0.into()), "{entry}");
}

/// A car at 30 metres a second, six metres away: first without `hearing`, then with `doppler` and `late`.
#[test]
#[ignore = "set AGENTENGINE_SOUND_DIR to an output directory for listening"]
fn capture_car() -> Result<()> {
    for (name, moving) in [("car-before", false), ("car-after", true)] {
        let (mut stage, mut play) = pass(moving, -150.);
        play.host.session.settings.hearing = moving.then(|| hearing(true));
        let game = play.game_mut();
        game.world.get_mut::<Transform>(game.source).unwrap().position.z = -6.;
        let car = game.world.get_mut::<SoundSource>(game.source).unwrap();
        *car = SoundSource { pitch: 2.5, range: Some(170.), ..SoundSource::new("engine") };
        let mut frames = Vec::with_capacity(10 * RATE as usize);
        for tick in 0..600 {
            if tick != 0 {
                play.send(Action::Move(0.5));
            }
            frames.extend(picture(&mut stage, &mut play));
            if moving && (tick == 240 || tick == 360) {
                let pitch = inspect(&stage, &play)["pitch"].as_f64().unwrap();
                assert!(if tick < 300 { pitch > 1.08 } else { pitch < 0.93 }, "{pitch} at tick {tick}");
            }
        }
        let (coming, going) = frames.split_at(5 * RATE as usize);
        assert!(side(coming, 0) > side(coming, 1) && side(going, 1) > side(going, 0));
        capture(name, &frames)?;
    }
    Ok(())
}

/// What everything at once costs: 64 loops behind 30 doors, `late`, `doppler`, the echo of the scene and two live
/// voices. The thread of the game and the callback are timed apart. The workers of the echo are in neither.
#[cfg(all(feature = "p2p", feature = "voice"))]
#[test]
#[ignore = "measures: a release build in a quiet turn, see docs/benchmarks/2026-12-29-sound.md"]
fn sound_full_scene() {
    use crate::net::voice::{Hearing as Placed, Output, Voices};
    use crate::sound::EchoMode;
    use agentengine_voice::Ear as _;
    let _workers = super::responses::WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let pictures = std::env::var("AE_PICTURES").unwrap_or_default().parse::<usize>().unwrap_or(1800);
    let warm = 300;
    // `budget` in microseconds is how long the callback may take at most.
    let show = |what: &str, mut ns: Vec<u128>, budget: Option<f64>| {
        ns.sort_unstable();
        let count = ns.len();
        let us = |ns: u128| ns as f64 / 1000.;
        let mean = us(ns.iter().sum::<u128>()) / count as f64;
        let [middle, p95, p99] = [50, 95, 99].map(|percent| us(ns[(count - 1) * percent / 100]));
        let most = us(ns[count - 1]);
        let part = |us: f64| budget.map_or(String::new(), |budget| format!(" ({:.2} %)", us / budget * 100.));
        println!(
            "{what}, {count} times: mean {mean:.2}{}, middle {middle:.2}, p95 {p95:.2}, p99 {p99:.2}{}, max {most:.2} us",
            part(mean),
            part(p99)
        );
    };
    // Something like speech: a voice with overtones, four syllables a second and never quite silent.
    let speech = |hertz: f32, from: usize| -> Vec<f32> {
        let wave = |i: usize| {
            let t = i as f32 / RATE as f32 * std::f32::consts::TAU;
            let voice: f32 = (1..8).map(|n| (t * hertz * n as f32).sin() / n as f32).sum();
            voice * 0.15 * (0.55 + 0.45 * (t * 4.).sin())
        };
        (from..from + PICTURE).map(wave).collect()
    };

    for block in [64, 441, 512, 1024] {
        let mut stage = house();
        // The house closes, so that the scene has an echo: floor, ceiling, outer walls, and walls between the rooms.
        for (at, size) in [
            ([0., -0.1, 1.], [96.4, 0.2, 18.4]),
            ([0., 3.1, 1.], [96.4, 0.2, 18.4]),
            ([0., 1.5, -8.1], [96.4, 3., 0.2]),
            ([0., 1.5, 10.1], [96.4, 3., 0.2]),
            ([-48.1, 1.5, 1.], [0.2, 3., 18.]),
            ([48.1, 1.5, 1.], [0.2, 3., 18.]),
        ] {
            stage.wall(at, size);
        }
        for i in 1..30 {
            stage.wall([(i as f32 - 15.) * 3.2, 1.5, -4.], [0.1, 3., 7.9]);
        }
        stage.physics.sync(&mut stage.world);
        let sky = stage.world.find("courtyard").unwrap();
        let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
        (hearing.echo, hearing.doppler, hearing.late) = (EchoMode::Scene, 1., true);
        let sources: Vec<_> = stage.world.all::<SoundSource>().map(|(who, _)| who).collect();
        let places: Vec<_> = sources.iter().map(|&who| stage.world.global(who).origin.x).collect();
        let (controller, mut mixer) = Mixer::new(RATE);
        stage.speaker = Speaker::with(controller, Device::Opening(None));
        let out = Output::device();
        out.rate(RATE);

        let (mut game, mut callback) = (Vec::new(), Vec::new());
        let (mut buffer, mut due, mut fewest, mut rays) = (vec![[0.; 2]; block], 0, usize::MAX, 0);
        for i in 0..pictures + warm {
            // The listener walks, and eight of the sources go to and fro in their rooms.
            stage.ear.x = ((i % 160) as f32 - 80.).abs() * 0.05 - 2.;
            for (n, &who) in sources.iter().take(8).enumerate() {
                let swing = ((i + n * 40) as f32 / 30.).sin();
                stage.world.get_mut::<Transform>(who).unwrap().position.x = places[n] + swing * 1.2;
            }
            for (slot, hertz) in [(1, 120.), (2, 205.)] {
                out.clone().push(slot, &speech(hertz, i * PICTURE));
            }
            let mut heard = Placed { ear: Some(Place::At(stage.ear)), metre: 1., range: 30., ..Placed::default() };
            // One beside the listener, and one in a room.
            heard.sources[1] = Some(Place::At(stage.ear + Vec3::RIGHT * 1.5));
            heard.sources[2] = Some(Place::At(Vec3::new(1.6, 1.5, -4.)));
            let mut peers = [0; crate::net::PLAYERS];
            (peers[0], peers[1], peers[2]) = (1, 2, 3);
            let output = out.clone();
            let voices =
                Voices { peers, output, active: 0b110, gain: 1., duck_db: -12., peak: 0., talk_db: 0., hearing: heard };

            let start = std::time::Instant::now();
            let cues = observe(&mut stage, Told::default());
            stage.around(|speaker, around, wanted, library, now| {
                let live = Around { now: Some(now), motion: now.motion.as_deref(), ..*around };
                speaker.voices(Some(voices));
                speaker.play(cues, &live, library);
                speaker.listen(&live, wanted, library, 1. / 60.);
                speaker.controller.collect();
            });
            let took = start.elapsed();
            stage.speaker.space.scene.iter_mut().for_each(|scene| scene.wait_for_workers());

            due += PICTURE;
            let mut sounds = 0f32;
            while due >= block {
                due -= block;
                let start = std::time::Instant::now();
                mixer.mix(&mut buffer);
                let took = start.elapsed();
                sounds = sounds.max(loud(&buffer));
                if i >= warm {
                    callback.push(took.as_nanos());
                }
            }
            if i < warm {
                continue;
            }
            game.push(took.as_nanos());
            rays = rays.max(stage.speaker.space.rays + stage.speaker.space.traced);
            // It only counts if everything is really there.
            let going = &stage.speaker.going;
            assert_eq!(going.len(), 64, "picture {i}");
            let paths = stage.now.paths.borrow();
            let ways = going.iter().filter(|one| {
                paths.as_ref().and_then(|paths| paths.get(&one.sound)).is_some_and(|track| track.route.is_some())
            });
            fewest = fewest.min(ways.count());
            let slots = stage.speaker.space.slots.iter().flatten();
            let echo = slots.filter_map(|slot| slot.scene).any(|info| info.plays == "scene");
            assert!(echo, "no echo of the scene in picture {i}");
            assert!(out.gain(1) > 0. && out.gain(2) > 0., "a voice is silent in picture {i}");
            assert!(sounds > 0. || block > PICTURE, "nothing is heard in picture {i}");
        }
        println!("blocks of {block}: 64 loops, at least {fewest} on a way around, two voices, at most {rays} rays");
        show("  game thread", game, None);
        show("  callback", callback, Some(block as f64 / f64::from(RATE) * 1e6));
    }
}
