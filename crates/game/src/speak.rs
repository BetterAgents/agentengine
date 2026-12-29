//! The recording and the movements of a speaking figure.
use crate::animation::{self, Animator, Face, Mouth, Saying};
use crate::library::Library;
use crate::{Sound, Step, sound};
use agentengine_assets::Kind;
use agentengine_core::{Fault, Result, Tick, closest, table::Problems};
use agentengine_reflect::json;
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

const ENDING: &str = ".mouth.toml";

fn stem(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

fn made() -> impl Iterator<Item = &'static str> {
    sound::SOUNDS.iter().chain(&sound::LOOPS).map(|&(name, _)| name)
}

/// Keep the full name in the save. A short name must not choose another take when the game resumes.
fn recording(library: &Library, name: &str) -> Result<String> {
    if let Some(take) = library.takes(name).first() {
        return Err(Fault::new(format!("the spoken line `{name}` has variants"))
            .fix(format!("name one recording, for example `{take}`, so the mouth can follow it")));
    }
    if let Some(path) = library.path(Kind::Sound, name) {
        return Ok(path);
    }
    sound::find(name, library).map_err(|mut fault| {
        if !library.is_sound(name) {
            let files = library.list(Kind::Sound, "");
            let mut paths: Vec<_> = files.iter().flat_map(|file| [file.as_str(), stem(file)]).collect();
            paths.extend(made());
            fault.fix = closest(name, paths.into_iter());
        }
        fault
    })?;
    Ok(name.into()) // A sound made by the engine.
}

/// Only recordings and mouth files next to each other belong together. Keep folders, even when several
/// speakers have a recording of the same name.
fn tracks(library: &Library, mut figures: Option<&mut animation::Library>) -> Vec<Fault> {
    let mut files = library.list(Kind::Text, "").into_iter().filter(|path| path.ends_with(ENDING)).peekable();
    if files.peek().is_none() {
        return Vec::new();
    }
    let mut recordings = BTreeMap::<String, Vec<String>>::new();
    for file in library.list(Kind::Sound, "") {
        recordings.entry(stem(&file).to_owned()).or_default().push(file);
    }
    let read = |path: String| -> Result {
        let name = path.strip_suffix(ENDING).unwrap_or(&path);
        let file = format!("assets/{path}");
        let short = name.strip_prefix("sounds/").unwrap_or(name);
        let line = match recordings.get(name).map(Vec::as_slice) {
            Some([one]) => one.as_str(),
            None if made().any(|sound| sound == short) && !library.is_sound(short) => short,
            Some(several) => {
                return Err(Fault::new(format!("several recordings have the same mouth file: {}", several.join(", ")))
                    .at(&file, 0)
                    .fix("give each recording and its mouth file a distinct name"));
            }
            None => {
                let near = closest(name, recordings.keys().map(String::as_str));
                return Err(Fault::new(format!("there is no recording `{name}` for this mouth"))
                    .at(&file, 0)
                    .fix(format!("{near} put the mouth file beside its recording with the same name").trim()));
            }
        };
        // A second face graph shares the first graph's parsed tracks.
        if figures.as_ref().is_some_and(|known| known.mouth(line).is_some()) {
            return Ok(());
        }
        let text = library.text(&path)?;
        let (mut mouth, head) = Mouth::read_with_head(&file, &text)?;
        let mut issues = Problems::default();
        if mouth.keys.is_empty() {
            issues.at("keys", "the mouth has no keys", "give it keys such as `0 aa, .2 sil`");
        } else if let Some(figures) = &mut figures {
            // Generated files end with silence. Hold a final hand-written shape until the sound ends.
            // For a synthetic voice with no recording give that shape one tenth of a second.
            if let Some(&(last, shape, _)) = mouth.keys.last()
                && shape != 0
            {
                let end =
                    if recordings.contains_key(name) { library.sound(line)?.seconds() as f32 } else { last + 0.1 };
                mouth.keys.push((end.max(last), 0, 1.));
            }
            figures.add_mouth(line, mouth);
        } else if let Some(expected) = head.sound {
            if !recordings.contains_key(name) {
                issues.at(
                    "sound",
                    format!("`{line}` is made by the engine and has no source file"),
                    "remove `sound` to keep the keys written by hand",
                );
            } else if let Some(actual) = library.source_hash(Kind::Sound, line)?
                && expected != actual
            {
                issues.at(
                    "sound",
                    format!("the mouth is out of date for `{line}`"),
                    format!("run `agentengine mouths assets/{line}` again, or remove `sound` to keep hand edits"),
                );
            }
        }
        issues.faults(&file, &text).pop().map_or(Ok(()), Err)
    };
    files.map(read).filter_map(Result::err).collect()
}

