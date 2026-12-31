use super::*;
use agentengine_assets::echo::{Reflection, Table};

// The process has two workers. Whoever counts on one of them holds this.
pub(super) static WORKERS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn response(stage: &Stage) -> Model {
    stage.speaker.responses[0].unwrap().1
}

fn load(stage: &mut Stage, load: f32) {
    stage.around(|speaker, around, _, library, _| speaker.install(around, library, load, speaker.space.slots));
}

// Keep the requested load fixed for this click. Let any previous room finish fading out first.
fn click(stage: &mut Stage) -> Vec<Frame> {
    stage.room.advance(24 * PICTURE);
    stage.room.frames.clear();
    stage.play(Sound::new("click.wav", Vec3::new(0., 0., -1.)));
    stage.room.advance(20 * PICTURE);
    std::mem::take(&mut stage.room.frames)
}

pub(super) fn files(stage: &mut Stage) {
    stage.file("assets.toml", r#"sound = [{ files = ["click.wav"], compress = false }]"#);
    let mut click = [0; 240];
    click[10] = 1800;
    stage.file("click.wav", wav(RATE, &click));
    let mut recording = vec![0; 4801];
    recording[0] = 20000;
    recording[2400] = 10000;
    recording[4800] = 5000;
    stage.file("echo/stone.wav", wav(RATE, &recording));
    let table = Table {
        seconds: 0.25,
        early: [[[0; 4]; 20]; 4],
        late: [[0; 92]; 4],
        from: [0; 3],
        reflections: vec![Reflection { delay: 0.04, gain: [0.3; 4], from: [1., 0., 0.] }],
    };
    stage.file("echo/stone-baked.echo", table.encode().unwrap());
}

#[test]
fn a_room_plays_its_recording_or_bake_and_only_the_fitted_network_under_load() {
    let _worker = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { response: Some("stone".into()), ..Room::default() });
    stage.listen(1);
    assert_eq!(response(&stage), Model::Fitted { source: "recording", reason: "preparing" });
    stage.speaker.space.responses.finish();
    stage.listen(1);
    let exact = Model::Exact { source: "recording", seconds: 4801. / 48000., limited: false };
    assert_eq!(response(&stage), exact);
    let original = click(&mut stage);
    let dry = original.iter().position(|frame| frame[0].abs() > 1e-5).unwrap();
    let peak = |at, samples: &[Frame]| loud(&samples[at..at + 20]);
    // The impulse of the recording is no second dry sound.
    assert!(loud(&original[dry + 240..dry + 512 + 2300]) < 1e-7);
    let echo = dry + 512 + 2400;
    let first = peak(echo, &original);
    let last = peak(echo + 2400, &original);
    assert!(first > 0.0001 && (last / first - 0.5).abs() < 0.001, "{first} {last}");
    assert!(loud(&original[6000..]) < 1e-7);

    for level in [0., 0.5, 4., 1.] {
        stage.world.get_mut::<Room>(room).unwrap().level = level;
        stage.listen(1);
        assert_eq!(response(&stage), exact);
        let heard = click(&mut stage);
        assert!((peak(echo, &heard) / first - level).abs() < 0.001);
        assert!((peak(dry, &heard) - peak(dry, &original)).abs() < 1e-6);
    }

    // A rejected change must leave the last accepted model visible.
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    load(&mut stage, 0.7501);
    assert_eq!(response(&stage), exact);
    stage.room.advance(PICTURE);
    load(&mut stage, 0.7501);
    let busy = Model::Fitted { source: "recording", reason: "mixer load" };
    assert_eq!(response(&stage), busy);
    let cheaper = click(&mut stage);
    assert!(loud(&cheaper[6000..]) > 1e-7);
    assert!(peak(echo, &cheaper) < first * 0.01);
    for (value, expected) in [(0.75, busy), (0.5001, busy), (0.5, exact), (0.75, exact)] {
        load(&mut stage, value);
        assert_eq!(response(&stage), expected, "load {value}");
    }
    assert!((peak(echo, &click(&mut stage)) - first).abs() < 1e-6);

    stage.world.get_mut::<Room>(room).unwrap().response_exact = false;
    stage.listen(1);
    assert_eq!(response(&stage), Model::Fitted { source: "recording", reason: "response_exact = false" });
    let chosen = click(&mut stage);
    assert!(loud(&chosen[6000..]) > 1e-7);
    assert!(peak(echo, &chosen) < first * 0.01);

    // A table has its own early arrival, with direction and no transform delay.
    stage.world.with(room, Room { response: Some("stone-baked".into()), ..Room::default() });
    stage.listen(1);
    stage.speaker.space.responses.finish();
    stage.listen(1);
    assert_eq!(response(&stage), Model::Exact { source: "baked", seconds: 0.25, limited: false });
    let baked = click(&mut stage);
    let tap = &baked[dry + 1920..dry + 1940];
    assert!(side(tap, 1) > 1e-4 && side(tap, 0) < 1e-7);
    assert!(loud(&baked[dry + 1940..]) < 1e-7);
    assert!(stage.library.take_faults().is_empty());

    stage.world.remove::<Room>(room);
    stage.listen(1);
    assert!(stage.speaker.responses.iter().all(Option::is_none));
    assert!(loud(&click(&mut stage)[512..]) < 1e-7);
}

