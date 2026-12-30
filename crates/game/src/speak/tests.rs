use super::*;
use crate::{Game, Play, Start, animation};
use agentengine_reflect::{Component, Reflect, state_hash};
use agentengine_world::Types;
use std::fs;

#[derive(Clone, Default, Reflect, Component)]
struct Speaker;

/// Somebody else who reads to the speaker.
#[derive(Clone, Default, Reflect, Component)]
struct Reader;

/// A speaker that guests build without a prefab.
#[cfg(feature = "multiplayer")]
#[derive(Clone, Default, Reflect, Component)]
struct Crier;

#[cfg(feature = "multiplayer")]
#[derive(Clone, Reflect, Component)]
struct Target(Option<Entity>);

#[derive(Clone, Reflect)]
struct Talk {
    world: World,
}

impl Talk {
    fn actor(&self) -> Entity {
        #[cfg(feature = "multiplayer")]
        if let Some((who, _)) = self.world.first::<Crier>() {
            return who;
        }
        self.world.first::<Speaker>().unwrap().0
    }

    fn saying(&self) -> Option<&Saying> {
        self.world.get::<Face>(figure(&self.world, self.actor()))?.says.as_ref()
    }
}

impl Game for Talk {
    const NAME: &str = "talk";
    type Command = String;
    #[cfg(feature = "mods")]
    fn settings(settings: &mut crate::Settings) {
        settings.mods.files = true;
    }
    fn types(types: &mut Types) {
        types.add::<Speaker>().add::<Reader>();
        #[cfg(feature = "multiplayer")]
        types.add::<Target>().add::<Crier>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let actor = start.spawn(&mut world, "speaker", "speaker", ())?;
        world.insert(actor, Speaker);
        Ok(Self { world })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<String>) {
        let line = step.commands.iter().find(|name| !name.is_empty()).map(String::as_str);
        if let Some(line) = line.or((step.tick == Tick(1)).then_some("hurt")) {
            let actor = self.actor();
            #[cfg(feature = "multiplayer")]
            if let Some(target) = self.world.get_mut::<Target>(actor) {
                target.0 = Some(actor);
            }
            if line == "together" {
                step.sound("coin", ()).from = -1.;
                let separate = step.speech("hurt", ());
                separate.by = Some(actor);
                separate.follows = true;
                step.say(&mut self.world, actor, "hurt");
            } else {
                for line in line.split(" then ") {
                    match line {
                        "child" => {
                            let body = figure(&self.world, actor);
                            step.say(&mut self.world, body, "hurt");
                        }
                        "shared" => {
                            let reader = self.world.first::<Reader>().unwrap().0;
                            step.say(&mut self.world, actor, "win");
                            step.say(&mut self.world, reader, "hurt");
                            self.world.attach(actor, Some(reader)).unwrap();
                        }
                        "body" => {
                            let body = self.world.first::<Animator>().unwrap().0;
                            self.world.attach(body, Some(actor)).unwrap();
                        }
                        "gone" => assert!(self.world.despawn(actor)),
                        "level" => {
                            // The new world gives the same number to somebody else.
                            self.world = World::with_types(self.world.types().clone());
                            let other = self.world.spawn("other");
                            self.world.insert(other, Speaker);
                            assert_eq!(other, actor);
                        }
                        "hush" => step.hush(&mut self.world, actor),
                        line => step.say(&mut self.world, actor, line),
                    }
                }
            }
        }
    }
}

/// A recording as long as `hurt`.
fn word(line: &str, began: u64) -> Spoken {
    Spoken { line: line.into(), began, until: began + 18 }
}

/// The record that a step of this tick leaves, without its sounds.
fn told(play: &mut Play<Talk>, tick: u64, act: impl FnOnce(&mut Step<()>, &mut World)) {
    let mut world = play.game().world.clone();
    let (mut told, mut kept, mut order) = Default::default();
    act(&mut Step::empty(Tick(tick), &[], &mut told, play.host.session.base(), &mut kept, &mut order), &mut world);
    play.game_mut().world = world;
}

/// Somebody who has said nothing before begins a line, which may be in a tick that still comes.
fn put(play: &mut Play<Talk>, who: Entity, line: &str, began: u64) {
    told(play, began, |step, world| {
        world.remove::<SpokenLine>(who);
        step.say(world, who, line);
    });
}

fn folder() -> Result<tempfile::TempDir> {
    let folder = tempfile::tempdir()?;
    let assets = folder.path().join("assets");
    fs::create_dir_all(assets.join("prefabs"))?;
    fs::create_dir_all(assets.join("animations"))?;
    fs::write(
        assets.join("prefabs/speaker.toml"),
        "transform = {}\nanimator = { model = 'mannequin', graph = 'talk' }\n",
    )?;
    fs::write(assets.join("animations/talk.toml"), "[face.bones]\njawOpen = { bone = 'head', turn = [18,0,0] }\n")?;
    fs::write(assets.join("hurt.mouth.toml"), "keys = '0 PP, .1 aa, .2 ou, .3 sil'")?;
    Ok(folder)
}

/// Use an actual posed joint. A saved line alone would not prove that the guest or loader has the keys.
fn head(play: &Play<Talk>) -> agentengine_core::Quat {
    let world = &play.game().world;
    let figures = play.host.session.base().library.figures_of(world);
    let bone = figures.rig("mannequin").unwrap().skeleton.find("head").unwrap();
    figures.pose_at(world, figure(world, play.game().actor()), play.tick().0).unwrap().bones[bone].rotation
}

#[test]
fn a_save_in_a_word_poses_and_resumes_the_same_speaker() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.step(1);
    let closed = head(&play);
    let version = play.game().world.version::<Face>();
    play.step(6);
    assert_eq!(play.game().world.version::<Face>(), version);
    let open = head(&play);
    assert_ne!(open, closed);
    let actor = play.game().actor();
    let world = &play.game().world;
    let figures = play.host.session.base().library.figures_of(world);
    let joint = figures.rig("mannequin").unwrap().skeleton.find("head").unwrap();
    let still = figures.body_pose(world, actor).unwrap().bones[joint].rotation;
    assert_ne!(still, open);
    drop(figures);
    let voice = &play.heard()[0].1;
    assert!(voice.speech && voice.follows && voice.by == Some(actor));
    assert_eq!(voice.from, 0.);
    let save = play.save_bytes();
    let hash = state_hash(play.game());
    play.step(20);
    assert_eq!(play.game().saying(), None);
    let mut restored = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    restored.load_bytes(&save)?;
    assert_eq!(restored.tick(), Tick(7));
    assert_eq!(restored.game().saying(), Some(&Saying { began: 1, line: "hurt".into() }));
    assert_eq!(state_hash(restored.game()), hash);
    assert_eq!(head(&restored), open);
    restored.step(1);
    assert_eq!(restored.sounds(), ["hurt"]);
    let voice = &restored.heard()[0].1;
    assert!(voice.speech && voice.follows && voice.by == Some(actor));
    assert_eq!(voice.from, Tick(6).seconds());
    restored.step(19);
    assert_eq!(head(&restored), head(&play));
    assert_eq!(state_hash(restored.game()), state_hash(play.game()));
    Ok(())
}

#[test]
fn a_recording_beginning_mid_word_enters_once_and_preserves_other_cues() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.step(7);
    let mouth = head(&play);
    play.host.session.record()?;
    play.step(3);
    let recording = play.host.session.finish()?;
    let hash = state_hash(play.game());
    let mut viewer = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let session = &mut viewer.host.session;
    let coin = sound::Cue::plain(Sound::new("coin", ()), &session.base().library);
    session.sounds.push(coin);
    session.play(recording.clone())?;
    let earlier = session.sounds[1].clone();
    let mut broken = recording.clone();
    broken.start.clear();
    assert!(session.play(broken).is_err());
    assert!(earlier.current());
    session.play(recording)?;
    assert!(!earlier.current());
    assert_eq!(session.sounds.len(), 2);
    assert_eq!(session.sounds[1].sound.from, 6. / 60.);
    assert_eq!(head(&viewer), mouth);
    viewer.step(3);
    assert_eq!(viewer.sounds(), ["coin", "hurt"]);
    assert_eq!(state_hash(viewer.game()), hash);
    Ok(())
}

#[test]
fn a_save_and_a_replay_before_the_first_word_wait_for_the_same_tick() -> Result {
    let folder = folder()?;
    let start = || Play::<Talk>::in_folder(folder.path(), 1, None);
    let mut play = start()?;
    play.step(3);
    let actor = play.game().actor();
    put(&mut play, actor, "hurt", 5);
    let saved = play.save_bytes();
    play.load_bytes(&saved)?;
    play.host.session.record()?;
    play.step(1);
    assert!(play.heard().is_empty());
    play.step(7);
    let recording = play.host.session.finish()?;
    let mut viewer = start()?;
    viewer.host.session.play(recording.clone())?;
    viewer.host.session.play(recording)?;
    viewer.step(8);
    for run in [&play, &viewer] {
        assert_eq!(run.sounds(), ["hurt"]);
        let (tick, voice) = &run.heard()[0];
        assert_eq!(*tick, Tick(5));
        assert_eq!(voice.from, 0.);
        assert_eq!(voice.by, Some(actor));
        assert!(voice.follows && voice.speech);
    }
    assert_eq!(head(&play), head(&viewer));
    assert_eq!(state_hash(play.game()), state_hash(viewer.game()));
    // Beginning another line on the due tick replaces the saved one, even with the same recording.
    play.load_bytes(&saved)?;
    play.step(1).send("hurt".into()).step(3);
    assert_eq!(play.sounds(), ["hurt"]);
    assert_eq!(play.heard()[0].0, Tick(5));
    Ok(())
}

