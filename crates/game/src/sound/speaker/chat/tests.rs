use super::*;
use crate::{
    Echo, Room, SoundSource,
    library::Library,
    net::voice::{Hearing, Output},
};
use agentengine_core::{Vec2, Vec3};
use agentengine_voice::Ear as _;
use agentengine_world::{Transform, World};

fn environment(world: Option<&World>) -> Around<'_> {
    Around {
        world,
        game: None,
        now: None,
        ear: Ear::Space(Transform3D::IDENTITY),
        more: &[],
        walls: &|_, _, _| None,
        hits: &|_, _, _, _| None,
        motion: None,
        usual: None,
    }
}

fn voices(output: &Output, anchor: Place, source: Place, range: f32) -> Voices {
    let mut sources = [None; PLAYERS];
    sources[1] = Some(source);
    Voices {
        peers: [1, 2, 0, 0, 0, 0, 0, 0],
        output: output.clone(),
        active: 2,
        gain: 1.,
        duck_db: -12.,
        peak: 0.,
        talk_db: 0.,
        hearing: Hearing { ear: Some(anchor), sources, metre: 1., range, ..Default::default() },
    }
}

#[test]
fn a_silent_peer_shares_a_single_ray_with_an_audible_loop() {
    let folder = tempfile::tempdir().unwrap();
    let assets = folder.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("loop.wav"), crate::sound::wav(48_000, &[3200; 1440])).unwrap();
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let source = world.spawn("loop");
    world.with(source, Transform::at(-Vec3::RIGHT * 2.));
    world.with(source, SoundSource::new("loop.wav"));
    let (game, chat) = (Cell::new(0), Cell::new(0));
    let walls = |_: Vec3, to: Vec3, _: bool| {
        let count = if to.x < 0. { &game } else { &chat };
        count.set(count.get() + 1);
        None
    };
    let around = Around {
        walls: &walls,
        usual: Some(crate::Hearing { walls: true, rays: 1, measure: false, ..Default::default() }),
        ..environment(Some(&world))
    };
    let (mut speaker, mut mixer) = Speaker::offline();
    let out = Output::new(480);
    speaker.voices(Some(voices(&out, Place::At(Vec3::ZERO), Place::At(Vec3::RIGHT), 20.)));
    speaker.listen(&around, &Default::default(), &library, 0.02);
    assert_eq!(speaker.going.len(), 1);
    game.set(0);
    chat.set(0);
    let mut frames = [[0.; 2]; 480];
    let mut last = None::<f32>;
    for step in 0..16 {
        let x = 1. + 0.02 * step as f32;
        speaker.voices(Some(voices(&out, Place::At(Vec3::ZERO), Place::At(Vec3::new(x, 0., 0.)), 20.)));
        let before = game.get() + chat.get();
        speaker.listen(&around, &Default::default(), &library, 0.02);
        mixer.mix(&mut frames);
        assert!(game.get() + chat.get() <= before + 1);
        let gain = out.gain(1);
        if let Some(previous) = last {
            assert!((gain - previous).abs() < 0.02, "{step}: {previous} -> {gain}");
        }
        last = Some(gain);
    }
    assert!(frames.iter().flatten().any(|v| v.abs() > 1e-4));
    assert!(game.get() >= 3 && chat.get() >= 3);
    assert_eq!(out.waiting(1), 0);
}

#[test]
fn a_live_voice_keeps_its_share_of_the_rays_while_somebody_says_a_line() {
    use crate::speak::{Spoken, SpokenLine};
    use agentengine_core::Tick;
    let folder = tempfile::tempdir().unwrap();
    let assets = folder.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("word.wav"), crate::sound::wav(48_000, &[3200; 48_000])).unwrap();
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let who = world.spawn("reader");
    world.with(who, Transform::at(-Vec3::RIGHT * 2.));
    let last = Spoken { line: "word.wav".into(), began: 1, until: 61 };
    world.insert(who, SpokenLine { last, before: None });
    let (game, chat) = (Cell::new(0), Cell::new(0));
    let walls = |_: Vec3, to: Vec3, _: bool| {
        let count = if to.x < 0. { &game } else { &chat };
        count.set(count.get() + 1);
        None
    };
    let around = Around {
        walls: &walls,
        usual: Some(crate::Hearing { walls: true, rays: 1, measure: false, ..Default::default() }),
        ..environment(Some(&world))
    };
    let (mut speaker, mut mixer) = Speaker::offline();
    let (out, mut now) = (Output::new(480), crate::sound::Now::default());
    let mut frames = [[0.; 2]; 800];
    for tick in 1..=20 {
        speaker.voices(Some(voices(&out, Place::At(Vec3::ZERO), Place::At(Vec3::RIGHT), 20.)));
        let cues = now.speak(Some(&world), Tick(tick), &mut Vec::new());
        speaker.play(cues, &around, &library);
        let before = game.get() + chat.get();
        speaker.listen(&around, &Default::default(), &library, 1. / 60.);
        mixer.mix(&mut frames);
        assert!(game.get() + chat.get() <= before + 1, "one ray in a picture");
    }
    assert!(game.get() >= 3 && chat.get() >= 3, "line {}, live voice {}", game.get(), chat.get());
    assert!(speaker.short.len() == 1 && frames.iter().flatten().any(|v| v.abs() > 1e-4));
}