#[test]
fn inspect_tells_which_response_plays_and_not_the_kind_of_the_room() {
    fn echo(stage: &mut Stage) -> agentengine_reflect::Value {
        stage.around(|_, around, _, library, now| Now::echo(&Around { now: Some(now), ..*around }, library)[0].clone())
    }
    fn picture(stage: &mut Stage, load: f32) {
        stage.around(|speaker, around, wanted, library, now| {
            let around = Around { now: Some(now), ..*around };
            speaker.listen(&around, wanted, library, 1. / 60.);
            speaker.install(&around, library, load, speaker.space.slots);
        });
        stage.room.advance(PICTURE);
    }
    let _worker = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { kind: Echo::Cathedral, response: Some("stone".into()), ..Room::default() });
    // Without a loudspeaker: what one would play.
    let told = echo(&mut stage);
    assert_eq!(
        (&told["response"], &told["plays"], &told["length"]),
        (&"stone".into(), &"recording".into(), &0.1.into())
    );
    assert!(told["seconds"].as_f64() < Some(0.5) && told.get("size").is_none(), "{told}");
    picture(&mut stage, 0.);
    let told = echo(&mut stage);
    // The worker can be done by now. `response/tests.rs` decides itself when it is.
    if told["plays"] != "recording" {
        assert_eq!((&told["plays"], &told["because"]), (&"fitted".into(), &"preparing".into()));
    }
    stage.speaker.space.responses.finish();
    picture(&mut stage, 0.);
    assert_eq!(echo(&mut stage)["plays"], "recording");
    // A full queue leaves the recording there, whatever was asked for.
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    picture(&mut stage, 0.9);
    assert_eq!(echo(&mut stage)["plays"], "recording");
    picture(&mut stage, 0.9);
    assert_eq!(echo(&mut stage)["because"], "mixer load");
    // An edit is not heard before the next picture.
    stage.world.get_mut::<Room>(room).unwrap().response = Some("stnoe".into());
    let told = echo(&mut stage);
    assert!(told["pending"] == true && told.get("plays").is_none(), "{told}");
    for speaker in [true, false] {
        if speaker {
            picture(&mut stage, 0.)
        } else {
            stage.now.leave_world()
        }
        let told = echo(&mut stage);
        assert!(told["plays"] == "nothing" && told.get("seconds").is_none(), "{told}");
        assert!(told["problem"].as_str().unwrap().contains("stone"), "{told}");
    }
    // Any other room is told as before.
    stage.world.get_mut::<Room>(room).unwrap().response = None;
    let told = echo(&mut stage);
    assert!(told["seconds"].as_f64() > Some(2.) && told["size"].is_array() && told.get("plays").is_none(), "{told}");
}

#[test]
fn a_file_among_the_echoes_is_no_sound_and_says_so() {
    let mut stage = Stage::new();
    files(&mut stage);
    for name in ["stone", "stone.wav", "echo/stone.wav"] {
        let fault = find(name, &stage.library).unwrap_err();
        assert!(fault.cause.contains("assets/echo/stone.wav is the echo of a room"), "{fault}");
        assert!(fault.fix.contains("move the file"), "{fault}");
    }
    assert!(!find("stnoe", &stage.library).unwrap_err().cause.contains("echo"));
    // Any other file there is a sound and no echo. This one has 20 samples of silence.
    let mut stage = Stage::new();
    let start = [&b"qoaf"[..], &[0, 0, 0, 20, 1, 0, 0xbb, 0x80, 0, 20, 0, 32]].concat();
    stage.file("echo/church.qoa", [&start[..], &[0; 24]].concat());
    assert!(find("church", &stage.library).is_ok());
    let fault = stage.library.echo("church").unwrap_err();
    assert!(fault.cause.contains("assets/echo/church.qoa is no WAV"), "{fault}");
    assert!(fault.fix.contains("assets/echo/church.wav"), "{fault}");
}

