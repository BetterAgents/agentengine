use super::*;
use crate::{Game, Play, Start, animation};
use agentengine_reflect::{Component, Reflect, state_hash};
use agentengine_world::Types;
use std::fs;

#[derive(Clone, Default, Reflect, Component)]
struct Speaker;

#[cfg(feature = "multiplayer")]
#[derive(Clone, Reflect, Component)]
struct Target(Option<Entity>);

#[derive(Clone, Reflect)]
struct Talk {
    world: World,
}

impl Talk {
    fn actor(&self) -> Entity {
        self.world.first::<Speaker>().unwrap().0
    }

    fn saying(&self) -> Option<&Saying> {
        self.world.get::<Face>(figure(&self.world, self.actor()))?.says.as_ref()
    }
}

impl Game for Talk {
    const NAME: &str = "talk";
    type Command = String;
    fn types(types: &mut Types) {
        types.add::<Speaker>();
        #[cfg(feature = "multiplayer")]
        types.add::<Target>();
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
            } else if line == "child" {
                let body = figure(&self.world, actor);
                step.say(&mut self.world, body, "hurt");
            } else {
                step.say(&mut self.world, actor, line);
            }
        }
    }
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
    assign(&mut play.game_mut().world, actor, Some(Saying { line: "hurt".into(), began: 5 }), false);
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
    assign(&mut play.game_mut().world, actor, Some(Saying { line: "hurt".into(), began: 5 }), false);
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
    let actor = play.game().actor();
    let saying = play.game().saying().cloned().unwrap();
    play.step(1);
    assert!(play.game().saying().is_none());
    // An old save or late network packet can still carry the line at the exact end.
    assign(&mut play.game_mut().world, actor, Some(saying), false);
    let save = play.save_bytes();
    play.load_bytes(&save)?;
    assert!(play.host.session.sounds.is_empty());
    play.step(1);
    assert!(play.game().saying().is_none());
    Ok(())
}

#[test]
fn an_added_companion_and_a_changed_recording_refresh_the_same_graph() -> Result {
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
    play.step(6);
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
    assert!(old[0].current() && !old[1].current());
    let resumed = play.host.session.sounds[1].clone();
    play.load_bytes(&save)?;
    assert!(!resumed.current());
    assert_eq!(play.host.session.sounds.len(), 2);
    assert!(play.host.session.sounds.iter().all(sound::Cue::current));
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
    play.step(23);
    assert_ne!(state_hash(play.game()), silent);
    play.step(1);
    assert_eq!(state_hash(play.game()), silent);
    play.load_bytes(&play.save_bytes())?;
    assert!(play.host.session.sounds.is_empty());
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
    assert!(!play.game().world.has::<SpokenLine>(root));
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
        assert!(!listener.game().world.has::<SpokenLine>(root));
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
fn an_old_save_with_two_words_on_one_figure_resumes_the_visible_word() -> Result {
    let folder = folder()?;
    let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    let body = play.game().actor();
    let root = play.game_mut().world.spawn("reader");
    let world = &mut play.game_mut().world;
    world.attach(body, Some(root))?;
    play.step(1).send("hurt".into()).step(2);
    // Older saves could keep the previous speaker's line after the child began its own.
    play.game_mut().world.insert(
        root,
        SpokenLine { current: Some((Saying { line: "win".into(), began: 1 }, false)), ..Default::default() },
    );
    let before = state_hash(play.game());
    let mut restored = Play::<Talk>::in_folder(folder.path(), 1, None)?;
    restored.load_bytes(&play.save_bytes())?;
    assert_eq!(state_hash(restored.game()), before);
    assert_eq!(restored.game().saying().unwrap().line, "hurt");
    let cues = &restored.host.session.sounds;
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].file, "hurt");
    assert_eq!(cues[0].sound.by, Some(body));
    assert_eq!(cues[0].sound.from, 1. / 60.);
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
    assert_eq!(cue.sound.by, Some(play.game().who));
    play.host.step();
    assert!(cue.current());
    play.host.step();
    assert!(!cue.current());
    let sounds = &play.host.session.sounds;
    assert_eq!(sounds.len(), 2);
    assert_eq!((&*sounds[0].file, &*sounds[1].file), ("coin", "hurt"));
    Ok(())
}