fn crowd(out: &Output, x: f32) -> Voices {
    let head = Vec3::new(x, 0., 0.);
    let source = Place::At(head + Vec3::RIGHT);
    let mut mix = voices(out, Place::At(head), source, 20.);
    mix.peers = [1, 2, 3, 4, 5, 6, 7, 8];
    mix.active = 0xfe;
    mix.hearing.sources[1..].fill(Some(source));
    mix
}

#[test]
fn a_single_ray_keeps_moving_guests_steady_at_twenty_pictures_per_second() {
    use agentengine_reflect::Wall;
    let folder = tempfile::tempdir().unwrap();
    let assets = folder.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("loop.wav"), crate::sound::wav(48_000, &[3200; 1440])).unwrap();
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    // Several loops keep the ordinary scene asking for its alternating ray.
    for i in 1..=3 {
        let source = world.spawn("loop");
        world.with(source, Transform::at(-Vec3::RIGHT * f64::from(i)));
        world.with(source, SoundSource::new("loop.wav"));
    }
    for (scene, rotation) in [(None, 7), (Some(&world), 14)] {
        for step in [0.055, 0.002] {
            let (mut speaker, mut mixer) = Speaker::offline();
            let out = Output::new(480);
            let calls = Cell::new(0);
            let solid = Cell::new(false);
            let walls = |_: Vec3, to: Vec3, _: bool| {
                calls.set(calls.get() + 1);
                (to.x > 0. && solid.get()).then_some(Wall { near: 0.1, far: 0.1, unit: 1., entity: 0 })
            };
            let around = Around {
                walls: &walls,
                usual: Some(crate::Hearing { rays: 1, measure: false, ..Default::default() }),
                ..environment(scene)
            };
            let mut previous = [None; PLAYERS];
            let mut turns = [0; PLAYERS];
            for picture in 0..140 {
                solid.set((50..90).contains(&picture));
                speaker.voices(Some(crowd(&out, picture as f32 * step)));
                speaker.listen(&around, &Default::default(), &library, 0.05);
                mixer.mix(&mut [[0.; 2]; 480]);
                assert_eq!(calls.replace(0), 1);
                let mut direct = 0;
                for slot in 1..PLAYERS {
                    if out.route(slot).0 {
                        assert!(!solid.get());
                        direct += 1;
                        if (7..50).contains(&picture)
                            && let Some(last) = previous[slot].replace(picture)
                        {
                            assert_eq!(picture - last, rotation);
                            turns[slot] += 1;
                        }
                    }
                    let db = linear_to_db(out.gain(slot));
                    if (28..50).contains(&picture) || picture >= 118 {
                        assert!(db > -1., "rotation {rotation}, step {step}, picture {picture}, slot {slot}: {db} dB");
                    } else if (78..90).contains(&picture) {
                        assert!(db < -13., "closed wall at picture {picture}, slot {slot}: {db} dB");
                    }
                }
                assert!(direct <= 1);
            }
            assert!(turns[1..].iter().all(|&n| n >= 2));
            // Even with a nonzero budget, neither a teleport nor a long
            // stall can keep a clear answer for an unchecked speaker.
            for (jump, elapsed) in [(0., 1.), (5., 0.05)] {
                for i in 140..170 {
                    speaker.voices(Some(crowd(&out, i as f32 * step)));
                    speaker.listen(&around, &Default::default(), &library, 0.05);
                    mixer.mix(&mut [[0.; 2]; 480]);
                }
                speaker.voices(Some(crowd(&out, 170. * step + jump)));
                speaker.listen(&around, &Default::default(), &library, elapsed);
                let quiet = (1..PLAYERS).filter(|&i| linear_to_db(out.gain(i)) < -3.).count();
                assert!(quiet >= PLAYERS - 2, "jump {jump}, elapsed {elapsed}: {quiet}");
            }
        }
    }
}