#[test]
fn missing_responses_stay_silent_and_report_a_nearby_name_once() {
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { response: Some("stnoe".into()), response_exact: false, ..Room::default() });
    let faults = crate::sound::problems(&stage.world, &stage.library);
    assert_eq!(faults.len(), 1);
    assert!(faults[0].cause.contains("thing") && faults[0].fix.contains("stone"), "{faults:?}");
    stage.listen(4);
    assert_eq!(response(&stage), Model::Missing);
    let heard = click(&mut stage);
    assert!(loud(&heard[..240]) > 0. && loud(&heard[512..]) < 1e-7);
    let faults = stage.library.take_faults();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].cause.contains("stnoe") && faults[0].fix.contains("stone"));
}

fn shortened() -> (Stage, Entity) {
    let mut stage = Stage::new();
    files(&mut stage);
    let mut table =
        Table { seconds: 4., early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0; 3], reflections: Vec::new() };
    table.late[3][62] = 255;
    stage.file("echo/late.echo", table.encode().unwrap());
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { response: Some("late".into()), response_exact: false, ..Room::default() });
    stage.listen(1);
    stage.world.get_mut::<Room>(room).unwrap().response_exact = true;
    load(&mut stage, 0.6);
    stage.speaker.space.responses.finish();
    load(&mut stage, 0.6);
    (stage, room)
}

#[test]
fn a_late_only_bake_recovers_its_full_tail_after_leaving_the_fitted_network() {
    let _worker = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut stage, room) = shortened();
    let short = Model::Exact { source: "baked", seconds: 2., limited: true };
    assert_eq!(response(&stage), short);
    assert_eq!(stage.speaker.controller.response_stats(0), Some((2., true)));
    // Load changes alone leave an uninterrupted response at its accepted length.
    load(&mut stage, 0.4);
    assert_eq!(response(&stage), short);
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    load(&mut stage, 0.9);
    assert_eq!(response(&stage), short);
    stage.room.advance(PICTURE);
    stage.world.get_mut::<Room>(room).unwrap().level = 0.75;
    stage.listen(1);
    assert_eq!(response(&stage), short);
    assert_eq!(stage.speaker.controller.response_stats(0), Some((2., true)));
    load(&mut stage, 0.9);
    assert!(matches!(response(&stage), Model::Fitted { reason: "mixer load", .. }));
    assert_eq!(stage.speaker.controller.response_stats(0), None);
    load(&mut stage, 0.4);
    stage.speaker.space.responses.finish();
    load(&mut stage, 0.4);
    assert_eq!(response(&stage), Model::Exact { source: "baked", seconds: 4., limited: false });
    assert_eq!(stage.speaker.controller.response_stats(0), Some((4., false)));
    stage.room.advance(48 * PICTURE);
    stage.room.frames.clear();
    stage.play(Sound::new("click.wav", Vec3::new(0., 0., -1.)));
    stage.room.advance(3 * RATE as usize);
    assert!(loud(&stage.room.frames[2 * RATE as usize..]) > 1e-7);

    // Move into another room using the very same file while the first still sounds.
    let (mut stage, room) = shortened();
    let other = stage.at(10., 0., 0.);
    stage
        .world
        .with(other, Room { size: Some(Vec3::new(6., 4., 6.)), response: Some("late".into()), ..Room::default() });
    stage.ear = Vec3::new(10., 0., 0.);
    stage.listen(1);
    stage.speaker.space.responses.finish();
    stage.listen(1);
    let full = Model::Exact { source: "baked", seconds: 4., limited: false };
    assert_eq!(stage.speaker.responses, [Some((Whose::Room(room), short)), Some((Whose::Room(other), full))]);
    assert_eq!(stage.speaker.controller.response_stats(0), Some((2., true)));
    assert_eq!(stage.speaker.controller.response_stats(1), Some((4., false)));
    rejected_detour(&mut stage, other, full);
    stage.world.remove::<Room>(room);
    stage.listen(1);
    assert_eq!(stage.speaker.responses, [None, Some((Whose::Room(other), full))]);

    // An earlier slot is free, but only slot 1 holds this click's pending return.
    stage.listen(36);
    stage.play(Sound::new("click.wav", Vec3::new(10., 0., -1.)));
    stage.listen(6);
    let original = stage.world.get::<Room>(other).unwrap().clone();
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    stage.world.remove::<Room>(other);
    stage.listen(1);
    assert_eq!(stage.speaker.responses, [None, Some((Whose::Room(other), full))]);
    stage.world.with(other, original);
    stage.listen(1);
    assert_eq!(stage.speaker.responses, [None, Some((Whose::Room(other), full))]);
    assert_eq!(stage.speaker.controller.response_stats(1), Some((4., false)));
    stage.room.advance(3 * RATE as usize);
    assert!(loud(&stage.room.frames[2 * RATE as usize..]) > 1e-7);
}

