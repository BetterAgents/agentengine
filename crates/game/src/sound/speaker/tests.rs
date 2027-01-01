//! The loudspeaker without a device: what comes out is measured.
mod motion;

use super::super::parts::{Echo, Hearing, Music, Room};
use super::super::{Asked, Now, wav};
use super::*;
use crate::speak::{Spoken, SpokenLine};
use agentengine_audio::{Frame, Offline};
use agentengine_core::{Basis, Tick, Transform3D};
use agentengine_physics::{Collider, Physics};
use agentengine_reflect::Reflect;
use agentengine_world::{Transform, World};
use std::path::Path;
#[cfg(feature = "mods")]
use std::sync::Arc;

mod responses;
mod scene;
mod several;

const PICTURE: usize = RATE as usize / 60;

struct Stage {
    folder: tempfile::TempDir,
    library: Library,
    speaker: Speaker,
    now: Now,
    tick: Tick,
    room: Offline,
    world: World,
    physics: Physics,
    ear: Vec3,
    turned: Basis,
    /// Those of the other views.
    more: Vec<Ear>,
    wanted: Preferences,
}
impl Stage {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (controller, mixer) = Mixer::new(RATE);
        Self {
            library: Library::new(folder.path().to_owned()),
            folder,
            speaker: Speaker::with(controller, Device::Opening(None)),
            now: Now::default(),
            tick: Tick(0),
            room: Offline::new(mixer),
            world: World::new(),
            physics: Physics::new(),
            ear: Vec3::ZERO,
            turned: Basis::IDENTITY,
            more: Vec::new(),
            wanted: Preferences::default(),
        }
    }
    fn file(&mut self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.folder.path().join("assets").join(name);
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(""))).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    fn at(&mut self, x: f32, y: f32, z: f32) -> Entity {
        let entity = self.world.spawn("thing");
        self.world.with(entity, Transform::at(Vec3::new(x, y, z)));
        entity
    }
    /// What `Step::say` leaves on a speaker, for a recording of a second.
    fn tell(&mut self, who: Entity, line: &str, began: u64) {
        let last = Spoken { line: line.into(), began, until: began + 60 };
        self.world.insert(who, SpokenLine { last, before: None });
    }
    /// The voices of this tick that have not begun yet.
    fn speak(&mut self, tick: u64) -> Vec<Cue> {
        self.now.speak(Some(&self.world), Tick(tick), &mut Vec::new())
    }
    /// Ticks and pictures in step, from the tick of `self` on.
    fn pass(&mut self, count: usize) -> Vec<Frame> {
        let mut heard = Vec::new();
        for _ in 0..count {
            self.tick = self.tick.next();
            let cues = self.speak(self.tick.0);
            self.begin(cues);
            heard.extend(self.listen(1));
        }
        heard
    }
    fn wall(&mut self, place: [f32; 3], size: [f32; 3]) {
        let entity = self.at(place[0], place[1], place[2]);
        self.world.with(entity, Collider::cuboid(Vec3::new(size[0], size[1], size[2])));
    }
    fn around<R>(&mut self, ask: impl FnOnce(&mut Speaker, &Around, &Preferences, &Library, &Now) -> R) -> R {
        let Self { speaker, physics, world, ear, turned, more, library, wanted, now, .. } = self;
        let walls = |from, to, flat| physics.wall_between(from, to, flat);
        let hits = |from, way, most, flat| physics.first_hit(from, way, most, flat);
        let ear = Ear::Space(Transform3D { origin: *ear, basis: *turned });
        let around = Around {
            world: Some(world),
            ear,
            more,
            walls: &walls,
            hits: &hits,
            motion: None,
            usual: None,
            game: Some(physics),
            now: None,
        };
        ask(speaker, &around, wanted, library, now)
    }
    fn tick(&mut self, sounds: Vec<Sound>) -> Vec<Cue> {
        self.tick = self.tick.next();
        self.now.hear(Some(&self.world), self.tick, sounds, Asked::default(), &self.library).0
    }
    fn begin(&mut self, cues: Vec<Cue>) {
        self.around(|speaker, around, _, library, _| speaker.play(cues, around, library));
    }
    fn play(&mut self, sound: Sound) {
        let cues = self.tick(vec![sound]);
        self.begin(cues);
    }
    fn inspect(&mut self) -> Vec<agentengine_reflect::Value> {
        let tick = self.tick;
        self.around(|_, around, _, library, now| now.list(around, tick, library, [1.; 4], 100))
    }
    fn tune(&mut self, tune: Option<&Tune>, stingers: &[&str]) {
        let stingers = stingers.iter().map(|name| (*name).to_owned()).collect();
        self.speaker.music(tune, stingers, &self.library);
    }
    /// What is heard in the next pictures.
    fn listen(&mut self, pictures: usize) -> Vec<Frame> {
        for _ in 0..pictures {
            self.around(|speaker, around, wanted, library, _| speaker.listen(around, wanted, library, 1. / 60.));
            self.room.advance(PICTURE);
        }
        std::mem::take(&mut self.room.frames)
    }
    /// Wait until the files are open and play.
    fn arrive(&mut self, tune: &Tune) {
        for _ in 0..500 {
            self.tune(Some(tune), &[]);
            if self.speaker.band.coming.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the music never came");
    }
}
fn side(heard: &[Frame], i: usize) -> f32 {
    (heard.iter().map(|f| f[i] * f[i]).sum::<f32>() / heard.len() as f32).sqrt()
}
fn loud(heard: &[Frame]) -> f32 {
    side(heard, 0).hypot(side(heard, 1))
}
/// The largest step from one sample to the next. A click is a large one.
fn jump(heard: &[Frame]) -> f32 {
    heard.windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs().max((pair[1][1] - pair[0][1]).abs())).fold(0., f32::max)
}
/// A WAV with two channels.
fn stereo(heard: &[Frame]) -> Vec<u8> {
    let size = heard.len() as u32 * 4;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 4).to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend(size.to_le_bytes());
    for &x in heard.iter().flatten() {
        out.extend(((x.clamp(-1., 1.) * 32767.).round() as i16).to_le_bytes());
    }
    out
}
/// Leave what is heard for somebody with ears, in the folder that `AGENTENGINE_SOUND_DIR` names.
fn capture(name: &str, heard: &[Frame]) -> agentengine_core::Result<()> {
    let path = std::env::var_os("AGENTENGINE_SOUND_DIR")
        .ok_or_else(|| agentengine_core::Fault::new("no output directory").fix("set AGENTENGINE_SOUND_DIR"))?;
    std::fs::create_dir_all(&path)?;
    assert!(loud(heard) > 0.01 && heard.iter().flatten().all(|x| x.is_finite()));
    std::fs::write(Path::new(&path).join(format!("{name}.wav")), stereo(heard))?;
    let seconds = heard.len() as f32 / RATE as f32;
    eprintln!("{name}: {seconds} s, RMS {:.5}, largest step {:.5}", loud(heard), jump(heard));
    Ok(())
}
fn tone(seconds: f32, hertz: f32, loud: f32) -> Vec<i16> {
    let wave = |i: usize| (i as f32 / 48000. * hertz * std::f32::consts::TAU).sin() * loud * 32767.;
    (0..(seconds * 48000.) as usize).map(|i| wave(i).round() as i16).collect()
}

#[test]
fn from_moves_a_click_by_the_requested_samples_and_stops_at_the_end() {
    let mut stage = Stage::new();
    // Keep the silent samples exactly zero, including the ones before the click.
    stage.file("assets.toml", r#"sound = [{ files = ["offset.wav"], compress = false }]"#);
    let mut samples = vec![0; 3 * PICTURE];
    samples[2 * PICTURE] = 16000;
    samples[3 * PICTURE - 1] = 16000;
    stage.file("offset.wav", wav(RATE, &samples));
    let mut click = |from: usize| {
        let from = from as f64 / f64::from(RATE);
        stage.play(Sound { from, ..Sound::new("offset.wav", ()) });
        stage.listen(4).iter().position(|frame| *frame != [0., 0.])
    };
    let first = click(0).unwrap();
    assert!(first >= 2 * PICTURE);
    // 27 / 48000, converted back to samples, is just below 27.
    for skip in [1, 27, 501, PICTURE, 2 * PICTURE] {
        assert_eq!(click(skip), Some(first - skip), "skip {skip}");
    }
    assert_eq!(click(samples.len()), None);
    assert_eq!(click(samples.len() + 1), None);
}

#[test]
fn only_takes_with_samples_left_are_heard_or_counted() {
    let mut stage = Stage::new();
    stage.file("bell-1.wav", wav(RATE, &tone(0.1, 480., 0.2)));
    stage.file("bell-2.wav", wav(RATE, &tone(0.2, 480., 0.2)));
    let bell = Sound { from: 0.1, ..Sound::new("bell", ()) };
    let ended = Sound { from: 0.06, ..Sound::new("click", ()) };
    let cues = stage.tick(vec![bell.clone(), bell, ended.clone()]);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].file, "bell-2.wav");
    let heard = stage.inspect();
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0]["sound"], "bell");

    // Even a cue that reaches the speaker at its end must leave a slot for the next one.
    let mut batch = vec![Cue::plain(ended, &stage.library); AT_ONCE];
    let who = stage.at(6., 0., 0.);
    let live = Sound { by: Some(who), follows: true, ..Sound::new("bell-2.wav", ()) };
    batch.extend(stage.tick(vec![live; AT_ONCE + 1]));
    stage.begin(batch);
    assert_eq!(stage.speaker.short.len(), AT_ONCE);
    assert!(loud(&stage.listen(2)) > 0.01);
}

#[test]
fn missing_files_and_a_full_queue_still_bound_work_in_one_picture() {
    let mut stage = Stage::new();
    for file in ["missing.wav", "click"] {
        if file == "click" {
            // Without advancing the mixer, fill its command queue.
            assert!((0..10_000).any(|_| stage.speaker.controller.stop(0).is_err()));
        }
        let mut cues = vec![Cue::plain(Sound::new(file, ()), &stage.library); AT_ONCE];
        cues.push(Cue::plain(Sound::new("win", ()), &stage.library));
        stage.begin(cues);
        assert!(stage.speaker.clips.names.contains_key(file));
        assert!(!stage.speaker.clips.names.contains_key("win"));
    }
}

#[test]
fn a_move_and_a_despawn_between_pictures_reach_queued_and_playing_sounds() {
    let mut stage = Stage::new();
    stage.file("moving.wav", wav(RATE, &tone(0.5, 480., 0.2)));
    let who = stage.at(-6., 0., 0.);
    let sound = Sound { by: Some(who), follows: true, ..Sound::new("moving.wav", ()) };
    stage.play(sound.clone());
    let first = stage.listen(3);
    assert!(side(&first, 0) > side(&first, 1));
    let queued = stage.tick(vec![sound]);
    stage.world.get_mut::<Transform>(who).unwrap().position.x = 6.;
    stage.tick(Vec::new());
    stage.world.despawn(who);
    stage.tick(Vec::new());
    let heard = stage.inspect();
    assert_eq!(heard.len(), 2);
    assert!(heard.iter().all(|one| one["side"] == "right"));
    stage.begin(queued);
    let last = stage.listen(4).split_off(2 * PICTURE);
    assert!(side(&last, 1) > 0.01 && side(&last, 1) > side(&last, 0) * 1.5);
    assert_eq!(stage.speaker.short.len(), 2);
    assert!(stage.speaker.short.iter().all(|one| one.sound.place == Place::At(Vec3::new(6., 0., 0.))));
}

