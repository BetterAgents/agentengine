//! Synthetic room test and optional checks with two independent speech WAVs.
//! Use clips with at least two seconds of speech each for the optional checks.
use super::tests::{Wire, encode, file};
use super::*;
use crate::{File, Mic};
use opus_pure::{Application, OpusDecoder, OpusEncoder};
use std::{env, f32::consts::TAU, fs};

const SECOND: usize = RATE as usize;
const START: usize = 12 * SECOND;
const END: usize = 24 * SECOND;

fn recording(var: &str) -> Vec<f32> {
    let mut mic = File::wav(&fs::read(env::var_os(var).expect(var)).unwrap()).unwrap();
    let mut samples = Vec::new();
    let mut block = [0.; BLOCK];
    while samples.len() < START {
        let n = mic.read(&mut block).unwrap();
        if n == 0 {
            break;
        }
        samples.extend_from_slice(&block[..n]);
    }
    assert!(samples.len() >= 2 * SECOND, "{var} must be at least two seconds long");
    samples
}

fn db(samples: &[f32]) -> f32 {
    10. * (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32 + 1e-12).log10()
}

// Include the cold start, then check that the cancellation is still
// effective at the end of the first second.
fn convergence(mic: &[f32], out: &[f32]) -> (f32, f32) {
    let first = db(&mic[..SECOND]) - db(&out[..SECOND]);
    let end = (4 * SECOND / 5)..SECOND;
    (first, db(&mic[end.clone()]) - db(&out[end]))
}