#[test]
fn rewinding_a_copy_keeps_the_scheduled_word_and_resumes_a_live_word_once() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.step(3);
    let actor = play.game().actor();
    put(&mut play, actor, "hurt", 5);
    play.load_bytes(&play.save_bytes())?;
    let before = play.copy();
    for run in 0..3 {
        if run > 0 {
            play.back(&before);
        }
        play.step(1);
        assert!(play.heard().is_empty());
        play.step(1);
        assert_eq!(play.sounds(), ["hurt"]);
        assert_eq!(play.heard()[0].0, Tick(5));
        assert_eq!(play.heard()[0].1.from, 0.);
    }
    play.step(6);
    let during = play.copy();
    play.send("together".into()).step(1);
    play.back(&during).back(&during).step(1);
    assert_eq!(play.sounds(), ["hurt"]);
    assert_eq!(play.heard()[0].1.from, 0.1);
    Ok(())
}

#[test]
fn a_line_survives_a_cold_load_while_its_graph_is_gone() -> Result {
    let folder = folder()?;
    fs::write(folder.path().join("assets/prefabs/speaker.toml"), "animator = { model = 'mannequin' }")?;
    let start = || Play::<Talk>::in_folder(folder.path(), 1, None);
    let graph = |play: &mut Play<Talk>, name: &str| {
        let actor = play.game().actor();
        play.game_mut().world.get_mut::<Animator>(actor).unwrap().graph = name.into();
    };
    let mut live = start()?;
    graph(&mut live, "talk");
    live.step(1);
    let closed = head(&live);
    graph(&mut live, "");
    live.step(1);
    let mut loaded = start()?;
    loaded.load_bytes(&live.save_bytes())?;
    assert_eq!(loaded.host.session.sounds[0].sound.from, 1. / 60.);
    for play in [&mut live, &mut loaded] {
        play.step(5);
        assert!(play.game().saying().is_some());
        graph(play, "talk");
        assert_ne!(head(play), closed);
    }
    assert_eq!(state_hash(live.game()), state_hash(loaded.game()));
    assert_eq!(head(&live), head(&loaded));
    Ok(())
}

#[test]
fn a_silent_final_key_does_not_cut_the_recording_short() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    fs::write(assets.join("word.wav"), sound::wav(48000, &[1; 48000]))?;
    fs::write(assets.join("word.mouth.toml"), "keys = '0 aa, .25 sil'")?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("word".into()).step(32);
    assert!(play.game().saying().is_some());
    let save = play.save_bytes();
    play.load_bytes(&save)?;
    assert_eq!(play.host.session.sounds[0].sound.from, 24800. / 48000.);
    play.step(28);
    assert!(play.game().saying().is_some());
    play.step(1);
    assert!(play.game().saying().is_none());
    Ok(())
}

#[test]
fn an_exact_end_never_replays_the_last_millisecond() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    fs::write(assets.join("word.wav"), sound::wav(48000, &[1; 18400]))?;
    fs::write(assets.join("word.mouth.toml"), "keys = '0 aa, .8 sil'")?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("word".into()).step(23);
    assert!(play.game().saying().is_some());
    play.step(1);
    assert!(play.game().saying().is_none());
    // The record is still there, and has come to its exact end.
    assert!(play.game().world.has::<SpokenLine>(play.game().actor()));
    let save = play.save_bytes();
    play.load_bytes(&save)?;
    assert!(play.host.session.sounds.is_empty());
    play.step(1);
    assert!(play.game().saying().is_none());
    Ok(())
}

#[test]
fn an_added_companion_and_a_changed_recording_count_from_the_next_word() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    fs::write(assets.join("word.wav"), sound::wav(16000, &[1; 8000]))?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let library = play.host.session.base().library.clone();
    play.send("word".into()).step(1);
    assert!(play.game().saying().is_none());
    let old = library.version();
    fs::write(assets.join("word.mouth.toml"), "keys = '0 aa'")?;
    library.cook_now();
    library.poll();
    assert_ne!(library.version(), old);
    play.send("word".into()).step(1);
    assert!(play.game().saying().is_some());
    assert_eq!(library.prepare_mouth("word.wav"), Some(30));
    fs::write(assets.join("word.wav"), sound::wav(16000, &[2; 1600]))?;
    library.cook_now();
    library.poll();
    assert_eq!(library.prepare_mouth("word.wav"), Some(6));
    // The length of a line is part of the state from its first tick on.
    play.step(6);
    assert!(play.game().saying().is_some());
    play.send("word".into()).step(6);
    assert!(play.game().saying().is_some());
    play.step(1);
    assert!(play.game().saying().is_none());
    Ok(())
}

#[test]
fn loading_replaces_only_say_even_after_filtering_an_invalid_sound() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("together".into());
    play.host.step();
    let old = play.host.session.sounds.clone();
    assert_eq!(old.len(), 2);
    assert_eq!(old[0].sound, old[1].sound);
    let save = play.save_bytes();
    play.load_bytes(&save)?;
    assert!(!old[0].current() && old[1].current());
    let resumed = play.host.session.sounds[1].clone();
    play.load_bytes(&save)?;
    assert!(!resumed.current());
    assert_eq!(play.host.session.sounds.len(), 2);
    assert!(play.host.session.sounds.iter().all(sound::Cue::current));
    Ok(())
}

#[test]
fn a_line_is_kept_when_too_many_sounds_wait_for_a_listener() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let coin = sound::Cue::plain(Sound::new("coin", ()), &play.host.session.base().library);
    play.host.session.sounds = vec![coin; 256];
    play.host.step();
    assert_eq!(play.host.session.sounds.len(), 257);
    assert_eq!(play.host.session.sounds[256].file, "hurt");
    Ok(())
}

#[test]
fn only_a_successful_restart_releases_the_line_before_reusing_the_speaker() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.host.step();
    let actor = play.game().actor();
    let first = play.host.session.sounds[0].clone();
    let coin = sound::Cue::plain(Sound::new("coin", ()), &play.host.session.base().library);
    play.host.session.sounds.push(coin);
    assert!(play.load_bytes(b"{}").is_err());
    assert!(play.host.session.restart(Some("missing")).is_err());
    assert!(first.current());
    assert_eq!(play.host.session.sounds.len(), 2);
    assert_eq!(play.tick(), Tick(1));
    play.restart()?;
    assert_eq!(play.game().actor(), actor);
    assert!(!first.current());
    assert_eq!(play.host.session.sounds.len(), 1);
    play.step(1);
    assert_eq!(play.sounds(), ["coin", "hurt"]);
    assert_eq!(play.heard()[1].1.by, Some(actor));
    Ok(())
}

#[test]
fn new_and_restored_voices_follow_the_first_change_of_place() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    // Move before the first picture, while the cue is still queued. Do not advance a tick to refresh its place.
    let first_picture = |play: &mut Play<Talk>, tick, x, side: &str| {
        let actor = play.game().actor();
        play.game_mut().world.get_mut::<agentengine_world::Transform>(actor).unwrap().position.x = x;
        let session = &play.host.session;
        assert_eq!(session.tick, Tick(tick));
        assert_eq!(session.sounds.len(), 1);
        let voice = &session.sounds[0].sound;
        assert!(voice.speech && voice.follows && voice.by == Some(actor));
        assert_eq!(voice.from, Tick(tick - 1).seconds());
        let ear = sound::Ear::Space(agentengine_core::Transform3D::IDENTITY);
        let heard = session
            .heard_from(ear, |around| session.now.list(around, session.tick, &session.base().library, [1.; 4], 2));
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert_eq!(heard[0]["side"], side);
    };
    play.host.step();
    first_picture(&mut play, 1, 4., "right");
    play.step(6);
    let saved = play.save_bytes();
    play.load_bytes(&saved)?;
    play.load_bytes(&saved)?; // A second load before the picture must replace the first cue.
    first_picture(&mut play, 7, -4., "left");
    Ok(())
}

#[test]
fn a_figure_without_a_face_still_speaks_and_logs_a_note() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let actor = play.game().actor();
    play.game_mut().world.get_mut::<Animator>(actor).unwrap().graph.clear();
    play.step(1);
    assert_eq!(play.sounds(), ["hurt"]);
    assert!(play.heard()[0].1.speech);
    assert!(play.game().world.get::<Face>(actor).is_none());
    let log = play.log();
    assert!(log.iter().any(|s| s.starts_with("info:") && s.contains("no face") && s.contains("hurt")), "{log:?}");
    assert!(!log.iter().any(|s| s.contains("error") || s.contains("fault")), "{log:?}");
    play.step(6);
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.load_bytes(&play.save_bytes())?;
    assert_eq!(state_hash(loaded.game()), state_hash(play.game()));
    let cues = &loaded.host.session.sounds;
    assert_eq!(cues.len(), 1);
    assert_eq!((cues[0].file.as_str(), cues[0].sound.by, cues[0].sound.from), ("hurt", Some(actor), 0.1));
    assert!(loaded.game().world.get::<Face>(actor).is_none());
    Ok(())
}