#[test]
fn a_camera_cut_keeps_followers_and_replacing_the_world_detaches_them() -> Result<()> {
    use crate::prelude::{Game, Play, Start, Step};

    #[derive(Clone, Reflect)]
    struct Visit {
        world: World,
        who: Entity,
    }
    impl Game for Visit {
        const NAME: &str = "visit";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let who = world.spawn("runner");
            world.with(who, Transform::at(Vec3::new(-6., 0., 0.)));
            Ok(Self { world, who })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn step(&mut self, step: &mut Step<()>) {
            if step.tick.0 == 2 {
                self.world.get_mut::<Transform>(self.who).unwrap().position.x = -3.;
                step.cut(self.world.spawn("camera"));
            }
            if step.tick.0 == 3 {
                let old = step.sound("win", Vec3::new(-9., 0., 0.));
                old.by = Some(self.who);
                old.follows = true;
                step.sound("click", ()).follows = true;
                self.world = World::new();
                self.who = self.world.spawn("other");
                self.world.with(self.who, Transform::at(Vec3::new(6., 0., 0.)));
                step.cut_all();
            }
            let sound = step.sound("win", ());
            sound.by = Some(self.who);
            sound.follows = true;
        }
    }

    let mut play = Play::<Visit>::new(1)?;
    let start = play.save_bytes();
    let who = play.game().who;
    let mut stage = Stage::new();
    let ear = Ear::Space(Transform3D::IDENTITY);
    let picture = |stage: &mut Stage, play: &Play<Visit>, cues| {
        play.host.session.heard_from(ear, |around| {
            stage.speaker.play(cues, around, &stage.library);
            stage.speaker.listen(around, &stage.wanted, &stage.library, 1. / 60.);
        });
        stage.room.advance(PICTURE);
        stage.speaker.short.iter().map(|one| one.sound.place).collect::<Vec<_>>()
    };
    let at = |x| Place::At(Vec3::new(x, 0., 0.));
    play.host.step();
    let first = std::mem::take(&mut play.host.session.sounds);
    assert_eq!(picture(&mut stage, &play, first), [at(-6.)]);
    // An edit while paused reaches either reader, even with no tick in between.
    play.game_mut().world.get_mut::<Transform>(who).unwrap().position.x = 4.;
    let session = &play.host.session;
    let heard = session.heard_from(ear, |around| session.now.list(around, session.tick, &stage.library, [1.; 4], 1));
    assert_eq!(heard[0]["side"], "right");
    play.game_mut().world.get_mut::<Transform>(who).unwrap().position.x = -2.;
    assert_eq!(picture(&mut stage, &play, vec![]), [at(-2.)]);
    play.host.step();
    assert_eq!(picture(&mut stage, &play, vec![]), [at(-3.)]);
    // The sound from the second tick is still queued when the world changes.
    play.host.session.settings.hearing = Some(Hearing { late: true, ..Hearing::default() });
    play.host.step();
    assert_eq!(play.game().who, who);
    let queued = std::mem::take(&mut play.host.session.sounds);
    assert_eq!(queued.len(), 3);
    assert_eq!(queued[1].sound.place, at(-9.));
    assert!(queued[1].following.is_none());
    assert!(play.log().iter().any(|line| line.contains("click") && line.contains("`by`")));
    assert_eq!(picture(&mut stage, &play, queued), [at(-3.), at(-3.), at(6.), at(-9.)]);

    play.load_bytes(&start)?;
    play.host.step();
    assert_eq!(picture(&mut stage, &play, vec![]), [at(-3.), at(-3.), at(6.), at(-9.)]);
    let queued = std::mem::take(&mut play.host.session.sounds);
    play.step(1);
    play.restart()?;
    play.host.step();
    // Those that have a voice go on. One that is still on its way belongs to the world before.
    assert_eq!(picture(&mut stage, &play, queued), [at(-3.), at(-3.), at(6.), at(-9.)]);
    Ok(())
}

#[test]
fn the_other_room_follows_a_sound_in_the_first_picture() {
    let mut stage = Stage::new();
    let here = stage.at(0., 0., 0.);
    let there = stage.at(6., 0., 0.);
    for entity in [here, there] {
        stage.world.with(entity, Room { size: Some(Vec3::new(4., 4., 4.)), edge: 0., ..Room::default() });
    }
    let who = stage.at(0., 0., 0.);
    stage.play(Sound { by: Some(who), follows: true, ..Sound::new("win", ()) });
    stage.listen(1);
    let rooms = |stage: &Stage| stage.speaker.space.slots.map(|slot| slot.map(|own| own.answer.whose));
    assert_eq!(rooms(&stage), [Some(Whose::Room(here)), None]);
    stage.world.get_mut::<Transform>(who).unwrap().position.x = 6.;
    stage.tick(Vec::new());
    stage.listen(1);
    assert_eq!(rooms(&stage), [Some(Whose::Room(here)), Some(Whose::Room(there))]);
}

#[test]
fn a_pending_line_uses_the_room_of_its_first_picture_even_after_a_move() {
    let hear = |kind| {
        let mut stage = Stage::new();
        stage.file("word.wav", wav(RATE, &tone(0.5, 6000., 0.5)));
        let here = stage.at(0., 0., 0.);
        let there = stage.at(6., 0., 0.);
        let other = stage.at(-6., 0., 0.);
        for (entity, kind) in [(here, Echo::SmallRoom), (there, kind), (other, Echo::Hall)] {
            stage.world.with(entity, Room { kind, size: Some(Vec3::new(4., 4., 4.)), edge: 0., ..Room::default() });
        }
        let gone = stage.at(-6., 0., 0.);
        let who = stage.at(0., 0., 0.);
        stage.listen(1);
        stage.tell(gone, "word.wav", 1);
        stage.tell(who, "word.wav", 1);
        let cues = stage.speak(1);
        assert_eq!(cues.len(), 2);
        stage.begin(cues);
        stage.world.remove::<SpokenLine>(gone);
        stage.world.get_mut::<Transform>(who).unwrap().position.x = 6.;
        assert!(stage.speak(1).is_empty());
        let first = stage.listen(1);
        assert_eq!(stage.speaker.short.len(), 1);
        let rooms = stage.speaker.space.slots.map(|slot| slot.map(|own| own.answer.whose));
        assert_eq!(rooms, [Some(Whose::Room(here)), Some(Whose::Room(there))]);
        loud(&first)
    };
    let dry = hear(Echo::SmallRoom);
    let wet = hear(Echo::Underwater);
    assert!(dry > 0.01 && wet < dry * 0.75, "dry {dry}, underwater {wet}");
}

#[test]
fn a_fixed_sound_keeps_its_room_for_the_picture_in_which_it_finishes() {
    let mut stage = Stage::new();
    stage.file("short.wav", wav(RATE, &tone(0.005, 480., 0.2)));
    let here = stage.at(0., 0., 0.);
    let first = stage.at(6., 0., 0.);
    let next = stage.at(-6., 0., 0.);
    for (entity, kind) in [(here, Echo::SmallRoom), (first, Echo::Hall), (next, Echo::Underwater)] {
        stage.world.with(entity, Room { kind, size: Some(Vec3::new(4., 4., 4.)), edge: 0., ..Room::default() });
    }
    stage.listen(1);
    stage.play(Sound::new("short.wav", Vec3::new(6., 0., 0.)));
    stage.listen(1);
    assert!(!stage.speaker.short[0].play.playing());
    stage.play(Sound::new("win", Vec3::new(-6., 0., 0.)));
    stage.listen(1);
    assert_eq!(stage.speaker.space.slots[1].unwrap().answer.whose, Whose::Room(first));
    stage.listen(1);
    assert_eq!(stage.speaker.space.slots[1].unwrap().answer.whose, Whose::Room(next));
}

#[test]
fn a_short_sound_follows_then_finishes_where_its_entity_went_away() {
    let mut stage = Stage::new();
    stage.file("moving.wav", wav(RATE, &tone(0.5, 480., 0.2)));
    let who = stage.at(-6., 0., 0.);
    stage.play(Sound { by: Some(who), follows: true, from: 0.1, ..Sound::new("moving.wav", ()) });
    let sides = |stage: &mut Stage| {
        stage.tick(Vec::new());
        let heard = stage.listen(4).split_off(2 * PICTURE);
        [side(&heard, 0), side(&heard, 1)]
    };
    let [left, right] = sides(&mut stage);
    assert!(left > 0.01 && left > right * 1.5, "{left} {right}");
    stage.world.get_mut::<Transform>(who).unwrap().position.x = 6.;
    let [left, right] = sides(&mut stage);
    assert!(right > 0.01 && right > left * 1.5, "{left} {right}");
    stage.world.despawn(who);
    stage.at(-6., 0., 0.);
    let [left, right] = sides(&mut stage);
    assert!(right > 0.01 && right > left * 1.5, "{left} {right}");
    // Twelve pictures left after the offset and twelve pictures of listening.
    stage.listen(13);
    assert_eq!(sides(&mut stage), [0.; 2]);
    assert!(stage.speaker.short.is_empty());
}

#[test]
fn two_followers_and_a_fixed_sound_of_one_file_move_independently_without_hearing() {
    let mut stage = Stage::new();
    stage.file("pair.wav", wav(RATE, &tone(1., 480., 0.1)));
    let a = stage.at(-6., 0., 0.);
    let b = stage.at(-6., 0., 0.);
    stage.listen(1);
    for entity in [a, b] {
        stage.play(Sound { by: Some(entity), follows: true, ..Sound::new("pair.wav", ()) });
    }
    stage.play(Sound { by: Some(a), ..Sound::new("pair.wav", Vec3::new(6., 0., 0.)) });
    assert_eq!(stage.speaker.short.len(), 2);
    let listen = |stage: &mut Stage, x, y| {
        stage.world.get_mut::<Transform>(a).unwrap().position.x = x;
        stage.world.get_mut::<Transform>(b).unwrap().position.x = y;
        stage.tick(Vec::new());
        let heard = stage.listen(5).split_off(3 * PICTURE);
        [side(&heard, 0), side(&heard, 1)]
    };
    let [left, right] = listen(&mut stage, -6., -6.);
    assert!(left > right * 1.1 && right > 0.01, "{left} {right}");
    // With one on each side and the fixed voice still on the right, the two levels trade places.
    for [a, b] in [[6., -6.], [-6., 6.]] {
        let [l, r] = listen(&mut stage, a, b);
        assert!((l - right).abs() < 1e-4 && (r - left).abs() < 1e-4, "{left} {right} -> {l} {r}");
    }
}

#[test]
fn a_sound_that_goes_on_follows_its_entity() {
    let mut stage = Stage::new();
    let fire = stage.at(6., 0., 0.);
    stage.world.with(fire, SoundSource::new("fire"));
    let place = |stage: &mut Stage, x: f32| stage.world.get_mut::<Transform>(fire).unwrap().position.x = x;
    // What comes out of the two sides, after a quarter of a second.
    let listen = |stage: &mut Stage| {
        let heard = stage.listen(30).split_off(15 * PICTURE);
        [side(&heard, 0), side(&heard, 1)]
    };
    let [left, right] = listen(&mut stage);
    assert!(right > 0.02 && right > left * 1.5, "{left} {right}");
    place(&mut stage, -6.);
    let [left, right] = listen(&mut stage);
    assert!(left > 0.02 && left > right * 1.5, "{left} {right}");
    // So far away that it is not even played.
    place(&mut stage, 60.);
    assert_eq!(listen(&mut stage), [0.; 2]);
    place(&mut stage, 2.);
    assert!(listen(&mut stage)[1] > 0.02);
    stage.world.despawn(fire);
    listen(&mut stage);
    assert_eq!((listen(&mut stage), stage.speaker.going.len()), ([0.; 2], 0));
}

#[cfg(feature = "physics-flat")]
#[test]
fn zooming_a_flat_camera_changes_the_mixed_range_without_restarting_the_loop() {
    use agentengine_core::Vec2;
    use agentengine_physics::{Collider2, Physics2};
    use agentengine_world::Transform2;
    let mut stage = Stage::new();
    stage.file("tone.wav", wav(RATE, &tone(2., 240., 0.5)));
    let bell = stage.world.spawn("bell");
    stage.world.with(bell, Transform2::at(Vec2::new(8., 0.))).with(bell, SoundSource::new("tone.wav"));
    let wall = stage.world.spawn("wall");
    stage.world.with(wall, Transform2::at(Vec2::new(4., 0.))).with(wall, Collider2::rect(Vec2::new(0.6, 40.)));
    let mut physics = Physics2::with_unit(1.);
    physics.sync(&mut stage.world);
    let walls = |a, b, flat| physics.wall_between(a, b, flat);
    let mut position = 0.;
    for (height, doors) in [(12., true), (4., true), (4., false), (12., false)] {
        let around = Around {
            world: Some(&stage.world),
            ear: Ear::Flat { center: Vec2::ZERO, height },
            walls: &walls,
            more: &[],
            hits: &|_, _, _, _| None,
            motion: None,
            game: Some(&physics),
            now: Some(&stage.now),
            usual: Some(Hearing { doors, measure: false, ..Hearing::default() }),
        };
        stage.room.frames.clear();
        for _ in 0..24 {
            stage.speaker.listen(&around, &stage.wanted, &stage.library, 1. / 60.);
            stage.room.advance(PICTURE);
        }
        let row = &stage.now.list(&around, Tick(1), &stage.library, [1.; 4], 1)[0];
        let heard = loud(&stage.room.frames[20 * PICTURE..]);
        assert_eq!(row["loud"].as_f64().unwrap() > 0., height == 12., "{row}");
        assert_eq!(row.get("muffled").is_some(), height == 12., "{row}");
        assert_eq!(heard > 1e-5, height == 12., "height {height}, doors {doors}, rms {heard}");
        assert_eq!(stage.speaker.going.len(), 1);
        let now = stage.speaker.going[0].play.position().unwrap();
        assert!(now > position + 0.35, "loop restarted or paused at {position} s");
        position = now;
    }
}

/// One file is enough for any sound of the engine, and several take turns.
#[test]
fn a_file_takes_the_place_of_a_sound_of_the_engine() {
    let mut stage = Stage::new();
    let length = |name: &str, library: &Library| load(name, library).unwrap().frames().len();
    for name in ["coin", "step-wood", "fire"] {
        assert!(is_own(name, &stage.library), "{name}");
        stage.file(&format!("sounds/{name}.wav"), wav(48000, &tone(0.5, 440., 0.5)));
        stage.library = Library::new(stage.folder.path().to_owned());
        assert!(!is_own(name, &stage.library), "{name}");
        assert_eq!(length(name, &stage.library), 24000, "{name}");
    }
}

