//! `agentengine voice --test`: three seconds from the microphone, played back, with their level and noise.
//! It keeps them in memory for that time only. [`run`] is the one place that opens devices.
use super::trial::{BLOCK, SECOND, db};
use agentengine_audio::{Clip, Controller, Mixer, Output, Player};
use agentengine_core::{Fault, Result};
use agentengine_voice::{Cpal, Mic, RATE};
use serde_json::{Value, json};
use std::{f32::consts::TAU, time::Duration};

/// How often to look. All limits count these.
const LOOK: Duration = Duration::from_millis(5);
const A_SECOND: usize = 200;
/// A person has to read a question of the system and answer it.
const ANSWER: usize = 60 * A_SECOND;
const START: usize = 10 * A_SECOND;

/// A short tone, and a silence in which its echo ends.
fn signal() -> Vec<f32> {
    let tone = |i: usize| {
        let edge = (i.min(SECOND / 5 - i) as f32 / 480.).min(1.);
        (TAU * 880. * i as f32 / RATE as f32).sin() * 0.2 * edge
    };
    (0..SECOND / 5).map(tone).chain(std::iter::repeat_n(0., SECOND / 4)).collect()
}

/// Play these samples to their end.
fn play(control: &mut Controller, device: &mut impl Output, samples: &[f32], mut wait: impl FnMut()) -> Result {
    let frames: Vec<_> = samples.iter().map(|s| [*s; 2]).collect();
    let playing = control.play(Player::default(), Clip::generated(RATE, frames)?)?;
    // A device needs a moment to begin, and one that has gone never ends.
    for _ in 0..samples.len() / (SECOND / A_SECOND) + 2 * A_SECOND {
        if !playing.playing() {
            return Ok(());
        }
        wait();
        device.advance(SECOND / A_SECOND);
    }
    Err(Fault::new("the loudspeaker stopped").fix("choose an output in the sound settings of the system"))
}

/// `right` gives false while the system asks the player.
fn check(
    mut right: impl FnMut() -> Result<bool>,
    mic: &mut dyn Mic,
    mut play: impl FnMut(&[f32]) -> Result,
    mut wait: impl FnMut(),
) -> Result<Value> {
    let mut looks = 0;
    while !right()? {
        looks += 1;
        if looks > ANSWER {
            return Err(Fault::new("nobody answered whether this may use the microphone")
                .fix("answer the question of the system, and call this again"));
        }
        wait();
    }
    let mut block = [0.; BLOCK];
    let mut read = |mic: &mut dyn Mic, stale: bool| -> Result<Vec<f32>> {
        let mut stale = stale;
        for _ in 0..START {
            let (n, _) = mic.read_block(&mut block, std::mem::take(&mut stale))?;
            if n > 0 {
                return Ok(block[..n].to_vec());
            }
            wait();
        }
        Err(Fault::new(format!("{} gives no sound", mic.device())).fix("connect it again, or choose another input"))
    };
    // First the microphone and then the tone, so that the first word is not lost while it opens.
    read(mic, false)?;
    // Without a loudspeaker nobody would know when to speak.
    play(&signal())?;
    let mut said = read(mic, true)?;
    while said.len() < 3 * SECOND {
        said.extend(read(mic, false)?);
    }
    let device = mic.device().to_owned();
    mic.close();
    // The device still has the last of it when the mixer has given everything.
    let mute = play(&[&said[..], &[0.; SECOND / 5]].concat()).err();

    let mut levels: Vec<f32> = said.chunks_exact(BLOCK).map(db).collect();
    levels.sort_by(f32::total_cmp);
    // One tenth of the time is quieter than the noise and one tenth louder than the level.
    let at = |part: usize| levels[levels.len() * part / 10].round();
    Ok(json!({
        "device": device, "seconds": 3, "level_db": at(9), "noise_db": at(1),
        "clipped": said.iter().filter(|s| s.abs() >= 0.999).count(),
        "zeros": said.iter().all(|s| *s == 0.),
        "mute": mute.map(|fault| fault.to_string()),
    }))
}

/// Opens the microphone and the loudspeaker of this computer.
pub(super) fn run() -> Result<Value> {
    let wait = || std::thread::sleep(LOOK);
    let mut loud = None;
    let play = |samples: &[f32]| {
        let (control, device) = loud.get_or_insert_with(|| {
            let (control, mixer) = Mixer::new(RATE);
            (control, agentengine_audio::Cpal::new(mixer))
        });
        if !device.connected() {
            return Err(
                Fault::new("there is no loudspeaker").fix("choose an output in the sound settings of the system")
            );
        }
        play(control, device, samples, wait)
    };
    check(agentengine_voice::allowed, &mut Cpal::default(), play, wait)
}