#[test]
fn a_recording_without_keys_or_an_animator_leaves_no_state_when_it_ends() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    fs::write(assets.join("prefabs/speaker.toml"), "transform = {}")?;
    fs::write(assets.join("word.wav"), sound::wav(16000, &[1; 8000]))?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let silent = state_hash(play.game());
    play.send("word".into()).step(7);
    let save = play.save_bytes();
    play.load_bytes(&save)?;
    assert_eq!(play.host.session.sounds.len(), 1);
    assert_eq!(play.host.session.sounds[0].sound.from, 0.1);
    play.step(24);
    play.load_bytes(&play.save_bytes())?;
    assert!(play.host.session.sounds.is_empty());
    // Guests can still need the end of the line for a moment.
    play.step(KEPT - 1);
    assert_ne!(state_hash(play.game()), silent);
    play.step(1);
    assert_eq!(state_hash(play.game()), silent);
    Ok(())
}

#[test]
fn a_restored_line_that_ends_before_the_next_picture_is_not_played() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    fs::write(assets.join("word.wav"), sound::wav(48000, &[1; 48000]))?;
    fs::write(assets.join("word.mouth.toml"), "keys = '0 aa'")?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("word".into()).step(60);
    play.load_bytes(&play.save_bytes())?;
    let last = play.host.session.sounds[0].clone();
    assert_eq!(last.sound.from, 59. / 60.);
    play.host.step();
    play.host.step();
    assert!(play.game().saying().is_none());
    assert!(!last.current());
    assert!(play.host.session.sounds.is_empty());
    Ok(())
}

#[test]
fn the_parent_and_its_animated_child_replace_one_another_at_their_own_places() -> Result {
    let folder = folder()?;
    fs::write(
        folder.path().join("assets/prefabs/speaker.toml"),
        "transform = { position = [4,0,0] }\n[parts.body]\ntransform = { position = [1,0,0] }\n\
         animator = { model = 'mannequin', graph = 'talk' }",
    )?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let root = play.game().actor();
    let body = figure(&play.game().world, root);
    assert_ne!(body, root);
    play.host.step();
    let mut a = play.host.session.sounds[0].clone();
    for (command, by, x) in [("child", body, 5.), ("hurt", root, 4.)] {
        play.send(command.into());
        play.host.step();
        assert!(!a.current());
        assert_eq!(play.host.session.sounds.len(), 1);
        a = play.host.session.sounds[0].clone();
        assert_eq!(a.sound.by, Some(by));
        assert_eq!(a.sound.place, crate::Place::At(agentengine_core::Vec3::new(x, 0., 0.)));
        let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        loaded.load_bytes(&play.save_bytes())?;
        assert_eq!(loaded.host.session.sounds.len(), 1);
        assert_eq!(loaded.host.session.sounds[0].sound, a.sound);
    }
    Ok(())
}

#[test]
fn a_speaker_that_gains_an_animated_child_keeps_only_the_new_word_on_load() -> Result {
    let folder = folder()?;
    fs::write(folder.path().join("assets/prefabs/speaker.toml"), "transform = {}")?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let root = play.game().actor();
    play.send("win".into());
    play.host.step();
    let first = play.host.session.sounds[0].clone();
    let world = &mut play.game_mut().world;
    let body = world.spawn("body");
    world.attach(body, Some(root))?;
    world.insert(body, Animator::with_graph("mannequin", "talk"));
    play.send("hurt".into());
    play.host.step();
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.load_bytes(&play.save_bytes())?;
    assert_eq!(loaded.game().saying().unwrap().line, "hurt");
    assert_eq!(loaded.host.session.sounds.len(), 1);
    assert_eq!(loaded.host.session.sounds[0].file, "hurt");
    assert!(!first.current());
    assert_eq!(play.host.session.sounds.len(), 1);
    assert_eq!(speakers(&play.game().world, play.tick()).count(), 1);
    let second = play.host.session.sounds[0].clone();
    // Move the animation back to the root while the child is still attached.
    play.game_mut().world.insert(root, Animator::with_graph("mannequin", "talk"));
    play.send("win".into());
    play.host.step();
    assert!(!second.current());
    assert!(play.game().world.get::<Face>(body).unwrap().says.is_none());
    loaded.load_bytes(&play.save_bytes())?;
    assert_eq!(loaded.host.session.sounds.len(), 1);
    assert_eq!(loaded.host.session.sounds[0].file, "win");
    Ok(())
}

#[test]
fn a_new_body_speaking_for_itself_replaces_the_old_recording_on_the_root() -> Result {
    let folder = folder()?;
    fs::write(folder.path().join("assets/prefabs/speaker.toml"), "transform = {}")?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let root = play.game().actor();
    play.send("win".into());
    play.host.step();
    let first = play.host.session.sounds[0].clone();
    let world = &mut play.game_mut().world;
    let body = world.spawn("body");
    world.attach(body, Some(root))?;
    world.insert(body, Animator::with_graph("mannequin", "talk"));
    play.send("child".into());
    play.host.step();
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.load_bytes(&play.save_bytes())?;
    for listener in [&loaded, &play] {
        assert_eq!(listener.game().saying().unwrap().line, "hurt");
        let cues = &listener.host.session.sounds;
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].file, "hurt");
        assert_eq!(cues[0].sound.by, Some(body));
        assert_eq!(speakers(&listener.game().world, listener.tick()).count(), 1);
    }
    assert!(!first.current());
    // Two animated figures can speak independently, even when attached to each other.
    play.game_mut().world.insert(root, Animator::with_graph("mannequin", "talk"));
    play.send("win".into());
    play.host.step();
    loaded.load_bytes(&play.save_bytes())?;
    for listener in [&loaded, &play] {
        let cues = &listener.host.session.sounds;
        assert_eq!(cues.len(), 2);
        assert!(cues.iter().any(|cue| cue.file == "win" && cue.sound.by == Some(root)));
        assert!(cues.iter().any(|cue| cue.file == "hurt" && cue.sound.by == Some(body)));
    }
    Ok(())
}

#[test]
fn two_speakers_that_come_to_share_a_figure_have_one_voice() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let body = play.game().actor();
    let root = play.game_mut().world.spawn("reader");
    play.send("win".into());
    play.host.step();
    put(&mut play, root, "hurt", 2);
    play.host.step();
    let cues = &play.host.session.sounds;
    assert_eq!(cues.iter().map(|cue| cue.sound.by).collect::<Vec<_>>(), [Some(body), Some(root)]);
    play.game_mut().world.attach(body, Some(root))?;
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.load_bytes(&play.save_bytes())?;
    for play in [&mut play, &mut loaded] {
        play.host.step();
        assert_eq!(play.game().saying().unwrap().line, "hurt");
        let cues = &play.host.session.sounds;
        assert_eq!(cues.len(), 1);
        assert_eq!((cues[0].file.as_str(), cues[0].sound.by), ("hurt", Some(root)));
        // The mouth is free again after the later word, and the earlier one does not come back.
        play.step(20);
        assert!(play.game().saying().is_none());
        assert_eq!(speakers(&play.game().world, play.tick()).count(), 0);
    }
    assert_eq!(state_hash(loaded.game()), state_hash(play.game()));
    Ok(())
}

#[test]
fn two_that_come_to_share_a_figure_in_the_tick_of_their_lines_have_one_voice() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let body = play.game().actor();
    let root = play.game_mut().world.spawn("reader");
    play.game_mut().world.insert(root, Reader);
    play.send("shared".into());
    play.host.step();
    assert_eq!(play.game().world.parent(body), Some(root));
    let cues = &play.host.session.sounds;
    assert_eq!(cues.len(), 1);
    assert_eq!(speakers(&play.game().world, play.tick()).count(), 1);
    Ok(())
}

#[test]
fn a_speaker_that_is_gone_takes_its_voice_along_even_in_the_same_tick() -> Result {
    let folder = folder()?;
    for end in ["gone", "level"] {
        // In the tick of the line.
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        play.send(format!("hurt then {end}"));
        play.host.step();
        assert!(play.host.session.sounds.is_empty(), "{end}");
        // In the middle of the word.
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        play.host.step();
        let voice = play.host.session.sounds[0].clone();
        play.send(end.into());
        play.host.step();
        assert!(!voice.current(), "{end}");
        assert!(play.host.session.sounds.is_empty());
    }
    Ok(())
}

#[test]
fn a_speaker_that_does_not_exist_is_a_fault() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    // The step looks the speaker up before it says the last word.
    play.send("gone then hurt".into());
    play.host.step();
    assert!(play.host.session.sounds.is_empty());
    let log = format!("{:?}", play.host.session.log(Tick(0)));
    assert!(log.contains("nobody says `hurt`") && log.contains("name an entity that is still there"), "{log}");
    Ok(())
}