/// A tone behind a wall with a door: nothing is asked without `hearing`, and nothing clicks on the way.
#[test]
fn a_wall_muffles_and_a_door_lets_through() {
    let mut stage = Stage::new();
    stage.file("tone.wav", wav(48000, &tone(2., 2000., 0.5)));
    // From -20 to -0.75 and from 0.75 to 20 along z, with the wall at x = 0.
    stage.wall([0., 1.5, -10.375], [0.4, 3., 19.25]);
    stage.wall([0., 1.5, 10.375], [0.4, 3., 19.25]);
    // Over it lies a roof, so that nothing comes over the top.
    stage.wall([0., 8., 0.], [40., 10., 40.]);
    let source = stage.at(3., 1.5, 10.);
    stage.world.with(source, SoundSource { range: Some(60.), ..SoundSource::new("tone.wav") });
    stage.physics.step(&mut stage.world);
    let place = |stage: &mut Stage, z: f32| {
        stage.ear = Vec3::new(-3., 1.5, z);
        stage.world.get_mut::<Transform>(source).unwrap().position.z = z;
    };
    let level = |stage: &mut Stage, z: f32| {
        place(stage, z);
        loud(&stage.listen(120).split_off(60 * PICTURE))
    };
    let state = |stage: &Stage| {
        let mut hash = agentengine_reflect::StateHash::new();
        stage.physics.hash_state(&mut hash);
        stage.world.hash_state(&mut hash);
        hash.finish()
    };
    let free = level(&mut stage, 10.);
    assert!((level(&mut stage, 0.) / free - 1.).abs() < 0.01, "nobody has asked for walls");
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { measure: false, ..Hearing::default() });
    let before = state(&stage);
    let (behind, beside, door) = (level(&mut stage, 10.), level(&mut stage, 2.5), level(&mut stage, 0.));
    eprintln!("a tone of 2 kHz: free {free:.4}, behind {behind:.4}, beside the door {beside:.4}, in it {door:.4}");
    assert!(behind < free * 0.03 && beside > behind * 2. && beside < free * 0.7, "{free} {behind} {beside} {door}");
    assert!((door / free - 1.).abs() < 0.01, "{door} {free}");
    // Walk by the door. A pure tone would show each click.
    let calm = jump(&stage.listen(60));
    let mut walked = Vec::new();
    for step in 0..240 {
        place(&mut stage, 4. - step as f32 / 30.);
        walked.extend(stage.listen(1));
    }
    assert!(jump(&walked) < calm * 1.03, "a click: {} instead of {calm}", jump(&walked));
    place(&mut stage, 10.);
    assert_ne!(before, 0);
    stage.world.get_mut::<Transform>(source).unwrap().position.z = 0.;
    assert_eq!(before, state(&stage), "listening has changed the state");
}

#[test]
fn what_is_left_over_of_the_rays_waits_for_the_next_picture() {
    let mut stage = Stage::new();
    stage.wall([5., 0., 0.], [1., 30., 60.]);
    for i in 0..40 {
        let one = stage.at(10., 0., i as f32 - 20.);
        stage.world.with(one, SoundSource::new("hum"));
    }
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { measure: false, rays: 30, ..Hearing::default() });
    stage.physics.step(&mut stage.world);
    let count = Cell::new(0);
    stage.listen(1);
    for _ in 0..60 {
        let before = count.get();
        let Stage { speaker, physics, world, library, wanted, .. } = &mut stage;
        let walls = |from, to, flat| {
            count.set(count.get() + 1);
            physics.wall_between(from, to, flat)
        };
        let ear = Ear::Space(Transform3D::IDENTITY);
        let hits = |from, way, most, flat| physics.first_hit(from, way, most, flat);
        let around = Around {
            world: Some(world),
            ear,
            more: &[],
            walls: &walls,
            hits: &hits,
            motion: None,
            usual: None,
            game: Some(physics),
            now: None,
        };
        speaker.listen(&around, wanted, library, 1. / 60.);
        // One that was begun is asked to the end.
        assert!(count.get() - before < 30 + 48, "{} rays", count.get() - before);
    }
    let walls: Vec<f32> = stage.speaker.going.iter().map(|one| one.way.wall).collect();
    assert!(
        count.get() > 500 && walls.len() == 40 && walls.iter().all(|wall| *wall > 0.9),
        "{} {walls:?}",
        count.get()
    );
}

#[test]
fn sixty_four_sounds_share_thirty_doors_from_the_first_picture() {
    let mut stage = house();
    for frame in 0..12 {
        let (rays, straight) = house_picture(&mut stage, vec![]);
        assert_eq!(stage.speaker.going.len(), 64);
        assert!(rays <= 160, "picture {frame} used {rays} rays");
        assert_eq!(stage.speaker.space.rays, rays);
        if frame == 0 {
            assert_eq!(straight, 64, "ask for every wall before any door");
        }
        stage.room.advance(PICTURE);
        stage.room.frames.clear();
    }
    let mut via = std::collections::BTreeSet::new();
    let paths = stage.speaker.paths.borrow();
    for one in &stage.speaker.going {
        let route = paths.as_ref().unwrap().get(&one.sound).unwrap().route.expect("every room has a way out");
        via.insert(route.via[0].unwrap());
        assert_eq!(route.open, 1.);
    }
    assert_eq!(via.len(), 30, "a busy door must not starve another one");

    drop(paths);
    // A whole burst of short cues before the next update shares that picture's budget too.
    let cues =
        stage.speaker.going.iter().take(AT_ONCE).map(|one| Cue::plain(one.sound.clone(), &stage.library)).collect();
    let (rays, _) = house_picture(&mut stage, cues);
    assert_eq!(stage.speaker.short.len(), AT_ONCE);
    assert!(rays <= 160, "the starts and updates used {rays} rays");
    assert_eq!(stage.speaker.space.rays, rays);
}

#[test]
fn the_full_house_keeps_every_proven_way_while_the_listener_moves() {
    let mut stage = house();
    stage.listen(60);
    let door = stage.world.first::<crate::Opening>().unwrap().0;
    let mut previous = Vec::new();
    let mut largest = 0f64;
    let mut dropped = 0;
    for picture in 0..=60 {
        if picture > 0 {
            stage.ear.y += 0.005;
        }
        // A single changed mark still fits alongside the 30 approaches.
        if picture > 30 {
            stage.world.get_mut::<Transform>(door).unwrap().position.y = (picture % 2) as f32 * 0.02;
        }
        let (rays, straight) = house_picture(&mut stage, vec![]);
        assert_eq!(rays, stage.speaker.space.rays);
        assert!(rays <= 160);
        if picture > 0 {
            assert_eq!(straight, 64);
        }
        assert_eq!(stage.speaker.going.len(), 64);
        let paths = stage.speaker.paths.borrow();
        for (i, one) in stage.speaker.going.iter().enumerate() {
            let track = paths.as_ref().unwrap().get(&one.sound).unwrap();
            let source = at(one.sound.place);
            if let Some(mark) = track.route.and_then(|route| route.via[0]) {
                assert_eq!(stage.world.global(mark).origin.x, source.x);
            } else {
                dropped += 1;
            }
            let direction = stage.ear.direction_to(track.air.from.unwrap_or(source));
            if picture == 0 {
                previous.push(direction);
            } else {
                largest = largest.max(previous[i].angle_to(direction).to_degrees());
                previous[i] = direction;
            }
        }
        stage.room.advance(PICTURE);
        stage.room.frames.clear();
    }
    eprintln!("{dropped} dropped ways, largest change {largest:.3} degrees");
    assert_eq!(dropped, 0);
    assert!(largest < 1.);
}

#[test]
fn moving_from_cold_never_drops_a_proven_house_route() {
    house_routes(0, 0);
}

#[test]
fn distinct_source_heights_keep_their_own_house_bends() {
    for extra in [1, 2] {
        house_routes(60, extra);
        house_routes(0, extra);
    }
}

#[test]
fn a_changing_opening_with_31_moving_bends_gives_every_voice_a_turn() {
    changing_house(1);
}

#[test]
fn a_changing_opening_with_32_moving_bends_gives_every_voice_a_turn() {
    changing_house(2);
}

fn changing_house(extra: usize) {
    // The 64 straight rays and five new probes leave 91 checks. Thirty
    // complete bends fit. Count successive misses, even across a repeat.
    for (index, panel) in [(0, false), (16, false), (29, true)] {
        let mut stage = house();
        let sources: Vec<_> = stage.world.all::<SoundSource>().map(|(entity, _)| entity).collect();
        for &entity in &sources[46..46 + extra] {
            stage.world.get_mut::<Transform>(entity).unwrap().position.y = 1.7;
        }
        let door = stage.world.all::<crate::Opening>().nth(index).unwrap().0;
        let moving = if panel {
            // The low edge of a sliding panel touches the probe volume,
            // below the crossing and all five clear samples.
            let x = stage.world.global(door).origin.x;
            let solid = stage.at(x, 0., 0.);
            stage.world.with(solid, Collider::cuboid(Vec3::new(1.1, 0.1, 0.04)));
            stage.physics.sync(&mut stage.world);
            let wall = stage.physics.wall_between(Vec3::new(x, 0., 1.), Vec3::new(x, 0., -1.), false);
            assert_eq!(wall.map(|hit| hit.entity), Some(solid.to_bits()));
            solid
        } else {
            door
        };
        stage.listen(60);
        let mut wait = [0; 64];
        for picture in 1..=108 {
            stage.ear.y += 0.005;
            // Once the opening stops moving all the bends fit again.
            if picture <= 96 {
                stage.world.get_mut::<Transform>(moving).unwrap().position.y = (picture % 2) as f32 * 0.02;
                if panel {
                    stage.physics.sync(&mut stage.world);
                }
            }
            let (rays, straight) = house_picture(&mut stage, vec![]);
            assert_eq!(straight, 64);
            assert_eq!(rays, stage.speaker.space.rays);
            assert!(rays <= 160);
            assert_eq!(stage.speaker.going.len(), 64);
            let paths = stage.speaker.paths.borrow();
            for (i, voice) in stage.speaker.going.iter().enumerate() {
                let route = paths.as_ref().unwrap().get(&voice.sound).unwrap().route;
                if let Some(mark) = route.and_then(|way| way.via[0]) {
                    assert_eq!(stage.world.global(mark).origin.x, at(voice.sound.place).x);
                    wait[i] = 0;
                } else {
                    wait[i] += 1;
                    assert!(
                        picture <= 96 && wait[i] < 3,
                        "voice {i}, picture {picture}, opening {index}, {extra} extra bends"
                    );
                }
            }
            stage.room.advance(PICTURE);
            stage.room.frames.clear();
        }
    }
}

fn house_routes(warm: usize, extra: usize) {
    let mut stage = house();
    stage.listen(warm);
    let sources: Vec<_> = stage.world.all::<SoundSource>().map(|(entity, _)| entity).collect();
    for &entity in &sources[46..46 + extra] {
        stage.world.get_mut::<Transform>(entity).unwrap().position.y = 1.7;
    }
    let mut reached = [false; 64];
    for picture in 1..=48 {
        stage.ear.y += 0.005;
        let (rays, straight) = house_picture(&mut stage, vec![]);
        assert_eq!(straight, 64);
        assert!(rays <= 160);
        assert_eq!(rays, stage.speaker.space.rays);
        let paths = stage.speaker.paths.borrow();
        for (i, voice) in stage.speaker.going.iter().enumerate() {
            let route = paths.as_ref().unwrap().get(&voice.sound).unwrap().route;
            if let Some(door) = route.and_then(|way| way.via[0]) {
                assert_eq!(stage.world.global(door).origin.x, at(voice.sound.place).x);
                reached[i] = true;
            } else {
                assert!(
                    !reached[i] && warm == 0 && picture < 24,
                    "voice {i}, picture {picture}, {extra} extra bends, {warm} warm pictures, {rays} rays"
                );
            }
        }
        stage.room.advance(PICTURE);
        stage.room.frames.clear();
    }
    assert!(reached.into_iter().all(|heard| heard));
}

#[test]
fn a_thin_house_wall_keeps_the_bearing_of_each_jamb() {
    let mut stage = house();
    stage.listen(60);
    let paths = stage.speaker.paths.borrow();
    let (mut measured, mut glided) = (0f64, 0f64);
    for one in &stage.speaker.going {
        let track = paths.as_ref().unwrap().get(&one.sound).unwrap();
        let x = at(one.sound.place).x;
        let target = stage.ear.direction_to(Vec3::new(x - 0.5 * x.signum(), 1.5, 0.));
        measured = measured.max(track.route.unwrap().first.angle_to(target).to_degrees());
        glided = glided.max(stage.ear.direction_to(track.air.from.unwrap()).angle_to(target).to_degrees());
    }
    eprintln!("house gap error {measured:.3} degrees measured, {glided:.3} glided");
    assert!(measured < 3. && glided < 3.);
}

#[test]
fn walking_every_picture_leaves_time_for_every_source_and_door() {
    check_house(false);
}

#[test]
fn moving_one_opening_every_picture_keeps_the_other_doors_in_rotation() {
    check_house(true);
}