fn lag(original: &[f32], result: &[f32]) -> usize {
    (0..2400)
        .map(|offset| {
            let correlation = (20000..60000).step_by(3).map(|i| original[i] * result[i + offset]).sum::<f32>();
            (offset, correlation)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap()
        .0
}

// RMS distance in 18 log-spaced bands for every 20 ms of active speech.
fn distance(original: &[f32], result: &[f32]) -> f32 {
    let mut sum = 0.;
    let mut count = 0;
    let n = original.len().min(result.len());
    let bins: Vec<_> = (0..18)
        .map(|band| {
            let hz = 150. * (8000f32 / 150.).powf(band as f32 / 17.);
            (0..FRAME)
                .map(|i| {
                    let weight = 0.5 - 0.5 * (TAU * i as f32 / FRAME as f32).cos();
                    let (s, c) = (TAU * hz / RATE as f32 * i as f32).sin_cos();
                    (weight * c, weight * s)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    for start in (0..n - FRAME).step_by(FRAME) {
        let a = &original[start..start + FRAME];
        if db(a) <= -45. {
            continue;
        }
        let b = &result[start..start + FRAME];
        let mut error = 0.;
        for bin in &bins {
            let power = |frame: &[f32]| {
                let mut re = 0.;
                let mut im = 0.;
                for (x, (c, s)) in frame.iter().zip(bin) {
                    re += x * c;
                    im += x * s;
                }
                10. * ((re * re + im * im) / FRAME as f32 + 1e-7).log10()
            };
            error += (power(a) - power(b)).powi(2);
        }
        sum += (error / bins.len() as f32).sqrt();
        count += 1;
    }
    sum / count as f32
}

struct Random(u32);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / 16777216.
    }
}

// A direct arrival and a diffuse tail that decays 60 dB in 200 ms.
fn room(render: &[f32], random: &mut Random) -> Vec<f32> {
    let mut echo = vec![0.; render.len()];
    for i in 0usize..9600 {
        let r = random.next() * 2. - 1.;
        if i == 0 || !i.is_multiple_of(7) {
            continue;
        }
        let gain = r * (-6.9 * i as f32 / 9600.).exp() * 0.05 * 2.6;
        for (s, x) in echo[i..].iter_mut().zip(render) {
            *s += gain * x;
        }
    }
    for (s, x) in echo[40..].iter_mut().zip(render) {
        *s += 0.5 * x;
    }
    echo
}

fn process(mic: &[f32], reference: Option<&[f32]>, speech_start: usize) -> (Vec<f32>, usize, usize) {
    let mut clean = Clean::new(reference.is_some());
    let mut out = Vec::with_capacity(mic.len());
    let mut false_opens = 0;
    let mut true_opens = 0;

    for (i, block) in mic.chunks_exact(BLOCK).enumerate() {
        let mut dest = [0.; BLOCK];
        let far = reference.map(|r| r[i * BLOCK..(i + 1) * BLOCK].try_into().unwrap());
        let vad = clean.process(block.try_into().unwrap(), far, &mut dest).unwrap();
        if vad {
            if i * BLOCK < speech_start {
                false_opens += 1;
            } else {
                true_opens += 1;
            }
        }
        out.extend(dest);
    }
    (out, false_opens, true_opens)
}

#[test]
fn talk_converges_during_the_first_second_of_far_speech() {
    let far = super::tests::syllables(1);
    let mut random = Random(3);
    let response = room(&far, &mut random);
    for ms in [60, 180] {
        let mic = (0..SECOND)
            .map(|i| {
                let echo = i.checked_sub(ms * 48).map_or(0., |j| response[j]);
                (echo + (random.next() - 0.5) * 0.004).clamp(-1., 1.)
            })
            .collect::<Vec<_>>();
        let (out, wrong, _) = process(&mic, Some(&far), SECOND);
        let (first, converged) = convergence(&mic, &out);
        println!("synthetic room, {ms} ms delay, first second reduction {first:.1} dB, last 200 ms {converged:.1} dB");
        assert_eq!(wrong, 0);
        assert!(first >= 43. && converged >= 55., "{ms} ms, first second {first:.1} dB, last 200 ms {converged:.1} dB");
    }
}

fn baseline(near: &[f32]) -> f32 {
    let mut enc = OpusEncoder::new(RATE as i32, 1, Application::Voip).unwrap();
    enc.bitrate_bps = 24000;
    enc.complexity = 5;
    enc.use_inband_fec = true;
    enc.packet_loss_perc = 10;
    let mut dec = OpusDecoder::new(RATE as i32, 1).unwrap();
    let mut decoded = Vec::new();
    let mut total = 0;
    let mut max = 0;
    for input in near.chunks_exact(FRAME) {
        let mut bytes = [0; 250];
        let n = enc.encode(input, FRAME, &mut bytes).unwrap();
        total += n;
        max = max.max(n);
        let mut block = [0.; FRAME];
        assert_eq!(dec.decode(&bytes[..n], FRAME, &mut block).unwrap(), FRAME);
        decoded.extend(block);
    }
    let delay = lag(near, &decoded);
    let d = distance(near, &decoded[delay..]);
    let average = total as f32 * FRAME as f32 / decoded.len() as f32;
    println!("codec average {average:.2} bytes, max {max}, delay {delay} samples, distance {d:.3}");
    d
}

fn decode(packets: &[Packet], length: usize, lost: &[bool], repair: bool) -> Vec<f32> {
    let mut decoder = OpusDecoder::new(RATE as i32, 1).unwrap();
    let mut samples = vec![0.; length];
    for (i, packet) in packets.iter().enumerate() {
        let start = packet.number as usize * FRAME;
        let output = &mut samples[start..start + FRAME];
        let n = if !lost[i] {
            decoder.decode(&packet.data, FRAME, output)
        } else if repair && !packet.last && i + 1 < packets.len() && !lost[i + 1] {
            decoder.decode_fec(&packets[i + 1].data, FRAME, output)
        } else {
            decoder.decode(&[], FRAME, output)
        }
        .unwrap();
        assert_eq!(n, FRAME);
        if packet.last {
            decoder.reset_state().unwrap();
        }
    }
    samples
}

fn check_packets(near: &[f32]) {
    let reference = baseline(near);
    let packets = encode(near);
    assert_eq!(packets, encode(near));
    let bytes = packets.iter().map(|p| p.data.len()).sum::<usize>() as f32 / packets.len() as f32;
    let max = packets.iter().map(|p| p.data.len()).max().unwrap();
    assert!(max <= 250 && packets.iter().all(|p| !p.data.is_empty()));
    let received = decode(&packets, near.len(), &vec![false; packets.len()], true);
    let lag = lag(near, &received);
    let score = distance(near, &received[lag..]);
    println!(
        "sender {} packets, average {bytes:.2} bytes, max {max}, delay {lag} samples, distance {score:.3}",
        packets.len()
    );
    for (loss, burst) in [(0.05, false), (0.10, false), (0.20, false), (0.05, true)] {
        let mut random = Random(9);
        let mut previous = false;
        let lost = packets
            .iter()
            .map(|_| {
                previous = random.next() < if burst && previous { 0.5 } else { loss };
                previous
            })
            .collect::<Vec<_>>();
        let missing = 100. * lost.iter().filter(|&&v| v).count() as f32 / packets.len() as f32;
        let repaired = distance(&received, &decode(&packets, near.len(), &lost, true));
        let concealed = distance(&received, &decode(&packets, near.len(), &lost, false));
        println!("loss {missing:.1}% burst {burst} repaired {repaired:.3}, concealed {concealed:.3}");
        assert!(repaired < concealed);
    }
    assert!((score - reference).abs() <= 0.3);
}

#[test]
#[ignore = "set VOICE_NEAR and VOICE_FAR to two recordings of speech"]
fn talk_trial() {
    let near = recording("VOICE_NEAR");
    let far = recording("VOICE_FAR");
    println!("near {} samples {:.1} dB, far {} samples {:.1} dB", near.len(), db(&near), far.len(), db(&far));
    check_packets(&near);
    let quiet = near.iter().map(|v| 0.05 * v).collect::<Vec<_>>();
    let (boost, _, spoken) = process(&quiet, None, 0);
    println!("quiet speech {:.1} dB -> {:.1} dB, {spoken} active 10 ms blocks", db(&quiet), db(&boost));
    assert!(spoken > quiet.len() / BLOCK / 3 && db(&boost) > db(&quiet) + 6.);

    let far = far.iter().copied().cycle().take(END + SECOND).map(|v| v * 0.8).collect::<Vec<_>>();
    // With headphones the render tap contains strong playback but the mic
    // has none of it. Quiet near speech must still get through.
    let (boost, _, spoken) = process(&quiet, Some(&far), 0);
    println!("quiet speech with playback {:.1} dB -> {:.1} dB, {spoken} active blocks", db(&quiet), db(&boost));
    assert!(spoken > quiet.len() / BLOCK / 4 && db(&boost) > db(&quiet) + 3.);
    let silent = vec![0.; near.len()];
    for (name, reference) in [("headphones", &far[..]), ("silent reference", &silent[..])] {
        let (out, _, spoken) = process(&near, Some(reference), 0);
        let delay = lag(&near, &out);
        let score = distance(&near, &out[delay..]);
        println!("{name}, delay {delay} samples, distance {score:.3}, {spoken} active blocks");
        assert!(score < 11. && spoken > near.len() / BLOCK / 3);
    }
    let mut random = Random(3);
    let response = room(&far, &mut random);
    // Two independent noise draws at 60 ms preserve the trial's noise
    // sequence for the subsequent delay and clock mismatch cases.
    for (ms, ppm) in [(60, 0), (60, 0), (180, 0), (60, 100), (60, -100), (180, 100), (180, -100)] {
        let input = (0..END)
            .map(|i| {
                let j = (i as f64 * (1. + ppm as f64 * 1e-6)) as usize;
                let e = j.checked_sub(ms * 48).map_or(0., |k| response[k]);
                let speech = i.checked_sub(START).and_then(|k| near.get(k)).copied().unwrap_or(0.);
                (e + speech + (random.next() - 0.5) * 0.004).clamp(-1., 1.)
            })
            .collect::<Vec<_>>();
        if ms == 60 && ppm == 0 {
            let start = input.iter().zip(&near).map(|(a, b)| (a + b).clamp(-1., 1.)).collect::<Vec<_>>();
            let (cold, _, _) = process(&start, Some(&far), 0);
            let delay = lag(&near, &cold);
            let score = distance(&near, &cold[delay..]);
            println!("simultaneous start, distance {score:.3}, first second {:.1} dB", db(&cold[..SECOND]));
            assert!(score < 11.);
        }
        let level = db(&input[6 * SECOND..START]);
        let untreated = distance(&near, &input[START..]);
        let (out, wrong, spoken) = process(&input, Some(&far), START);
        let speech = &out[START..];
        let score = distance(&near, &speech[lag(&near, speech)..]);
        let reduction = level - db(&out[6 * SECOND..START]);
        let (first, converged) = convergence(&input, &out);
        println!("{ms} ms {ppm} ppm, first second reduction {first:.1} dB, last 200 ms {converged:.1} dB");
        let mut talk = Talker::new(Box::new(file(&input)), None, How { open: true, ..How::default() }).unwrap();
        let wire = Wire { loss: 0.10, ..Wire::default() };
        for (i, reference) in far[..END].chunks_exact(BLOCK).enumerate() {
            talk.advance(i == 0, &wire, Ok(Some(reference.try_into().unwrap()))).unwrap();
        }
        let packets = wire.packets.into_inner().unwrap();
        let echoes = packets.iter().filter(|p| (p.number as usize) * FRAME < START).count();
        let decoded = decode(&packets, END, &vec![false; packets.len()], true);
        let received = &decoded[START..];
        let end_to_end = distance(&near, &received[lag(&near, received)..]);
        println!(
            "{ms} ms {ppm} ppm, mic 6-12 s {level:.1} dB, echo 0-1 s {:.1}, 1-3 s {:.1}, 6-12 s {:.1} dB, \
                  reduction {reduction:.1} dB, double-talk {score:.3} (raw {untreated:.3}, decoded {end_to_end:.3}), \
                  {wrong} false and {spoken} true detections, {echoes} echo packets, {} total",
            db(&out[..SECOND]),
            db(&out[SECOND..3 * SECOND]),
            db(&out[6 * SECOND..START]),
            packets.len()
        );
        assert_eq!((wrong, echoes), (0, 0));
        assert!(spoken > near.len() / BLOCK / 3 && !packets.is_empty());
        assert!(first >= 55. && converged >= 55., "first second {first:.1} dB, last 200 ms {converged:.1} dB");
        assert!(reduction >= 55. && score < 11.);
    }
}

#[test]
#[ignore = "timing in a quiet run with VOICE_NEAR and VOICE_FAR"]
fn talk_cost() {
    let near = recording("VOICE_NEAR");
    let far = recording("VOICE_FAR");
    let wire = Wire { loss: 0.10, ..Wire::default() };
    let mut talk = Talker::new(Box::new(file(&near)), None, How::default()).unwrap();
    let mut costs = [Vec::new(), Vec::new()];
    for (i, reference) in far.chunks_exact(BLOCK).cycle().take(near.len() / BLOCK).enumerate() {
        let render = reference.try_into().unwrap();
        let start = std::time::Instant::now();
        talk.advance(true, &wire, Ok(Some(render))).unwrap();
        let elapsed = start.elapsed();
        if i >= 100 {
            costs[i % 2].push(elapsed);
        }
    }
    for (label, mut times) in ["capture and clean", "capture, clean and send"].into_iter().zip(costs) {
        times.sort_unstable();
        let median = times[times.len() / 2];
        let p99 = times[times.len() * 99 / 100];
        println!("{label} per 10 ms, median {median:?}, p99 {p99:?}");
    }
}