#[test]
fn seven_moving_guests_share_one_ray_without_pulsing_or_guessing_a_direct_path() {
    use agentengine_reflect::Wall;
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut out = Output::new(480);
    let calls = Cell::new(0);
    let solid = Cell::new(false);
    let walls = |_, _, _| {
        calls.set(calls.get() + 1);
        solid.get().then_some(Wall { near: 0.1, far: 0.1, unit: 1., entity: 0 })
    };
    let around = Around {
        walls: &walls,
        usual: Some(crate::Hearing { rays: 1, measure: false, ..Default::default() }),
        ..environment(None)
    };
    let crowd = |x| crowd(&out, x);
    let mut last = [0f32; PLAYERS];
    for picture in 0..160 {
        solid.set((60..110).contains(&picture));
        speaker.voices(Some(crowd(picture as f32 * 0.055)));
        speaker.hear_players(&around, &Default::default());
        mixer.mix(&mut [[0.; 2]; 480]);
        assert_eq!(calls.replace(0), 1);
        // Only the pair checked in this picture has a current clear ray.
        let direct = (1..PLAYERS).filter(|&i| out.route(i).0).count();
        assert_eq!(direct, usize::from(!solid.get()), "picture {picture}");
        for (i, previous) in last.iter_mut().enumerate().skip(1) {
            let db = linear_to_db(out.gain(i));
            if picture > 40 {
                assert!((db - *previous).abs() < 2.6, "picture {picture} slot {i}: {previous} -> {db}");
            }
            if (45..60).contains(&picture) || picture >= 155 {
                assert!(db > -1., "picture {picture} slot {i}: {db} dB");
            } else if (105..110).contains(&picture) {
                assert!(db < -13., "picture {picture} slot {i}: {db} dB");
            }
            *previous = db;
        }
    }
    // An untested jump invalidates the previous clear answer. Removing
    // a listener's permission closes the stream even during the glide.
    speaker.voices(Some(crowd(30.)));
    let mut moved = crowd(30.);
    speaker.hear_players(&around, &Default::default());
    let slot = (1..PLAYERS).find(|&i| !out.route(i).0).unwrap();
    assert!(linear_to_db(out.gain(slot)) < last[slot] - 1.);
    out.push(slot as u8, &[0.5; 960]);
    assert!(out.queued(slot as u8) > 0);
    moved.active &= !(1 << slot);
    speaker.voices(Some(moved));
    speaker.hear_players(&around, &Default::default());
    assert_eq!((out.queued(slot as u8), out.gain(slot)), (0, 0.));
}

#[test]
fn a_short_flat_range_keeps_the_nearest_player_at_full_gain() {
    for unit in [1., 100.] {
        let (mut speaker, mut mixer) = Speaker::offline();
        let out = Output::new(480);
        let here = Place::Flat(Vec2::ZERO);
        let mut chat = voices(&out, here, here, unit);
        chat.hearing.metre = unit;
        speaker.voices(Some(chat));
        speaker.hear_players(&environment(None), &Default::default());
        mixer.mix(&mut [[0.; 2]; 480]);
        assert!((0.95..=1.05).contains(&out.gain(1)), "{}", out.gain(1));
    }
}

#[test]
#[cfg(feature = "p2p")]
fn a_missing_output_disconnects_before_recovery_and_does_not_duck_music() {
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut output = Output::device();
    let mut chat = voices(&output, Place::At(Vec3::ZERO), Place::Everywhere, 20.);
    chat.peak = 1.;
    speaker.voices(Some(chat));
    speaker.hear_players(&environment(None), &Default::default());
    assert!(speaker.buses[super::super::MUSIC_BUS].volume < 1.);
    output.push(1, &[0.5; 960]);
    assert!(output.waiting(1) > 0);
    speaker.voice_device(None);
    assert_eq!(output.waiting(1), 0);
    assert_eq!(output.gain(1), 0.);
    output.push(1, &[0.5; 960]);
    assert_eq!(output.waiting(1), 0);
    speaker.voices(Some(voices(&output, Place::At(Vec3::ZERO), Place::Everywhere, 20.)));
    speaker.voice_device(Some(48_000));
    speaker.hear_players(&environment(None), &Default::default());
    assert_eq!(speaker.buses[super::super::MUSIC_BUS].volume, 1.);
    let mut frames = [[0.; 2]; 2048];
    mixer.mix(&mut frames);
    assert!(frames.iter().all(|f| *f == [0., 0.]));
    output.push(1, &[-0.5; 960]);
    mixer.mix(&mut frames);
    assert!(frames.iter().any(|s| s[0] < -0.2));
}

