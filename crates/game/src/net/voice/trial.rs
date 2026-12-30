//! `agentengine voice --from`: speech out of a file goes the way of a live room to an ear, in simulated time.
//! No device and no socket. The microphone, the line and the loudspeakers are samples in memory.
use super::{output::Output, pack, unpack};
use agentengine_audio::{Mixer, Player, live};
use agentengine_core::{Fault, Result, math::real};
use agentengine_voice::{FRAME, File, How, Line, Listener, Mic, Packet, RATE, Speaker, Talker};
use serde_json::{Value, json};
use std::{collections::VecDeque, f32::consts::TAU, path::Path, sync::Mutex};

pub(super) const BLOCK: usize = FRAME / 2;
pub(super) const SECOND: usize = RATE as usize;
const LONGEST: usize = 60 * SECOND;
/// What a device usually asks for at once.
const DEVICE: usize = 512;
/// Quieter than this many dB is no speech.
const QUIET: f32 = -45.;
/// Every sixth sample is enough to find a delay.
const THIN: usize = 6;
const WINDOW: usize = SECOND / 5;

/// A packet needs 0 to `jitter` ms. What every packet needs would only be added to the delay.
#[derive(Clone, Copy)]
struct Way {
    loss: f32,
    jitter: u32,
    seed: u64,
}

impl Way {
    fn draw(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.seed >> 40) as f32 / (1 << 24) as f32
    }
}

#[derive(Default)]
struct Wire {
    packets: Mutex<VecDeque<Packet>>,
    loss: f32,
}

impl Line for Wire {
    fn send(&self, packet: &Packet) -> bool {
        self.packets.lock().unwrap().push_back(packet.clone());
        true
    }
    fn next(&self) -> Option<Packet> {
        self.packets.lock().unwrap().pop_front()
    }
    fn loss(&self) -> f32 {
        self.loss
    }
}

struct Samples(std::vec::IntoIter<f32>);

impl Mic for Samples {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        // A person who has said everything still holds the key for a moment.
        mono.fill_with(|| self.0.next().unwrap_or(0.));
        Ok(mono.len())
    }
}

/// A made-up voice: 18 harmonics below two moving formants. As a microphone it has four syllables a second and never
/// pauses, so whoever hears it hears it in every window.
pub(crate) struct Babble {
    pitch: f32,
    phase: f32,
    at: u32,
}

impl Babble {
    /// `pitch` in Hz, such as 110 for a low voice and 220 for a high one.
    pub fn new(pitch: f32) -> Self {
        Self { pitch, phase: 0., at: 0 }
    }

    fn next(&mut self) -> f32 {
        let moves = real::sinf(TAU * 1.6 * self.time());
        // All that moves here repeats after 5 s.
        self.at = (self.at + 1) % (5 * RATE);
        let hz = self.pitch * (1. + 0.2 * moves);
        self.phase = (self.phase + TAU * hz / RATE as f32) % TAU;
        let voice = (1..19).fold(0., |sum, k| {
            let peak = |center: f32, width: f32| {
                let away = (hz * k as f32 - center) / width;
                1. / (1. + away * away)
            };
            let formants = peak(570. + 190. * moves, 120.) + 0.5 * peak(1730. - 290. * moves, 160.);
            sum + real::sinf(k as f32 * self.phase) * formants
        });
        voice * 0.15
    }

    fn time(&self) -> f32 {
        self.at as f32 / RATE as f32
    }
}

impl Mic for Babble {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        mono.fill_with(|| {
            let loud = 0.25 + 0.75 * real::sinf(TAU * 2. * self.time()).abs();
            self.next() * loud
        });
        Ok(mono.len())
    }
}

struct Carried {
    /// What the listener hears, on the same clock as the microphone.
    heard: Vec<f32>,
    sent: usize,
    lost: usize,
    report: Speaker,
}