// Both slots are occupied. Let the second fade to a send from a source in
// that room, then visit a third for one picture while the queue is full.
fn rejected_detour(stage: &mut Stage, other: Entity, full: Model) {
    let third = stage.at(20., 0., 0.);
    stage.world.with(
        third,
        Room {
            size: Some(Vec3::new(6., 4., 6.)),
            response: Some("stone".into()),
            response_exact: false,
            ..Room::default()
        },
    );
    stage.ear = Vec3::ZERO;
    stage.listen(90);
    stage.play(Sound::new("click.wav", Vec3::new(10., 0., -1.)));
    stage.listen(6);
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    stage.ear = Vec3::new(20., 0., 0.);
    stage.listen(1);
    assert_eq!(stage.speaker.responses[1], Some((Whose::Room(other), full)));
    assert_eq!(stage.speaker.space.slots[1].unwrap().answer.whose, Whose::Room(other));
    stage.ear = Vec3::new(10., 0., 0.);
    stage.listen(1);
    assert_eq!(stage.speaker.responses[1], Some((Whose::Room(other), full)));
    assert_eq!(stage.speaker.space.slots[1].unwrap().answer.whose, Whose::Room(other));
    stage.room.advance(3 * RATE as usize);
    assert!(loud(&stage.room.frames[2 * RATE as usize..]) > 1e-7);
}

#[test]
fn walking_away_before_the_first_admission_cancels_a_response() {
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(
        room,
        Room {
            size: Some(Vec3::new(4., 4., 4.)),
            edge: 0.,
            response: Some("stone".into()),
            response_exact: false,
            ..Room::default()
        },
    );
    for cancel in [true, false] {
        stage.ear = Vec3::ZERO;
        for _ in 0..2 {
            assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
            stage.listen(1);
            assert!(stage.speaker.responses.iter().all(Option::is_none));
            let air = stage.around(|speaker, around, _, _, _| {
                speaker.space.air(around, &around.rooms(), Place::At(Vec3::ZERO), 0.)
            });
            assert_eq!(air.rooms, [0.; ROOMS]);
        }
        if cancel {
            stage.ear = Vec3::new(4., 0., 0.);
            stage.listen(1);
            assert!(stage.speaker.responses.iter().all(Option::is_none));
            assert!(loud(&click(&mut stage)[512..]) < 1e-7);
        } else {
            stage.listen(1);
            assert!(matches!(response(&stage), Model::Fitted { source: "recording", .. }));
            assert!(loud(&click(&mut stage)[512..]) > 1e-7);
        }
    }
}