#[test]
fn a_line_whose_recording_is_gone_after_a_load_tells_so_once() -> Result {
    let folder = folder()?;
    let path = folder.path().join("assets/own.wav");
    fs::write(&path, sound::wav(8000, &[0; 8000]))?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("own".into());
    play.host.step();
    let save = play.save_bytes();
    fs::remove_file(path)?;
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    for _ in 0..2 {
        loaded.load_bytes(&save)?;
        loaded.host.step();
    }
    let log = loaded.host.session.log(Tick(0));
    let told = log.iter().filter(|(_, event)| event.to_string().contains("own.wav")).count();
    assert_eq!(told, 1, "{log:?}");
    Ok(())
}

#[test]
fn a_resumed_line_is_heard_from_where_its_speaker_is() -> Result {
    let folder = folder()?;
    fs::write(
        folder.path().join("assets/prefabs/speaker.toml"),
        "transform = { position = [4,0,0] }\nanimator = { model = 'mannequin', graph = 'talk' }",
    )?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.host.step();
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.host.session.settings.hearing = Some(crate::Hearing { late: true, ..Default::default() });
    loaded.load_bytes(&play.save_bytes())?;
    loaded.host.step();
    let session = &loaded.host.session;
    let ear = sound::Ear::Space(agentengine_core::Transform3D::IDENTITY);
    let heard =
        session.heard_from(ear, |around| session.now.list(around, session.tick, &session.base().library, [1.; 4], 2));
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert_eq!(heard[0]["from"], agentengine_reflect::json!([4., 0., 0.]), "{heard:?}");
    assert_eq!(heard[0]["late"], 0.012);
    Ok(())
}

#[test]
fn a_figure_gained_in_the_middle_of_a_word_moves_its_mouth_without_another_one() -> Result {
    let folder = folder()?;
    fs::write(folder.path().join("assets/prefabs/speaker.toml"), "transform = {}")?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let root = play.game().actor();
    play.host.step();
    let voice = play.host.session.sounds[0].clone();
    let world = &mut play.game_mut().world;
    let body = world.spawn("body");
    world.attach(body, Some(root))?;
    world.insert(body, Animator::with_graph("mannequin", "talk"));
    let closed = head(&play);
    for _ in 0..6 {
        play.host.step();
    }
    assert_eq!(play.game().saying(), Some(&Saying { line: "hurt".into(), began: 1 }));
    assert_ne!(head(&play), closed);
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.load_bytes(&play.save_bytes())?;
    assert_eq!(head(&loaded), head(&play));
    let world = &mut play.game_mut().world;
    world.attach(body, None)?;
    play.host.step();
    assert!(play.game().world.get::<Face>(body).unwrap().says.is_none());
    assert!(voice.current(), "the speaker goes on without the figure");
    assert_eq!(play.host.session.sounds.len(), 1);
    Ok(())
}

#[test]
fn a_save_just_before_another_speaker_takes_the_mouth_leaves_one_voice() -> Result {
    let folder = folder()?;
    fs::write(
        folder.path().join("assets/prefabs/speaker.toml"),
        "transform = {}\n[parts.body]\ntransform = {}\nanimator = { model = 'mannequin', graph = 'talk' }",
    )?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let root = play.game().actor();
    let body = figure(&play.game().world, root);
    play.step(7);
    let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    loaded.load_bytes(&play.save_bytes())?;
    let old = loaded.host.session.sounds[0].clone();
    assert_eq!((old.sound.by, old.sound.from), (Some(root), 0.1));
    for play in [&mut play, &mut loaded] {
        play.send("child".into());
        play.host.step();
        assert_eq!(play.game().saying().unwrap().began, 8);
        let cues = &play.host.session.sounds;
        assert_eq!(cues.len(), 1);
        assert_eq!((cues[0].sound.by, cues[0].sound.from), (Some(body), 0.));
    }
    assert!(!old.current());
    assert_eq!(state_hash(loaded.game()), state_hash(play.game()));
    Ok(())
}

#[test]
fn hush_ends_the_voice_and_closes_the_mouth() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.host.step();
    let first = play.host.session.sounds[0].clone();
    play.send("hush".into());
    play.host.step();
    assert!(!first.current() && play.host.session.sounds.is_empty());
    assert!(play.game().saying().is_none());
    play.load_bytes(&play.save_bytes())?;
    assert!(play.host.session.sounds.is_empty());
    // A line that was replaced or ended in its own tick is never heard.
    play.send("hurt then win".into());
    play.host.step();
    assert_eq!(play.host.session.sounds.len(), 1);
    assert_eq!(play.host.session.sounds[0].file, "win");
    play.send("hurt then hush".into());
    play.host.step();
    assert!(play.host.session.sounds.is_empty() && play.game().saying().is_none());
    Ok(())
}

#[test]
fn a_game_that_draws_its_own_world_still_hears_the_line_at_the_supplied_place() -> Result {
    use agentengine_core::Vec3;
    use agentengine_world::Transform;
    #[derive(Clone, Reflect)]
    struct Drawn {
        scene: World,
        who: Entity,
    }
    impl Game for Drawn {
        const NAME: &str = "drawn";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut scene = start.world();
            let who = scene.spawn("speaker");
            scene.insert(who, Transform::at(Vec3::new(3., 0., 0.)));
            Ok(Self { scene, who })
        }
        fn step(&mut self, step: &mut Step<()>) {
            if step.tick == Tick(1) {
                step.say(&mut self.scene, self.who, "win");
                step.speech("coin", ());
            } else if step.tick == Tick(3) {
                step.say(&mut self.scene, self.who, "hurt");
            }
        }
    }
    let folder = folder()?;
    let mut play = Play::<Drawn>::in_folder(folder.path(), 1, None)?;
    play.host.step();
    assert_eq!(play.host.session.sounds.len(), 2);
    let cue = play.host.session.sounds[0].clone();
    assert_eq!(cue.file, "win");
    assert_eq!(cue.sound.place, crate::Place::At(Vec3::new(3., 0., 0.)));
    assert!(cue.sound.speech && cue.sound.by.is_none(), "nobody else can find the speaker");
    play.host.step();
    assert_eq!(play.host.session.sounds.len(), 2, "it plays once");
    // The engine cannot find this world again. Neither the next line nor a load reaches the voice.
    play.host.step();
    let files = |play: &Play<Drawn>| play.host.session.sounds.iter().map(|cue| cue.file.clone()).collect::<Vec<_>>();
    assert_eq!(files(&play), ["win", "coin", "hurt"]);
    play.load_bytes(&play.save_bytes())?;
    assert_eq!(files(&play), ["win", "coin", "hurt"]);
    Ok(())
}

#[test]
fn speaking_checks_the_emitter_and_the_exact_interval_of_its_recording() -> Result {
    let folder = folder()?;
    let play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let mut world = play.game().world.clone();
    let parent = world.spawn("reader");
    let actor = play.game().actor();
    world.attach(actor, Some(parent))?;
    let (mut told, mut kept, mut order) = Default::default();
    let mut step = Step::empty(Tick(1), &[], &mut told, play.host.session.base(), &mut kept, &mut order);
    assert!(!step.speaking(&world, parent));
    step.say(&mut world, parent, "hurt");
    assert!(step.speaking(&world, parent) && !step.speaking(&world, actor));
    step.tick = Tick(18);
    assert!(step.speaking(&world, parent));
    step.tick = Tick(19);
    assert!(!step.speaking(&world, parent));
    step.say(&mut world, actor, "hurt");
    assert!(step.speaking(&world, actor) && !step.speaking(&world, parent));
    step.tick = Tick(20);
    assert!(step.speaking(&world, actor));
    step.tick = Tick(21);
    step.hush(&mut world, actor);
    assert!(!step.speaking(&world, actor));
    step.animate_speech(&mut world);
    let animator = world.remove::<Animator>(actor).unwrap();
    step.say(&mut world, parent, "win");
    assert!(step.speaking(&world, parent));
    // Gaining a body alone does not finish the parent's recording.
    world.insert(actor, animator);
    assert!(step.speaking(&world, parent) && !step.speaking(&world, actor));
    step.say(&mut world, parent, "hurt");
    step.tick = Tick(1000);
    assert!(!step.speaking(&world, parent));
    Ok(())
}

#[test]
fn a_game_can_keep_its_own_face_component() -> Result {
    #[derive(Clone, Reflect, Component)]
    #[component(name = "face")]
    struct Mask(String);

    let mut types = Types::new();
    animation::types(&mut types);
    types.add::<Mask>();
    let mut world = World::with_types(types);
    let actor = world.spawn("speaker");
    world.insert(actor, Mask("glad".into()));
    world.insert(actor, Animator::with_graph("mannequin", "talk"));
    world.insert(actor, SpokenLine { last: word("hurt", 1), before: None });
    let folder = folder()?;
    let library = Library::new(folder.path().into());
    advance(&mut world, &library, Tick(2));
    assert_eq!(world.get::<Mask>(actor).unwrap().0, "glad");
    assert!(world.get::<Face>(actor).is_none());
    assert!(stays_still(&world, &library, actor, "hurt").unwrap().contains("own `face`"));
    Ok(())
}