mod private_world {
    use super::*;
    use agentengine_core::Vec3;
    use agentengine_world::Transform;

    #[derive(Clone, Reflect)]
    struct Stage {
        scene: World,
        speaker: Entity,
        body: Entity,
    }

    impl Game for Stage {
        const NAME: &str = "stage";
        type Command = String;

        fn new(start: &mut Start) -> Result<Self> {
            let mut scene = start.world();
            let speaker = scene.spawn("reader");
            scene.insert(speaker, Transform::at(Vec3::new(3., 0., 0.)));
            let body = scene.spawn("body");
            scene.attach(body, Some(speaker))?;
            scene.insert(body, Transform::at(Vec3::new(1., 0., 0.)));
            scene.insert(body, Animator::with_graph("mannequin", "talk"));
            Ok(Self { scene, speaker, body })
        }

        fn step(&mut self, step: &mut Step<String>) {
            for command in step.commands {
                match command.as_str() {
                    "reader" => step.say(&mut self.scene, self.speaker, "win"),
                    "body" => step.say(&mut self.scene, self.body, "hurt"),
                    _ => {
                        // Filtering a bad cue must keep the right figure with each later line.
                        step.sound("coin", ()).from = -1.;
                        let ordinary = step.speech("coin", ());
                        ordinary.by = Some(self.body);
                        ordinary.follows = true;
                    }
                }
            }
        }
    }