#[test]
fn a_dry_player_does_not_take_the_cameras_underwater_treatment() {
    let mut world = World::new();
    let lake = world.spawn("lake");
    world.with(lake, Transform::at(Vec3::ZERO));
    world
        .with(lake, Room { kind: Echo::Underwater, size: Some(Vec3::new(4., 4., 4.)), edge: 0., ..Default::default() });
    let around = environment(Some(&world));
    let folder = tempfile::tempdir().unwrap();
    let library = Library::new(folder.path().to_owned());
    let (mut speaker, mut mixer) = Speaker::offline();
    let output = Output::new(480);
    let at = |x| Place::At(Vec3::new(x, 0., 0.));
    speaker.voices(Some(voices(&output, at(8.), at(9.), 20.)));
    for _ in 0..20 {
        speaker.listen(&around, &Default::default(), &library, 0.1);
        mixer.mix(&mut [[0.; 2]; 480]);
    }
    assert!(output.gain(1) > 0.9);
    speaker.voices(Some(voices(&output, at(0.), at(1.), 20.)));
    speaker.listen(&around, &Default::default(), &library, 0.1);
    assert!(output.gain(1) < 0.5);
}

#[test]
fn a_voice_answers_in_the_room_that_the_sounds_of_the_game_have() {
    use crate::sound::response::Model;
    use crate::sound::wav;
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("assets/echo")).unwrap();
    // Two echoes, 50 and 100 ms after the sound, and nothing else.
    let mut recording = vec![0; 4801];
    (recording[0], recording[2400], recording[4800]) = (20000, 10000, 5000);
    std::fs::write(folder.path().join("assets/echo/stone.wav"), wav(48_000, &recording)).unwrap();
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let hall = world.spawn("hall");
    let room = Room { kind: Echo::Hall, size: Some(Vec3::new(20., 6., 20.)), edge: 0., ..Default::default() };
    world.with(hall, Transform::at(Vec3::ZERO));
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut out = Output::new(480);
    // The loudest sample of 20 ms of speech, of the second echo of the recording and after it.
    let mut echo = |speaker: &mut Speaker, world: Option<&World>| {
        speaker.voices(Some(voices(&out, Place::At(Vec3::ZERO), Place::At(Vec3::RIGHT), 20.)));
        speaker.listen(&environment(world), &Default::default(), &library, 0.02);
        // Let the echo of the room before this one end.
        for _ in 0..60 {
            mixer.mix(&mut [[0.; 2]; 4800]);
        }
        out.push(1, &[0.5; 960]);
        let mut frames = [[0.; 2]; 9600];
        mixer.mix(&mut frames);
        [0..2400, 4800..7200, 7200..9600]
            .map(|part| frames[part].iter().flatten().fold(0f32, |peak, s| peak.max(s.abs())))
    };
    let [speech, second, after] = echo(&mut speaker, None);
    assert!(speech > 0.1 && second == 0. && after == 0.);
    world.with(hall, room.clone());
    let network = echo(&mut speaker, Some(&world));
    assert!(network[2] > 1e-3, "network {network:?}");

    // The fit plays until the recording is ready. Neither has the echo of the kind.
    world.with(hall, Room { response: Some("stone".into()), ..room.clone() });
    let fitted = echo(&mut speaker, Some(&world));
    assert!(matches!(speaker.responses[0].unwrap().1, Model::Fitted { reason: "preparing", .. }));
    assert!(fitted[2] > 1e-3 && (fitted[2] / network[2] - 1.).abs() > 0.1, "fitted {fitted:?}, network {network:?}");
    speaker.space.responses.finish();
    let exact = echo(&mut speaker, Some(&world));
    assert!(matches!(speaker.responses[0].unwrap().1, Model::Exact { source: "recording", .. }));
    assert!(exact[1] > 1e-3 && exact[2] < 1e-6, "exact {exact:?}");

    // The mixer takes no other room in this picture, so the voice stays in the accepted one.
    world.with(hall, room.clone());
    assert!((0..10000).any(|_| speaker.controller.stop(999).is_err()));
    let kept = echo(&mut speaker, Some(&world));
    assert!((kept[1] - exact[1]).abs() < 1e-4 && kept[2] < 1e-6, "kept {kept:?}");

    // A name without a file is silent for the voice as well.
    world.with(hall, Room { response: Some("stnoe".into()), ..room });
    assert_eq!(echo(&mut speaker, Some(&world))[1..], [0., 0.]);
}