/// Check unused recordings too. Comparing source bytes belongs here, never in the tick.
pub(crate) fn mistakes(library: &Library) -> Vec<Fault> {
    tracks(library, None)
}

pub(crate) fn load(library: &Library, figures: &mut animation::Library, graph: &str) {
    if figures.graph(graph).is_some_and(|graph| graph.face.is_some()) {
        for fault in tracks(library, Some(figures)) {
            library.fault(fault);
        }
    }
}

/// The game may already own the name `face`. Leave that component alone, also on a guest.
pub(crate) fn assign(world: &mut World, figure: Entity, saying: Option<Saying>) -> bool {
    if let Some(face) = world.get_mut::<Face>(figure) {
        face.says = saying;
    } else if saying.is_some() {
        if world.types().contains("face") && !crate::brief::is_known(world.types(), "face") {
            return false;
        }
        world.insert(figure, Face { says: saying, ..Face::default() });
    }
    true
}

fn active(figures: &animation::Library, saying: &Saying, tick: Tick) -> bool {
    let Some(age) = tick.0.checked_sub(saying.began) else { return true };
    figures
        .mouth(&saying.line)
        .and_then(|mouth| mouth.keys.last())
        .is_some_and(|&(end, ..)| Tick(age).seconds() as f32 <= end)
}

impl<C> Step<'_, C> {
    /// Whether a recorded line has a companion mouth file, even before a speaker has been animated.
    pub fn has_mouth(&self, line: &str) -> bool {
        let library = &self.base.library;
        let exists = |name: &str| {
            let path = format!("{name}{ENDING}");
            library.path(Kind::Text, &path).as_deref() == Some(path.as_str())
        };
        if let Some(file) = library.path(Kind::Sound, line) {
            return exists(stem(&file));
        }
        exists(line) || exists(&format!("sounds/{line}")) || library.takes(line).iter().any(|path| exists(stem(path)))
    }

    /// Speak one recording and make room for it in the music. The figure follows the keys by tick,
    /// even without a sound card. With several takes, give the name of the one to play.
    pub fn say(&mut self, world: &mut World, figure: Entity, line: &str) {
        let library = &self.base.library;
        let file = match recording(library, line) {
            Ok(file) => file,
            Err(fault) => return self.fault(fault),
        };
        let voice = self.speech(&file, sound::place_of(world, figure));
        voice.by = Some(figure);
        voice.follows = true;
        let figures = self.base.library.figures_of(world);
        let speaker = world.get::<Animator>(figure).is_some_and(|a| figures.can_speak(&a.model, &a.graph));
        let has_keys = figures.mouth(&file).is_some();
        drop(figures);
        let why = if !speaker {
            "the figure has no face with a movable mouth".into()
        } else if !has_keys {
            format!("there is no `{}{ENDING}`", stem(&file))
        } else if assign(world, figure, Some(Saying { line: file, began: self.tick.0 })) {
            return;
        } else {
            "the game has its own `face` component".into()
        };
        assign(world, figure, None);
        let who = world.label(figure);
        let text = format!("{who} speaks `{line}` without moving the mouth because {why}");
        self.log(json!({"level": "info", "text": text}));
    }

    pub(crate) fn animate_speech(&mut self, world: &mut World) {
        if world.first::<Face>().is_none() {
            return;
        }
        let figures = self.base.library.figures();
        let mut ended = Vec::new();
        world.each::<&Face>(|figure, face| {
            if face.says.as_ref().is_some_and(|saying| !active(&figures, saying, self.tick)) {
                ended.push(figure);
            }
        });
        for figure in ended {
            assign(world, figure, None);
        }
    }
}

/// A restored voice must enter the ordinary follower list, just like one begun by Step::say.
pub(crate) fn resume(
    world: Option<&World>,
    library: &Library,
    tick: Tick,
    now: &mut sound::Now,
    sounds: &mut Vec<sound::Cue>,
) {
    sounds.retain(|cue| !cue.sound.speech || !cue.sound.follows);
    let Some(world) = world.filter(|w| w.all::<Face>().any(|(_, face)| face.says.is_some())) else { return };
    let figures = library.figures_of(world);
    let voices: Vec<_> = world
        .all::<Face>()
        .filter_map(|(figure, face)| {
            let saying = face.says.as_ref().filter(|s| active(&figures, s, tick))?;
            let age = tick.0.checked_sub(saying.began)?;
            Some(Sound {
                by: Some(figure),
                speech: true,
                follows: true,
                from: Tick(age).seconds(),
                ..Sound::new(&saying.line, sound::place_of(world, figure))
            })
        })
        .collect();
    if !voices.is_empty() {
        let (cues, _) = now.hear(Some(world), tick, voices, sound::Asked::default(), library);
        sounds.extend(cues);
    }
}