    #[test]
    fn a_parent_and_child_share_one_mouth_and_keep_their_own_places() -> Result {
        let folder = folder()?;
        let mut play = Play::<Stage>::in_folder(folder.path(), 1, None)?;
        play.send("other".into()).send("reader".into()).send("body".into());
        play.host.step();
        let cues = &play.host.session.sounds;
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].file, "coin");
        let word = cues[1].clone();
        assert_eq!(word.file, "hurt");
        assert_eq!(word.sound.by, Some(play.game().body));
        assert_eq!(word.sound.place, crate::Place::At(Vec3::new(4., 0., 0.)));
        play.send("reader".into());
        play.host.step();
        assert!(!word.current());
        let cues = &play.host.session.sounds;
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].file, "coin");
        assert_eq!(cues[1].file, "win");
        assert_eq!(cues[1].sound.by, Some(play.game().speaker));
        assert_eq!(cues[1].sound.place, crate::Place::At(Vec3::new(3., 0., 0.)));
        Ok(())
    }

    #[test]
    fn a_new_body_replaces_the_unanimated_speaker_even_without_an_exposed_world() -> Result {
        let folder = folder()?;
        let mut play = Play::<Stage>::in_folder(folder.path(), 1, None)?;
        let body = play.game().body;
        let animator = play.game_mut().scene.remove::<Animator>(body).unwrap();
        play.send("reader".into());
        play.host.step();
        let first = play.host.session.sounds[0].clone();
        play.game_mut().scene.insert(body, animator);
        play.send("body".into());
        play.host.step();
        assert!(!first.current());
        assert_eq!(play.host.session.sounds.len(), 1);
        assert_eq!(play.host.session.sounds[0].sound.by, Some(body));
        Ok(())
    }

    #[test]
    fn rewinding_a_hidden_scene_resumes_only_its_active_recording() -> Result {
        let folder = folder()?;
        let mut play = Play::<Stage>::in_folder(folder.path(), 1, None)?;
        let body = play.game().body;
        play.game_mut().scene.remove::<Animator>(body);
        play.send("other".into()).send("reader".into()).step(3);
        let at = play.copy();
        play.send("body".into()).step(2);
        play.back(&at).back(&at);
        let cues = &play.host.session.sounds;
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].file, "win");
        assert_eq!(cues[0].sound.by, Some(play.game().speaker));
        assert_eq!(cues[0].sound.from, 2. / 60.);
        play.step(2);
        assert_eq!(play.sounds(), ["win"]);
        Ok(())
    }

    #[test]
    fn a_hidden_scene_resumes_after_a_cold_load_and_replay_and_keeps_playing_on_failure() -> Result {
        let folder = folder()?;
        let mut play = Play::<Stage>::in_folder(folder.path(), 1, None)?;
        play.send("body".into()).step(7);
        let saved = play.save_bytes();
        let hash = state_hash(play.game());
        play.host.session.record()?;
        play.step(2);
        let replay = play.host.session.finish()?;
        let mut loaded = Play::<Stage>::in_folder(folder.path(), 1, None)?;
        loaded.load_bytes(&saved)?;
        assert_eq!(state_hash(loaded.game()), hash);
        assert_eq!(loaded.host.session.sounds.len(), 1);
        let voice = loaded.host.session.sounds[0].clone();
        assert_eq!(voice.file, "hurt");
        assert_eq!(voice.sound.by, Some(loaded.game().body));
        assert_eq!(voice.sound.place, crate::Place::At(Vec3::new(4., 0., 0.)));
        assert_eq!(voice.sound.from, 0.1);
        assert!(loaded.load_bytes(&saved[..saved.len() / 2]).is_err());
        assert!(voice.current());
        assert_eq!(state_hash(loaded.game()), hash);
        loaded.host.session.play(replay)?;
        assert!(!voice.current());
        loaded.step(2);
        assert_eq!(loaded.sounds(), ["hurt"]);
        assert_eq!(loaded.heard()[0].1, voice.sound);
        Ok(())
    }

    #[test]
    fn a_future_word_in_a_hidden_scene_starts_once_and_only_if_still_current() -> Result {
        let folder = folder()?;
        let mut play = Play::<Stage>::in_folder(folder.path(), 1, None)?;
        play.step(3);
        let body = play.game().body;
        assign(&mut play.game_mut().scene, body, Some(Saying { line: "hurt".into(), began: 5 }), false);
        play.load_bytes(&play.save_bytes())?;
        let before = play.copy();
        play.step(1);
        assert!(play.heard().is_empty());
        play.step(1);
        assert_eq!(play.sounds(), ["hurt"]);
        assert_eq!(play.heard()[0].0, Tick(5));
        play.back(&before).step(1).send("reader".into()).step(2);
        assert_eq!(play.sounds(), ["win"]);
        play.back(&before).step(25);
        play.load_bytes(&play.save_bytes())?;
        assert!(play.host.session.sounds.is_empty());
        Ok(())
    }
}

#[test]
fn resuming_never_guesses_between_two_private_scenes() -> Result {
    #[derive(Clone, Reflect)]
    struct Scenes {
        first: World,
        second: World,
    }
    impl Game for Scenes {
        const NAME: &str = "scenes";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { first: start.world(), second: start.world() })
        }
        fn step(&mut self, step: &mut Step<()>) {
            let who = self.second.spawn("speaker");
            step.say(&mut self.second, who, "win");
        }
    }
    let mut play = Play::<Scenes>::new(1)?;
    play.step(1);
    assert_eq!(play.sounds(), ["win"]);
    play.load_bytes(&play.save_bytes())?;
    assert!(play.host.session.sounds.is_empty());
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
    stop_at(&mut world, actor, 21);
    step.tick = Tick(20);
    assert!(step.speaking(&world, actor));
    step.tick = Tick(21);
    assert!(!step.speaking(&world, actor));
    step.animate_speech(&mut world);
    let animator = world.remove::<Animator>(actor).unwrap();
    step.say(&mut world, parent, "win");
    assert!(step.speaking(&world, parent));
    // Gaining a body alone does not finish the parent's recording.
    world.insert(actor, animator);
    assert!(step.speaking(&world, parent) && !step.speaking(&world, actor));
    step.say(&mut world, parent, "hurt");
    #[cfg(feature = "multiplayer")]
    {
        install(&mut world, actor, Some(Saying { line: "win".into(), began: 27 }), false, Tick(27));
        step.tick = Tick(26);
        assert!(step.speaking(&world, parent) && !step.speaking(&world, actor));
        step.tick = Tick(27);
        assert!(!step.speaking(&world, parent) && step.speaking(&world, actor));
    }
    step.tick = Tick(1000);
    assert!(!step.speaking(&world, parent));
    Ok(())
}