fn check_house(move_door: bool) {
    for budget in [160, 64] {
        let mut stage = house();
        let door = stage.world.first::<crate::Opening>().unwrap().0;
        let listener = stage.at(0., 1.5, 4.);
        stage.world.with(listener, Collider::ball(0.5).sensor());
        let sky = stage.world.find("courtyard").unwrap();
        let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
        hearing.rays = budget;
        hearing.ear = Some(listener);
        let mut heard = std::collections::BTreeSet::new();
        let mut doors = std::collections::BTreeSet::new();
        for frame in 0..48 {
            if move_door {
                stage.world.get_mut::<Transform>(door).unwrap().position.y = (frame % 2) as f32 * 0.02;
            }
            if !move_door || frame >= 24 {
                // Both the camera and an actual entity move, without moving a wall.
                stage.ear.x = ((frame % 20) as f32 - 10.).abs() * 0.02 - 0.1;
                stage.world.get_mut::<Transform>(listener).unwrap().position = stage.ear;
            }
            stage.physics.sync(&mut stage.world);
            let (rays, straight) = house_picture(&mut stage, vec![]);
            assert!(rays <= budget, "{rays} rays with a budget of {budget}");
            assert_eq!(rays, stage.speaker.space.rays);
            if frame == 0 {
                assert_eq!(straight, 64);
            }
            // Everyone must be heard through the right door in each stretch,
            // even after the initial set of clear apertures has been measured.
            if frame == 24 {
                assert_eq!((heard.len(), doors.len()), (64, 30), "first stretch, {budget} rays");
                heard.clear();
                doors.clear();
            }
            let paths = stage.speaker.paths.borrow();
            for one in &stage.speaker.going {
                let track = paths.as_ref().unwrap().get(&one.sound).unwrap();
                if let Some(door) = track.route.and_then(|route| route.via[0]) {
                    assert_eq!(stage.world.global(door).origin.x, at(one.sound.place).x);
                    doors.insert(door);
                    heard.insert(one.entity);
                }
            }
            stage.room.advance(PICTURE);
            stage.room.frames.clear();
        }
        assert_eq!((heard.len(), doors.len()), (64, 30), "second stretch, {budget} rays");
    }
}

#[test]
fn a_fixed_first_sound_waits_for_the_first_listener() {
    let (mut stage, _, _) = passage(true);
    let sound = Sound::new("notes.wav", Vec3::new(0., 1.5, -4.));
    let cues = stage.tick(vec![sound.clone()]);
    stage.around(|speaker, around, _, library, _| {
        speaker.play(cues, &Around { ear: Ear::Nowhere, ..*around }, library);
    });
    assert!(stage.speaker.short.is_empty());
    assert_eq!(stage.speaker.starting.len(), 1);
    stage.ear.x = 3.;
    let heard = stage.listen(1);
    assert_eq!(stage.speaker.short.len(), 1);
    let paths = stage.speaker.paths.borrow();
    let route = paths.as_ref().unwrap().get(&sound).unwrap().route.unwrap();
    assert_eq!(route.via[0], stage.world.find("hall-door"));
    assert!(side(&heard, 0) > side(&heard, 1));
}

#[test]
fn a_queued_cue_uses_the_picture_wall_settings() {
    for walls in [true, false] {
        let (mut stage, sky, _) = passage(true);
        stage.play(Sound::new("notes.wav", Vec3::new(0., 1.5, -4.)));
        assert_eq!(stage.speaker.starting.len(), 1);
        let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
        hearing.doors = false;
        hearing.walls = walls;
        stage.listen(1);
        assert_eq!(stage.speaker.short[0].way.wall > 0., walls);
        assert!(stage.speaker.paths.borrow().is_none());
    }
}

#[test]
fn new_sounds_take_no_rays_from_the_others_without_a_voice() {
    let (mut stage, sky, _) = passage(true);
    let cue = || Sound::new("notes.wav", Vec3::new(0., 1.5, -4.));
    stage.play(cue());
    stage.listen(3);
    stage.play(cue());
    let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
    (hearing.doors, hearing.rays) = (false, 1);
    stage.listen(1);
    let asked: Vec<_> = stage.speaker.short.iter().map(|one| one.way.asked).collect();
    assert_eq!(asked, [stage.speaker.space.picture; 2]);
}

#[test]
fn a_distant_wall_listener_does_not_bypass_a_wall_for_an_audible_camera() {
    let play = |walls| {
        let (mut stage, sky, panel) = passage(true);
        let listener = stage.at(0., 1.5, 65.);
        let hearing = stage.world.get_mut::<Hearing>(sky).unwrap();
        hearing.ear = Some(listener);
        hearing.walls = walls;
        stage.world.get_mut::<Transform>(panel).unwrap().position.x = 0.;
        stage.physics.sync(&mut stage.world);
        for _ in 0..24 {
            stage.around(|speaker, around, wanted, library, now| {
                let live = Around { now: Some(now), ..*around };
                speaker.listen(&live, wanted, library, 1. / 60.);
                let list = now.list(&live, Tick(0), library, [1.; 4], 10);
                assert_eq!(list.len(), 1);
                assert!(list[0].get("pending").is_none());
                assert!(list[0]["loud"].as_f64().unwrap() > 0.);
                if walls {
                    assert_eq!(list[0]["muffled"], 1.);
                    let paths = now.paths.borrow();
                    let track = paths.as_ref().unwrap().get(&speaker.going[0].sound).unwrap();
                    assert_eq!(track.air, Air::behind(1.));
                }
            });
            stage.room.advance(PICTURE);
        }
        loud(&stage.room.frames[16 * PICTURE..])
    };
    let (direct, muffled) = (play(false), play(true));
    assert!(muffled > 0. && muffled < 0.25 * direct, "{muffled} of {direct}");
}

#[test]
fn live_inspection_uses_the_published_camera_even_between_ticks() {
    let (mut stage, sky, _) = passage(true);
    let courtyard = stage.at(0., 1.5, 4.);
    stage.world.rename(courtyard, "court");
    stage.world.with(courtyard, Room { size: Some(Vec3::new(40., 3., 8.)), ..Room::default() });
    let mark = stage.world.find("hall-door").unwrap();
    stage.world.get_mut::<crate::Opening>(mark).unwrap().rooms.push("court".into());
    stage.around(|speaker, around, wanted, library, now| {
        let count = Cell::new(0);
        let walls = |a, b, flat| {
            count.set(count.get() + 1);
            (around.walls)(a, b, flat)
        };
        let picture = Around { now: Some(now), walls: &walls, ..*around };
        speaker.listen(&picture, wanted, library, 1. / 60.);
        let published = now.list(&picture, Tick(1), library, [1.; 4], 10);
        let rooms = Now::echo(&picture, library);
        assert_eq!(published[0]["via"], "hall-door");
        assert_eq!(now.cost(&picture).unwrap()["rays"], speaker.space.rays);
        assert_eq!(rooms[0]["neighbor"]["via"], "hall-door");
        // The simulation has a different camera pose than the last interpolated picture.
        let exact = Ear::Space(Transform3D { origin: Vec3::new(-2.8, 1.5, 4.), ..Transform3D::IDENTITY });
        let tick = Around { ear: exact, ..picture };
        assert_eq!(now.list(&tick, Tick(1), library, [1.; 4], 10), published);
        assert_eq!(Now::echo(&tick, library), rooms);
        assert_eq!(count.get(), speaker.space.rays);
    });
    // A named listener can also move between publication and inspection.
    stage.room.advance(PICTURE);
    let listener = stage.at(2.4, 1.5, 4.);
    stage.world.get_mut::<Hearing>(sky).unwrap().ear = Some(listener);
    let rooms = stage.around(|speaker, around, wanted, library, now| {
        let live = Around { now: Some(now), ..*around };
        speaker.listen(&live, wanted, library, 1. / 60.);
        Now::echo(&live, library)
    });
    assert_eq!(rooms[0]["room"], "court");
    stage.world.get_mut::<Transform>(listener).unwrap().position.z = -4.;
    stage.around(|_, around, _, library, now| {
        assert_eq!(Now::echo(&Around { now: Some(now), ..*around }, library), rooms);
    });
}

#[test]
fn inspect_names_the_loops_that_found_no_voice() {
    let mut stage = Stage::new();
    for i in 0..GOING + 3 {
        let who = stage.at(i as f32 * 0.05, 0., -3.);
        stage.world.with(who, SoundSource::new("fire"));
    }
    // It would not be heard with a voice either.
    let far = stage.at(500., 0., 0.);
    stage.world.with(far, SoundSource::new("fire"));
    let silent = |stage: &mut Stage| {
        let rows = stage.around(|speaker, around, wanted, library, now| {
            let live = Around { now: Some(now), ..*around };
            speaker.listen(&live, wanted, library, 1. / 60.);
            now.list(&live, Tick(1), library, [1.; 4], 200)
        });
        let why = rows.iter().filter_map(|row| row["silent"].as_str().map(str::to_owned));
        why.collect::<Vec<_>>()
    };
    let why = silent(&mut stage);
    assert_eq!(stage.speaker.going.len(), GOING);
    assert_eq!(why.iter().filter(|why| why.contains("no voice is free")).count(), 3, "{why:?}");
    assert!(why.len() == 4 && why.iter().any(|why| why.contains("heard up to 40")), "{why:?}");
    // With fewer of them each has a voice again.
    let going: Vec<_> = stage.speaker.going.iter().take(3).map(|one| one.entity).collect();
    for who in going {
        assert!(stage.world.despawn(who));
    }
    for _ in 0..30 {
        silent(&mut stage);
    }
    assert_eq!(silent(&mut stage).len(), 1);
}

#[test]
fn inspection_between_ticks_and_pictures_cannot_change_the_mix_or_spend_another_live_budget() {
    let run = |inspect: bool| {
        let (mut stage, sky, panel) = passage(true);
        let mut history = Vec::new();
        if inspect {
            // No speaker has published anything yet. Give the headless solver
            // a different listener so its route must never seed the live glide.
            stage.ear.x = -3.;
            assert!(stage.inspect()[0].get("via").is_some());
        }
        for frame in 0..36 {
            stage.ear.x = 2. + frame as f32 * 0.04;
            let budget = [16, 1, 8, 0][frame % 4];
            stage.world.get_mut::<Hearing>(sky).unwrap().rays = budget;
            stage.world.get_mut::<Transform>(panel).unwrap().position.x = ((frame as f32 - 18.).abs() * 0.1).min(1.25);
            stage.physics.sync(&mut stage.world);
            let cues = stage.tick(vec![]);
            let tick = stage.tick;
            stage.around(|speaker, around, wanted, library, now| {
                let count = Cell::new(0);
                let walls = |a, b, flat| {
                    count.set(count.get() + 1);
                    (around.walls)(a, b, flat)
                };
                let around = Around { walls: &walls, now: Some(now), ..*around };
                assert!(now.openings(&around, None).is_empty());
                speaker.play(cues, &around, library);
                if inspect {
                    let _ = now.list(&around, tick, library, [1.; 4], 20);
                    let _ = Now::echo(&around, library);
                }
                speaker.listen(&around, wanted, library, 1. / 60.);
                if inspect {
                    let list = now.list(&around, tick, library, [1.; 4], 20);
                    assert_eq!(now.cost(&around).unwrap()["rays"], speaker.space.rays);
                    let _ = Now::echo(&around, library);
                    assert_eq!(list, now.list(&around, tick, library, [1.; 4], 20));
                }
                assert_eq!(count.get(), speaker.space.rays);
                assert!(count.get() <= budget);
                let paths = now.paths.borrow();
                let sound = &speaker.going[0].sound;
                let track = paths.as_ref().unwrap().get(sound).unwrap();
                history.push((track.air, track.route, count.get()));
            });
            stage.room.advance(PICTURE);
        }
        assert!(loud(&stage.room.frames) > 0.01);
        (history, stage.room.frames)
    };
    let (plain, samples) = run(false);
    let (inspected, other) = run(true);
    assert_eq!(plain, inspected);
    assert!(samples == other);
}

/// A row of rooms on a courtyard. The straight lines from the ear hit the walls
/// between the openings. Two or three voices share each way out.
fn house() -> Stage {
    let mut stage = Stage::new();
    stage.ear = Vec3::new(0., 1.5, 4.);
    let sky = stage.world.spawn("courtyard");
    stage.world.with(sky, Hearing { doors: true, ..Hearing::default() });
    let at = |i: usize| ((i % 30) as f32 - 14.5) * 3.2;
    for i in 0..30 {
        let x = at(i);
        let name = format!("room-{i}");
        let room = stage.world.spawn(&name);
        stage
            .world
            .with(room, Transform::at(Vec3::new(x, 1.5, -4.)))
            .with(room, Room { size: Some(Vec3::new(3.2, 3., 8.)), ..Room::default() });
        let door = stage.at(x, 0., 0.);
        stage
            .world
            .with(door, crate::Opening { size: agentengine_core::Vec2::new(1., 2.5), rooms: vec![name], open: true });
        for side in [-1., 1.] {
            stage.wall([x + side * 1.05, 1.5, 0.], [1.1, 3., 0.04]);
        }
    }
    stage.file("house.wav", wav(RATE, &tone(0.5, 480., 0.01)));
    for i in 0..64 {
        let who = stage.at(at(i), 1.5, -4.);
        stage.world.with(who, SoundSource { range: Some(100.), ..SoundSource::new("house.wav") });
    }
    stage.physics.sync(&mut stage.world);
    stage
}