/// Clean, encode, send, wait, decode and mix. `game` plays in the room of the speaker.
fn carry(mic: Vec<f32>, game: Option<&[f32]>, mut way: Way) -> Result<Carried> {
    let blocks = mic.len().div_ceil(BLOCK);
    let (mut near, mut room) = Mixer::new(RATE);
    let tap = game.map(|_| near.tap());
    let (mut played, source) = live(RATE, 0.2);
    let _game = near.play(Player::default(), source)?;
    let mut talker = Talker::new(Box::new(Samples(mic.into_iter())), tap, How::default())?;

    let output = Output::new(BLOCK + 1024);
    let (mut far, mut device) = Mixer::new(RATE);
    let _voice = far.play(Player::default(), output.source(1))?;
    output.level(1, 1.);
    let (mut ear, mut listener) = (output, Listener::new());

    let (up, down) = (Wire { loss: way.loss, ..Wire::default() }, Wire::default());
    let mut flying: Vec<(f32, Vec<u8>)> = Vec::new();
    let (mut sent, mut lost) = (0, 0);
    // What is recorded in a step can sound with the next one at the earliest.
    let mut heard = vec![0.; BLOCK];
    // The tail after the key, the longest delay and the end of the last word.
    for step in 0..blocks + 80 {
        if let Some(game) = game {
            let mut block = [0.; BLOCK];
            let rest = game.get(step * BLOCK..).unwrap_or_default();
            let n = rest.len().min(BLOCK);
            block[..n].copy_from_slice(&rest[..n]);
            played.push(&block);
            room.mix(&mut [[0.; 2]; BLOCK]);
        }
        talker.step(step < blocks, &up)?;
        let now = step as f32 * 10.;
        while let Some(packet) = up.next() {
            sent += 1;
            let late = way.draw() * way.jitter as f32;
            if way.draw() < way.loss {
                lost += 1;
            } else if let Some(bytes) = pack(&packet, 1) {
                flying.push((now + late, bytes));
            }
        }
        flying.retain(|(at, bytes)| {
            let here = *at <= now;
            if here && let Some(packet) = unpack(bytes) {
                down.send(&packet);
            }
            !here
        });
        listener.step(&down, &mut ear);
        if let Some(fault) = listener.fault() {
            return Err(fault.clone());
        }
        while heard.len() < (step + 2) * BLOCK {
            let mut frames = [[0.; 2]; DEVICE];
            device.mix(&mut frames);
            heard.extend(frames.map(|[left, right]| (left + right) / 2.));
        }
    }
    Ok(Carried { heard, sent, lost, report: listener.state()[1] })
}

pub(super) fn db(samples: &[f32]) -> f32 {
    10. * (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32 + 1e-12).log10()
}

/// So many packets of this are louder than [`QUIET`].
fn loud(samples: &[f32]) -> usize {
    samples.chunks_exact(FRAME).filter(|frame| db(frame) > QUIET).count()
}

/// How much later each fifth of a second is heard, in samples. None if it is silent or cannot be found again.
fn delays(said: &[f32], heard: &[f32]) -> Vec<Option<usize>> {
    let thin = |samples: &[f32]| -> Vec<f32> {
        samples.chunks_exact(THIN).map(|chunk| chunk.iter().sum::<f32>() / THIN as f32).collect()
    };
    let (said_thin, heard) = (thin(said), thin(heard));
    let size = WINDOW / THIN;
    let find = |(i, window): (usize, &[f32])| {
        let energy = |samples: &[f32]| samples.iter().map(|s| s * s).sum::<f32>();
        let own = energy(window);
        if db(window) <= QUIET {
            return None;
        }
        let mut best = (0.5, None);
        for lag in 0..SECOND * 2 / 5 / THIN {
            let Some(there) = heard.get(i * size + lag..(i + 1) * size + lag) else { break };
            let same = window.iter().zip(there).map(|(a, b)| a * b).sum::<f32>();
            let score = same / (own * energy(there)).sqrt().max(1e-9);
            if score > best.0 {
                best = (score, Some(lag * THIN));
            }
        }
        best.1
    };
    said_thin.chunks_exact(size).enumerate().map(find).collect()
}