#[test]
fn a_silent_mouth_tells_how_to_make_its_file() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    let bytes = sound::wav(16000, &[1; 8000]);
    let hash = agentengine_assets::source_hash(bytes.as_slice())?;
    fs::write(assets.join("word.wav"), &bytes)?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("word".into()).step(1);
    assert_eq!(play.sounds(), ["word.wav"]);
    let log = play.log();
    let hint = "agentengine mouths assets/word.wav --text";
    assert!(log.iter().any(|s| s.starts_with("info:") && s.contains(hint)), "{log:?}");
    // A generated file belongs to the words of its line.
    fs::write(assets.join("word.mouth.toml"), format!("sound = \"{hash}\"\nkeys = \"0 aa, .5 sil\"\n"))?;
    let play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let faults: Vec<_> = play.mistakes().into_iter().filter(|f| f.file.ends_with(".mouth.toml")).collect();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].line == 1 && faults[0].fix.contains(hint), "{faults:?}");
    Ok(())
}

#[test]
fn a_line_with_variants_must_identify_one_take() -> Result {
    let folder = folder()?;
    let voices = folder.path().join("assets/voices");
    fs::create_dir_all(&voices)?;
    fs::write(voices.join("halt.wav"), sound::wav(16000, &[0; 8000]))?;
    for take in ["halt-1", "halt-2"] {
        fs::write(voices.join(format!("{take}.wav")), sound::wav(16000, &[0; 8000]))?;
        fs::write(voices.join(format!("{take}.mouth.toml")), "keys = '0 aa, .5 sil'")?;
    }
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("halt".into()).step(1);
    let log = play.log();
    assert!(log.iter().any(|s| s.contains("variants") && s.contains("halt-1.wav")), "{log:?}");
    assert!(play.sounds().is_empty() && play.game().saying().is_none());
    play.send("halt-2".into()).step(1);
    assert_eq!(play.sounds(), ["voices/halt-2.wav"]);
    assert_eq!(play.game().saying(), Some(&Saying { line: "voices/halt-2.wav".into(), began: 2 }));
    Ok(())
}

#[test]
fn checking_an_unused_line_compares_the_source_and_respects_hand_edits() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    let bytes = sound::wav(16000, &[1; 8000]);
    let hash = agentengine_assets::source_hash(bytes.as_slice())?;
    fs::write(assets.join("word.wav"), &bytes)?;
    let generated = format!(
        "# Remove sound to keep edits made by hand.\nsound = \"{hash}\"\n\
         text = \"A word\"\nlanguage = \"en\"\nscore = 0.914\nkeys = \"0.00 aa 0.85, 0.50 sil\"\n"
    );
    fs::write(assets.join("word.mouth.toml"), generated)?;
    let check = || -> Result<_> {
        let play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        Ok(play.mistakes().into_iter().filter(|f| f.file.ends_with(".mouth.toml")).collect::<Vec<_>>())
    };
    assert_eq!(check()?, []);
    fs::write(assets.join("word.wav"), sound::wav(16000, &[2; 8000]))?;
    let faults = check()?;
    assert_eq!(faults.len(), 1, "{faults:?}");
    let fault = &faults[0];
    assert_eq!((&*fault.file, fault.line), ("assets/word.mouth.toml", 2));
    assert!(
        fault.cause.contains("word.wav") && fault.fix.contains("agentengine mouths") && fault.fix.contains("remove")
    );
    fs::write(assets.join("word.mouth.toml"), "keys = '0 PP, .4 sil'")?;
    assert_eq!(check()?, []);
    fs::write(assets.join("word.mouth.toml"), "keys = '0 bad'")?;
    let broken = check()?;
    assert_eq!(broken.len(), 1);
    assert!(broken[0].cause.contains("bad"));
    fs::write(assets.join("word.mouth.toml"), "# a hand edit\nkeys = ''")?;
    let empty = check()?;
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0].line, 2);
    assert!(empty[0].cause.contains("no keys"));
    fs::rename(assets.join("word.mouth.toml"), assets.join("wrod.mouth.toml"))?;
    let unmatched = check()?;
    assert_eq!(unmatched.len(), 1);
    assert!(unmatched[0].fix.contains("`word`"), "{unmatched:?}");
    Ok(())
}

#[test]
fn same_named_recordings_use_the_keys_in_their_own_folder() -> Result {
    let folder = folder()?;
    for (speaker, keys) in [("left", "0 PP"), ("right", "0 aa")] {
        let voices = folder.path().join("assets").join(speaker);
        fs::create_dir_all(&voices)?;
        fs::write(voices.join("word.wav"), sound::wav(16000, &[1; 3200]))?;
        fs::write(voices.join("word.mouth.toml"), format!("keys = '{keys}'"))?;
    }
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    play.send("left/word".into()).step(1);
    assert_eq!(play.game().saying().unwrap().line, "left/word.wav");
    let closed = head(&play);
    play.send("right/word.wav".into()).step(1);
    assert_eq!(play.game().saying().unwrap().line, "right/word.wav");
    assert_ne!(head(&play), closed);
    play.step(11);
    assert!(play.game().saying().is_some());
    play.step(2);
    assert!(play.game().saying().is_none());
    Ok(())
}

#[test]
fn drafts_replace_the_keys_and_cooked_games_need_no_original_audio() -> Result {
    let folder = folder()?;
    let assets = folder.path().join("assets");
    fs::write(assets.join("word.wav"), sound::wav(16000, &[1; 3200]))?;
    fs::write(assets.join("word.mouth.toml"), "sound = '00000000000000000000000000000000'\nkeys = '0 aa, .2 sil'")?;
    let library = Library::new(folder.path().into());
    let mut world = World::new();
    let actor = world.spawn("actor");
    world.insert(actor, Animator::with_graph("mannequin", "talk"));
    let face = |line: &str| Face { says: Some(Saying { line: line.into(), began: 1 }), ..Face::default() };
    world.insert(actor, face("hurt"));
    let first = || library.figures_of(&world).mouth("hurt").unwrap().keys[0].1;
    assert_eq!(first(), 1);
    assert!(library.figures().mouth("word.wav").is_none(), "unused lines stay cold");
    let audio = library.sound("word.wav")?;
    let weak = std::sync::Arc::downgrade(&audio);
    assert_eq!(library.prepare_mouth("word.wav"), Some(12));
    drop(audio);
    assert!(weak.upgrade().is_none(), "the mouth cache must not retain the recording");
    library.draft("hurt.mouth.toml", Some("keys = '0 aa, .2 sil'".into()));
    library.refresh();
    assert_eq!(first(), 10);
    library.draft("hurt.mouth.toml", None);
    library.refresh();
    assert_eq!(first(), 1);
    assert_eq!(mistakes(&library).len(), 1);
    let cooked = agentengine_assets::Assets::open(folder.path().join(".x/assets"))?;
    let packed = Library::from_origin(folder.path().join("absent"), crate::library::Origin::Cooked(Some(cooked)));
    assert_eq!(mistakes(&packed), []);
    world.insert(actor, face("word.wav"));
    assert!(packed.figures_of(&world).mouth("word.wav").is_some());
    Ok(())
}

#[cfg(feature = "mods")]
mod mods {
    use super::*;
    use crate::mods::{Choice, Selection};
    use std::path::{Path, PathBuf};