#[cfg(test)]
mod tests {
    use super::{super::trial::tests::words, *};
    use agentengine_audio::Offline;
    use std::sync::{Arc, Mutex};

    /// What happens, one letter for each kind in a row.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<String>>);

    impl Log {
        fn note(&self, what: char) {
            let mut log = self.0.lock().unwrap();
            if !log.ends_with(what) {
                log.push(what);
            }
        }
    }

    /// Gives nothing while it opens, and then these samples and silence.
    struct Person {
        opens: usize,
        said: std::vec::IntoIter<f32>,
        log: Log,
    }

    impl Mic for Person {
        fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
            self.log.note('m');
            if self.opens > 0 {
                self.opens -= 1;
                return Ok(0);
            }
            mono.fill_with(|| self.said.next().unwrap_or(0.));
            Ok(mono.len())
        }
        fn device(&self) -> &str {
            "generated"
        }
        fn close(&mut self) {
            self.log.note('c');
        }
    }

    fn person(opens: usize, said: Vec<f32>) -> (Person, Log) {
        let log = Log::default();
        (Person { opens, said: said.into_iter(), log: log.clone() }, log)
    }

    #[test]
    fn it_asks_then_listens_and_plays_only_after_the_microphone_is_closed() -> Result {
        let (mut mic, log) = person(7, words(170.));
        let (mut control, mixer) = Mixer::new(RATE);
        let mut device = Offline::new(mixer);
        let mut questions = 3;
        let right = || {
            log.note('r');
            questions -= 1;
            Ok(questions == 0)
        };
        let play = |samples: &[f32]| {
            log.note('p');
            play(&mut control, &mut device, samples, || {})
        };
        let answer = check(right, &mut mic, play, || {})?;
        assert_eq!(*log.0.lock().unwrap(), "rmpmcp");
        let db = |key: &str| answer[key].as_f64().unwrap();
        assert!((-40. ..-6.).contains(&db("level_db")) && db("noise_db") < -100., "{answer}");
        assert!(answer["device"] == "generated" && answer["clipped"] == 0 && answer["zeros"] == false, "{answer}");
        assert!(answer["mute"].is_null(), "{answer}");
        // The tone with its silence, and then all that was said.
        let heard = &device.frames[signal().len()..];
        assert!(
            heard.len() >= 3 * SECOND + SECOND / 5 && heard.iter().filter(|s| s[0].abs() > 0.02).count() > SECOND / 4
        );
        Ok(())
    }

    #[test]
    fn a_refusal_opens_nothing_and_nobody_waits_forever() {
        let quiet = |_: &[f32]| Ok(());
        let refused = || Err(Fault::new("the system does not let this program use the microphone"));
        let (mut mic, log) = person(0, vec![]);
        assert!(check(refused, &mut mic, quiet, || {}).unwrap_err().cause.contains("does not let"));
        assert!(check(|| Ok(false), &mut mic, quiet, || {}).unwrap_err().cause.contains("nobody answered"));
        assert_eq!(*log.0.lock().unwrap(), "");
        let (mut mic, _) = person(usize::MAX, vec![]);
        assert!(check(|| Ok(true), &mut mic, quiet, || {}).unwrap_err().cause.contains("generated gives no sound"));
    }

    #[test]
    fn silence_and_a_missing_loudspeaker_are_told_and_not_explained() -> Result {
        // Without one it ends before it records.
        let nobody = |_: &[f32]| Err(Fault::new("there is no loudspeaker"));
        let (mut mic, _) = person(0, vec![0.5; SECOND]);
        assert!(check(|| Ok(true), &mut mic, nobody, || {}).unwrap_err().cause.contains("no loudspeaker"));
        assert_eq!(mic.said.len(), SECOND - BLOCK);
        let mut plays = 0;
        let once = |_: &[f32]| {
            plays += 1;
            if plays == 1 { Ok(()) } else { Err(Fault::new("the loudspeaker stopped")) }
        };
        let (mut mic, _) = person(0, vec![0.; SECOND]);
        let answer = check(|| Ok(true), &mut mic, once, || {})?;
        assert!(answer["zeros"] == true && answer["level_db"].as_f64() < Some(-100.), "{answer}");
        assert!(answer["mute"].as_str().is_some_and(|text| text.contains("stopped")), "{answer}");
        // One that has gone does not keep the caller.
        struct Gone;
        impl Output for Gone {
            fn rate(&self) -> u32 {
                RATE
            }
            fn advance(&mut self, _: usize) {}
        }
        let (mut control, _mixer) = Mixer::new(RATE);
        assert!(play(&mut control, &mut Gone, &[0.1; BLOCK], || {}).unwrap_err().cause.contains("stopped"));
        Ok(())
    }
}