/// How many dB 18 bands of speech from 150 to 8000 Hz differ on average, apart from the loudness.
fn distance(said: &[f32], heard: &[f32], delays: &[Option<usize>], usual: usize) -> f32 {
    let bands: Vec<Vec<[f32; 2]>> = (0..18)
        .map(|band| {
            let hz = 150. * (8000f32 / 150.).powf(band as f32 / 17.);
            (0..FRAME)
                .map(|i| {
                    let weight = 0.5 - 0.5 * (TAU * i as f32 / FRAME as f32).cos();
                    let (sin, cos) = (TAU * hz / RATE as f32 * i as f32).sin_cos();
                    [weight * cos, weight * sin]
                })
                .collect()
        })
        .collect();
    let level = |samples: &[f32], band: &[[f32; 2]]| {
        let [re, im] = samples.iter().zip(band).fold([0.; 2], |[re, im], (s, [cos, sin])| [re + s * cos, im + s * sin]);
        10. * ((re * re + im * im) / FRAME as f32 + 1e-7).log10()
    };
    let (mut sum, mut count) = (0., 0);
    for (i, frame) in said.chunks_exact(FRAME).enumerate().filter(|(_, frame)| db(frame) > QUIET) {
        let at = i * FRAME + delays.get(i * FRAME / WINDOW).copied().flatten().unwrap_or(usual);
        let Some(there) = heard.get(at..at + FRAME) else { continue };
        let differs: Vec<f32> = bands.iter().map(|band| level(there, band) - level(frame, band)).collect();
        let louder = differs.iter().sum::<f32>() / differs.len() as f32;
        sum += (differs.iter().map(|d| (d - louder).powi(2)).sum::<f32>() / differs.len() as f32).sqrt();
        count += 1;
    }
    sum / count.max(1) as f32
}

/// What a microphone hears of loudspeakers in a small room: the straight way and some walls, 60 ms after the mixer.
fn echo(game: &[f32], len: usize) -> Vec<f32> {
    const DEVICES: usize = SECOND * 60 / 1000;
    let mut out = vec![0.; len];
    for (n, gain) in [0.5, 0.2, -0.14, 0.1, -0.07, 0.05, 0.03, -0.02].into_iter().enumerate() {
        // The last wall answers 38 ms after the straight way.
        let late = DEVICES + n * n * 23 + n * 101;
        for (out, sample) in out.iter_mut().skip(late).zip(game) {
            *out += sample * gain;
        }
    }
    out
}

fn sorted(mut delays: Vec<usize>) -> Option<(usize, usize)> {
    delays.sort_unstable();
    Some((delays[delays.len().checked_sub(1)? / 2], *delays.last()?))
}

/// The numbers for these samples, and what the listener hears.
fn measure(said: &[f32], game: Option<&[f32]>, way: Way) -> Result<(Value, Vec<f32>)> {
    // A shorter piece cannot be found again on the other side.
    if loud(said) * FRAME < WINDOW {
        return Err(Fault::new(format!("there is less than 0.2 s of speech louder than {QUIET} dB"))
            .fix("record more of it, with peaks near half of full scale"));
    }
    let noise = game.map(|game| echo(game, said.len()));
    let unheard = noise.as_deref().is_some_and(|noise| loud(noise) == 0);
    let mix = |echo: &[f32]| said.iter().zip(echo).map(|(a, b)| (a + b).clamp(-1., 1.)).collect();
    let mic: Vec<f32> = noise.as_deref().map_or_else(|| said.to_vec(), mix);
    let clips = |samples: &[f32]| samples.iter().filter(|s| s.abs() >= 0.999).count();
    let clipping = clips(&mic);

    // The other jobs do not need each other, and a minute of speech should not take minutes.
    let perfect = Way { loss: 0., jitter: 0, ..way };
    let like = |carried: &Carried| {
        let delays = delays(said, &carried.heard);
        let found = sorted(delays.iter().flatten().copied().collect());
        let pieces = delays.iter().flatten().count();
        (found, pieces, distance(said, &carried.heard, &delays, found.map_or(0, |(usual, _)| usual)))
    };
    let (main, clean, left) = std::thread::scope(|scope| {
        let main = scope.spawn(|| carry(mic.clone(), game, way).map(|carried| (like(&carried), carried)));
        let clean = scope.spawn(|| carry(mic.clone(), game, perfect).map(|carried| like(&carried).2));
        let left = scope.spawn(|| -> Result<Option<f32>> {
            let (Some(noise), Some(game), false) = (&noise, game, unheard) else { return Ok(None) };
            let heard = carry(noise.clone(), Some(game), perfect)?.heard;
            Ok(Some((db(noise) - db(&heard)).min(90.)))
        });
        let ended = |_| {
            Fault::new("the voice trial ended early").fix("this is a mistake in the engine: report what it said before")
        };
        (main.join().map_err(ended), clean.join().map_err(ended), left.join().map_err(ended))
    });
    let ((found, pieces, distance), carried) = main??;
    // A few pieces that look alike by chance would give any delay.
    let all = said.chunks_exact(WINDOW).filter(|window| db(window) > QUIET).count();
    let found = found.filter(|_| pieces * 2 >= all);
    let Carried { heard, sent, lost, report } = carried;
    let ms = |samples: usize| samples * 1000 / SECOND;
    let round = |value: f32| (f64::from(value) * 10.).round() / 10.;
    let value = json!({
        "seconds": round(said.len() as f32 / RATE as f32), "loss": round(way.loss * 100.), "jitter_ms": way.jitter,
        "seed": way.seed, "delay_ms": found.map(|(usual, _)| ms(usual)), "longest_delay_ms": found.map(|(_, most)| ms(most)),
        "pieces": {"found": pieces, "all": all},
        "packets": {"sent": sent, "lost": lost, "late": report.late, "repaired": report.repaired,
            "waited": report.held, "filled": report.filled - report.held},
        "distance_db": round(distance), "clean_distance_db": round(clean??),
        "echo_db": left??.map(round),
        "no_echo": unheard.then(|| format!("what comes back of the game sound is never louder than {QUIET} dB")),
        "clipped": {"microphone": clipping, "heard": clips(&heard)},
    });
    Ok((value, heard))
}