    fn install(root: &Path, name: &str) -> Result<PathBuf> {
        let folder = root.join("mods").join(name);
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("mod.toml"), format!("name = '{name}'\nversion = '1.0.0'\ngame = 'talk'"))?;
        Ok(folder)
    }

    fn open(root: &Path, names: &[&str]) -> Result<Play<Talk>> {
        Play::with_mods(root, 1, None, &Selection { active: names.iter().map(|name| Choice::files(*name)).collect() })
    }

    /// The first tick without the line.
    fn end(play: &mut Play<Talk>) -> u64 {
        while play.game().saying().is_some() {
            play.step(1);
        }
        play.tick().0
    }

    #[test]
    fn a_line_that_a_mod_replaces_ends_with_the_recording_of_the_mod() -> Result {
        let folder = folder()?;
        let root = folder.path();
        fs::write(root.join("assets/word.wav"), sound::wav(16000, &[1; 8000]))?;
        fs::write(root.join("assets/word.mouth.toml"), "keys = '0 aa, .4 sil'")?;
        let long = install(root, "long")?;
        fs::write(long.join("word.wav"), sound::wav(16000, &[2; 16000]))?;
        for (names, last) in [(&[][..], 31), (&["long"], 61)] {
            let mut play = open(root, names)?;
            play.host.session.record()?;
            play.send("word".into()).step(20);
            let save = play.save_bytes();
            assert_eq!(end(&mut play), last);
            let replay = play.host.session.finish()?;

            let mut loaded = open(root, names)?;
            loaded.load_bytes(&save)?;
            assert_eq!(end(&mut loaded), last);
            assert_eq!(state_hash(loaded.game()), state_hash(play.game()));

            let mut again = open(root, names)?;
            again.host.session.play(replay)?;
            again.step(1);
            assert_eq!(end(&mut again), last);
            assert_eq!(state_hash(again.game()), state_hash(play.game()));
        }
        Ok(())
    }

    #[test]
    fn an_edited_recording_of_a_mod_counts_from_the_next_word_for_every_library() -> Result {
        let folder = folder()?;
        let long = install(folder.path(), "long")?;
        fs::write(long.join("word.wav"), sound::wav(16000, &[2; 16000]))?;
        fs::write(long.join("word.mouth.toml"), "keys = '0 aa'")?;
        let mut play = open(folder.path(), &["long"])?;
        let own = play.host.session.base().library.clone();
        let worker = Library::with(own.common());
        let first = |library: &Library| {
            let end = library.prepare_mouth("word.wav");
            (end, library.figures().mouth("word.wav").unwrap().keys[0].1)
        };
        assert_eq!((first(&own), first(&worker)), ((Some(60), 10), (Some(60), 10)));
        fs::write(long.join("word.wav"), sound::wav(16000, &[2; 1600]))?;
        fs::write(long.join("word.mouth.toml"), "keys = '0 PP, .05 sil'")?;
        assert_eq!(play.host.reload(), []);
        // Nobody has asked the other one for its version.
        assert_eq!((first(&worker), first(&own)), ((Some(6), 1), (Some(6), 1)));
        Ok(())
    }

    #[test]
    fn a_mouth_is_compared_with_the_recording_that_is_played() -> Result {
        let folder = folder()?;
        let root = folder.path();
        let mouth = |bytes: &[u8]| -> Result<String> {
            let hash = agentengine_assets::source_hash(bytes)?;
            Ok(format!("sound = '{hash}'\ntext = 'A word'\nkeys = '0 aa, .2 sil'"))
        };
        let (stock, other) = (sound::wav(16000, &[1; 8000]), sound::wav(16000, &[2; 8000]));
        fs::write(root.join("assets/word.wav"), &stock)?;
        fs::write(root.join("assets/word.mouth.toml"), mouth(&stock)?)?;
        let voice = install(root, "voice")?;
        fs::write(voice.join("word.wav"), &other)?;
        fs::write(install(root, "quiet")?.join("more.wav"), &other)?;
        // Another ending does not make it another line.
        let song = include_bytes!("../../../audio/fixtures/high.ogg");
        fs::write(install(root, "song")?.join("word.ogg"), song)?;
        let told = |names: &[&str]| -> Result<Vec<Fault>> {
            let play = open(root, names)?;
            let (mut all, warnings) = crate::absent::mistakes(play.host.session.base());
            all.retain(|fault| fault.file.ends_with(ENDING));
            assert_eq!(all, [], "a mod does not make the files of the game wrong");
            Ok(warnings.into_iter().filter(|fault| fault.file.ends_with(ENDING)).collect())
        };
        assert_eq!(told(&[])?, []);
        assert_eq!(told(&["quiet"])?, []);
        for name in ["voice", "song"] {
            let faults = told(&["quiet", name])?;
            assert_eq!(faults.len(), 1, "{faults:?}");
            assert!(faults[0].cause.contains(&format!("the mod `{name}` replaces `word.")), "{faults:?}");
        }
        fs::write(voice.join("word.mouth.toml"), mouth(&other)?)?;
        assert_eq!(told(&["voice"])?, []);

        // The author of the mod has to hear of a mouth that is older than the recording beside it.
        fs::write(voice.join("word.mouth.toml"), mouth(&stock)?)?;
        let faults = mistakes(&open(root, &["voice"])?.host.session.base().library);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!((&*faults[0].file, faults[0].line), ("mods/voice/word.mouth.toml", 1));
        assert!(faults[0].fix.contains("agentengine mouths mods/voice/word.wav"), "{faults:?}");
        // Nobody has the source of a pack.
        fs::create_dir(root.join("out"))?;
        crate::mods::pack(&voice, &root.join("out/voice.mod"))?;
        fs::remove_dir_all(&voice)?;
        fs::rename(root.join("out/voice.mod"), root.join("mods/voice.mod"))?;
        assert_eq!(mistakes(&open(root, &["voice"])?.host.session.base().library), []);
        Ok(())
    }

    #[test]
    fn a_mod_with_a_broken_mouth_or_table_of_surfaces_is_refused() -> Result {
        let folder = folder()?;
        let bad = install(folder.path(), "bad")?;
        fs::create_dir(bad.join("acoustics"))?;
        let many = format!("keys = '{}'", vec!["0 aa"; 65_537].join(","));
        for (file, text) in [
            ("word.mouth.toml", "keys = '0 aa, nan sil'"),
            ("word.mouth.toml", "keys = '0 aa, inf sil'"),
            ("word.mouth.toml", "keys = '1 aa, .5 sil'"),
            ("word.mouth.toml", "keys = ''"),
            ("word.mouth.toml", &many),
            ("word.mouth.toml", &format!("# {}\nkeys = '0 aa'", "x".repeat(1 << 20))),
            ("acoustics/absorption.toml", "stone = [0, 0, 0, 2]"),
        ] {
            fs::write(bad.join(file), text)?;
            let fault = open(folder.path(), &["bad"]).err().expect(file);
            assert_eq!(fault.file, format!("mods/bad/{file}"), "{fault}");
            assert!(!fault.fix.is_empty(), "{fault}");
            fs::remove_file(bad.join(file))?;
        }
        open(folder.path(), &["bad"]).map(drop)
    }
}

#[cfg(feature = "multiplayer")]
mod guests {
    use super::*;
    use crate::Controls;
    use crate::net::{Multiplayer, NetPlay, Network, PeerId, Plan};

    impl Multiplayer for Talk {
        type Input = ();
        type View = ();
        fn network(plan: &mut Plan<Self>) {
            // In the failed-install test a field after speech deliberately drops its reference.
            plan.prefab::<Speaker>("speaker").speech().reference::<Target>(|target| target.0, |_| Target(None));
            plan.entity::<Crier>().speech();
            plan.request::<u8>(
                |_, _, n| Ok(["hurt", "child", "hush", "win then child", "body"][usize::from(n)].into()),
            );
        }
        fn input(&self, _: PeerId, _: &Controls) {}
        fn command(_: PeerId, _: ()) -> String {
            String::new()
        }
        fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
            let mut world = start.world();
            world.spawn("local");
            Ok(Self { world })
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
    }

    #[test]
    fn a_failed_install_never_requests_a_voice() -> Result {
        let folder = folder()?;
        let mut host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let actor = host.game().actor();
        host.game_mut().world.insert(actor, Target(None));
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        let Err(fault) = room.step(1) else { panic!("the target should not survive the round trip") };
        assert!(fault.cause.contains("field target"), "{fault}");
        let guest = room.peer(2)?;
        assert!(guest.game().saying().is_none());
        assert!(guest.host.session.sounds.is_empty());
        Ok(())
    }

    #[test]
    fn a_guest_and_a_late_joiner_pose_the_line_then_see_it_end() -> Result {
        let folder = folder()?;
        fs::write(
            folder.path().join("assets/prefabs/speaker.toml"),
            "transform = { position = [4,0,0] }\nsound = { file = 'coin', repeat = false }\n\
             [parts.body]\ntransform = { position = [1,0,0] }\nanimator = { model = 'mannequin', graph = 'talk' }",
        )?;
        let host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        room.step(8)?;
        let late = room.join(Network::default())?;
        let host = room.peer(1)?;
        assert!(host.game().saying().is_some());
        for id in [2, late] {
            let guest = room.peer(id)?;
            assert_ne!(guest.game().actor(), host.game().actor());
            assert_eq!(guest.game().saying(), host.game().saying());
            assert_eq!(head(guest), head(host));
            let root = guest.game().actor();
            let actor = figure(&guest.game().world, root);
            assert_ne!(actor, root);
            let sounds = &guest.host.session.sounds;
            assert_eq!(sounds.len(), 1, "no unrelated short source or repeated line");
            let voice = &sounds[0].sound;
            assert_eq!(voice.name, "hurt");
            assert_eq!(voice.by, Some(root));
            assert_eq!(voice.place, crate::Place::At(agentengine_core::Vec3::new(4., 0., 0.)));
            assert!(voice.follows && voice.speech);
            assert_eq!(voice.from, if id == late { 7. / 60. } else { 0. });
        }
        room.step(13)?;
        for id in [1, 2, late] {
            let guest = room.peer(id)?;
            assert_eq!(guest.game().saying(), None);
        }
        room.check()?;
        Ok(())
    }

    /// The guest knows the speaker, but for some ticks there is no space for what it says.
    #[test]
    fn a_line_that_waits_starts_where_it_is_by_then_and_not_at_all_when_it_is_over() -> Result {
        let folder = folder()?;
        let host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        let silent = |room: &NetPlay<Talk>| -> Result<bool> { Ok(room.peer(2)?.host.session.sounds.is_empty()) };
        room.narrow(2, Some((0, 0)))?.step(5)?;
        assert!(room.peer(1)?.game().saying().is_some() && silent(&room)?);
        room.narrow(2, None)?.step(1)?;
        let sounds = &room.peer(2)?.host.session.sounds;
        assert_eq!(sounds.len(), 1);
        assert_eq!(sounds[0].sound.from, 5. / 60.);
        room.step(40)?;
        assert!(room.peer(1)?.game().saying().is_none() && silent(&room)?);

        room.narrow(2, Some((0, 0)))?.request(1, 0u8)?;
        room.step(2)?;
        assert!(room.peer(1)?.game().saying().is_some());
        for _ in 0..60 {
            room.step(1)?;
            assert!(silent(&room)?);
        }
        room.narrow(2, None)?;
        for _ in 0..10 {
            room.step(1)?;
            assert!(silent(&room)?);
        }
        assert_eq!(room.stats(2)?.waiting_roots, 0);
        room.check()
    }