/// Count outside the solver, including misses, the first plays and room measurement.
fn house_picture(stage: &mut Stage, cues: Vec<Cue>) -> (u32, u32) {
    let Stage { speaker, physics, world, ear, library, wanted, .. } = stage;
    let (count, straight) = (Cell::new(0), Cell::new(0));
    // The first picture hears its sounds before it asks the doors.
    let cold = speaker.going.is_empty() && world.all::<Hearing>().any(|(_, hearing)| hearing.doors);
    let walls = |from: Vec3, to: Vec3, flat| {
        count.set(count.get() + 1);
        if from == *ear && to.z == -4. {
            straight.set(straight.get() + 1);
        } else if (from.z - to.z).abs() < 0.61 && from.z * to.z < 0. {
            assert!(!cold || straight.get() >= 64);
        }
        physics.wall_between(from, to, flat)
    };
    let hits = |from, way, most, flat| {
        count.set(count.get() + 1);
        physics.first_hit(from, way, most, flat)
    };
    let ear = Ear::Space(Transform3D { origin: *ear, ..Transform3D::IDENTITY });
    let around = Around {
        world: Some(world),
        ear,
        more: &[],
        walls: &walls,
        hits: &hits,
        motion: None,
        usual: None,
        game: Some(physics),
        now: None,
    };
    speaker.play(cues, &around, library);
    speaker.listen(&around, wanted, library, 1. / 60.);
    (count.get(), straight.get())
}

/// Build this test in release. Time the game thread, never offline mixing,
/// asset decoding or scene construction. Include all 64 starts in the cold case.
#[test]
#[ignore = "for a quiet turn"]
fn time_house() {
    fn sample(stage: &mut Stage) -> (f64, u32) {
        let start = Instant::now();
        let (rays, _) = house_picture(stage, vec![]);
        let ms = start.elapsed().as_secs_f64() * 1000.;
        stage.room.advance(PICTURE);
        stage.room.frames.clear();
        stage.speaker.controller.collect();
        (ms, rays)
    }
    fn report(what: &str, mut values: Vec<(f64, u32)>) {
        values.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mean = values.iter().map(|v| v.0).sum::<f64>() / values.len() as f64;
        let rays = values.iter().map(|v| v.1).max().unwrap();
        let pct = |fraction: usize| values[(values.len() - 1) * fraction / 100].0;
        eprintln!(
            "{what} ({} pictures), mean {mean:.4} ms, p50 {:.4}, p95 {:.4}, p99 {:.4}, max {:.4}, at most {rays} rays",
            values.len(),
            pct(50),
            pct(95),
            pct(99),
            pct(100)
        );
    }
    let mut stage = house();
    let clip = load("house.wav", &stage.library).unwrap();
    let content: Rc<str> = stage.library.sound_blob("house.wav").unwrap().into();
    let mut cold = Vec::new();
    for _ in 0..40 {
        let (controller, mixer) = Mixer::new(RATE);
        stage.room = Offline::new(mixer);
        stage.speaker = Speaker::with(controller, Device::Opening(None));
        stage.speaker.refresh(&stage.library);
        let ready = Rc::new(Recording { content: content.clone(), streams: false, clip: clip.clone().into() });
        stage.speaker.clips.sounds.insert(content.clone(), ready);
        cold.push(sample(&mut stage));
        assert_eq!(stage.speaker.going.len(), 64);
    }
    report("first plays", cold);
    for _ in 0..30 {
        sample(&mut stage);
    }
    report("steady", (0..600).map(|_| sample(&mut stage)).collect());
    report(
        "walking",
        (0..600)
            .map(|i| {
                stage.ear.x = ((i % 160) as f32 - 80.).abs() * 0.05 - 2.;
                sample(&mut stage)
            })
            .collect(),
    );
    let sky = stage.world.find("courtyard").unwrap();
    stage.world.get_mut::<Hearing>(sky).unwrap().doors = false;
    for _ in 0..30 {
        sample(&mut stage);
    }
    report("doors off", (0..600).map(|_| sample(&mut stage)).collect());
}

