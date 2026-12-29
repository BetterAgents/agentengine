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
        hearing: Hearing { ear: Some(anchor), sources, metre: 1., range },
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
    for _ in 0..16 {
        let before = game.get() + chat.get();
        speaker.listen(&around, &Default::default(), &library, 0.02);
        mixer.mix(&mut frames);
        assert!(game.get() + chat.get() <= before + 1);
    }
    assert!(frames.iter().flatten().any(|v| v.abs() > 1e-4));
    assert!(game.get() >= 3 && chat.get() >= 3);
    assert_eq!(out.waiting(1), 0);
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