    #[test]
    fn speech_without_an_animator_reaches_a_guest_and_a_late_joiner() -> Result {
        let folder = folder()?;
        fs::write(folder.path().join("assets/prefabs/speaker.toml"), "transform = {}")?;
        let host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        room.step(7)?;
        let late = room.join(Network::default())?;
        for id in [2, late] {
            let guest = room.peer(id)?;
            assert!(guest.game().world.first::<Face>().is_none());
            let cues = &guest.host.session.sounds;
            assert_eq!(cues.len(), 1);
            assert_eq!(cues[0].sound.by, Some(guest.game().actor()));
            assert_eq!(cues[0].sound.name, "hurt");
            assert_eq!(cues[0].sound.from, if id == late { 0.1 } else { 0. });
        }
        room.step(15)?;
        for id in [2, late] {
            let guest = room.peer(id)?;
            assert!(guest.host.session.sounds.is_empty());
            assert_eq!(speakers(&guest.game().world, guest.tick()).count(), 0);
        }
        room.check()?;
        Ok(())
    }

    #[test]
    fn a_guest_without_the_animated_child_hears_it_and_keeps_the_session() -> Result {
        bare(false)?;
        bare(true)
    }

    /// The root of a guest is that of a prefab without the child, or an empty entity of `plan.entity`.
    fn bare(empty: bool) -> Result {
        let folder = folder()?;
        fs::write(folder.path().join("assets/prefabs/speaker.toml"), "transform = {}")?;
        let mut host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let root = host.game().actor();
        let world = &mut host.game_mut().world;
        let body = world.spawn("body");
        world.attach(body, Some(root))?;
        world.insert(body, Animator::with_graph("mannequin", "talk"));
        if empty {
            world.remove::<Speaker>(root);
            world.insert(root, Crier);
        }
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        let heard = |room: &NetPlay<Talk>, id, began: u64, first: u64| -> Result {
            let guest = room.peer(id)?;
            assert!(guest.game().world.first::<Face>().is_none());
            let cues = &guest.host.session.sounds;
            assert_eq!(cues.len(), 1, "player {id}");
            assert_eq!((cues[0].file.as_str(), cues[0].sound.by), ("hurt", Some(guest.game().actor())));
            assert_eq!(cues[0].sound.from, (first - began) as f64 / 60.);
            Ok(())
        };
        room.step(5)?;
        assert!(room.peer(1)?.game().saying().is_some());
        let late = room.join(Network::default())?;
        heard(&room, 2, 1, 1)?;
        heard(&room, late, 1, 5)?;
        // Now the child speaks for itself. The guest still has only the root to hear it from.
        room.request(1, 1u8)?;
        room.step(1)?;
        assert_eq!(room.peer(1)?.game().world.get::<SpokenLine>(body).unwrap().last.began, 6);
        let later = room.join(Network::default())?;
        room.step(3)?;
        for id in [2, late, later] {
            heard(&room, id, 6, 6)?;
        }
        room.request(1, 1u8)?;
        room.step(1)?;
        room.step(18 + KEPT + 5)?;
        for id in [2, late, later] {
            let guest = room.peer(id)?;
            assert!(guest.host.session.sounds.is_empty());
            assert!(guest.game().world.first::<SpokenLine>().is_none());
        }
        // The session goes on with another word.
        room.request(1, 0u8)?;
        room.step(4)?;
        let began = room.tick().0 - 3;
        for id in [2, late, later] {
            heard(&room, id, began, began)?;
        }
        room.check()?;
        Ok(())
    }

    /// A root without a figure, and a body with one that nobody has attached yet.
    fn apart(folder: &tempfile::TempDir) -> Result<(Play<Talk>, Entity, Entity)> {
        fs::write(folder.path().join("assets/prefabs/speaker.toml"), "transform = {}")?;
        let mut host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let root = host.game().actor();
        let body = host.game_mut().world.spawn("body");
        host.game_mut().world.insert(body, Animator::with_graph("mannequin", "talk"));
        Ok((host, root, body))
    }

    #[test]
    fn a_guest_hears_the_child_when_both_speak_in_one_tick() -> Result {
        let folder = folder()?;
        let (mut host, root, body) = apart(&folder)?;
        host.game_mut().world.attach(body, Some(root))?;
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        room.step(30)?;
        room.request(1, 3u8)?;
        room.step(3)?;
        let late = room.join(Network::default())?;
        for id in [2, late] {
            let cues = &room.peer(id)?.host.session.sounds;
            assert_eq!(cues.iter().map(|cue| cue.file.as_str()).collect::<Vec<_>>(), ["hurt"], "player {id}");
            assert_eq!(cues[0].sound.from, if id == late { 2. / 60. } else { 0. });
        }
        Ok(())
    }

    #[test]
    fn a_guest_hears_a_body_that_joins_a_root_whose_later_line_is_over() -> Result {
        let folder = folder()?;
        let (mut host, root, body) = apart(&folder)?;
        // The root says a short word in the first tick, after the body has begun a long one.
        put(&mut host, body, "win", 0);
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        room.step(24)?;
        assert!(room.peer(2)?.host.session.sounds.is_empty());
        let host = room.peer(1)?;
        let own = |who| host.game().world.get::<SpokenLine>(who).unwrap();
        assert!(own(root).last.began > own(body).last.began);
        assert!(own(root).at(host.tick()).is_none() && own(body).at(host.tick()).is_some());
        room.request(1, 4u8)?;
        room.step(1)?;
        let guest = room.peer(2)?;
        let cues = &guest.host.session.sounds;
        assert_eq!(cues.iter().map(|cue| cue.file.as_str()).collect::<Vec<_>>(), ["win"]);
        assert_eq!((cues[0].sound.by, cues[0].sound.from), (Some(guest.game().actor()), 25. / 60.));
        Ok(())
    }

    #[test]
    fn a_guest_far_away_says_at_each_tick_what_the_host_has_said() -> Result {
        let folder = folder()?;
        let host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let mut far = Network::rtt(120);
        far.to_guest.jitter_ms = 25;
        far.to_host.jitter_ms = 25;
        let mut room = NetPlay::from_play(host, 2, far)?;
        let (mut said, mut compared, mut exact) = (BTreeMap::new(), 0, 0);
        let mut words = std::collections::BTreeSet::new();
        for round in 0..90 {
            // A new line takes the place of one that has gone on for 7 ticks, and a hush that of the third.
            match round {
                20 | 27 | 34 => drop(room.request(1, 0u8)?),
                43 => drop(room.request(1, 2u8)?),
                _ => {}
            }
            room.step(1)?;
            let host = room.peer(1)?;
            said.insert(host.tick(), host.game().saying().cloned());
            let guest = room.peer(2)?;
            if guest.game().world.first::<Speaker>().is_none() || guest.tick() < Tick(20) {
                continue;
            }
            assert!(guest.tick() < room.tick(), "the guest shows an earlier tick");
            // The record can come up to 3 ticks after the picture that needs it, but it never changes one before.
            let saying = guest.game().saying().cloned();
            let late = (0..=3).find(|&late| said.get(&Tick(guest.tick().0 - late)) == Some(&saying));
            assert!(late.is_some(), "{:?}: {saying:?} and not {:?}", guest.tick(), said[&guest.tick()]);
            exact += usize::from(late == Some(0));
            // Nobody has listened, so the queue holds the one voice that goes on.
            let voices = guest.host.session.sounds.iter().filter(|cue| cue.current()).count();
            assert_eq!(voices, usize::from(saying.is_some()), "{:?}", guest.tick());
            words.extend(saying.map(|saying| saying.began));
            compared += 1;
        }
        assert!(exact > 40 && compared - exact <= 3 && words.len() == 3, "{exact} of {compared} ticks, {words:?}");
        room.check()?;
        Ok(())
    }

    #[test]
    fn hush_reaches_a_guest_and_a_late_joiner() -> Result {
        let folder = folder()?;
        let host = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let mut room = NetPlay::from_play(host, 2, Network::default())?;
        room.step(4)?;
        let voice = room.peer(2)?.host.session.sounds[0].clone();
        assert!(voice.current());
        room.request(1, 2u8)?;
        room.step(1)?;
        for id in [1, 2] {
            assert!(room.peer(id)?.game().saying().is_none());
        }
        assert!(!voice.current());
        assert!(room.peer(2)?.host.session.sounds.is_empty());
        let late = room.join(Network::default())?;
        assert!(room.peer(late)?.host.session.sounds.is_empty());
        room.check()?;
        Ok(())
    }

