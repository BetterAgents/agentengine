//! Everything that can be heard: the sounds of the engine, what entities say about theirs, and the loudspeaker.
//!
//! A tick only tells which sounds there are. So a game without a loudspeaker, or that nobody listens to, is the same
//! game, and an agent can read what it would hear.
mod ear;
#[cfg(not(feature = "packaged"))]
pub(crate) mod echo;
mod events;
mod far;
mod gaps;
mod made;
mod motion;
mod names;
mod now;
mod parts;
mod rays;
mod response;
mod score;
mod space;
mod speaker;
mod trace;
mod ways;

pub use ear::Ear;
pub use events::figures;
#[cfg(feature = "physics")]
pub use events::{heard, standing};
#[cfg(feature = "physics-flat")]
pub use events::{heard2, standing2};
pub use made::{LOOPS, SOUNDS};
pub use names::{find, problems};
pub use now::{Asked, Cue, Now, place_of};
pub(crate) use now::{Sounding, duration};
pub use parts::{Change, Echo, EchoMode, Hearing, Music, Room, SoundSource, Sounds, Surface};
pub use score::{FOLDER as MUSIC, Piece, has_music, has_stinger, mistakes, read};
#[cfg(not(feature = "packaged"))]
pub(crate) use space::each as each_in;
pub use space::{Around, hit_in, wall_in};
pub use speaker::Speaker;
#[cfg(feature = "mods")]
pub(crate) use trace::check_layers;

/// A WAV with one channel, for tests and for what `agentengine voice` writes.
#[cfg(any(test, all(feature = "voice", not(feature = "packaged"))))]
pub fn wav(rate: u32, samples: &[i16]) -> Vec<u8> {
    let bytes: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + bytes.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
    out
}

#[cfg(test)]
mod compatibility {
    use super::{EchoMode, Hearing, Room, SoundSource};
    use crate::prelude::*;
    use agentengine_reflect::{load, parse, save, state_hash};
    use agentengine_sim::Replay;

    #[derive(Clone, Reflect)]
    struct Hall {
        hearing: Hearing,
        room: Room,
        sound: SoundSource,
        count: i32,
    }

    impl Game for Hall {
        const NAME: &str = "hall";
        type Command = i32;
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { hearing: Hearing::default(), room: Room::default(), sound: SoundSource::new("fire"), count: 0 })
        }
        fn step(&mut self, step: &mut Step<i32>) {
            self.count += step.ask("count", step.commands.iter().sum::<i32>());
        }
    }

    #[test]
    fn old_save_and_recording() -> Result<()> {
        // State and hashes from before the new hearing options. Keep the old fields and their order.
        let fields = concat!(
            r#"{"hearing":{"walls":true,"measure":true,"ear":null,"rays":160},"#,
            r#""room":{"size":null,"kind":"small_room","level":1.0,"decay":null,"edge":2.0},"#,
            r#""sound":{"file":"fire","volume":1.0,"pitch":1.0,"range":null,"repeat":true,"on":true},"count":"#,
        );
        let saved =
            [r#"{"game":"hall","tick":0,"seed":1,"scenes":"616fab659ca25d88","kept":{},"state":"#, fields, "0}}"]
                .concat();
        let start = [
            r#"{"scenes":"616fab659ca25d88","state":"#,
            fields,
            r#"0},"more":{"scene":null,"end":"#,
            fields,
            r#"3}},"bytes":"0000000000000101"}"#,
        ]
        .concat();
        let replay = Replay {
            seed: 1,
            from: Tick(0),
            start: start.into_bytes(),
            until: Tick(1),
            commands: vec![(Tick(1), b"3".to_vec())],
            hashes: vec![(Tick(0), 5538874529361777875), (Tick(1), 3365390711835917679)],
        };
        assert!(agentengine_sim::check::<crate::State<Hall>>(&replay)?.difference.is_none());
        let folder = tempfile::tempdir()?;
        let mut play = Play::<Hall>::in_folder(folder.path(), 1, None)?;
        play.load_bytes(saved.as_bytes())?;
        assert_eq!(play.game().hearing, Hearing::default());
        assert_eq!(play.game().hearing.echo, EchoMode::Kinds);
        assert!(play.game().hearing.walls && play.game().hearing.measure);
        assert_eq!(play.game().room.response, None);
        assert!(play.game().room.response_exact);
        assert_eq!(play.game().sound.doppler, None);
        assert_eq!(play.save_bytes(), saved.as_bytes());
        play.send(3).step(1);
        assert_eq!(play.hash(), replay.hashes[1].1);
        Ok(())
    }

    #[test]
    fn the_new_options_are_saved_only_when_set() -> Result<()> {
        let old = parse::<Hearing>(&json!({"measure": false}))?;
        assert!(old.walls && !old.measure && !old.doors && !old.late);
        assert_eq!((old.doppler, old.echo), (0., EchoMode::Kinds));
        let hearing = parse::<Hearing>(&json!({"doors": true, "doppler": 1, "late": true, "echo": "scene"}))?;
        assert_eq!(
            hearing,
            Hearing { doors: true, doppler: 1., late: true, echo: EchoMode::Scene, ..Hearing::default() }
        );
        assert!(parse::<Hearing>(&json!({"echo": "cave"})).is_err());
        let room = parse::<Room>(&json!({"response": "hall"}))?;
        let sound = parse::<SoundSource>(&json!({"file": "fire", "doppler": 0.0}))?;
        assert_eq!(room.response.as_deref(), Some("hall"));
        assert!(room.response_exact);
        let fitted = parse::<Room>(&json!({"response": "hall", "response_exact": false}))?;
        assert!(!fitted.response_exact);
        assert_ne!(state_hash(&room), state_hash(&fitted));
        assert_eq!(load::<Room>(&save(&fitted))?.0, fitted);
        assert_eq!(sound.doppler, Some(0.));
        assert_ne!(state_hash(&hearing), state_hash(&Hearing::default()));
        assert_ne!(state_hash(&sound), state_hash(&SoundSource::new("fire")));
        assert_eq!(load::<Hearing>(&save(&hearing))?.0, hearing);
        assert_eq!(load::<Room>(&save(&room))?.0, room);
        assert_eq!(load::<SoundSource>(&save(&sound))?.0, sound);
        Ok(())
    }

    #[test]
    fn voice_and_mods_are_off_by_default() {
        let settings = Settings::of::<Hall>();
        assert!(!settings.voice.on && !settings.voice.open);
        assert_eq!(settings.mods, crate::Mods::off());
        #[cfg(not(feature = "mods"))]
        assert_eq!(size_of::<crate::tape::Hands<Hall>>(), size_of::<(Controls, Vec<i32>)>());
    }
}