#[test]
fn equal_recordings_still_need_admission_when_the_room_changes() {
    let _worker = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut stage = Stage::new();
    files(&mut stage);
    let mut samples = vec![0; 144000];
    samples[0] = 20000;
    samples[134400] = 10000;
    stage.file("echo/shared.wav", wav(RATE, &samples));
    let global = stage.at(0., 0., 0.);
    stage.world.with(global, Room { level: 0., ..Room::default() });
    let [a, c] = [10., 20.].map(|x| {
        let who = stage.at(x, 0., 0.);
        stage.world.with(
            who,
            Room { size: Some(Vec3::new(6., 4., 6.)), response: Some("shared".into()), level: 0.5, ..Room::default() },
        );
        who
    });
    stage.listen(1);
    stage.ear = Vec3::new(10., 0., 0.);
    stage.listen(1);
    stage.speaker.space.responses.finish();
    stage.listen(1);
    let full = Model::Exact { source: "recording", seconds: 3., limited: false };
    assert_eq!(stage.speaker.responses[1], Some((Whose::Room(a), full)));
    stage.ear = Vec3::ZERO;
    stage.listen(90);
    // Even equal levels and filters belong to different rooms. The new room
    // must wait for admission so the mixer can apply its current load limit.
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    stage.ear = Vec3::new(20., 0., 0.);
    stage.listen(1);
    assert_eq!(stage.speaker.responses[1], Some((Whose::Room(a), full)));
    stage.ear.x += 0.01;
    stage.listen(24);
    assert_eq!(stage.speaker.responses[1], Some((Whose::Room(c), full)));
    stage.play(Sound::new("click.wav", Vec3::new(20., 0., -1.)));
    stage.room.advance(3 * RATE as usize);
    assert!(loud(&stage.room.frames[2 * RATE as usize..]) > 1e-7);
}

#[test]
fn a_cut_or_another_host_can_reuse_the_entity_without_inheriting_its_returns() {
    let _worker = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut stage = Stage::new();
    files(&mut stage);
    let mut samples = vec![0; 24001];
    samples[0] = 20000;
    samples[24000] = 10000;
    stage.file("echo/long.wav", wav(RATE, &samples));
    let rebuild = |stage: &mut Stage| {
        stage.world = World::new();
        let room = stage.at(0., 0., 0.);
        stage.world.with(room, Room { response: Some("long".into()), ..Room::default() });
        room
    };
    let install = |stage: &mut Stage| {
        stage.around(|speaker, around, wanted, library, now| {
            let live = Around { now: Some(now), ..*around };
            speaker.listen(&live, wanted, library, 1. / 60.);
        });
    };
    let original = rebuild(&mut stage);
    stage.listen(1);
    stage.speaker.space.responses.finish();
    install(&mut stage);
    for change in ["same room", "cut", "another host"] {
        stage.room.advance(24 * PICTURE);
        stage.room.frames.clear();
        stage.play(Sound::new("click.wav", Vec3::new(0., 0., -1.)));
        stage.room.advance(6 * PICTURE);
        if change != "same room" {
            if change == "cut" {
                stage.now.leave_world();
            } else {
                stage.now = Now::default();
            }
            assert_eq!(rebuild(&mut stage), original);
        }
        install(&mut stage);
        assert!(matches!(response(&stage), Model::Exact { source: "recording", .. }));
        stage.room.advance(30 * PICTURE);
        let heard = loud(&stage.room.frames[30 * PICTURE..32 * PICTURE]) > 1e-6;
        assert_eq!(heard, change == "same room", "{change}");
    }
}

#[test]
fn rejected_swaps_keep_the_recordings_pending_return() {
    let _worker = WORKERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut stage = Stage::new();
    files(&mut stage);
    let mut recording = vec![0; 24001];
    recording[0] = 20000;
    recording[4800] = 10000;
    recording[24000] = 10000;
    stage.file("echo/long.wav", wav(RATE, &recording));
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { response: Some("long".into()), ..Room::default() });
    stage.listen(1);
    stage.speaker.space.responses.finish();
    stage.listen(24);
    let exact = response(&stage);
    assert!(matches!(exact, Model::Exact { source: "recording", .. }));
    stage.play(Sound::new("click.wav", Vec3::new(0., 0., -1.)));
    stage.listen(6);
    for replacement in [None, Some("stone"), None] {
        assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
        let own = stage.world.get_mut::<Room>(room).unwrap();
        own.response = replacement.map(String::from);
        own.response_exact = false;
        stage.listen(1);
        assert_eq!(response(&stage), exact);
        let own = stage.world.get_mut::<Room>(room).unwrap();
        own.response = Some("long".into());
        own.response_exact = true;
        stage.listen(1);
        assert_eq!(response(&stage), exact);
    }
    let heard = stage.listen(24);
    assert!(loud(&heard[18 * PICTURE..19 * PICTURE]) > 1e-6);

    // Keep an exact response after walking out and reject its first level change.
    let own = stage.world.get_mut::<Room>(room).unwrap();
    own.size = Some(Vec3::new(4., 4., 4.));
    own.edge = 0.;
    stage.ear = Vec3::new(4., 0., 0.);
    stage.listen(90);
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    stage.world.get_mut::<Room>(room).unwrap().level = 0.;
    stage.listen(2);
    let muted = click(&mut stage);
    assert!(loud(&muted[..240]) > 0. && loud(&muted[512..]) < 1e-7);
    stage.world.get_mut::<Room>(room).unwrap().level = 1.;
    stage.listen(1);
    assert!(loud(&click(&mut stage)[512..]) > 1e-7);
    // The next command did not replace the named response. Removing its owner
    // must still discard the slot, even though the last request had no name.
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    stage.world.get_mut::<Room>(room).unwrap().response = None;
    stage.listen(1);
    assert_eq!(response(&stage), exact);
    stage.world.remove::<Room>(room);
    stage.listen(1);
    assert!(stage.speaker.space.slots.iter().all(Option::is_none));
    assert!(loud(&click(&mut stage)[512..]) < 1e-7);
}