fn wav(path: &Path) -> Result<Vec<f32>> {
    let bytes = std::fs::read(path)
        .map_err(|e| Fault::new(format!("cannot read {}: {e}", path.display())).fix("name a WAV file that is there"))?;
    let mut file = File::wav(&bytes)
        .map_err(|fault| Fault::new("this WAV cannot be read").fix(fault.fix).at(path.display().to_string(), 0))?;
    let mut samples = Vec::new();
    let mut block = [0.; BLOCK];
    loop {
        let n = file.read(&mut block)?;
        samples.extend_from_slice(&block[..n]);
        if samples.len() > LONGEST {
            return Err(Fault::new(format!("{} is longer than a minute", path.display())).fix("cut out a part"));
        }
        if n < BLOCK {
            return Ok(samples);
        }
    }
}

/// `options` is JSON with `from`, and maybe `game`, `loss` in percent, `jitter` in ms, `seed` and `out`. Only with
/// `test` and nothing else it opens the microphone.
pub(crate) fn run(options: &str) -> Result<Value> {
    let options: Value = serde_json::from_str(options)
        .map_err(|e| Fault::new(format!("`--voice` needs JSON: {e}")).fix("use `agentengine voice --from a.wav`"))?;
    if options == json!({"test": true}) {
        return super::check::run();
    }
    let number = |key: &str, whole: bool, most: f64| match &options[key] {
        Value::Null => Ok(0.),
        value => value.as_f64().filter(|n| (0. ..=most).contains(n) && !(whole && n.fract() != 0.)).ok_or_else(|| {
            Fault::new(format!("`--{key}` cannot be {value}"))
                .fix(format!("use a {}number from 0 to {most}", if whole { "whole " } else { "" }))
        }),
    };
    let way = Way {
        loss: number("loss", false, 100.)? as f32 / 100.,
        jitter: number("jitter", true, 500.)? as u32,
        seed: options["seed"].as_u64().unwrap_or(1),
    };
    let from = options["from"]
        .as_str()
        .ok_or_else(|| Fault::new("there is no speech to send").fix("name a WAV: `agentengine voice --from a.wav`"))?;
    let said = wav(Path::new(from))?;
    let game = options["game"].as_str().map(|file| wav(Path::new(file))).transpose()?;
    let (value, heard) = measure(&said, game.as_deref(), way)?;
    if let Some(out) = options["out"].as_str() {
        let pcm: Vec<i16> = heard.iter().map(|s| (s.clamp(-1., 1.) * 32767.) as i16).collect();
        // A new file. The old one can have a second name, such as that of the speech.
        let new = format!("{out}.new");
        std::fs::write(&new, crate::sound::wav(RATE, &pcm))
            .and_then(|()| std::fs::rename(&new, out).inspect_err(|_| drop(std::fs::remove_file(&new))))
            .map_err(|e| Fault::new(format!("cannot write {out}: {e}")).fix("name a file in a folder that exists"))?;
    }
    Ok(value)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Words of 400 ms with a pause of 200 ms.
    pub fn words(pitch: f32) -> Vec<f32> {
        let mut babble = Babble::new(pitch);
        let sample = |i: usize| {
            let loud = real::sinf(TAU * i as f32 / RATE as f32 / 1.2).abs();
            babble.next() * real::powf(loud, 0.3) * f32::from(u8::from(i % (SECOND * 3 / 5) < SECOND * 2 / 5))
        };
        (0..3 * SECOND).map(sample).collect()
    }

    #[test]
    fn a_line_with_faults_is_told_from_a_good_one_and_repeats_with_its_seed() -> Result {
        // The echo of a higher voice, all tone and no breath, takes seconds to go.
        let (said, game) = (words(210.), words(150.));
        let trial = |loss, jitter| measure(&said, Some(&game), Way { loss, jitter, seed: 3 });
        let (good, _) = trial(0., 0)?;
        assert_eq!((&good["packets"]["lost"], &good["packets"]["filled"]), (&json!(0), &json!(0)));
        assert!(good["distance_db"].as_f64().is_some_and(|db| db < 9.), "{good}");
        assert!(good["delay_ms"].as_u64().is_some_and(|ms| (20..100).contains(&ms)), "{good}");
        assert!(good["echo_db"].as_f64().is_some_and(|db| db > 30.), "{good}");
        let (bad, heard) = trial(0.1, 40)?;
        assert!(bad["packets"]["lost"].as_u64() > Some(5) && bad["packets"]["repaired"].as_u64() > Some(2), "{bad}");
        assert!(bad["delay_ms"].as_u64() > good["delay_ms"].as_u64(), "{bad}");
        assert!(bad["longest_delay_ms"].as_u64() < Some(150), "{bad}");
        assert_eq!((bad, heard), trial(0.1, 40)?);
        // The game in the room says nothing about the line: both take the same way.
        assert_eq!(good["distance_db"], good["clean_distance_db"], "{good}");
        assert_eq!(good["pieces"]["found"], good["pieces"]["all"], "{good}");
        let (torn, _) = trial(0., 500)?;
        assert!(torn["delay_ms"].is_null() && torn["pieces"]["all"].as_u64() > Some(5), "{torn}");
        // Without an echo there is nothing to remove.
        let (still, _) = measure(&said, Some(&[0.; SECOND]), Way { loss: 0., jitter: 0, seed: 3 })?;
        assert!(still["echo_db"].is_null() && still["no_echo"].is_string() && good["no_echo"].is_null(), "{still}");
        let (gone, heard) = trial(1., 0)?;
        assert!(gone["delay_ms"].is_null() && heard.iter().all(|s| *s == 0.), "{gone}");
        Ok(())
    }

    #[test]
    fn a_file_goes_in_and_a_file_comes_out() -> Result {
        let folder = tempfile::tempdir()?;
        let file = |name: &str| folder.path().join(name).display().to_string();
        let save = |name: &str, samples: &[f32]| {
            let pcm: Vec<i16> = samples.iter().map(|s| (s * 32767.) as i16).collect();
            std::fs::write(file(name), crate::sound::wav(RATE, &pcm))
        };
        save("a.wav", &words(170.)[..SECOND])?;
        save("still.wav", &[0.; SECOND])?;
        save("short.wav", &words(170.)[..SECOND / 8])?;
        std::fs::write(file("no.wav"), "text")?;
        let answer = run(&json!({"from": file("a.wav"), "out": file("b.wav"), "loss": 5}).to_string())?;
        assert!(answer["echo_db"].is_null() && answer["seconds"] == 1., "{answer}");
        assert!(wav(Path::new(&file("b.wav")))?.iter().any(|s| s.abs() > 0.05));
        std::fs::hard_link(file("a.wav"), file("twin.wav"))?;
        let said = std::fs::read(file("a.wav"))?;
        run(&json!({"from": file("a.wav"), "out": file("twin.wav")}).to_string())?;
        assert!(std::fs::read(file("a.wav"))? == said && std::fs::read(file("twin.wav"))? != said);
        for (wrong, part) in [
            (json!({"from": file("none.wav")}), "none.wav"),
            (json!({"from": file("still.wav")}), "louder than"),
            (json!({"from": file("a.wav"), "loss": 130}), "`--loss` cannot be 130"),
            (json!({"from": file("short.wav")}), "less than 0.2 s"),
            (json!({"from": file("a.wav"), "jitter": -1}), "0 to 500"),
            (json!({"from": file("a.wav"), "jitter": 1.5}), "whole number"),
            (json!({"from": file("a.wav"), "game": file("no.wav")}), "this WAV cannot be read"),
            (json!({}), "no speech"),
        ] {
            let fault = run(&wrong.to_string()).unwrap_err();
            assert!(fault.to_string().contains(part) && !fault.fix.is_empty(), "{fault}");
        }
        Ok(())
    }
}