#[test]
fn the_speaker_takes_precedence_and_a_detached_body_keeps_its_own_voice() -> Result {
    let mut world = World::new();
    let root = world.spawn("speaker");
    let body = world.spawn("body");
    world.attach(body, Some(root))?;
    world.insert(body, Animator::with_graph("mannequin", "talk"));
    let saying = Some(Saying { line: "hurt".into(), began: 1 });
    assert_eq!(figure(&world, root), body);
    assign(&mut world, body, saying.clone(), true);
    let emitter = |world: &World| source(world, body, world.get::<Face>(body).unwrap().voice_from_parent);
    assert_eq!(emitter(&world), root);
    world.attach(body, None)?;
    assert_eq!(emitter(&world), body);
    world.attach(body, Some(root))?;
    world.insert(root, Animator::with_graph("mannequin", "talk"));
    assert_eq!(figure(&world, root), root);
    assert_eq!(emitter(&world), body);
    assign(&mut world, body, saying, false);
    assert!(!world.get::<Face>(body).unwrap().voice_from_parent);
    Ok(())
}

#[test]
fn a_game_can_keep_its_own_face_component() {
    #[derive(Clone, Reflect, Component)]
    #[component(name = "face")]
    struct Mask(String);

    let mut types = Types::new();
    animation::types(&mut types);
    types.add::<Mask>();
    let mut world = World::with_types(types);
    let actor = world.spawn("speaker");
    world.insert(actor, Mask("glad".into()));
    assert!(!assign(&mut world, actor, Some(Saying { line: "hurt".into(), began: 1 }), false));
    assert_eq!(world.get::<Mask>(actor).unwrap().0, "glad");
    assert!(world.get::<Face>(actor).is_none());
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
    assign(&mut world, actor, Some(Saying { line: "hurt".into(), began: 1 }), false);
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
    assign(&mut world, actor, Some(Saying { line: "word.wav".into(), began: 1 }), false);
    assert!(packed.figures_of(&world).mouth("word.wav").is_some());
    Ok(())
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
        assert!(guest.host.session.guest_speech.as_ref().is_none_or(|guest| guest.pending.is_empty()));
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
            assert!(guest.game().world.get::<Face>(actor).unwrap().voice_from_parent);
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
            let world = &guest.game().world;
            let actor = figure(world, guest.game().actor());
            assert_eq!(guest.game().saying(), None);
            assert!(!world.get::<Face>(actor).unwrap().voice_from_parent);
        }
        room.check()?;
        Ok(())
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
            assert_eq!(encode(&guest.game().world, guest.game().actor())?, [0]);
        }
        room.check()?;
        Ok(())
    }

    #[test]
    fn an_early_replacement_keeps_the_first_mouth_until_the_next_word() -> Result {
        let folder = folder()?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let root = play.game().actor();
        let install = |play: &mut Play<Talk>, began| -> Result {
            let line = Some(Saying { line: "hurt".into(), began });
            super::install(&mut play.game_mut().world, root, line.clone(), false, Tick(began));
            assert_eq!(decode(&encode(&play.game().world, root)?)?, (line, false));
            play.host.session.guest_speech.get_or_insert_with(Default::default).installed(vec![root], &[]);
            Ok(())
        };
        install(&mut play, 1)?;
        play.host.session.presented(Tick(9));
        let open = head(&play);
        let previous = play.host.session.sounds.pop().unwrap();
        install(&mut play, 12)?;
        install(&mut play, 12)?;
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
        install(&mut play, 12)?;
        play.host.session.presented(Tick(13));
        assert!(next.current() && play.host.session.sounds.is_empty());
        install(&mut play, 35)?;
        play.host.session.presented(Tick(31));
        assert!(play.game().saying().is_none() && !next.current());
        play.host.session.presented(Tick(35));
        assert_eq!(play.game().saying().unwrap().began, 35);
        assert_eq!(play.host.session.sounds.len(), 1);
        Ok(())
    }

    fn receive(play: &mut Play<Talk>, tick: u64, word: Option<&str>) {
        let root = play.game().actor();
        let line = word.map(|name| Saying { line: name.into(), began: tick });
        super::install(&mut play.game_mut().world, root, line, false, Tick(tick));
        play.host.session.guest_speech.get_or_insert_with(Default::default).installed(vec![root], &[]);
    }

    fn end_of_word(end: u64, early: bool) -> Result {
        let folder = folder()?;
        fs::write(folder.path().join("assets/hurt.mouth.toml"), "keys = '0 aa'")?;
        let mut play = Play::<Talk>::in_folder(folder.path(), 1, None)?;
        let root = play.game().actor();
        let neutral = head(&play);
        receive(&mut play, 1, Some("hurt"));
        play.host.session.presented(Tick(end - 2));
        let voice = play.host.session.sounds.pop().unwrap();
        let speaking = head(&play);
        assert_ne!(speaking, neutral);
        if early {
            receive(&mut play, end, None);
            assert_eq!(encode(&play.game().world, root)?, [0]);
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
        assert!(!play.game().world.has::<SpokenLine>(root));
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
        let root = play.game().actor();
        let neutral = head(&play);
        receive(&mut play, 1, Some("hurt"));
        play.host.session.presented(Tick(10));
        let first = play.host.session.sounds[0].clone();
        receive(&mut play, 12, None);
        receive(&mut play, 15, Some("hurt"));
        assert_ne!(encode(&play.game().world, root)?, [0]);
        receive(&mut play, 17, None);
        assert_eq!(encode(&play.game().world, root)?, [0]);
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
            let saying = Saying { line: "hurt".into(), began };
            assign(&mut play.game_mut().world, root, Some(saying), false);
            play.host.session.guest_speech.get_or_insert_with(Default::default).installed(vec![root], &[]);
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
        play.host.session.guest_speech.as_mut().unwrap().installed(Vec::new(), &[root]);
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
    fn speech_keeps_local_expressions_and_rejects_partial_or_extra_bytes() -> Result {
        let mut world = World::new();
        let actor = world.spawn("speaker");
        let saying = Some(Saying { line: "voice.wav".into(), began: 9 });
        world.insert(actor, Face { mood: "glad".into(), ..Face::default() });
        assign(&mut world, actor, saying.clone(), false);
        let mut bytes = encode(&world, actor)?;
        assert_eq!(decode(&bytes)?, (saying, false));
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n]).is_err());
        }
        let mut invalid = bytes.clone();
        invalid[9] = 2;
        assert!(decode(&invalid).is_err());
        *invalid.last_mut().unwrap() = 0xff;
        invalid[9] = 0;
        assert!(decode(&invalid).is_err());
        bytes.push(0);
        assert!(decode(&bytes).is_err());
        assign(&mut world, actor, None, false);
        assert_eq!(decode(&encode(&world, actor)?)?, (None, false));
        assert_eq!(world.get::<Face>(actor).unwrap().mood, "glad");
        Ok(())
    }
}