#[cfg(feature = "physics")]
fn doorway(world: &mut World) -> (agentengine_world::Entity, Vec3, Vec3) {
    use agentengine_physics::Collider;
    let hall = Vec3::new(0., 1.5, -4.);
    let court = Vec3::new(3., 1.5, 4.);
    for (name, at) in [("hall", hall), ("court", Vec3::new(0., 1.5, 4.))] {
        let entity = world.spawn(name);
        world
            .with(entity, Transform::at(at))
            .with(entity, Room { size: Some(Vec3::new(40., 3., 8.)), ..Default::default() });
    }
    let door = world.spawn("door");
    world
        .with(door, Transform::at(Vec3::ZERO))
        .with(door, crate::Opening { size: Vec2::new(1.2, 3.), rooms: Vec::new(), open: true });
    for (x, y, width, height) in [(-10.3, 1.5, 19.4, 3.), (10.3, 1.5, 19.4, 3.), (0., 6., 40., 6.)] {
        let id = world.spawn("wall");
        world.with(id, Transform::at(Vec3::new(x, y, 0.))).with(id, Collider::cuboid(Vec3::new(width, height, 0.6)));
    }
    (door, hall, court)
}

#[cfg(feature = "physics")]
#[test]
fn generated_speech_follows_the_listeners_door_in_a_headless_room() -> agentengine_core::Result {
    use crate::net::{Hears, Multiplayer, NetPlay};
    use crate::{Controls, Game, Settings, Start, Step};
    use agentengine_core::Result;
    use agentengine_physics::Physics;
    use agentengine_reflect::Reflect;
    use agentengine_world::Entity;

    #[derive(Clone, Reflect)]
    struct Hall {
        world: World,
        physics: Physics,
        ear: Entity,
        guest: Entity,
    }
    impl Game for Hall {
        const NAME: &str = "hall";
        type Command = bool;
        fn settings(settings: &mut Settings) {
            settings.voice.on = true;
            settings.voice.range = 20.;
            settings.hearing = Some(crate::Hearing { doors: true, measure: false, rays: 9, ..Default::default() });
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let (_, hall, court) = doorway(&mut world);
            let guest = world.spawn("guest");
            let ear = world.spawn("ear");
            world.with(guest, Transform::at(hall));
            world.with(ear, Transform::at(court));
            let mut physics = Physics::new();
            physics.sync(&mut world);
            Ok(Self { world, physics, ear, guest })
        }
        fn step(&mut self, step: &mut Step<bool>) {
            if step.commands.contains(&true) {
                let beside = self.world.global(self.guest).origin + Vec3::RIGHT;
                self.world.with(self.ear, Transform::at(beside));
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }
    impl Multiplayer for Hall {
        type Input = bool;
        type View = ();
        fn input(&self, _: PeerId, controls: &Controls) -> bool {
            controls.held("right")
        }
        fn command(_: PeerId, crossing: bool) -> bool {
            crossing
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
        fn hears(&self, speaker: PeerId, listener: PeerId) -> Hears {
            match (speaker, listener) {
                (1, 1) => Hears::At(self.ear),
                (2, 1) => Hears::At(self.guest),
                _ => Hears::No,
            }
        }
    }

    let mut room = NetPlay::<Hall>::new(11, 2)?;
    let mark = room.peer(1)?.game().world.find("door").unwrap();
    room.speak(2, Box::new(agentengine_voice::Tone::new(308., 0.6)?))?.hold(2, "v")?.step(40)?;
    let through = room.heard(1, 2)?;
    assert!(through.level > 0. && !through.direct, "{through:?}");
    assert_eq!(through.via, [Some(mark), None, None, None]);
    room.hold(1, "right")?.step(40)?;
    let beside = room.heard(1, 2)?;
    assert!(beside.level > through.level && beside.direct, "{beside:?}");
    assert_eq!(beside.via, [None; 4]);
    room.mute(1, 2, true)?.step(12)?;
    let closed = room.heard(1, 2)?;
    assert_eq!((closed.level, closed.packets, closed.forwarded), (0., 0, 0));
    assert_eq!(closed.via, [None; 4]);
    room.check()
}

#[cfg(feature = "physics")]
#[test]
fn opposite_listeners_share_one_door_budget_without_publishing_a_conversation() {
    use crate::sound::{Cue, Now};
    use agentengine_core::Tick;
    use agentengine_physics::{Collider, Physics};
    use agentengine_reflect::Reflect;

    let folder = tempfile::tempdir().unwrap();
    let assets = folder.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("loop.wav"), crate::sound::wav(48_000, &[3200; 1440])).unwrap();
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let (door, hall, court) = doorway(&mut world);
    let camera = world.spawn("listener");
    let player = world.spawn("player");
    let guest = world.spawn("guest");
    let bell = world.spawn("bell");
    world.with(camera, Transform::at(hall));
    world.with(player, Transform::at(court));
    world.with(guest, Transform::at(hall));
    world.with(bell, Transform::at(court)).with(bell, SoundSource::new("loop.wav"));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    for limit in [0, 1, 2, 5, 8, 9] {
        let (mut speaker, mut mixer) = Speaker::offline();
        let now = Now::default();
        let calls = Cell::new(0);
        let walls = |from, to, flat| {
            calls.set(calls.get() + 1);
            physics.wall_between(from, to, flat)
        };
        let scene = crate::Hearing {
            ear: Some(camera),
            walls: true,
            doors: true,
            measure: false,
            rays: limit,
            ..Default::default()
        };
        let mut around = Around {
            ear: Ear::Space(Transform3D { origin: hall, ..Transform3D::IDENTITY }),
            game: Some(&physics),
            walls: &walls,
            now: Some(&now),
            usual: Some(scene),
            ..environment(Some(&world))
        };
        let out = Output::new(480);
        let chat = |ear| {
            let mut mix = voices(&out, Place::At(ear), Place::At(hall), 20.);
            mix.hearing.listener = Some(player);
            mix.hearing.by[1] = Some(guest);
            mix
        };
        speaker.voices(Some(chat(court)));
        speaker.play(vec![Cue::plain(Sound::new("loop.wav", court), &library)], &around, &library);
        let mut game_door = false;
        let mut chat_door = false;
        for i in 0..56 {
            speaker.listen(&around, &Default::default(), &library, 1. / 60.);
            mixer.mix(&mut [[0.; 2]; 480]);
            let public = now.list(&around, Tick(i), &library, [1.; 4], 10);
            assert_eq!(public.len(), 1);
            assert!(!format!("{public:?}").contains("guest"));
            assert_eq!(calls.get(), speaker.space.rays);
            assert!(calls.replace(0) <= limit);
            assert!(!out.route(1).0);
            game_door |= public[0]["via"] == "door";
            chat_door |= out.route(1).1[0] == Some(door);
        }
        assert_eq!((game_door, chat_door), (limit > 0, limit > 0), "{limit}");
        if limit == 0 {
            continue;
        }
        around.ear = Ear::Nowhere;
        around.usual.as_mut().unwrap().rays = 160;
        speaker.hear_players(&around, &Default::default());
        assert_eq!(out.route(1).1[0], Some(door));
        speaker.voices(Some(chat(hall + Vec3::RIGHT)));
        speaker.hear_players(&around, &Default::default());
        assert_eq!(out.route(1), (true, [None; 4]));
        let mut replaced = chat(hall + Vec3::RIGHT);
        replaced.peers[1] = 301;
        speaker.voices(Some(replaced));
        around.usual.as_mut().unwrap().rays = 0;
        speaker.hear_players(&around, &Default::default());
        assert_eq!(out.route(1), (false, [None; 4]));
        if limit < 8 {
            continue;
        }

        // Both sets of paths must forget a closed aperture even in a
        // picture without one spare ray. Reopen it with the same players.
        speaker.voices(Some(chat(court)));
        let mut picture = |world: &World, physics: &Physics, rays| {
            let calls = Cell::new(0);
            let walls = |from, to, flat| {
                calls.set(calls.get() + 1);
                physics.wall_between(from, to, flat)
            };
            let here = Around {
                ear: Ear::Space(Transform3D { origin: hall, ..Transform3D::IDENTITY }),
                walls: &walls,
                game: Some(physics),
                now: Some(&now),
                usual: Some(crate::Hearing { rays, ..scene }),
                ..environment(Some(world))
            };
            speaker.listen(&here, &Default::default(), &library, 0.05);
            mixer.mix(&mut [[0.; 2]; 480]);
            let public = now.list(&here, Tick(100), &library, [1.; 4], 10);
            assert_eq!(calls.get(), speaker.space.rays);
            assert!(calls.get() <= rays);
            (public[0]["via"] == "door", out.route(1).1[0] == Some(door))
        };
        assert!((0..12).any(|_| picture(&world, &physics, limit) == (true, true)));
        let shutter = world.spawn("shutter");
        world
            .with(shutter, Transform::at(Vec3::new(0., 1.5, 0.)))
            .with(shutter, Collider::cuboid(Vec3::new(1.5, 3., 0.6)));
        physics.sync(&mut world);
        assert_eq!(picture(&world, &physics, 0), (false, false));
        world.get_mut::<Transform>(shutter).unwrap().position.x = 3.;
        physics.sync(&mut world);
        assert!((0..12).any(|_| picture(&world, &physics, limit) == (true, true)));
        world.despawn(shutter);
        physics.sync(&mut world);
    }
}

#[test]
fn the_own_microphone_and_the_others_lower_the_music_by_the_lower_of_both() {
    use super::super::MUSIC_BUS;
    use crate::sound::Now;
    let output = Output::new(480);
    let now = Now::default();
    let around = Around { now: Some(&now), ..environment(None) };
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut settled = |speaker: &mut Speaker, [duck_db, peak, talk_db]: [f32; 3]| {
        for _ in 0..600 {
            let mix = voices(&output, Place::At(Vec3::ZERO), Place::Everywhere, 20.);
            speaker.voices(Some(Voices { duck_db, peak, talk_db, ..mix }));
            speaker.hear_players(&around, &Default::default());
            mixer.mix(&mut [[0.; 2]; 480]);
        }
        (linear_to_db(speaker.buses[MUSIC_BUS].volume).round(), now.lowered.get().map(|(db, by)| (db.round(), by)))
    };
    let (own, others) = ("settings.voice.talk_duck_db", "settings.voice.duck_db");
    for (mix, db, by) in [
        ([0., 1., 0.], 0., None),
        ([0., 1., -12.], -12., Some(own)),
        ([-6., 1., -12.], -12., Some(own)),
        ([-20., 1., -12.], -20., Some(others)),
        ([-20., 0., -12.], -12., Some(own)),
        ([-20., 0., 0.], 0., None),
    ] {
        assert_eq!(settled(&mut speaker, mix), (db, by.map(|by| (db, by))), "{mix:?}");
    }
    settled(&mut speaker, [0., 0., -12.]);
    // Out of the room the reason goes too.
    speaker.voices(None);
    speaker.volumes(Some(&now), &Default::default(), 0.02);
    assert_eq!((speaker.buses[MUSIC_BUS].volume, now.lowered.get()), (1., None));
}

#[test]
fn without_a_change_for_the_own_microphone_the_music_has_the_same_bits() {
    let output = Output::new(480);
    let (mut speaker, _mixer) = Speaker::offline();
    let mut db = 0f32;
    for i in 0..300 {
        let peak = if i / 60 % 2 == 0 { 0.03 } else { 0. };
        let mix = voices(&output, Place::At(Vec3::ZERO), Place::Everywhere, 20.);
        speaker.voices(Some(Voices { duck_db: -9., peak, talk_db: 0., ..mix }));
        let level = speaker.chat.as_mut().unwrap().music(0.016);
        let target = -9. * (peak * 20f32).clamp(0., 1.);
        db += (target - db) * (1. - (-0.016f32 / if target < db { 0.08 } else { 0.7 }).exp());
        if db.abs() < 0.001 {
            db = 0.;
        }
        assert_eq!(level.to_bits(), agentengine_audio::db_to_linear(db).to_bits(), "picture {i}");
    }
}
