# How do I use Steam Voice, or another source of my own, as the microphone?

<!-- words: Steam Voice, Steamworks, ISteamUser, GetVoice, microphone input, custom microphone, voice provider, capture, codec, PCM, voice chat -->

The game keeps the SDK and decodes what it gives. The engine takes the samples in place of a microphone, and still asks the
player, packs the speech and brings it to the right ears. The room is as in `agentengine recipes multiplayer`, with `"voice"`
in the features. In `src/input.rs`, with `mod input;` in `src/main.rs`:

    use agentengine_game::{prelude::*, voice::Mic};
    use std::{collections::VecDeque, sync::Mutex};

    static SPEECH: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());

    /// Mono, 48000 a second, from the thread of the SDK. At most 100 ms wait, and the oldest go first.
    pub fn put(samples: &[i16]) {
        let mut speech = SPEECH.lock().unwrap();
        speech.extend(samples.iter().map(|sample| f32::from(*sample) / 32768.));
        let old = speech.len().saturating_sub(4800);
        speech.drain(..old);
    }

    pub struct Provider;

    impl Mic for Provider {
        fn read(&mut self, out: &mut [f32]) -> Result<usize> {
            let mut speech = SPEECH.lock().unwrap();
            let count = out.len().min(speech.len());
            out.iter_mut().zip(speech.drain(..count)).for_each(|(to, sample)| *to = sample);
            Ok(count)
        }
        fn close(&mut self) {
            SPEECH.lock().unwrap().clear();
        }
    }

In `settings`. The engine calls it only after the player has pressed the talk key and agreed:

    settings.voice.on = true;
    settings.voice.from = Some(|| Ok(Box::new(crate::input::Provider)));

A test needs no SDK. In `src/tests.rs`, with 800 samples for each tick:

    #[test]
    fn speech_of_the_provider_reaches_a_guest() -> Result {
        let mut room = NetPlay::<State>::new(7, 3)?;
        room.step(30)?.speak(2, Box::new(crate::input::Provider))?.hold(2, "v")?;
        for tick in 0..60 {
            crate::input::put(&std::array::from_fn::<i16, 800, _>(|i| if (tick * 800 + i) % 200 < 100 { 6000 } else { -6000 }));
            room.step(1)?;
        }
        assert!(room.hears(3, 2)?);
        room.check()
    }

With Steam: call `StartVoiceRecording` when the player begins to talk and `StopVoiceRecording` when they stop. In every
update give the bytes of `GetVoice` to `DecompressVoice` at 48000 Hz, and its samples to `put`. Its packed bytes are no
packets of the engine. To send speech through a service too, see `voice::RoomLine` in `docs/Multiplayer.md` of the engine.