#[test]
fn a_retained_room_follows_its_level_even_when_the_ear_is_outside() {
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(
        room,
        Room {
            size: Some(Vec3::new(4., 4., 4.)),
            edge: 0.,
            response: Some("stone".into()),
            response_exact: false,
            ..Room::default()
        },
    );
    stage.listen(1);
    stage.ear = Vec3::new(4., 0., 0.);
    stage.listen(90);
    let first = click(&mut stage);
    assert!(loud(&first[512..]) > 1e-7);
    stage.world.get_mut::<Room>(room).unwrap().level = 0.;
    stage.listen(1);
    let muted = click(&mut stage);
    assert!(loud(&muted[..240]) > 0. && loud(&muted[512..]) < 1e-7);
    stage.world.remove::<Room>(room);
    stage.listen(1);
    assert!(stage.speaker.space.slots.iter().all(Option::is_none));
}

#[test]
fn an_unnamed_room_keeps_its_old_level_until_the_listener_returns() {
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { size: Some(Vec3::new(4., 4., 4.)), edge: 0., ..Room::default() });
    stage.listen(1);
    stage.ear = Vec3::new(4., 0., 0.);
    stage.listen(90);
    stage.world.get_mut::<Room>(room).unwrap().level = 0.;
    stage.listen(1);
    assert_eq!(stage.speaker.space.slots[0].unwrap().answer.level, 1.);
    assert!(loud(&click(&mut stage)[512..]) > 1e-7);
    stage.ear = Vec3::ZERO;
    stage.listen(1);
    assert_eq!(stage.speaker.space.slots[0].unwrap().answer.level, 0.);
    assert!(loud(&click(&mut stage)[512..]) < 1e-7);
}

#[test]
fn a_rejected_clear_keeps_the_named_request_until_the_room_is_removed() {
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Hearing { measure: false, ..Hearing::default() });
    stage.world.with(room, Room { response: Some("stone".into()), response_exact: false, ..Room::default() });
    for response in [Some("stone"), None] {
        stage.world.get_mut::<Room>(room).unwrap().response = response.map(String::from);
        assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
        stage.listen(1);
        assert!(stage.speaker.responses[0].is_none());
        assert!(stage.speaker.space.slots[0].is_some());
    }
    stage.world.remove::<Room>(room);
    stage.listen(1);
    assert!(stage.speaker.space.slots.iter().all(Option::is_none));
    let heard = click(&mut stage);
    assert!(loud(&heard[..240]) > 0. && loud(&heard[512..]) < 1e-7);
}

#[test]
fn removing_a_room_before_a_full_queue_retries_drops_its_send() {
    let mut stage = Stage::new();
    files(&mut stage);
    let room = stage.at(0., 0., 0.);
    stage.world.with(room, Room { response: Some("stone".into()), response_exact: false, ..Room::default() });
    assert!((0..10000).any(|_| stage.speaker.controller.stop(999).is_err()));
    stage.listen(1);
    assert!(stage.speaker.responses[0].is_none());
    assert!(stage.speaker.space.slots[0].is_some());
    stage.world.remove::<Room>(room);
    stage.listen(1);
    assert!(stage.speaker.space.slots.iter().all(Option::is_none));
    assert!(loud(&click(&mut stage)[512..]) < 1e-7);
}