fn passage(doors: bool) -> (Stage, Entity, Entity) {
    let mut stage = Stage::new();
    stage.ear = Vec3::new(2.4, 1.5, 4.);
    let sky = stage.world.spawn("sky");
    stage.world.with(sky, Hearing { doors, measure: false, ..Hearing::default() });
    let hall = stage.world.spawn("hall");
    stage
        .world
        .with(hall, Transform::at(Vec3::new(0., 1.5, -4.)))
        .with(hall, Room { size: Some(Vec3::new(40., 3., 8.)), level: 0., ..Room::default() });
    let mark = stage.world.spawn("hall-door");
    stage.world.with(mark, Transform::default()).with(
        mark,
        crate::Opening { size: agentengine_core::Vec2::new(1.2, 3.), rooms: vec!["hall".into()], open: true },
    );
    for side in [-1., 1.] {
        stage.wall([side * 10.3, 1.5, 0.], [19.4, 3., 0.6]);
    }
    stage.wall([0., 6., 0.], [40., 6., 0.6]);
    let panel = stage.at(1.25, 1.5, 0.);
    stage.world.with(panel, Collider::cuboid(Vec3::new(1.2, 3., 0.6)));
    let source = stage.at(0., 1.5, -4.);
    stage.world.with(source, SoundSource { range: Some(60.), ..SoundSource::new("notes.wav") });
    // Integer numbers of periods in a second. The two high partials make the filter easy to hear.
    let notes = (0..RATE)
        .map(|i| {
            let phase = f64::from(i) * std::f64::consts::TAU / f64::from(RATE);
            let low = 0.27 * (phase * 250.).sin() + 0.14 * (phase * 500.).sin();
            let high = 0.12 * (phase * 3000.).sin() + 0.08 * (phase * 4000.).sin();
            ((low + high) * (0.75 - 0.25 * (phase * 2.).cos()) * 32767.).round() as i16
        })
        .collect::<Vec<_>>();
    stage.file("assets.toml", r#"sound = [{ files = ["notes.wav"], compress = false }]"#);
    stage.file("notes.wav", wav(RATE, &notes));
    stage.physics.sync(&mut stage.world);
    (stage, sky, panel)
}

#[test]
fn the_full_recorded_walk_points_to_the_gap_in_both_directions() {
    let source = Vec3::new(0., 1.5, -4.);
    for (steps, marked) in [(240, true), (600, true), (240, false), (600, false)] {
        let (mut stage, _, _) = passage(true);
        if !marked {
            stage.world.despawn(stage.world.find("hall-door").unwrap());
        }
        let (mut db, mut degrees, mut measured, mut glided) = (0f32, 0f64, 0f64, 0f64);
        let mut before: Option<(f32, Vec3)> = None;
        for i in (0..=steps).chain((0..steps).rev()) {
            stage.ear.x = -6. + 12. * i as f32 / steps as f32;
            stage.listen(1);
            assert!(stage.speaker.space.rays <= 160);
            let paths = stage.speaker.paths.borrow();
            let track = paths.as_ref().unwrap().get(&stage.speaker.going[0].sound).unwrap();
            let direction = stage.ear.direction_to(track.air.from.unwrap_or(source));
            if let Some(route) = track.route {
                let gap = Vec3::new(0.6 * stage.ear.x.signum(), 1.5, 0.);
                let target = stage.ear.direction_to(gap);
                assert_eq!(route.via[0], stage.world.find("hall-door"));
                measured = measured.max(route.first.angle_to(target).to_degrees());
                glided = glided.max(direction.angle_to(target).to_degrees());
            } else {
                assert!(stage.ear.x.abs() < 1.2);
            }
            if let Some((gain, last)) = before {
                db = db.max((20. * (track.air.gain / gain).log10()).abs());
                degrees = degrees.max(last.angle_to(direction).to_degrees());
            }
            before = Some((track.air.gain, direction));
        }
        eprintln!(
            "marked {marked}, {steps} steps each way, largest change {db:.3} dB, {degrees:.3} degrees, \
             gap error {measured:.3} degrees measured, {glided:.3} glided"
        );
        assert!(db < 1. && degrees < 1. && measured < 3. && glided < 3.);
    }
}

#[test]
fn turning_off_doors_keeps_the_sealed_wall_on_loops_and_short_sounds() {
    for pictures in [24, 1] {
        let (mut stage, sky, panel) = passage(true);
        stage.world.get_mut::<Transform>(panel).unwrap().position.x = 0.;
        stage.physics.sync(&mut stage.world);
        stage.play(Sound::new("notes.wav", Vec3::new(0., 1.5, -4.)));
        stage.listen(pictures);
        let sealed = Air::behind(1.);
        {
            let paths = stage.speaker.paths.borrow();
            for sound in [&stage.speaker.going[0].sound, &stage.speaker.short[0].sound] {
                let track = paths.as_ref().unwrap().get(sound).unwrap();
                assert_eq!(track.route, None);
                assert_eq!(track.air, sealed);
            }
        }
        stage.world.get_mut::<Hearing>(sky).unwrap().doors = false;
        for _ in 0..4 {
            stage.listen(1);
            assert!(stage.speaker.paths.borrow().is_none());
            for way in [&stage.speaker.going[0].way, &stage.speaker.short[0].way] {
                assert_eq!(Air::behind(way.wall), sealed, "after {pictures} pictures, wall {}", way.wall);
            }
        }
    }
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
#[test]
fn a_loop_through_a_door_restarts_only_when_its_recording_changes() -> Result<()> {
    use crate::mods::{Choice, Selection};
    use std::fs;

    let (mut stage, _, _) = passage(true);
    let root = stage.folder.path().to_owned();
    let folder = root.join("mods/hall");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("mod.toml"), "name = 'hall'\ngame = 'sample'\nversion = '1.0.0'")?;
    let mount = |library: &Library| -> Result<()> {
        let choices = Selection { active: vec![Choice::files("hall")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        library.mount(Arc::new(choices.resolve(&root, None, "sample", settings)?));
        Ok(())
    };
    let notes = folder.join("notes.wav");
    fs::write(&notes, wav(RATE, &tone(1., 660., 0.6)))?;
    mount(&stage.library)?;
    assert!(loud(&stage.listen(24)) > 0.001);
    assert!(stage.speaker.paths.borrow().is_some());
    let voice = &stage.speaker.going[0];
    let id = voice.id;
    let recording = voice.content.clone();

    fs::write(folder.join("notes.txt"), "unrelated")?;
    mount(&stage.library)?;
    stage.listen(1);
    assert_eq!(stage.speaker.going.len(), 1);
    assert_eq!(stage.speaker.going[0].id, id);

    fs::remove_file(notes)?;
    mount(&stage.library)?;
    stage.listen(1);
    let voices = &stage.speaker.going;
    assert_eq!(voices.len(), 2);
    assert!(voices[0].ends && !voices[1].ends);
    assert_ne!(voices[1].id, id);
    assert_ne!(voices[1].content, recording);
    assert_eq!(Some(&*voices[1].content), stage.library.sound_blob("notes.wav").as_deref());
    let stock = voices[1].id;
    assert!(loud(&stage.listen(24)) > 0.001);
    assert_eq!(stage.speaker.going.len(), 1);
    assert_eq!(stage.speaker.going[0].id, stock);
    Ok(())
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
#[test]
fn restoring_a_loop_before_the_next_picture_preserves_its_voice() -> Result<()> {
    let (mut stage, _, _) = passage(true);
    stage.listen(12);
    let id = stage.speaker.going[0].id;
    let position = stage.speaker.going[0].play.position().unwrap();
    let layer = stage.folder.path().join("mods/score");
    std::fs::create_dir_all(&layer)?;
    std::fs::write(layer.join("notes.wav"), wav(RATE, &tone(0.5, 330., 0.2)))?;
    mount_music(&stage, "replacement")?;
    stage.speaker.refresh(&stage.library);
    assert!(!stage.speaker.going[0].ends);
    std::fs::remove_file(layer.join("notes.wav"))?;
    mount_music(&stage, "restored")?;
    stage.speaker.refresh(&stage.library);
    stage.listen(1);
    assert_eq!(stage.speaker.going.len(), 1);
    assert_eq!(stage.speaker.going[0].id, id);
    assert!(stage.speaker.going[0].play.position().unwrap() > position);
    Ok(())
}

#[test]
fn walls_off_ignore_doors_bit_for_bit() {
    let play = |doors| {
        let (mut stage, sky, _) = passage(doors);
        stage.world.get_mut::<Hearing>(sky).unwrap().walls = false;
        stage.play(Sound::new("click", Vec3::new(0., 1.5, -4.)));
        let heard = stage.listen(24);
        assert!(stage.speaker.paths.borrow().is_none());
        assert_eq!(stage.speaker.space.rays, 0);
        assert!(loud(&heard) > 0.01);
        heard
    };
    assert_eq!(play(false), play(true));
}

#[test]
#[ignore = "set AGENTENGINE_SOUND_DIR to an output directory for listening"]
fn capture_doors() -> agentengine_core::Result<()> {
    for (name, factor, closing) in [
        ("door-past-old", None, false),
        ("door-past-06", Some(0.6), false),
        ("door-past-10", Some(1.), false),
        ("door-close-old", None, true),
        ("door-close-06", Some(0.6), true),
    ] {
        let (mut stage, _, panel) = passage(factor.is_some());
        if factor.is_some() {
            stage.speaker.paths.get_mut().get_or_insert_with(Box::default).factor = factor;
        }
        let mut frames = Vec::with_capacity(10 * RATE as usize);
        let mut max_rays = 0;
        for frame in 0..600 {
            if closing {
                // Close over half a second at 3 s and reopen at 7 s.
                let x = ((frame as f32 - 300.).abs() - 90.).clamp(0., 30.) / 30.;
                stage.world.get_mut::<Transform>(panel).unwrap().position.x = x * 1.25;
                stage.physics.sync(&mut stage.world);
            } else {
                stage.ear.x = -6. + frame as f32 * 0.02;
            }
            frames.extend(stage.listen(1));
            max_rays = max_rays.max(stage.speaker.space.rays);
        }
        capture(name, &frames)?;
        eprintln!("  at most {max_rays} rays for the ways");
    }
    Ok(())
}

/// A short bang in a cave goes on for seconds, and outside of it does not.
#[test]
fn sounds_have_the_echo_of_the_room_around() {
    let mut stage = Stage::new();
    let click: Vec<i16> = (0..480).map(|i| if i % 7 < 3 { 20000 } else { -15000 }).collect();
    stage.file("click.wav", wav(48000, &click));
    let cave = stage.at(0., 0., 0.);
    let own = Room { size: Some(Vec3::new(20., 8., 30.)), kind: Echo::Cave, ..Room::default() };
    let bang = |stage: &mut Stage, ear: Vec3| {
        stage.ear = ear;
        stage.listen(120);
        stage.play(Sound { place: Place::At(ear + Vec3::new(0., 0., -2.)), ..Sound::new("click.wav", ()) });
        // From a fifth of a second to a whole one after it.
        loud(&stage.listen(60).split_off(12 * PICTURE))
    };
    let dry = bang(&mut stage, Vec3::ZERO);
    stage.world.with(cave, own);
    let (inside, outside) = (bang(&mut stage, Vec3::ZERO), bang(&mut stage, Vec3::new(0., 0., 60.)));
    eprintln!("after a bang: {inside:.5} in the cave, {outside:.6} outside, {dry:.6} without it");
    assert_eq!(dry, 0.);
    assert!(inside > 1e-3 && outside < inside * 0.01, "{inside} {outside}");
    // Somebody outside who hears a bang inside hears the cave too, more quietly.
    stage.listen(300);
    stage.play(Sound { place: Place::At(Vec3::ZERO), range: Some(200.), ..Sound::new("click.wav", ()) });
    let through = loud(&stage.listen(60).split_off(12 * PICTURE));
    assert!(through > inside * 0.02 && through < inside, "{through} {inside}");
}

/// Two files that are the opposite of each other: together they are silence, if no sample is out of place.
#[test]
fn layers_run_on_the_same_sample_and_follow_the_heat() {
    let mut stage = Stage::new();
    let calm = tone(3., 4000., 0.4);
    stage.file("music/calm.wav", wav(48000, &calm));
    stage.file("music/fight.wav", wav(48000, &calm.iter().map(|sample| -sample).collect::<Vec<_>>()));
    stage.file(
        "music/forest.toml",
        "tempo = 120\nfade = 0.5\n[layers.calm]\nfile = \"calm.wav\"\n[layers.fight]\nfile = \"fight.wav\"\nheat = [0.2, 1]\n",
    );
    let mut tune = Tune::new("forest".into());
    stage.arrive(&tune);
    let calm = stage.listen(90);
    assert!((loud(&calm) - 0.4 * VOLUME).abs() < 0.002, "{}", loud(&calm));
    tune.heat = 1.;
    stage.tune(Some(&tune), &[]);
    let fades = stage.listen(120);
    let full = stage.listen(180);
    let left = loud(&full) / loud(&calm);
    eprintln!("two opposite layers leave {left:.4}, the largest step is {:.4} and {:.4}", jump(&fades), jump(&calm));
    // What is left is the noise of how files are kept. One sample beside each other they would be at 0.5.
    assert!(left < 0.05, "{left}");
    assert!(jump(&fades) <= jump(&calm) * 1.03, "a click");
    tune.heat = 0.6;
    stage.tune(Some(&tune), &[]);
    stage.listen(120);
    assert!((loud(&stage.listen(60)) / (0.2 * VOLUME) - 1.).abs() < 0.02);
}

#[test]
fn an_edited_loop_and_tune_begin_again_and_a_deleted_one_ends() {
    let mut stage = Stage::new();
    let recipe = "sound=[{files=['motor.wav','music/a.wav'],compress=false}]";
    stage.file("assets.toml", recipe);
    stage.file("motor.wav", wav(RATE, &tone(1., 440., 0.3)));
    stage.file("music/a.wav", wav(RATE, &tone(1., 330., 0.3)));
    let motor = stage.at(1., 0., 0.);
    stage.world.with(motor, SoundSource::new("motor"));
    let tune = Tune::new("music/a".into());
    let play = |stage: &mut Stage| {
        stage.library.cook_now();
        stage.library.refresh();
        stage.arrive(&tune);
        stage.listen(30);
        let music = stage.speaker.band.playing.as_ref().map(|own| own.ids[0]);
        (stage.speaker.going.first().map(|one| one.id), music)
    };
    stage.arrive(&tune);
    let first = play(&mut stage);
    assert!(first.0.is_some() && first.1.is_some());
    // Something else has changed.
    assert_eq!(play(&mut stage), first);

    stage.file("motor.wav", wav(RATE, &tone(1., 550., 0.3)));
    let second = play(&mut stage);
    assert!(second.0.is_some() && second.0 != first.0 && second.1 == first.1);
    stage.file("music/a.wav", wav(RATE, &tone(1., 660., 0.3)));
    let third = play(&mut stage);
    assert!(third.0 == second.0 && third.1.is_some() && third.1 != first.1);

    for file in ["motor.wav", "music/a.wav"] {
        std::fs::remove_file(stage.folder.path().join("assets").join(file)).unwrap();
    }
    assert_eq!(play(&mut stage), (None, None));
    assert_eq!(loud(&stage.listen(2)), 0.);
}

#[test]
fn all_names_and_uses_of_a_recording_share_its_samples() {
    let mut stage = Stage::new();
    stage.file("assets.toml", "sound=[{files=['s/lead.wav'],compress=false}]");
    stage.file("s/lead.wav", wav(RATE, &[9000; 2048]));
    let Stage { speaker, library, .. } = &mut stage;
    let first = speaker.clips.clip("lead", library).unwrap();
    for name in ["lead", "lead.wav", "s/lead", "s/lead.wav"] {
        assert!(std::ptr::eq(first.frames(), speaker.clips.clip(name, library).unwrap().frames()));
        assert!(speaker.clips.going(name, library).is_some());
    }
    assert_eq!(speaker.clips.sounds.len(), 1);
    // Whoever plays it keeps it for the next one, and then it is gone.
    speaker.clips.forget();
    assert_eq!(speaker.clips.sounds.len(), 1);
    drop(first);
    speaker.clips.forget();
    assert!(speaker.clips.sounds.is_empty());
}

/// Two copies of a recording that cancel each other show whether they run together, and a compressed layer needs its time
/// before it can begin.
#[test]
fn a_compressed_layer_and_samples_begin_together() -> Result<()> {
    let mut stage = Stage::new();
    stage.file("assets.toml", "sound=[{files=['music/low.wav'],compress=false}]");
    stage.file("music/high.ogg", include_bytes!("../../../../audio/fixtures/high.ogg"));
    // The layers of a piece have the same length.
    let long = Source::ogg(stage.folder.path().join("assets/music/high.ogg"), false, 0.)?.duration() as f32;
    stage.file("music/low.wav", wav(RATE / 2, &tone(long / 2., 440., 0.3)));
    stage.file(
        "music/trio.toml",
        "fade=0.02\n[layers.a]\nfile='low'\nvolume=0.2\n[layers.b]\nfile='high'\n[layers.c]\nfile='low'\nvolume=0.7",
    );
    assert_eq!(Score::read("trio", &stage.library).err(), None);
    stage.arrive(&Tune::new("trio".into()));
    let own = stage.speaker.band.playing.as_ref().unwrap();
    assert_eq!(own.plays.len(), 3);
    stage.room.advance(2048);

    let (mut control, mut reference) = Mixer::new(RATE);
    let compressed = stage.library.sound("high")?;
    let mut ready = Source::ogg_group(vec![compressed.into()], true, 0.)?.recv().unwrap()?;
    let low = stage.speaker.clips.going("low", &stage.library).unwrap().0;
    let again = stage.speaker.clips.going("low", &stage.library).unwrap().0;
    let players = [0.2, 1., 0.7].into_iter().enumerate().map(|(index, volume)| Player {
        id: index as u32,
        volume_db: level(volume),
        bus: MUSIC_BUS,
        ..Player::default()
    });
    control.play_together(players.zip([low, ready.remove(0), again]))?;
    let mut wanted = [[0.; 2]; 2048];
    reference.mix(&mut wanted);
    assert!(wanted.iter().any(|frame| *frame != [0.; 2]));
    assert!(stage.room.frames[..] == wanted[..]);
    Ok(())
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
#[test]
fn a_stock_room_reusing_the_lobby_entity_replaces_only_a_changed_motor() -> Result<()> {
    use crate::mods::{Choice, Selection};
    use std::fs;
    for (same, equal_version) in [(false, false), (false, true), (true, true)] {
        let mut stage = Stage::new();
        let layer = stage.folder.path().join("mods/motors");
        fs::create_dir_all(&layer)?;
        fs::write(layer.join("mod.toml"), "name='motors'\nversion='1.0.0'\ngame='sample'")?;
        // Packs store PCM. Keep the stock and layer encodings identical
        // in the case where the original loop should continue.
        let recipe = "sound = [{ files = ['motor.wav'], compress = false }]";
        fs::write(layer.join("assets.toml"), recipe)?;
        stage.file("assets.toml", recipe);
        fs::write(layer.join("motor.wav"), wav(RATE, &[12000; 4096]))?;
        stage.file("motor.wav", wav(RATE, &[if same { 12000 } else { 0 }; 4096]));
        let choices = Selection { active: vec![Choice::files("motors")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        stage.library.mount(Arc::new(choices.resolve(stage.folder.path(), None, "sample", settings)?));
        let motor = stage.at(1., 0., 0.);
        stage.world.with(motor, SoundSource::new("motor"));
        stage.listen(20);
        let old = stage.speaker.going[0].play.clone();
        let id = stage.speaker.going[0].id;
        let room = Library::new(stage.folder.path().to_owned());
        if equal_version {
            room.refresh();
            assert_eq!(stage.library.version(), room.version());
        }
        assert_eq!(stage.library.sound_blob("motor") == room.sound_blob("motor"), same);
        let original = stage.speaker.clips.clip("motor", &stage.library).unwrap();
        let mut previous = std::mem::replace(&mut stage.library, room);
        stage.world = World::new();
        let other = stage.at(1., 0., 0.);
        assert_eq!(motor, other);
        stage.world.with(other, SoundSource::new("motor"));
        stage.listen(1);
        assert_eq!(stage.speaker.going.len(), if same { 1 } else { 2 });
        stage.listen(24);
        assert_eq!(stage.speaker.going.len(), 1);
        assert_eq!(stage.speaker.going[0].id == id, same);
        assert_eq!(old.playing(), same);
        if !same {
            assert!(loud(&stage.listen(4)) < 0.001);
            continue;
        }
        for round in 0..5 {
            if round != 0 {
                std::mem::swap(&mut stage.library, &mut previous);
            }
            let next = stage.at(1., 0., 0.);
            stage.world.with(next, SoundSource::new("motor"));
            stage.listen(2);
            let shared = stage.speaker.clips.clip("motor", &stage.library).unwrap();
            assert!(std::ptr::eq(original.frames(), shared.frames()));
        }
        // The hit above still registered the stock name with the watcher.
        stage.file("motor.wav", wav(RATE, &[-12000; 4096]));
        stage.library.cook_now();
        stage.library.poll();
        stage.listen(1);
        let changed = stage.speaker.clips.clip("motor", &stage.library).unwrap();
        assert!(changed.frames()[500][0] < 0.);
    }
    Ok(())
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
#[test]
fn the_same_score_on_equal_version_hosts_keeps_only_identical_playback() -> Result<()> {
    use crate::mods::{Choice, Selection};
    use std::fs;
    for same in [false, true] {
        let mut stage = Stage::new();
        let layer = stage.folder.path().join("mods/score");
        fs::create_dir_all(layer.join("music"))?;
        fs::write(layer.join("mod.toml"), "name='score'\nversion='1.0.0'\ngame='sample'")?;
        let recipe = "sound = [{ files = ['music/lead.wav'], compress = false }]";
        fs::write(layer.join("assets.toml"), recipe)?;
        stage.file("assets.toml", recipe);
        stage.file("music/song.toml", "fade=0.02\nlayers.main.file='lead.wav'");
        let samples = tone(1., 440., 0.6);
        fs::write(layer.join("music/lead.wav"), wav(RATE, &samples))?;
        stage.file("music/lead.wav", if same { wav(RATE, &samples) } else { wav(RATE, &vec![0; samples.len()]) });
        let choices = Selection { active: vec![Choice::files("score")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        stage.library.mount(Arc::new(choices.resolve(stage.folder.path(), None, "sample", settings)?));
        let mut other = Library::new(stage.folder.path().to_owned());
        other.refresh();
        assert_eq!(stage.library.version(), other.version());
        let tune = Tune::new("song".into());
        stage.arrive(&tune);
        assert!(loud(&stage.listen(12)) > 0.05);
        for layered in [false, true] {
            let own = stage.speaker.band.playing.as_ref().unwrap();
            let (id, position) = (own.ids[0], own.plays[0].position());
            std::mem::swap(&mut stage.library, &mut other);
            stage.arrive(&tune);
            let own = stage.speaker.band.playing.as_ref().unwrap();
            assert_eq!(own.ids[0] == id, same);
            if same {
                assert_eq!(own.plays[0].position(), position);
            }
            stage.listen(6);
            let heard = loud(&stage.listen(6));
            assert_eq!(heard > 0.05, same || layered, "level {heard}, layered {layered}");
        }
    }
    Ok(())
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
fn mount_music(stage: &Stage, note: &str) -> Result<()> {
    use crate::mods::{Choice, Selection};
    use std::fs;
    let root = stage.folder.path();
    let folder = root.join("mods/score");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("mod.toml"), "name='score'\nversion='1.0.0'\ngame='sample'")?;
    fs::write(folder.join("notes.txt"), note)?;
    let choices = Selection { active: vec![Choice::files("score")] };
    let settings = crate::Mods { files: true, ..crate::Mods::off() };
    let mut layers = choices.resolve(root, None, "sample", settings)?;
    layers.resolve_texts(root, &stage.library, &[])?;
    stage.library.mount(Arc::new(layers));
    Ok(())
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
#[test]
fn a_text_edit_cannot_skip_the_tune_waiting_for_its_bar() -> Result<()> {
    let play = |edit: bool| -> Result<Vec<Frame>> {
        let mut stage = Stage::new();
        stage.file("assets.toml", "sound=[{files=['music/a.wav','music/b.wav','music/c.wav'],compress=false}]");
        for (name, sample) in [("a", 0), ("b", 12000), ("c", -12000)] {
            stage.file(&format!("music/{name}.wav"), wav(RATE, &vec![sample; RATE as usize * 2]));
            let clock = if name == "a" { "tempo=120\nbeats=2\n" } else { "" };
            stage.file(&format!("music/{name}.toml"), format!("{clock}fade=0.02\nlayers.main.file='{name}.wav'"));
        }
        mount_music(&stage, "before")?;
        stage.arrive(&Tune::new("a".into()));
        stage.listen(36);
        stage.arrive(&Tune::new("b".into()));
        let waiting = stage.speaker.band.playing.as_ref().unwrap().plays[0].clone();
        stage.listen(6);
        let c = Tune::new("c".into());
        stage.arrive(&c);
        stage.listen(3);
        assert_eq!(waiting.position(), Some(0.));
        if edit {
            mount_music(&stage, "after")?;
        }
        stage.arrive(&c);
        let heard = stage.listen(24);
        let attack = heard.iter().position(|frame| frame[0].abs() > 0.05).unwrap();
        assert!(attack.abs_diff(15 * PICTURE) <= 2, "{attack}");
        assert!(heard[attack][0] > 0. && waiting.playing() && waiting.position() != Some(0.));
        // The next ordinary request can now take over from the untimed B.
        stage.arrive(&c);
        assert!(stage.listen(5).last().unwrap()[0] < -0.05);
        Ok(heard)
    };
    let before = play(false)?;
    assert!(before == play(true)?);
    Ok(())
}

#[cfg(all(feature = "mods", not(feature = "packaged")))]
#[test]
fn generated_loops_share_their_frames_across_repeated_text_edits() -> Result<()> {
    let mut stage = Stage::new();
    let add = |stage: &mut Stage| {
        let entity = stage.at(1., 0., 0.);
        stage.world.with(entity, SoundSource::new("hum"));
        stage.listen(2);
        stage.speaker.clips.clip("hum", &stage.library).unwrap()
    };
    let generated = add(&mut stage);
    let first = stage.speaker.going[0].id;
    for i in 1..=4 {
        mount_music(&stage, &format!("note {i}"))?;
        let clip = add(&mut stage);
        assert_eq!(stage.speaker.going.len(), i + 1);
        assert_eq!(stage.speaker.going[0].id, first);
        assert!(std::ptr::eq(generated.frames(), clip.frames()));
    }
    // An actual recording of the same name must still replace the generator.
    std::fs::write(stage.folder.path().join("mods/score/hum.wav"), wav(RATE, &[0; 4096]))?;
    mount_music(&stage, "recording")?;
    let file = add(&mut stage);
    assert!(!std::ptr::eq(generated.frames(), file.frames()));
    stage.listen(20);
    assert!(stage.speaker.going.iter().all(|one| one.id != first));
    assert!(loud(&stage.listen(2)) < 0.001);
    Ok(())
}

/// The new piece begins with a bang on the first beat of the next bar.
#[test]
fn another_piece_begins_with_the_next_bar() {
    let mut stage = Stage::new();
    let bang = |loud: i16| {
        let mut all = vec![0; 48000 * 8];
        all[..40].fill(loud);
        wav(48000, &all)
    };
    stage.file("music/a.wav", bang(20000));
    stage.file("music/b.wav", bang(20000));
    let text = |file: &str| {
        format!(
            "tempo = 100\nbeats = 3\n[layers.all]\nfile = \"{file}\"\n[stingers]\nfound = \"ping.wav\"\n[layers.other]\nfile = \"{file}\"\nheat = [0.5, 1]\n"
        )
    };
    stage.file("music/a.toml", text("a.wav"));
    stage.file("music/b.toml", text("b.wav"));
    stage.file("music/ping.wav", wav(48000, &[20000; 30]));
    let bangs = |heard: &[Frame]| -> Vec<usize> {
        let loud = |i: usize| i == 0 || heard[i - 1][0].abs() < 0.02;
        (0..heard.len()).filter(|i| heard[*i][0].abs() > 0.05 && loud(*i)).collect()
    };
    let a = Tune::new("a".into());
    stage.arrive(&a);
    let mut heard = stage.listen(40);
    // The beat after 0.666 seconds is the third one.
    stage.tune(Some(&a), &["found"]);
    heard.extend(stage.listen(50));
    let b = Tune::new("b".into());
    stage.arrive(&b);
    for _ in 0..100 {
        stage.tune(Some(&b), &[]);
        heard.extend(stage.listen(1));
    }
    // A beat is 0.6 s and a bar 1.8 s.
    let wanted = [0, 28800 * 2, 28800 * 3];
    let found = bangs(&heard);
    assert!(found.len() == 3 && found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 2), "{found:?}, not {wanted:?}");
    // Silence is wanted, and comes.
    stage.tune(None, &[]);
    stage.listen(200);
    assert!(stage.speaker.band.playing.is_none() && loud(&stage.listen(1)) == 0.);
}

#[test]
fn only_the_current_line_uses_the_door_and_can_be_heard() {
    let (mut stage, _, _) = passage(true);
    let who = stage.world.first::<SoundSource>().unwrap().0;
    stage.world.remove::<SoundSource>(who);
    let say = |stage: &mut Stage| {
        stage.tick = stage.tick.next();
        stage.tell(who, "notes.wav", stage.tick.0);
        let cues = stage.speak(stage.tick.0);
        stage.begin(cues);
    };
    say(&mut stage);
    say(&mut stage);
    stage.wanted.speech = 0.;
    // A pair of pictures may arrive before the first audio callback.
    stage.around(|speaker, around, wanted, library, _| speaker.listen(around, wanted, library, 1. / 60.));
    assert_eq!(loud(&stage.listen(1)), 0.);
    assert_eq!(stage.speaker.short.len(), 1);
    assert_eq!(stage.inspect().len(), 1);
    let first = &stage.speaker.short[0];
    let paths = stage.speaker.paths.borrow();
    let route = paths.as_ref().unwrap().get(&first.sound).unwrap().route.unwrap();
    assert_eq!(route.via[0], stage.world.find("hall-door"));
    drop(paths);
    let old = first.play.clone();

    // Replace a queued line between pictures, then revoke it after it reaches the mixer.
    stage.wanted.speech = 1.;
    say(&mut stage);
    say(&mut stage);
    let heard = stage.listen(4).split_off(2 * PICTURE);
    assert!(!old.playing());
    assert!(side(&heard, 0) > side(&heard, 1));
    assert_eq!(stage.speaker.short.len(), 1);
    assert_eq!(stage.inspect().len(), 1);
    let current = stage.speaker.short[0].play.clone();
    stage.world.remove::<SpokenLine>(who);
    stage.speak(stage.tick.0);
    stage.listen(2);
    assert!(!current.playing());
    assert!(stage.inspect().is_empty());
}

#[test]
fn a_said_line_waits_for_the_listener_and_begins_muted_when_requested() {
    let mut stage = Stage::new();
    stage.file("word.wav", wav(RATE, &tone(0.5, 480., 0.2)));
    let who = stage.at(-4., 0., 0.);
    stage.tell(who, "word.wav", 1);
    let cues = stage.speak(1);
    stage.begin(cues);
    assert!(stage.speaker.short.is_empty());
    stage.room.advance(PICTURE);
    stage.wanted.speech = 0.;
    assert_eq!(loud(&stage.listen(2)), 0.);
    stage.wanted.speech = 1.;
    let heard = stage.listen(4).split_off(2 * PICTURE);
    assert!(side(&heard, 0) > 0.01 && side(&heard, 0) > 1.5 * side(&heard, 1));
}

fn first_muted_picture(stage: &mut Stage, master: bool, updates: usize) {
    if master {
        stage.wanted.volume = 0.;
    } else {
        stage.wanted.speech = 0.;
    }
    for _ in 0..updates {
        stage.around(|speaker, around, wanted, library, _| speaker.listen(around, wanted, library, 1. / 60.));
    }
    stage.room.advance(PICTURE);
    assert!(stage.room.frames.iter().all(|frame| *frame == [0.; 2]));
    stage.wanted = Preferences::default();
}

#[test]
fn a_said_line_uses_the_current_mute_even_with_a_previous_listener() {
    for master in [false, true] {
        let mut stage = Stage::new();
        stage.file("word.wav", wav(RATE, &tone(0.5, 480., 0.2)));
        let who = stage.at(-4., 0., 0.);
        stage.listen(1);
        if master {
            stage.wanted.volume = 0.;
        } else {
            stage.wanted.speech = 0.;
        }
        stage.tell(who, "word.wav", 1);
        let cues = stage.speak(1);
        stage.begin(cues);
        // The device can pull before this picture has applied the player's new preferences.
        stage.room.advance(PICTURE);
        assert!(stage.room.frames.iter().all(|frame| *frame == [0.; 2]));
        assert!(stage.listen(2).iter().all(|frame| *frame == [0.; 2]));
        stage.wanted = Preferences::default();
        assert!(loud(&stage.listen(3)[2 * PICTURE..]) > 0.01);
    }
}

#[test]
fn a_said_line_replaces_a_pending_word_even_in_a_full_picture() {
    let mut stage = Stage::new();
    let speakers: Vec<_> = (0..AT_ONCE).map(|_| stage.at(1., 0., 0.)).collect();
    speakers.iter().for_each(|&who| stage.tell(who, "win", 1));
    stage.listen(1);
    let cues = stage.speak(1);
    assert_eq!(cues.len(), AT_ONCE);
    stage.begin(cues);
    stage.tell(speakers[0], "hurt", 2);
    let cues = stage.speak(2);
    stage.begin(cues);
    assert!(stage.speaker.short.is_empty());
    stage.listen(1);
    assert_eq!(stage.speaker.short.len(), AT_ONCE);
    let words = stage.speaker.short.iter().filter(|s| s.sound.by == Some(speakers[0]));
    assert_eq!(words.map(|s| s.sound.name.as_str()).collect::<Vec<_>>(), ["hurt"]);
}

#[test]
fn a_line_that_a_full_queue_refuses_starts_with_the_next_picture_as_far_in_as_it_is() {
    for doors in [false, true] {
        let (mut stage, _, _) = passage(doors);
        let who = stage.world.first::<SoundSource>().unwrap().0;
        stage.world.remove::<SoundSource>(who);
        stage.listen(1);
        stage.tell(who, "notes.wav", 1);
        let cues = stage.speak(1);
        stage.begin(cues);
        assert!((0..10_000).any(|_| stage.speaker.controller.stop(0).is_err()));
        stage.listen(1);
        assert!(stage.speaker.short.is_empty(), "the queue was full, doors {doors}");
        // The state still says that somebody speaks, and gives no second cue.
        assert!(stage.speak(4).is_empty());
        let heard = stage.listen(2);
        assert_eq!(stage.speaker.short.len(), 1, "doors {doors}");
        assert_eq!(stage.speaker.short[0].sound.from, 3. / 60.);
        assert!((stage.speaker.short[0].play.position().unwrap() - 5. / 60.).abs() < 0.002);
        assert!(loud(&heard) > 0.001, "doors {doors}");
        stage.listen(1);
        assert_eq!(stage.speaker.short.len(), 1, "it begins once");
    }
}

#[test]
fn a_crowd_that_speaks_at_once_loses_nobody() {
    let mut stage = Stage::new();
    let many = AT_ONCE + 6;
    let speakers: Vec<_> = (0..many).map(|_| stage.at(1., 0., 0.)).collect();
    speakers.iter().for_each(|&who| stage.tell(who, "win", 1));
    stage.listen(1);
    let mut cues = vec![Cue::plain(Sound::new("click", ()), &stage.library); AT_ONCE];
    cues.extend(stage.speak(1));
    stage.begin(cues);
    stage.listen(1);
    let lines = |stage: &Stage| stage.speaker.short.iter().filter(|one| one.line.is_some()).count();
    assert_eq!(lines(&stage), AT_ONCE, "the work in one picture has a limit");
    stage.speak(2);
    stage.listen(1);
    assert_eq!(lines(&stage), many);
}

#[test]
fn a_line_resumed_in_a_word_is_not_silent_for_as_long_as_its_way() {
    let arrives = |from: f64, after| {
        let mut own = Player { start_seconds: (from > 0.).then_some(from), after, ..Player::default() };
        travel(&mut own, 1.);
        (own.start_seconds, own.after)
    };
    // It takes half a second. After two, the ear is at what was said half a second ago.
    assert_eq!(arrives(2., 0.5), (Some(1.5), 0.));
    assert_eq!(arrives(0.25, 0.5), (None, 0.25));
    assert_eq!(arrives(0., 0.5), (None, 0.5));
    assert_eq!(arrives(2., 0.), (Some(2.), 0.));
}

/// Somebody says a recording of a second and has said it for ten ticks.
fn speaking() -> (Stage, Playback) {
    let mut stage = Stage::new();
    stage.file("word.wav", wav(RATE, &tone(1., 480., 0.2)));
    let who = stage.at(-4., 0., 0.);
    stage.tell(who, "word.wav", 1);
    assert!(loud(&stage.pass(10)) > 0.01);
    let play = stage.speaker.short[0].play.clone();
    (stage, play)
}

/// How many seconds the voice is ahead of the mouth.
fn ahead(stage: &Stage, play: &Playback) -> f64 {
    play.position().unwrap() - stage.tick.0 as f64 / 60.
}

#[test]
fn a_held_game_holds_the_voices_of_lines_and_nothing_else() {
    let (mut stage, play) = speaking();
    stage.file("other.wav", wav(RATE, &tone(1., 480., 0.2)));
    stage.play(Sound::new("other.wav", ()));
    stage.listen(1);
    let other = stage.speaker.short.len();
    stage.speaker.pace(0.);
    stage.listen(2);
    let at = play.position().unwrap();
    stage.listen(70);
    assert_eq!(play.position(), Some(at));
    assert_eq!((other, stage.speaker.short.len()), (1, 1), "the fixed sound has no place to follow");
    // Two single ticks while it is held, and then on.
    stage.pass(2);
    assert_eq!(play.position(), Some(at));
    stage.speaker.pace(1.);
    let heard = stage.pass(4);
    assert!(ahead(&stage, &play).abs() < 0.02, "{}", ahead(&stage, &play));
    assert!(loud(&heard) > 0.01 && stage.speaker.short.len() == 1);
}

#[test]
fn a_line_loaded_while_the_game_is_held_begins_with_the_ticks() {
    let (mut stage, play) = speaking();
    stage.speaker.pace(0.);
    stage.listen(2);
    stage.now.end_lines();
    let cues = stage.speak(stage.tick.0);
    stage.begin(cues);
    assert!(loud(&stage.listen(30)[4 * PICTURE..]) == 0.);
    assert!(!play.playing() && stage.speaker.short.is_empty());
    stage.speaker.pace(1.);
    assert!(loud(&stage.pass(4)) > 0.01);
    let play = stage.speaker.short[0].play.clone();
    assert!(ahead(&stage, &play).abs() < 0.02);
}

#[test]
fn a_paused_voice_whose_line_ends_does_not_come_back() {
    let (mut stage, play) = speaking();
    stage.speaker.pace(0.);
    stage.pass(60);
    assert!(!play.playing() && stage.speaker.short.is_empty());
    stage.speaker.pace(1.);
    assert_eq!(loud(&stage.pass(4)), 0.);
}

#[test]
fn a_long_picture_brings_the_voice_back_to_the_mouth_once() {
    let (mut stage, play) = speaking();
    // Below the limit nothing happens.
    stage.room.advance(6 * PICTURE);
    stage.pass(2);
    assert!(ahead(&stage, &play) > 0.09);
    stage.room.advance(12 * PICTURE);
    stage.pass(2);
    assert!(ahead(&stage, &play).abs() < 0.02, "{}", ahead(&stage, &play));
}

#[test]
fn a_computer_that_is_always_too_slow_does_not_make_the_voice_stutter() {
    let mut stage = Stage::new();
    stage.file("word.wav", wav(RATE, &tone(2., 480., 0.2)));
    let who = stage.at(-4., 0., 0.);
    let last = Spoken { line: "word.wav".into(), began: 1, until: 121 };
    stage.world.insert(who, SpokenLine { last, before: None });
    stage.pass(1);
    let play = stage.speaker.short[0].play.clone();
    let (mut back, mut before) = (0, 0.);
    for _ in 0..50 {
        stage.pass(1);
        stage.listen(1);
        let Some(now) = play.position() else { break };
        back += usize::from(now < before);
        before = now;
    }
    assert_eq!(back, 2, "after 0.15 and after another 0.3 seconds");
}

#[test]
fn slow_motion_slows_the_voice_down_without_a_seek() {
    let (mut stage, play) = speaking();
    stage.speaker.pace(0.5);
    let mut before = play.position().unwrap();
    for _ in 0..40 {
        stage.pass(1);
        stage.listen(1);
        let now = play.position().unwrap();
        assert!((0. ..0.04).contains(&(now - before)), "{before} to {now}");
        before = now;
        assert!(ahead(&stage, &play).abs() < 0.03);
    }
}

#[test]
fn a_line_that_ends_by_itself_keeps_its_last_samples() {
    let (mut stage, play) = speaking();
    // The voice is three pictures behind, as with a way to the ear.
    stage.tick = Tick(stage.tick.0 + 3);
    stage.pass(48);
    assert!(stage.speaker.short[0].line.as_ref().unwrap().line.ended());
    assert!(play.playing());
    let heard = stage.pass(2);
    assert!(play.playing() && loud(&heard[PICTURE..]) > 0.01);
    stage.pass(3);
    assert!(!play.playing() && stage.speaker.short.is_empty());
}

#[test]
fn a_said_line_stays_muted_across_updates_before_the_first_pull() {
    let hear = |master: bool, updates: usize| {
        let mut stage = Stage::new();
        stage.file("word.wav", wav(RATE, &tone(0.5, 480., 0.2)));
        let who = stage.at(-4., 0., 0.);
        stage.tell(who, "word.wav", 1);
        let cues = stage.speak(1);
        stage.begin(cues);
        first_muted_picture(&mut stage, master, updates);
        let frames = stage.listen(3);
        assert!(loud(&frames[2 * PICTURE..]) > 0.01);
        frames
    };
    for master in [false, true] {
        let reference = hear(master, 1);
        assert!(reference == hear(master, 2));
        assert!(reference == hear(master, 4));
    }
}

#[test]
fn a_said_line_that_waits_for_its_picture_starts_at_the_sample_of_the_last_tick() {
    let samples: Vec<i16> = (0..RATE).map(|i| ((i * 73) % 32000) as i16 - 16000).collect();
    let hear = |first, last, pcm: &[i16], mute: Option<bool>| {
        let mut stage = Stage::new();
        stage.file("assets.toml", r#"sound = [{ files = ["word.wav"], compress = false }]"#);
        stage.file("word.wav", wav(RATE, pcm));
        let who = stage.at(4., 0., 0.);
        stage.tell(who, "word.wav", 1);
        let cues = [first, last].map(|tick| stage.speak(tick)).into_iter().flatten().collect();
        stage.begin(cues);
        if let Some(master) = mute {
            first_muted_picture(&mut stage, master, 2);
        }
        stage.listen(2)
    };
    // Tick 32 needs exactly 24,800 samples. Multiplication of 31 / 60 by 48 kHz can round down.
    for mute in [None, Some(false), Some(true)] {
        let expected = hear(1, 1, &samples[31 * PICTURE..], mute);
        assert!(loud(&expected) > 0.01);
        for first in [1, 17, 32] {
            let heard = hear(first, 32, &samples, mute);
            assert!(heard == expected, "begun at tick {first}, mute {mute:?}");
        }
    }
    assert!(hear(60, 62, &samples, None).iter().all(|frame| *frame == [0.; 2]));
}

#[test]
fn loading_a_said_line_twice_stops_only_the_replaced_voice_even_when_the_queue_fills() {
    let mut stage = Stage::new();
    stage.file("word.wav", wav(RATE, &tone(1., 480., 0.2)));
    let who = stage.at(-4., 0., 0.);
    stage.tell(who, "word.wav", 1);
    let sound = Sound { by: Some(who), follows: true, speech: true, ..Sound::new("word.wav", ()) };
    let (cues, _) = stage.now.hear(Some(&stage.world), Tick(1), vec![sound], Asked::default(), &stage.library);
    assert_eq!(cues.len(), 2);
    stage.listen(1);
    stage.begin(cues);
    stage.pass(30);
    let ordinary = stage.speaker.short.iter().find(|one| one.line.is_none()).unwrap().play.clone();
    let mut previous = stage.speaker.short.iter().find(|one| one.line.is_some()).unwrap().play.clone();
    assert!((previous.position().unwrap() - 0.5).abs() < 0.002);
    for _ in 0..2 {
        stage.now.jump(Some(&stage.world));
        stage.now.end_lines();
        let cues = stage.speak(16);
        assert_eq!(cues[0].sound.from, 0.25);
        stage.begin(cues);
        stage.listen(2);
        assert!(!previous.playing() && ordinary.playing());
        assert_eq!(stage.speaker.short.len(), 2);
        previous = stage.speaker.short.iter().find(|one| one.line.is_some()).unwrap().play.clone();
        assert!((previous.position().unwrap() - (0.25 + 2. / 60.)).abs() < 0.002);
    }
    stage.now.end_lines();
    assert!((0..10_000).any(|_| stage.speaker.controller.stop(0).is_err()));
    stage.listen(1);
    assert!(previous.playing());
    stage.listen(2);
    assert!(!previous.playing() && ordinary.playing());
}

#[test]
fn music_makes_room_for_speech() {
    let mut stage = Stage::new();
    stage.file("music.wav", wav(48000, &tone(2., 200., 0.5)));
    stage.file("word.wav", wav(48000, &tone(1.5, 5000., 0.3)));
    let tune = Tune::new("music.wav".into());
    stage.arrive(&tune);
    // Only the music: the part of what is heard that swings with 200 hertz.
    let music = |heard: &[Frame]| {
        let part = |shift: f32| {
            let wave = |i: usize| (i as f32 / 240. * std::f32::consts::TAU + shift).sin();
            heard.iter().enumerate().map(|(i, f)| f[0] * wave(i)).sum::<f32>() / heard.len() as f32 * 2.
        };
        part(0.).hypot(part(std::f32::consts::FRAC_PI_2))
    };
    let before = music(&stage.listen(60));
    stage.play(Sound { speech: true, ..Sound::new("word.wav", ()) });
    stage.listen(40);
    let under = music(&stage.listen(30));
    stage.listen(300);
    let after = music(&stage.listen(60));
    eprintln!("music {before:.4}, under speech {under:.4}, after it {after:.4}");
    assert!(under < before * 0.5 && (after / before - 1.).abs() < 0.02, "{before} {under} {after}");
    // The player wants no music at all.
    stage.wanted.music = 0.;
    stage.listen(60);
    assert_eq!(music(&stage.listen(60)), 0.);
}

#[test]
fn music_of_the_scene_wins_over_that_of_the_code() {
    let stage = Stage::new();
    let mut world = World::new();
    let sky = world.spawn("sky");
    world.with(sky, Music { heat: 0.4, ..Music::new("forest") });
    let mut now = super::super::Now::default();
    let mut ask = |world: &World, music: Option<&Option<String>>, heat| {
        let asked = super::super::Asked { music, heat, stingers: &[] };
        now.hear(Some(world), agentengine_core::Tick(1), Vec::new(), asked, &stage.library);
        now.tune.as_ref().map(|tune| (tune.name.clone(), tune.heat))
    };
    let theme = Some("theme.ogg".to_owned());
    assert_eq!(ask(&world, Some(&theme), Some(0.9)), Some(("forest".into(), 0.4)));
    world.remove::<Music>(sky);
    assert_eq!(ask(&world, None, None), Some(("theme.ogg".into(), 0.9)));
    assert_eq!(ask(&world, Some(&None), None), None);
}