#[cfg(feature = "multiplayer")]
pub(crate) fn encode(world: &World, figure: Entity) -> Result<Vec<u8>> {
    use agentengine_net::{Wire, stream::put};
    let mut bytes = Vec::new();
    let saying = world.get::<Face>(figure).and_then(|face| face.says.as_ref());
    saying.is_some().write(&mut bytes)?;
    if let Some(saying) = saying {
        saying.began.write(&mut bytes)?;
        put(&mut bytes, saying.line.as_bytes())?;
    }
    Ok(bytes)
}

#[cfg(feature = "multiplayer")]
pub(crate) fn decode(mut bytes: &[u8]) -> Result<Option<Saying>> {
    use agentengine_net::{
        Wire,
        stream::{get, malformed},
    };
    let mut saying = None;
    if bool::read(&mut bytes)? {
        let began = u64::read(&mut bytes)?;
        let line = std::str::from_utf8(get(&mut bytes)?).map_err(|_| malformed())?;
        if line.is_empty() {
            return Err(malformed());
        }
        saying = Some(Saying { line: line.into(), began });
    }
    if !bytes.is_empty() {
        return Err(malformed());
    }
    Ok(saying)
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests {
    use super::*;
    use crate::{Game, Play, Start};
    use agentengine_reflect::{Component, Reflect, state_hash};
    use agentengine_world::Types;
    use std::fs;

    #[derive(Clone, Default, Reflect, Component)]
    struct Speaker;

    #[derive(Clone, Reflect)]
    struct Talk {
        world: World,
    }

    impl Talk {
        fn actor(&self) -> Entity {
            self.world.first::<Speaker>().unwrap().0
        }

        fn saying(&self) -> Option<&Saying> {
            self.world.get::<Face>(self.actor())?.says.as_ref()
        }
    }

    impl Game for Talk {
        const NAME: &str = "talk";
        type Command = String;
        fn types(types: &mut Types) {
            types.add::<Speaker>();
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
                step.say(&mut self.world, actor, line);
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
        figures.pose_at(world, play.game().actor(), play.tick().0).unwrap().bones[bone].rotation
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
        assert!(!assign(&mut world, actor, Some(Saying { line: "hurt".into(), began: 1 })));
        assert_eq!(world.get::<Mask>(actor).unwrap().0, "glad");
        assert!(world.get::<Face>(actor).is_none());
    }

    #[test]
    fn a_line_with_variants_must_identify_one_take() -> Result {
        let folder = folder()?;
        let voices = folder.path().join("assets/voices");
        fs::create_dir_all(&voices)?;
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
        let hash = agentengine_assets::source_hash(&bytes);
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
            fault.cause.contains("word.wav")
                && fault.fix.contains("agentengine mouths")
                && fault.fix.contains("remove")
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
        let first = || library.figures_of(&world).mouth("hurt").unwrap().keys[0].1;
        assert_eq!(first(), 1);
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
                plan.prefab::<Speaker>("speaker").speech();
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
        fn a_guest_and_a_late_joiner_pose_the_line_then_see_it_end() -> Result {
            let folder = folder()?;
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
            }
            room.step(13)?;
            assert_eq!(room.peer(2)?.game().saying(), None);
            assert_eq!(room.peer(late)?.game().saying(), None);
            Ok(())
        }

        #[test]
        fn speech_keeps_local_expressions_and_rejects_partial_or_extra_bytes() -> Result {
            let mut world = World::new();
            let actor = world.spawn("speaker");
            let saying = Some(Saying { line: "voice.wav".into(), began: 9 });
            world.insert(actor, Face { mood: "glad".into(), ..Face::default() });
            assign(&mut world, actor, saying.clone());
            let mut bytes = encode(&world, actor)?;
            assert_eq!(decode(&bytes)?, saying);
            for n in 0..bytes.len() {
                assert!(decode(&bytes[..n]).is_err());
            }
            bytes.push(0);
            assert!(decode(&bytes).is_err());
            assign(&mut world, actor, None);
            assert_eq!(decode(&encode(&world, actor)?)?, None);
            assert_eq!(world.get::<Face>(actor).unwrap().mood, "glad");
            Ok(())
        }
    }
}
