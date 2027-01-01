//! A fire in the evening, and two people who talk to whoever comes near.
use crate::kit::dialogue::{self, Dialogue, Wish};
use crate::kit::third_person;
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    pub dialogue: Dialogue,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Move(third_person::Wish),
    Look(Gaze),
    Talk(Wish),
}

impl Game for Demo {
    const NAME: &str = "dialogue";
    type Command = Command;

    fn types(types: &mut Types) {
        crate::kit::types(types);
    }
    fn settings(settings: &mut Settings) {
        settings.title = "One map less".into();
        third_person::keys(&mut settings.bindings);
        dialogue::keys(&mut settings.bindings);
    }

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("system/dialogue")?, physics: Physics::default(), dialogue: Dialogue::new(start) })
    }

    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        if !View::players(&self.world).is_empty() {
            input.join("talk", 2);
        }
        send.extend(self.dialogue.read(&self.world, input).into_iter().map(Command::Talk));
        if self.dialogue.holds() {
            return;
        }
        send.extend(Gaze::read(&self.world, input).map(Command::Look));
        send.extend(third_person::Wish::read(&self.world, input).map(Command::Move));
    }

    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Look(look) => look.turn(&mut self.world),
                Command::Move(wish) => wish.give(&mut self.world),
                Command::Talk(wish) => self.dialogue.wish(wish),
            }
        }
        let told = third_person::step(&mut self.world, step);
        step.physics(&mut self.world, &mut self.physics);
        third_person::show(&mut self.world, step, &told);
        self.dialogue.step(&mut self.world, step);
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }

    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        send.extend(self.dialogue.ui(&self.world, ui).into_iter().map(Command::Talk));
    }
    fn draw(&self, frame: &mut Frame) {
        self.dialogue.draw(&self.world, frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::dialogue::{Doing, Habits, Show, Speaker};

    fn begun() -> Play<Demo> {
        let mut play = Play::new(1).unwrap();
        play.step(30).press("talk").step(2);
        play
    }
    /// Read on until there is something to choose or the talk is over. What was said comes back.
    fn read(play: &mut Play<Demo>) -> Vec<String> {
        let before = play.game().dialogue.said.len();
        for _ in 0..60 {
            let Some(now) = &play.game().dialogue.now else { break };
            if now.doing == Doing::Asks {
                break;
            }
            play.press("talk_next").step(2);
        }
        play.game().dialogue.said[before..].iter().map(|one| format!("{}: {}", one.name, one.text)).collect()
    }
    fn front(play: &Play<Demo>) -> &str {
        let world = &play.game().world;
        let best = world.all::<Camera>().max_by_key(|(_, camera)| camera.priority);
        best.and_then(|(entity, _)| world.name(entity)).unwrap()
    }

    fn speaker_scene(name: &str) -> Result<std::path::PathBuf> {
        let folder = std::env::temp_dir().join(format!("dialogue-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder)?;
        let assets = folder.join("assets");
        for sub in ["scenes/system", "animations", "dialogues"] {
            std::fs::create_dir_all(assets.join(sub))?;
        }
        std::fs::write(
            assets.join("scenes/system/dialogue.toml"),
            "[entities.reader]\ntransform = {}\nspeaker = {}\n\
             [entities.reader.parts.body]\ntransform = {}\nanimator = { model = 'mannequin', graph = 'voice' }",
        )?;
        std::fs::write(
            assets.join("animations/voice.toml"),
            "[face.bones]\njawOpen = { bone = 'head', turn = [18,0,0] }",
        )?;
        Ok(folder)
    }

    #[test]
    fn a_recorded_line_moves_the_speaker_in_place_of_letter_sounds() -> Result<()> {
        let folder = speaker_scene("voice")?;
        let assets = folder.join("assets");
        std::fs::write(assets.join("hurt.mouth.toml"), "keys = '0 PP, .1 aa, .3 sil'")?;
        std::fs::write(assets.join("dialogues/line.txt"), "reader: [sound hurt][sound coin] Stay here.\n")?;
        let mut play = Play::<Demo>::in_folder(&folder, 1, None)?;
        play.send(Command::Talk(Wish::Begin("line".into()))).step(16);
        let world = &play.game().world;
        let reader = world.find("reader").unwrap();
        let actor = world.children(reader)[0];
        let saying = world.get::<Face>(actor).and_then(|face| face.says.as_ref());
        assert_eq!(saying.map(|s| s.line.as_str()), Some("hurt"), "{:?}", play.log());
        assert_eq!(play.heard()[0].1.by, Some(reader));
        let sounds: Vec<_> = play.heard().iter().map(|(_, voice)| (voice.name.as_str(), voice.speech)).collect();
        assert_eq!(sounds, [("hurt", true), ("coin", false)]);
        drop(play);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn automatic_talk_keeps_the_speaker_until_the_recording_ends() -> Result<()> {
        let folder = speaker_scene("wait")?;
        let assets = folder.join("assets");
        let scene = assets.join("scenes/system/dialogue.toml");
        let original = std::fs::read_to_string(&scene)?;
        std::fs::write(&scene, format!("{original}\n[entities.next]\nat = [2, 0, 0]\nspeaker = {{}}"))?;
        // Three seconds of silence, mono, 16 kHz. The mouth comes to rest before the voice does.
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80>\0\0\0}\0\0\x02\0\x10\0data\0\0\0\0".to_vec();
        let bytes = 3u32 * 16_000 * 2;
        wav[4..8].copy_from_slice(&(36 + bytes).to_le_bytes());
        wav[40..44].copy_from_slice(&bytes.to_le_bytes());
        wav.resize(44 + bytes as usize, 0);
        std::fs::write(assets.join("wait.wav"), wav)?;
        std::fs::write(assets.join("wait.mouth.toml"), "keys = '0 aa, .5 sil'")?;
        for who in ["reader", "next"] {
            std::fs::write(
                assets.join("dialogues/line.txt"),
                format!("reader: [sound wait] A\n{who}: [sound wait] B\n"),
            )?;
            let mut play = Play::<Demo>::in_folder(&folder, 1, None)?;
            play.send(Command::Talk(Wish::Habits(Habits { auto: true, ..Default::default() })));
            play.send(Command::Talk(Wish::Begin("line".into()))).step(150);
            assert_eq!(play.game().dialogue.said.len(), 1, "{who}: {:?}", play.log());
            play.step(65);
            assert_eq!(play.game().dialogue.said.len(), 2);
            let ticks: Vec<_> = play.heard().iter().filter(|(_, sound)| sound.speech).map(|(tick, _)| *tick).collect();
            assert_eq!(ticks.len(), 2);
            assert!(ticks[1].0 >= ticks[0].0 + 180, "{who}: {ticks:?}");
        }
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn a_line_that_is_left_takes_its_voice_and_mouth_with_it() -> Result<()> {
        let folder = speaker_scene("left")?;
        let assets = folder.join("assets");
        // `wind` is long: the voice is still at its beginning when the reader goes on.
        std::fs::write(assets.join("wind.mouth.toml"), "keys = '0 aa, 1 oh'")?;
        std::fs::write(assets.join("dialogues/line.txt"), "reader: [sound wind] A\nyou: B\nreader: [sound wind] C\n")?;
        let speaks = |play: &Play<Demo>| {
            let world = &play.game().world;
            let reader = world.find("reader").unwrap();
            let says = world.get::<Face>(world.children(reader)[0]).is_some_and(|face| face.says.is_some());
            let own = world.component(reader, "spoken_line").map(|own| own.to_value());
            let voice = own.is_some_and(|own| own["last"]["until"].as_u64().unwrap() > play.tick().0);
            assert_eq!(says, voice);
            voice
        };
        let mut play = Play::<Demo>::in_folder(&folder, 1, None)?;
        play.send(Command::Talk(Wish::Begin("line".into()))).step(30);
        assert!(speaks(&play), "{:?}", play.log());
        play.press("talk_next").step(4);
        assert_eq!(play.game().dialogue.said.len(), 2);
        assert!(!speaks(&play), "another one has the word");
        play.step(30).press("talk_next").step(30);
        assert!(speaks(&play), "{:?}", play.log());
        play.press("talk_next").step(4);
        assert!(play.game().dialogue.now.is_none());
        assert!(!speaks(&play), "the talk is over");
        drop(play);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[test]
    fn a_plain_sound_beside_two_spoken_takes_still_needs_a_take_number() -> Result<()> {
        let folder = speaker_scene("takes")?;
        let assets = folder.join("assets");
        // A tenth of a second of silence, mono, 16 kHz.
        let mut wav =
            b"RIFF\xa4\x0c\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80>\0\0\0}\0\0\x02\0\x10\0data\x80\x0c\0\0".to_vec();
        wav.resize(44 + 3200, 0);
        std::fs::write(assets.join("halt.wav"), &wav)?;
        for take in ["halt-1", "halt-2"] {
            std::fs::write(assets.join(format!("{take}.wav")), &wav)?;
            std::fs::write(assets.join(format!("{take}.mouth.toml")), "keys = '0 aa, .1 sil'")?;
        }
        std::fs::write(assets.join("dialogues/line.txt"), "reader: [sound halt] Stay here.\n")?;
        let mut play = Play::<Demo>::in_folder(&folder, 1, None)?;
        play.send(Command::Talk(Wish::Begin("line".into()))).step(16);
        let log = play.log();
        assert!(log.iter().any(|s| s.contains("variants") && s.contains("halt-1.wav")), "{log:?}");
        assert!(!play.sounds().iter().any(|name| name.contains("halt")));
        drop(play);
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// Two players, one at Fenn and one at Gus, each with half of the picture.
    fn two() -> Play<Demo> {
        let mut play = Play::<Demo>::new(1).unwrap();
        play.step(2);
        let world = &mut play.game_mut().world;
        let gus = world.global(world.find("gus").unwrap()).origin;
        world.get_mut::<Camera>(world.find("camera").unwrap()).unwrap().player = 1;
        let second = world.spawn("second");
        world.insert(second, Transform::at(gus + vec3(0.5, 0., 1.6)));
        let camera = world.spawn("second-camera");
        world.with(camera, Transform::default()).with(camera, Camera::fov(60.).player(2));
        world.insert(camera, Rig { target: Some(second), ..Rig::default() });
        play.step(2).press("player 1 talk").step(2);
        // That was only to come in.
        play.send(Command::Talk(Wish::Leave)).game_mut().dialogue.now = None;
        play.press("player 2 talk").step(2).game_mut().dialogue.now = None;
        play.step(30);
        play
    }

    #[test]
    fn in_a_split_screen_a_talk_belongs_to_who_began_it() {
        let mut play = two();
        let hints = play.ui().unwrap().to_string();
        assert!(hints.contains("Talk to Fenn") && hints.contains("Talk to Gus"), "{hints}");
        play.press("player 2 talk").step(3);
        let now = |play: &Play<Demo>| play.game().dialogue.now.clone();
        let talk = now(&play).unwrap();
        let world = &play.game().world;
        assert_eq!((talk.player, talk.you, talk.with), (2, world.find("second"), world.find("gus")));
        assert!(play.game().dialogue.holds_player(2) && !play.game().dialogue.holds_player(1));
        // Their camera goes to the talk, and the other one stays.
        play.step(60);
        let seen = |play: &Play<Demo>, who: usize| {
            let world = &play.game().world;
            let own = world.all::<Camera>().filter(|(_, camera)| usize::from(camera.player) == who);
            let best = own.max_by_key(|(_, camera)| camera.priority).unwrap().0;
            world.name(best).unwrap().to_owned()
        };
        assert_eq!([seen(&play, 1), seen(&play, 2)], ["camera", "dialogue-camera"]);
        assert!(play.ui().unwrap().to_string().contains("of player 2"), "{}", play.ui().unwrap());
        // The first one can neither read on nor begin another one.
        play.step(300).press("player 1 pad south").press("player 1 talk").step(3);
        assert_eq!(now(&play).map(|now| (now.doing, now.player)), Some((Doing::Asks, 2)));
        play.press("player 2 pad south").step(3);
        assert_ne!(now(&play).unwrap().doing, Doing::Asks);
        // Whoever leaves ends it, and their half goes with them.
        let world = &mut play.game_mut().world;
        for name in ["second", "second-camera"] {
            world.despawn(world.find(name).unwrap());
        }
        play.step(3);
        assert!(now(&play).is_none() && play.game().world.find("dialogue-camera").is_none());
        assert!(View::players(&play.game().world).is_empty());
        play.check().unwrap();
    }

    #[test]
    fn a_page_goes_with_its_player_and_a_talk_for_all_takes_the_whole_picture() {
        let mut play = two();
        play.press("player 2 talk").step(3).send(Command::Talk(Wish::Read(true))).step(2);
        assert!(play.game().dialogue.reads);
        play.send(Command::Talk(Wish::Read(false))).step(2);
        // The talk of player 2 gives way to one for all, with a camera for all.
        play.send(Command::Talk(Wish::Begin("camp/hums".into()))).step(60);
        let world = &play.game().world;
        let camera = world.get::<Camera>(world.find("dialogue-camera").unwrap()).unwrap();
        assert_eq!((play.game().dialogue.now.as_ref().unwrap().player, camera.player), (0, 0));
        assert!(View::players(world).is_empty());
        for _ in 0..20 {
            play.send(Command::Talk(Wish::Next)).step(2);
        }
        assert!(play.game().dialogue.now.is_none());
        assert_eq!(View::players(&play.game().world), [1, 2]);
        // Somebody leaves while they read what was said.
        play.press("player 2 talk").step(3).send(Command::Talk(Wish::Read(true))).step(2);
        let world = &mut play.game_mut().world;
        for name in ["second", "second-camera"] {
            world.despawn(world.find(name).unwrap());
        }
        play.step(3);
        let (own, world) = (&play.game().dialogue, &play.game().world);
        assert!(!own.is_open() && world.find("dialogue-camera").is_none());
    }

    #[test]
    fn letters_come_one_after_the_other_with_a_voice_and_wait_after_a_sentence() {
        let mut play = begun();
        let letters = |play: &Play<Demo>| play.game().dialogue.now.as_ref().unwrap().letters;
        assert!(letters(&play) < 3.);
        let mut last = 0.;
        let mut waits = 0;
        play.until(400, |game| game.dialogue.now.as_ref().unwrap().letters >= 14.).unwrap();
        // "There you are!" has 14 letters.
        for _ in 0..30 {
            waits += i32::from(last == letters(&play));
            last = letters(&play);
            play.step(1);
        }
        assert!((14..24).contains(&waits), "{waits} ticks of silence");
        assert!(play.log().is_empty(), "{:?}", play.log());
        let voice = play.sounds().iter().filter(|name| **name == "ui/letter").count();
        assert!((2..9).contains(&voice), "{voice} sounds for three words");
        play.press("talk_next").step(2);
        assert_eq!(play.game().dialogue.now.as_ref().unwrap().doing, Doing::Rests, "all of it at once");
        play.step(300);
        assert_eq!(play.game().dialogue.now.as_ref().unwrap().doing, Doing::Rests, "it waits for the reader");
        play.check().unwrap();
    }

    #[test]
    fn both_turn_to_each_other_the_camera_comes_and_all_is_as_before_at_the_end() {
        let mut play = begun();
        play.step(80);
        let world = &play.game().world;
        let [you, fenn] = ["player", "fenn"].map(|name| world.global(world.find(name).unwrap()));
        let way = (fenn.origin - you.origin).normalized();
        assert!((you.basis * Vec3::FORWARD).dot(way) > 0.96 && (fenn.basis * Vec3::FORWARD).dot(way) < -0.96);
        assert_eq!(front(&play), "dialogue-camera");
        assert!(play.shows("There you are!").unwrap());
        let before = you.origin;
        play.axis("ahead", 1.).step(30).axis("ahead", 0.);
        let world = &play.game().world;
        assert!(
            (world.global(world.find("player").unwrap()).origin - before).length() < 0.01,
            "the keys mean the talk"
        );
        read(&mut play);
        play.send(Command::Talk(Wish::Leave)).step(1);
        read(&mut play);
        play.step(60);
        assert!(play.game().dialogue.now.is_none());
        assert_eq!(front(&play), "camera");
        let world = &play.game().world;
        let turns = world.component(world.find("player").unwrap(), "turns").unwrap().to_value();
        assert!(turns.get("at").is_none_or(|at| *at == json!("walk")), "{turns}");
        play.axis("ahead", 1.).step(40).axis("ahead", 0.);
        let world = &play.game().world;
        assert!(
            (world.global(world.find("player").unwrap()).origin - before).length() > 0.5,
            "and now they walk again"
        );
    }

    #[test]
    fn the_key_that_talks_takes_the_choice_with_the_focus() {
        let mut play = begun();
        read(&mut play);
        let asks = |play: &Play<Demo>| play.game().dialogue.now.as_ref().is_some_and(|now| now.doing == Doing::Asks);
        // Once too often.
        play.step(2).press("e").step(4);
        assert!(asks(&play));
        play.step(30).press("down").step(2).press("e").step(4);
        assert!(!asks(&play), "{}", play.ui().unwrap());
        assert_eq!(play.game().dialogue.now.as_ref().map(|now| now.line.who.as_str()), Some("fenn"));
    }

    #[test]
    fn choices_by_number_by_click_and_locked_ones() {
        let mut play = begun();
        let said = read(&mut play);
        assert_eq!(said, ["Gus: I heard that.", "Fenn: You were ~meant~ to."]);
        let choices = |play: &Play<Demo>| play.game().dialogue.now.as_ref().unwrap().choices.len();
        assert_eq!(choices(&play), 5);
        play.send(Command::Talk(Wish::Choose(3))).step(5);
        assert_eq!(choices(&play), 5, "nobody has asked for the way yet");
        play.press("2").step(5);
        let said = read(&mut play);
        assert!(said.is_empty(), "the line was there after the choice: {said:?}");
        assert_eq!(choices(&play), 4, "a question for once is gone");
        play.click("talk/choice-0").unwrap().step(3);
        let said = read(&mut play).join("\n");
        assert!(said.contains("Gus: There was a cheese on it. Drawn. *Very* well drawn."), "{said}");
        play.send(Command::Talk(Wish::Choose(1))).step(2);
        read(&mut play);
        // Now it is open, and it ends the talk.
        play.press("3").step(3);
        read(&mut play);
        play.step(5);
        assert!(play.game().dialogue.now.is_none());
        play.check().unwrap();
    }

    #[test]
    fn what_was_said_can_be_read_again() {
        let mut play = begun();
        read(&mut play);
        play.press("talk_history").step(3);
        assert!(play.game().dialogue.reads && play.shows("There you are!").unwrap());
        play.check().unwrap();
        play.click("said/back").unwrap().step(3);
        assert!(!play.game().dialogue.reads && play.game().dialogue.now.is_some());
    }

    #[test]
    fn they_say_something_by_themselves_and_not_while_somebody_talks() {
        let mut play = Play::<Demo>::new(3).unwrap();
        play.until(600, |game| !game.dialogue.shouts.is_empty()).unwrap();
        play.until(600, |game| game.dialogue.shouts.is_empty()).unwrap();
        play.press("talk").step(1200);
        assert!(play.game().dialogue.shouts.is_empty());
        // Far away nobody is heard.
        let mut play = Play::<Demo>::new(3).unwrap();
        play.set("world/player/transform/position/z", 30.).unwrap();
        play.step(1200);
        assert!(play.game().dialogue.shouts.is_empty());
    }

    #[test]
    fn a_reader_who_is_fast_a_talk_that_goes_on_alone_and_bubbles() {
        let mut play = begun();
        play.hold("talk_fast");
        let fast = play.until(3000, |game| game.dialogue.now.as_ref().unwrap().doing == Doing::Asks).unwrap();
        play.release("talk_fast");
        let mut play = begun();
        play.send(Command::Talk(Wish::Habits(Habits { auto: true, size: 1.3, ..Habits::default() })));
        play.game_mut().dialogue.show = Show::Bubble;
        play.step(40);
        assert!(!play.shows("There you are!").unwrap(), "it stands over the head and is no widget");
        let alone = play.until(3000, |game| game.dialogue.now.as_ref().unwrap().doing == Doing::Asks).unwrap();
        assert!(fast * 3 < alone, "{fast} and {alone} ticks");
        assert_eq!(play.kept::<Habits>("dialogue").unwrap().unwrap().size, 1.3);
        play.check().unwrap();
    }

    #[test]
    fn a_wrong_talk_is_a_fault_and_ends_nothing() {
        let mut play = Play::<Demo>::new(1).unwrap();
        play.send(Command::Talk(Wish::Begin("camp/fen".into()))).step(2);
        assert!(play.log().iter().any(|line| line.contains("fenn")), "{:?}", play.log());
        assert!(play.game().dialogue.now.is_none());
        // Nobody in particular tells a story, and a name without an entity is only a name.
        let gus = play.game().world.find("gus").unwrap();
        play.game_mut().world.get_mut::<Speaker>(gus).unwrap().talk = String::new();
        play.send(Command::Talk(Wish::Talk(gus))).step(2);
        assert!(play.game().dialogue.now.is_none(), "he has nothing to say");
    }
}