    /// What a guest has installed after the host has said this.
    fn receive(play: &mut Play<Talk>, tick: u64, line: Option<&str>) {
        let root = play.game().actor();
        told(play, tick, |step, world| match line {
            Some(line) => step.say(world, root, line),
            None => step.hush(world, root),
        });
    }

    #[test]
    fn an_early_replacement_keeps_the_first_mouth_until_the_next_word() -> Result {
        let folder = folder()?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        receive(&mut play, 1, Some("hurt"));
        play.host.session.presented(Tick(9));
        let open = head(&play);
        let previous = play.host.session.sounds.pop().unwrap();
        receive(&mut play, 12, Some("hurt"));
        receive(&mut play, 12, Some("hurt"));
        play.host.session.presented(Tick(9));
        assert_eq!(head(&play), open);
        assert!(previous.current() && play.host.session.sounds.is_empty());
        let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let saved = play.save_bytes();
        loaded.load_bytes(&saved)?;
        assert_eq!(head(&loaded), open);
        assert_eq!(loaded.host.session.sounds.pop().unwrap().sound.from, 8. / 60.);
        play.host.session.presented(Tick(11));
        loaded.step(2);
        assert_eq!(head(&play), open);
        assert_eq!(head(&loaded), open);
        play.host.session.presented(Tick(12));
        let next = play.host.session.sounds.pop().unwrap();
        loaded.step(1);
        assert_ne!(head(&play), open);
        assert_eq!(head(&loaded), head(&play));
        assert!(!previous.current() && next.current());
        assert_eq!(next.sound.from, 0.);
        assert_eq!(loaded.sounds(), ["hurt"]);
        assert_eq!(loaded.heard()[0].0, Tick(12));
        // The same three ticks without a picture must discard the old queued cue.
        loaded.load_bytes(&saved)?;
        let first = loaded.host.session.sounds[0].clone();
        for _ in 0..3 {
            loaded.host.step();
        }
        assert!(!first.current());
        assert_eq!(loaded.host.session.sounds.len(), 1);
        assert_eq!(loaded.host.session.sounds[0].sound.from, 0.);
        receive(&mut play, 12, Some("hurt"));
        play.host.session.presented(Tick(13));
        assert!(next.current() && play.host.session.sounds.is_empty());
        receive(&mut play, 35, Some("hurt"));
        play.host.session.presented(Tick(31));
        assert!(play.game().saying().is_none() && !next.current());
        play.host.session.presented(Tick(35));
        assert_eq!(play.game().saying().unwrap().began, 35);
        assert_eq!(play.host.session.sounds.len(), 1);
        Ok(())
    }

    fn end_of_word(end: u64, early: bool) -> Result {
        let folder = folder()?;
        fs::write(folder.path().join("assets/hurt.mouth.toml"), "keys = '0 aa'")?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let neutral = head(&play);
        receive(&mut play, 1, Some("hurt"));
        play.host.session.presented(Tick(end - 2));
        let voice = play.host.session.sounds.pop().unwrap();
        let speaking = head(&play);
        assert_ne!(speaking, neutral);
        if early {
            receive(&mut play, end, None);
        }
        play.host.session.presented(Tick(end - 1));
        assert_eq!(head(&play), speaking);
        assert!(voice.current());
        if early {
            let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
            loaded.load_bytes(&play.save_bytes())?;
            assert_eq!(head(&loaded), speaking);
            let queued = loaded.host.session.sounds[0].clone();
            assert_eq!(queued.sound.from, (end - 2) as f64 / 60.);
            loaded.host.step();
            assert_eq!(head(&loaded), neutral);
            assert!(!queued.current() && loaded.host.session.sounds.is_empty());
        }
        play.host.session.presented(Tick(end));
        assert_eq!(head(&play), neutral);
        assert!(play.game().saying().is_none());
        assert!(!voice.current());
        receive(&mut play, end, None);
        play.host.session.presented(Tick(end));
        assert_eq!(head(&play), neutral);
        assert!(play.host.session.sounds.is_empty());
        Ok(())
    }

    #[test]
    fn an_early_clear_keeps_the_last_spoken_tick() -> Result {
        end_of_word(19, true)?;
        // An explicit early stop also has to keep its tick through a save.
        end_of_word(12, true)
    }

    #[test]
    fn a_late_clear_cannot_hold_the_last_shape_past_the_recording() -> Result {
        end_of_word(19, false)
    }

    #[test]
    fn a_guest_and_a_save_keep_the_gap_between_two_early_stops() -> Result {
        let folder = folder()?;
        fs::write(folder.path().join("assets/hurt.mouth.toml"), "keys = '0 aa'")?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let neutral = head(&play);
        receive(&mut play, 1, Some("hurt"));
        play.host.session.presented(Tick(10));
        let first = play.host.session.sounds[0].clone();
        receive(&mut play, 12, None);
        receive(&mut play, 15, Some("hurt"));
        receive(&mut play, 17, None);
        play.host.session.presented(Tick(11));
        assert!(first.current());
        let mut loaded = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        loaded.load_bytes(&play.save_bytes())?;
        for tick in 12..=17 {
            play.host.session.presented(Tick(tick));
            loaded.host.step();
            assert!(!first.current());
            let speaks = (15..17).contains(&tick);
            for listener in [&play, &loaded] {
                assert_eq!(head(listener) != neutral, speaks, "tick {tick}");
                assert_eq!(listener.host.session.sounds.len(), usize::from(speaks), "tick {tick}");
                if speaks {
                    assert_eq!(listener.game().saying().unwrap().began, 15);
                    assert_eq!(listener.host.session.sounds[0].sound.from, 0.);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn only_the_latest_installed_line_plays_once_even_on_late_or_repeated_presentation() -> Result {
        let folder = folder()?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let root = play.game().actor();
        let installed = |play: &mut Play<Talk>, began| {
            super::put(play, root, "hurt", began);
        };
        installed(&mut play, 1);
        installed(&mut play, 4);
        play.host.session.presented(Tick(3));
        assert!(play.host.session.sounds.is_empty());
        let before_start = play.save_bytes();
        play.load_bytes(&before_start)?;
        play.host.session.presented(Tick(3));
        assert!(play.host.session.sounds.is_empty());
        play.host.session.presented(Tick(9));
        assert_eq!(play.host.session.sounds.len(), 1);
        let first = play.host.session.sounds.pop().unwrap();
        assert_eq!(first.sound.from, 5. / 60.);
        installed(&mut play, 4);
        play.host.session.presented(Tick(9));
        play.host.session.presented(Tick(10));
        assert!(play.host.session.sounds.is_empty() && first.current());
        installed(&mut play, 11);
        play.host.session.presented(Tick(11));
        assert!(!first.current());
        let save = play.save_bytes();
        play.load_bytes(&save)?;
        installed(&mut play, 11);
        play.host.session.presented(Tick(11));
        assert_eq!(play.host.session.sounds.len(), 1);
        let resumed = play.host.session.sounds.pop().unwrap();
        installed(&mut play, 12);
        play.host.session.presented(Tick(30));
        assert!(!resumed.current() && play.host.session.sounds.is_empty());
        installed(&mut play, 31);
        play.host.session.presented(Tick(31));
        let removed = play.host.session.sounds.pop().unwrap();
        play.game_mut().world.despawn(root);
        let replacement = play.game_mut().world.spawn("replacement");
        assert_ne!(root, replacement);
        play.host.session.presented(Tick(31));
        assert!(!removed.current() && play.host.session.sounds.is_empty());
        // A replacement can arrive while the saved line is still waiting for its start.
        play.load_bytes(&before_start)?;
        installed(&mut play, 8);
        play.host.session.presented(Tick(4));
        assert!(play.host.session.sounds.is_empty());
        play.host.session.presented(Tick(8));
        assert_eq!(play.host.session.sounds.len(), 1);
        assert_eq!(play.host.session.sounds[0].sound.from, 0.);
        play.load_bytes(&before_start)?;
        play.host.session.presented(Tick(30));
        assert!(play.host.session.sounds.is_empty(), "the whole recording has already elapsed");
        Ok(())
    }

    #[test]
    fn a_record_crosses_whole_or_not_at_all_and_keeps_a_local_expression() -> Result {
        for before in [None, Some(word("wait.wav", 2))] {
            let own = SpokenLine { last: word("voice.wav", 9), before };
            let mut bytes = Vec::new();
            own.write(&mut bytes)?;
            assert_eq!(SpokenLine::read(&mut bytes.as_slice())?, own);
            for n in 0..bytes.len() {
                assert!(SpokenLine::read(&mut &bytes[..n]).is_err());
            }
            // The name begins after two ticks and its own length.
            bytes[18] = 0xff;
            assert!(SpokenLine::read(&mut bytes.as_slice()).is_err());
        }
        let folder = folder()?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let root = play.game().actor();
        play.game_mut().world.insert(root, Face { mood: "glad".into(), ..Face::default() });
        receive(&mut play, 1, Some("hurt"));
        for tick in [3, 19] {
            play.host.session.presented(Tick(tick));
            assert_eq!(play.game().world.get::<Face>(root).unwrap().mood, "glad");
            assert_eq!(play.game().saying().is_some(), tick == 3);
        }
        Ok(())
    }
}
