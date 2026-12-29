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
fn room_measurement_uses_only_whole_sets_of_spare_rays_from_the_player() {
    use agentengine_reflect::Wall;
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut out = Output::new(480);
    let listener = Vec3::new(10., 0., 0.);
    let talker = listener + Vec3::RIGHT;
    let rays = Cell::new(0);
    let walls = |from: Vec3, to: Vec3, flat: bool| {
        assert!(!flat);
        assert_eq!(from, listener);
        rays.set(rays.get() + 1);
        (to != talker).then_some(Wall { near: 2., far: 57., unit: 1., entity: 0 })
    };
    let mut around = Around { walls: &walls, ..environment(None) };
    speaker.voices(Some(voices(&out, Place::At(listener), Place::At(talker), 20.)));
    for (limit, expected) in [(13, 1), (14, 14), (14, 1)] {
        around.usual = Some(crate::Hearing { rays: limit, ..Default::default() });
        speaker.hear_players(&around, &Default::default());
        mixer.mix(&mut [[0.; 2]; 480]);
        assert_eq!(rays.replace(0), expected);
    }
    let measured = speaker.chat.as_ref().unwrap().measured.as_ref().unwrap().room.unwrap();
    assert_eq!(measured.open, 0.);
    out.push(1, &[0.5; 960]);
    mixer.mix(&mut [[0.; 2]; 1440]);
    let mut tail = [[0.; 2]; 4096];
    mixer.mix(&mut tail);
    assert!(tail.iter().flatten().any(|s| s.abs() > 1e-5));
    out.clear(1);
    mixer.mix(&mut tail);
    assert!(tail.iter().all(|frame| *frame == [0.; 2]));
}

#[test]
fn an_indoor_measurement_expires_outdoors_without_a_full_set_of_spare_rays() {
    use agentengine_reflect::Wall;
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut out = Output::new(480);
    let rays = Cell::new(0);
    let walls = |from: Vec3, to: Vec3, _: bool| {
        rays.set(rays.get() + 1);
        (from == Vec3::ZERO && to != Vec3::RIGHT).then_some(Wall { near: 2., far: 57., unit: 1., entity: 0 })
    };
    let mut around =
        Around { walls: &walls, usual: Some(crate::Hearing { rays: 14, ..Default::default() }), ..environment(None) };
    speaker.voices(Some(voices(&out, Place::At(Vec3::ZERO), Place::At(Vec3::RIGHT), 20.)));
    speaker.hear_players(&around, &Default::default());
    assert_eq!(rays.replace(0), 14);
    assert!(speaker.chat.as_ref().unwrap().measured.as_ref().unwrap().room.is_some());
    speaker.hear_players(&around, &Default::default());
    mixer.mix(&mut [[0.; 2]; 480]);
    assert_eq!(rays.replace(0), 1);
    let outside = Vec3::RIGHT * 10.;
    speaker.voices(Some(voices(&out, Place::At(outside), Place::At(outside + Vec3::RIGHT), 20.)));
    around.usual.as_mut().unwrap().rays = 13;
    for _ in 0..72 {
        speaker.hear_players(&around, &Default::default());
        mixer.mix(&mut [[0.; 2]; 480]);
        assert_eq!(rays.replace(0), 1);
    }
    assert!(speaker.chat.as_ref().unwrap().measured.is_none());
    out.push(1, &[0.5; 960]);
    let mut dry = [[0.; 2]; 1440];
    mixer.mix(&mut dry);
    assert!(dry.iter().flatten().any(|s| s.abs() > 0.1));
    let mut tail = [[0.; 2]; 4096];
    mixer.mix(&mut tail);
    assert!(tail.iter().flatten().all(|s| s.abs() < 1e-6));
}

#[test]
fn zooming_over_a_flat_room_leaves_its_private_reflections_unchanged() {
    use agentengine_world::Transform2;
    let mut world = World::new();
    let room = world.spawn("room");
    world
        .with(room, Transform2::default())
        .with(room, Room { kind: Echo::Hall, edge: 0., size: Some(Vec3::new(800., 500., 0.)), ..Default::default() });
    let render = |height| {
        let folder = tempfile::tempdir().unwrap();
        let library = Library::new(folder.path().to_owned());
        let (mut speaker, mut mixer) = Speaker::offline();
        let mut out = Output::new(480);
        let center = Place::Flat(Vec2::ZERO);
        let mut chat = voices(&out, center, center, 100.);
        chat.hearing.metre = 100.;
        speaker.voices(Some(chat));
        let around = Around { ear: Ear::Flat { center: Vec2::ZERO, height }, ..environment(Some(&world)) };
        speaker.listen(&around, &Default::default(), &library, 0.02);
        out.push(1, &[0.5; 960]);
        let mut frames = vec![[0.; 2]; 7200];
        mixer.mix(&mut frames);
        assert!(frames[1440..].iter().flatten().any(|x| x.abs() > 1e-5));
        frames
    };
    assert_eq!(render(600.), render(1200.));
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
