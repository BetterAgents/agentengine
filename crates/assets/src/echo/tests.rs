use super::*;
use crate::{Assets, Root, cook_for_edit, write_pack};
use agentengine_core::math::real;
use std::fs;

fn room() -> Table {
    let mut table = Table {
        seconds: 1.5,
        early: [[[0; 4]; 20]; 4],
        late: [[0; 92]; 4],
        from: [-30, 40, 80],
        reflections: vec![Reflection { delay: 0.012, gain: [0.8, 0.7, 0.3, 0.1], from: [-1., 0., 0.] }],
    };
    table.early[1][2][3] = 201;
    table.late[2][13] = 110;
    table
}

#[test]
fn table_layout_version_length_and_ranges() {
    let mut table = room();
    let bytes = table.encode().unwrap();
    assert_eq!(bytes.len(), 732);
    assert_eq!(&bytes[..4], b"AER1");
    assert_eq!(bytes[8], 1);
    assert_eq!(bytes[9 + 80 + 8 + 3], 201);
    assert_eq!(bytes[9 + 320 + 184 + 13], 110);
    assert_eq!(&bytes[697..700], &[226, 40, 80]);
    assert_eq!(&bytes[700..704], &0.012_f32.to_le_bytes());
    assert_eq!(Table::read(&bytes).unwrap(), table);
    for n in 0..bytes.len() {
        assert!(Table::read(&bytes[..n]).is_err());
    }
    assert!(Table::read(&[&bytes[..], &[0]].concat()).is_err());
    for (at, value) in [(3, b'2'), (8, 25), (697, 127)] {
        let mut wrong = bytes.clone();
        wrong[at] = value;
        assert!(Table::read(&wrong).is_err());
    }
    for (at, value) in [(4, 0.), (4, 7.), (700, 0.21), (704, -1.), (708, 4.1), (724, 0.1), (728, f32::NAN)] {
        let mut wrong = bytes.clone();
        wrong[at..at + 4].copy_from_slice(&value.to_le_bytes());
        assert!(Table::read(&wrong).is_err());
    }
    table.reflections.resize(24, table.reflections[0]);
    assert_eq!(table.encode().unwrap().len(), Table::MAX_BYTES);
    table.reflections.push(table.reflections[0]);
    assert!(table.encode().is_err());
    table.reflections.clear();
    assert_eq!(table.encode().unwrap().len(), 700);
    table.from = [127; 3];
    assert!(table.encode().is_err());
}

fn wave(tag: u16, bits: u16, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
    let stride = channels * (bits / 8);
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data.len() as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0");
    bytes.extend(tag.to_le_bytes());
    bytes.extend(channels.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * u32::from(stride)).to_le_bytes());
    bytes.extend(stride.to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}

pub(crate) fn mono(rate: u32, samples: &[i16]) -> Vec<u8> {
    wave(1, 16, 1, rate, &samples.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<_>>())
}

#[test]
fn trim_the_two_ears_together_and_preserve_polarity_at_every_rate() {
    for rate in [8000, 22050, 44100, 48000, 96000, 192000] {
        let mut samples = vec![[0i16; 2]; 37 + rate / 10];
        samples[37] = [20000, 0];
        samples[37 + rate / 50] = [10000, -10000];
        let data: Vec<_> = samples.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
        let (out, delay) = wav::read(&wave(1, 16, 2, rate as u32, &data)).unwrap();
        assert_eq!(out.len(), 4800 + 2 * delay);
        let last = out.iter().enumerate().max_by(|a, b| a.1[1].abs().total_cmp(&b.1[1].abs())).unwrap().0;
        assert_eq!(last, delay + 960, "{rate} Hz, frame {last}");
        assert!(out[delay][0] > 0. && out[delay][1] == 0.);
        assert!(out[last][0] > 0. && out[last][0] == -out[last][1]);
        assert!((out[last][0] * 2. - out[delay][0]).abs() < 0.001);
    }
}

#[test]
fn a_delayed_ear_has_the_whole_same_impulse_including_the_leading_lobe() {
    for rate in [8000, 22000, 44000, 48000, 96000, 192000] {
        let mut samples = vec![[0i16; 2]; rate / 200 + 1];
        samples[0][0] = 30000;
        samples[rate / 200][1] = 30000;
        let data: Vec<_> = samples.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
        let (out, delay) = wav::read(&wave(1, 16, 2, rate as u32, &data)).unwrap();
        let shifted = RATE as usize / 200;
        assert_eq!(out.len() - shifted, 2 * delay + (RATE as usize).div_ceil(rate));
        for (a, b) in out.iter().zip(&out[shifted..]) {
            assert!((a[0] - b[1]).abs() < 1e-6, "{rate} Hz {a:?} {b:?}");
        }
        if rate == 8000 {
            assert_eq!(delay, 96);
            assert!(out[delay - 1][0] > 0.8);
        }
    }
}

#[test]
fn a_delayed_return_is_an_impulse_at_every_rate() {
    for rate in [8000, 22050, 44100, 48000, 96000, 192000] {
        let mut samples = vec![0; rate * 3 / 100];
        samples[0] = 30000;
        samples[rate / 50] = 27000;
        let (out, delay) = wav::read(&mono(rate as u32, &samples)).unwrap();
        let fit = Fit::recording(&out, delay);
        assert!((fit.delay - 0.02).abs() < 0.001, "{fit:?}");
    }
}

#[test]
fn downsampling_filters_the_octave_above_the_new_nyquist_frequency() {
    let mut signal = vec![[0i16; 2]; 9600];
    signal[0] = [30000; 2];
    for (i, pair) in signal[1..4000].iter_mut().enumerate() {
        let t = (i + 1) as f64 / 96000.;
        *pair = [12000., 36000.].map(|hz| (8000. * real::sin(std::f64::consts::TAU * t * hz)) as i16);
    }
    let data: Vec<_> = signal.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
    let (out, _) = wav::read(&wave(1, 16, 2, 96000, &data)).unwrap();
    let peak = |ear: usize| out[100..1900].iter().map(|pair| pair[ear].abs()).fold(0., f32::max);
    assert!((peak(0) - 8000. / 32768.).abs() < 0.001 && peak(1) < 0.001, "{} and {}", peak(0), peak(1));
}

#[test]
fn extensible_wave_checks_the_whole_format_and_channel_layout() {
    let mut bytes = wave(0xfffe, 24, 2, RATE, &[0, 0, 64, 0, 0, 192]);
    bytes.splice(36..36, [22, 0, 24, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    bytes[4] += 24;
    bytes[16] = 40;
    assert_eq!(wav::read(&bytes).unwrap().0, [[0.5, -0.5]]);
    for i in [36, 38, 40, 44, 59] {
        let mut wrong = bytes.clone();
        wrong[i] = 255;
        assert!(wav::read(&wrong).is_err(), "{i}");
    }
}

#[test]
fn a_subthreshold_tail_cannot_move_one_ear_at_the_six_second_cutoff() {
    let mut data = vec![0; 576000 * 8];
    for i in [0, 1, 480, 481] {
        let at = 8 * i + usize::from(i >= 480) * 4;
        data[at..at + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    let silence = 1e-5_f32;
    for tail in [1e-8, silence.next_down(), silence, silence.next_up()] {
        data[575999 * 8..575999 * 8 + 4].copy_from_slice(&tail.to_le_bytes());
        let (out, delay) = wav::read(&wave(3, 32, 2, 96000, &data)).unwrap();
        assert_eq!(out.len(), FRAMES);
        if tail <= silence {
            assert!(delay > 0 && out[delay - 1][0] < -0.09, "tail {tail}, delay {delay}");
            for i in 0..40 {
                assert!((out[i][0] - out[240 + i][1]).abs() < 1e-6);
            }
        } else {
            assert!(out[FRAMES - 1][0] > 0.);
        }
    }
}

#[test]
fn leading_silence_and_attack_use_the_same_cutoffs_for_both_ears() {
    let silence = 1e-5f32;
    for level in [silence.next_down(), silence, silence.next_up()] {
        let data: Vec<_> = [0., -level, 1., 0.].into_iter().flat_map(f32::to_le_bytes).collect();
        let (out, _) = wav::read(&wave(3, 32, 2, RATE, &data)).unwrap();
        assert_eq!(out.len(), if level > silence { 2 } else { 1 });
    }
    for start in [0.5f32.next_down(), 0.5, 0.5f32.next_up()] {
        let mut samples = vec![0.; 9600];
        samples[0] = start;
        samples[2400] = 1.;
        let data: Vec<_> = samples.into_iter().flat_map(f32::to_le_bytes).collect();
        assert_eq!(wav::read(&wave(3, 32, 1, RATE, &data)).is_ok(), start >= 0.5);
    }
}

#[test]
fn dividing_a_reflection_does_not_quieten_the_fitted_room() {
    let mut table = room();
    table.early = [[[0; 4]; 20]; 4];
    table.late = [[0; 92]; 4];
    let tap = Reflection { delay: 0.025, gain: [1.; 4], from: [0., 0., 1.] };
    table.reflections = vec![tap];
    let one = Fit::baked(&table);
    assert_eq!(one.early, 1.);
    table.reflections = vec![Reflection { gain: [0.0625; 4], ..tap }; 16];
    assert_eq!(Fit::baked(&table), one);
    // Two different arrivals still contribute independent energy.
    for tap in &mut table.reflections[8..] {
        tap.delay += 0.01;
    }
    assert!((Fit::baked(&table).early - 0.5f32.sqrt()).abs() < 1e-6);
    for tap in &mut table.reflections[8..] {
        tap.delay = 0.025;
        tap.from = [0., 0., -1.];
    }
    assert!((Fit::baked(&table).early - 0.5f32.sqrt()).abs() < 1e-6);
    for tap in &mut table.reflections[8..] {
        tap.from = [0., 0., 1.];
        tap.delay += 0.25 / RATE as f32;
    }
    assert_eq!(Fit::baked(&table), one);
}

#[test]
fn a_quieter_continuation_cannot_hide_a_sustained_sweep() {
    for (change, rest) in [(8000, 12000.), (8000, 11000.), (8000, 13000.), (1600, 12000.), (800, 6000.)] {
        let sweep: Vec<_> = (0..16001)
            .map(|i| {
                let t = f64::from(i) / 8000.;
                let gain = if i < change { 30000. } else { rest };
                (gain * real::sin(5000. * t * t + 3. * t)) as i16
            })
            .collect();
        assert!(wav::read(&mono(8000, &sweep)).is_err_and(|fault| fault.fix.contains("deconvolve")), "{change} {rest}");
    }
}

#[test]
fn a_loud_impulse_followed_by_a_dense_diffuse_decay_is_a_response() {
    for silence in [67, 66, 68, 0, 160] {
        let mut seed = 13u32;
        let mut samples = vec![0; 48000];
        samples[0] = 30000;
        for (i, sample) in samples.iter_mut().enumerate().skip(1 + silence) {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let sign = if seed & (1 << 31) == 0 { 1. } else { -1. };
            *sample = (sign * 30000. * real::pow(10., -3. * i as f64 / 48000.)) as i16;
        }
        assert!(wav::read(&mono(8000, &samples)).is_ok(), "{silence}");
    }
}

#[test]
fn a_fading_tone_may_keep_its_pitch_or_change_it() {
    for rate in [8000, 44100, 96000] {
        for slope in [0., -700., 700.] {
            let mut samples = vec![[0i16; 2]; rate];
            samples[0] = [30000; 2];
            for (i, sample) in samples.iter_mut().enumerate().skip(1) {
                let t = i as f64 / rate as f64;
                let angle = std::f64::consts::TAU * t * (1000. + 0.5 * slope * t);
                sample[1] = (6000. * real::sin(angle) * real::pow(10., -1.5 * t)) as i16;
            }
            let data: Vec<_> = samples.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
            let heard = wav::read(&wave(1, 16, 2, rate as u32, &data));
            assert!(heard.is_ok(), "{rate} Hz, {slope} Hz/s");
        }
    }
}

#[test]
fn a_slowly_decaying_dense_room_is_not_a_sweep() {
    let mut seed = 15u32;
    let mut samples: Vec<_> = (0..48000)
        .map(|i| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = f64::from(seed) / f64::from(u32::MAX) - 0.5;
            (59000. * noise * real::pow(10., -3. * f64::from(i) / 48000.)) as i16
        })
        .collect();
    samples[0] = 30000;
    assert!(wav::read(&mono(8000, &samples)).is_ok());
}

#[test]
fn fading_room_modes_can_ring_and_beat_but_a_steady_tone_is_no_echo() {
    for rate in [8000, 44100, 96000] {
        let seconds = |i| f64::from(i) / f64::from(rate);
        let tone = |cycles| real::cos(std::f64::consts::TAU * cycles);
        for (low, high) in [(30., 30.), (50., 50.), (90., 90.), (50., 52.), (50., 85.)] {
            let mut samples: Vec<_> = (0..rate)
                .map(|i| {
                    let t = seconds(i);
                    let a = 11500. * tone(low * t) * real::pow(10., -3. * t);
                    let b = 9000. * tone(high * t) * real::pow(10., -2. * t);
                    (a + b) as i16
                })
                .collect();
            samples[0] = 30000;
            let heard = wav::read(&mono(rate, &samples));
            assert!(heard.is_ok(), "{rate} Hz, modes {low} and {high}, {:?}", heard.err());
        }
        let steady: Vec<_> = (0..rate).map(|i| (30000. * tone(30. * seconds(i))) as i16).collect();
        assert!(wav::read(&mono(rate, &steady)).is_err_and(|f| f.cause.contains("does not fade")), "{rate} Hz");
    }
}

#[test]
fn beating_bass_modes_can_fade_together_over_six_seconds() {
    for (low, high) in [(78., 82.), (48., 52.), (61., 67.)] {
        let mut samples: Vec<_> = (0..48000)
            .map(|i| {
                let t = f64::from(i) / 8000.;
                let phase = std::f64::consts::TAU * t;
                (12000. * (real::cos(low * phase) - real::cos(high * phase)) * real::pow(10., -0.5 * t)) as i16
            })
            .collect();
        samples[0] = 30000;
        let heard = wav::read(&mono(8000, &samples));
        assert!(heard.is_ok(), "{low} and {high} Hz, {:?}", heard.err());
    }
}

#[test]
fn a_short_ringing_return_can_follow_a_click() {
    for rate in [8000, 48000] {
        for hz in [35., 70., 135.] {
            let mut samples = vec![0; 3 * rate / 10];
            samples[0] = 30000;
            for (i, value) in samples[rate / 40..].iter_mut().enumerate() {
                let t = i as f64 / rate as f64;
                let phase = std::f64::consts::TAU * t;
                *value = (20000. * real::cos(hz * phase) * real::pow(10., -10. * t)) as i16;
            }
            assert!(wav::read(&mono(rate as u32, &samples)).is_ok(), "{hz} Hz at {rate}");
        }
    }
}

#[test]
fn dense_falling_tails_and_separate_loud_returns_are_valid() {
    for rate in [8000, 48000, 96000] {
        let mut seed = 13u32;
        let mut samples: Vec<_> = (0..rate * 2)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = f64::from(seed) / f64::from(u32::MAX) - 0.5;
                (50000. * noise * real::pow(10., -3. * i as f64 / rate as f64)) as i16
            })
            .collect();
        samples[0] = 30000;
        samples[rate..rate + rate / 1000].fill(-26000);
        let (out, _) = wav::read(&mono(rate as u32, &samples)).unwrap();
        assert!(out[RATE as usize..][..200].iter().any(|pair| pair[0] < -0.5));
    }
}

/// What a pair of microphones takes home from a hall: noise all the time, `lead` ms of air, the
/// direct sound, which reaches the second ear 12 frames later, and `echo` dB below it a tail of 1.2 s.
fn hall(rate: usize, noise: f64, lead: usize, echo: f64) -> Vec<u8> {
    let mut seed = 13u32;
    let mut white = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX) * 2. - 1.
    };
    let level = |db: f64| real::pow(10., db / 20.);
    let start = rate * lead / 1000;
    let mut data = Vec::new();
    for i in 0..start + 2 * rate {
        for ear in 0..2 {
            let at = (i as f64 - start as f64 - 12. * ear as f64) / rate as f64;
            let mut x = level(noise) * white();
            // The loudspeaker rings for a moment.
            if at >= 0. {
                x += real::cos(at * 9000.) * real::pow(10., -3. * at / 0.002);
            }
            if at >= 0.012 {
                x += level(echo) * white() * real::pow(10., -3. * at / 1.2);
            }
            data.extend(((x * 0.9 * 32767.).clamp(-32767., 32767.) as i16).to_le_bytes());
        }
    }
    wave(1, 16, 2, rate as u32, &data)
}

#[test]
fn a_recording_with_noise_and_air_before_the_sound_is_cut_to_just_before_it() {
    for rate in [44100, 48000, 96000] {
        for (noise, lead) in [-60., -80.].into_iter().flat_map(|noise| [5, 30, 200].map(|lead| (noise, lead))) {
            let (out, attack) = wav::read(&hall(rate, noise, lead, -15.))
                .unwrap_or_else(|fault| panic!("{rate} Hz, noise {noise} dB, {lead} ms: {fault}"));
            // At most a millisecond of air is left, besides what a change of rate adds.
            assert!(attack <= 48 + 32, "{rate} Hz, noise {noise} dB, {lead} ms: {attack}");
            let peak = out.iter().flatten().fold(0f32, |peak, x| peak.max(x.abs()));
            let first = |ear: usize| out.iter().position(|pair| pair[ear].abs() > 0.5 * peak).unwrap();
            assert!(first(0).abs_diff(attack) <= 1, "{} {attack}", first(0));
            let apart = (first(1) - first(0)) as f64 * rate as f64 / f64::from(RATE);
            assert!((apart - 12.).abs() < 1.5, "{rate} Hz: the ears are {apart} frames apart");
        }
    }
}

#[test]
fn a_sound_that_swells_is_refused_and_told_where_to_cut() {
    // Somebody speaks before the clap.
    let mut samples = vec![0i16; 48000];
    for (i, x) in samples[4800..9600].iter_mut().enumerate() {
        *x = (3000. * real::sin(i as f64 * 0.05)) as i16;
    }
    samples[24000] = 30000;
    let fault = wav::read(&mono(RATE, &samples)).unwrap_err();
    assert!(fault.cause.contains("loud start") && fault.fix.contains("cut the first 0.499 s"), "{fault}");
    assert!(wav::read(&mono(RATE, &samples[23952..])).is_ok());
}

#[test]
fn the_direct_sound_is_left_out_of_a_place_but_not_of_a_radio() {
    let energy = |part: &[[f32; 2]]| part.iter().flatten().map(|x| f64::from(*x).powi(2)).sum::<f64>();
    let cooked = |bytes: &[u8]| {
        let (whole, attack) = wav::read(bytes).unwrap();
        let mut left = whole.clone();
        leave_out_direct(&mut left, attack);
        assert_eq!(left.len(), whole.len());
        (whole, left, attack)
    };
    for (echo, share) in [(-10., 0.04), (-20., 0.27), (-30., 0.79)] {
        let (whole, left, attack) = cooked(&hall(48000, -80., 30, echo));
        assert!(left[..attack + 96].iter().all(|pair| *pair == [0.; 2]));
        assert_eq!(left[attack + 160..], whole[attack + 160..], "nothing else changes, and no gap closes");
        let direct = 1. - energy(&left[attack..]) / energy(&whole);
        assert!((direct - share).abs() < 0.02, "echoes at {echo} dB, a direct sound of {direct}");
        let fit = Fit::recording(&left, attack);
        assert!((fit.delay - 0.012).abs() < 0.001, "{fit:?}");
    }
    // 300 to 3400 Hz, over in a few milliseconds.
    let radio: Vec<_> = (0..4800)
        .map(|i| {
            let t = f64::from(i) / 48000.;
            (30000. * real::cos(12000. * t) * real::pow(10., -t / 0.001)) as i16
        })
        .collect();
    let (whole, left, _) = cooked(&mono(RATE, &radio));
    assert_eq!(whole, left);
    // Each pass through a spring is a longer chirp from high to low, and nothing of it is direct.
    let mut spring = vec![0i16; 96000];
    for k in 1..14 {
        let length = 288 * k;
        for i in 0..length {
            let t = i as f64 / 48000.;
            let cycles = 4000. * t - 1800. * t * t / (length as f64 / 48000.);
            let x = real::pow(0.75, k as f64) * real::sin(std::f64::consts::TAU * cycles);
            spring[1584 * (k - 1) + i] += (20000. * x) as i16;
        }
    }
    let (whole, left, _) = cooked(&mono(RATE, &spring));
    assert!(energy(&left) > 0.9 * energy(&whole));
    // The far end of a pipe sends the sound back, turned over.
    let mut pipe = vec![0i16; 48000];
    for k in 0..40 {
        pipe[k * 420] = (30000. * real::pow(-0.8, k as f64)) as i16;
    }
    let (whole, left, _) = cooked(&mono(RATE, &pipe));
    assert_eq!((left[0], &left[420..]), ([0.; 2], &whole[420..]));
}

#[test]
fn a_final_return_has_priority_over_filter_padding_at_six_seconds() {
    for (rate, last) in [(8000, 47999), (96000, 575998), (192000, 1151999)] {
        let mut bytes = vec![0; 6 * rate * 4];
        bytes[..2].copy_from_slice(&30000i16.to_le_bytes());
        bytes[last * 4 + 2..last * 4 + 4].copy_from_slice(&30000i16.to_le_bytes());
        let (out, delay) = wav::read(&wave(1, 16, 2, rate as u32, &bytes)).unwrap();
        assert_eq!(out.len(), FRAMES);
        assert!(out[delay][0] > 0.2);
        let peak = out[FRAMES - 8..].iter().map(|s| s[1]).fold(0., f32::max);
        assert!(peak > 0.05, "{rate} Hz, final peak {peak}");
        if rate == 96000 {
            assert_eq!(out[FRAMES - 1][1], out[0][0]);
        }
    }
}

#[test]
fn six_seconds_after_trimming_even_at_the_boundary() {
    let mut samples = vec![0; 8000 * 7];
    samples[8000] = 30000;
    assert_eq!(wav::read(&mono(8000, &samples)).unwrap().0.len(), FRAMES);
    samples.push(0);
    let fault = wav::read(&mono(8000, &samples)).unwrap_err();
    assert!(fault.cause.contains("at most 6") && fault.fix.contains("cut"));
    assert!(wav::read(&mono(8000, &[0; 200])).unwrap_err().cause.contains("silent"));
    for ramp in [true, false] {
        let mut sweep: Vec<_> = (0..8000)
            .map(|i| {
                let t = f64::from(i) / 8000.;
                let gain = if ramp { t } else { 1. };
                (30000. * gain * real::sin(5000. * t * t + 3. * t)) as i16
            })
            .collect();
        let Err(fault) = wav::read(&mono(8000, &sweep)) else { panic!("a sweep must be deconvolved") };
        assert!(fault.cause.contains("loud start") && fault.fix.contains("deconvolve"));
        sweep.resize(16000, 0);
        assert!(wav::read(&mono(8000, &sweep)).is_err_and(|fault| fault.cause.contains("loud start")));
        for last in [2000, 30000] {
            sweep[15999] = last;
            assert!(wav::read(&mono(8000, &sweep)).is_err_and(|fault| fault.cause.contains("loud start")));
        }
        sweep.push(0);
        for n in [4, 5, 6, 79, 81, 160] {
            sweep[16001 - n..].fill(30000);
            assert!(wav::read(&mono(8000, &sweep)).is_err_and(|f| f.cause.contains("loud start")), "{n}");
        }
    }
}

#[test]
fn compressed_truncated_or_inconsistent_waves_never_reach_the_mixer() {
    for (tag, bits, data) in [
        (1, 8, vec![192]),
        (1, 16, vec![0, 64]),
        (1, 24, vec![0, 0, 64]),
        (1, 32, vec![0, 0, 0, 64]),
        (3, 32, 0.5_f32.to_le_bytes().to_vec()),
    ] {
        let wav = wave(tag, bits, 1, RATE, &data);
        assert_eq!(wav::read(&wav).unwrap().0, [[0.5; 2]]);
        for i in 0..wav.len() {
            assert!(wav::read(&wav[..i]).is_err());
        }
    }
    for value in [f32::INFINITY, f32::NAN, -1.01] {
        assert!(wav::read(&wave(3, 32, 1, RATE, &value.to_le_bytes())).is_err());
    }
    let valid = mono(RATE, &[2000, -1000, 0]);
    for (at, value) in [(0, 1), (4, 0), (16, 255), (20, 7), (22, 3), (28, 0xff), (32, 0), (34, 0), (40, 7)] {
        let mut bad = valid.clone();
        bad[at] = value;
        assert!(wav::read(&bad).is_err(), "{at}");
    }
    for rate in [0, 7999, 192001] {
        assert!(wav::read(&mono(rate, &[2000])).is_err());
    }
    let mut huge = valid;
    huge.extend(b"JUNK");
    huge.extend(65536u32.to_le_bytes());
    huge.extend([0; 65536]);
    let size = (huge.len() - 8) as u32;
    huge[4..8].copy_from_slice(&size.to_le_bytes());
    assert!(wav::read(&huge).unwrap_err().cause.contains("metadata"));
    // A program that writes into a pipe leaves the lengths open. Others put something behind the sound.
    let (mut open, mut data) = (mono(RATE, &[2000, 0]), mono(RATE, &[2000, 0]));
    open[4..8].fill(255);
    data[40..44].fill(255);
    let spare = [&mono(RATE, &[2000, 0])[..], &[0; 3]].concat();
    for bytes in [open, data, spare] {
        assert!(wav::read(&bytes).unwrap_err().fix.contains("save the file again as a WAV"));
    }
}

#[test]
fn a_known_three_band_tail_and_a_clear_first_return() {
    let mut samples = vec![[0.; 2]; RATE as usize * 2];
    let times = [1.8, 1.2, 0.65];
    samples[0] = [0.95, -0.95];
    let start = RATE as usize / 50;
    samples[start] = [0.8, -0.8];
    for (i, sample) in samples[start + 1..].iter_mut().enumerate() {
        let t = i as f64 / f64::from(RATE);
        let x: f64 = [125., 1000., 6000.]
            .into_iter()
            .zip(times)
            .map(|(hz, time)| 0.08 * real::sin(std::f64::consts::TAU * hz * t) * real::pow(10., -3. * t / time))
            .sum();
        *sample = [x as f32, -x as f32];
    }
    let fit = Fit::recording(&samples, 0);
    for (got, wanted) in fit.decay.into_iter().zip(times) {
        assert!((f64::from(got) / wanted - 1.).abs() < 0.12, "{fit:?}");
    }
    assert_eq!(fit.delay, 0.02);
    assert!((fit.early.hypot(fit.late) - 0.5).abs() < 0.0001 && fit.late > 0.);
    assert_eq!(fit.size[1], fit.delay * 343.);
}

#[test]
fn recordings_and_bakes_survive_packing_and_a_failed_edit_keeps_the_last_good_one() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("src");
    let out = folder.path().join("cooked");
    let roots = [Root::new("", &root)];
    fs::create_dir_all(root.join("echo"))?;
    let recording = mono(RATE, &[0, 16384, -8192, 0]);
    fs::write(root.join("click.wav"), &recording)?;
    fs::write(root.join("echo/stairs.wav"), &recording)?;
    fs::write(root.join("echo/room.echo"), room().encode()?)?;
    let report = cook_for_edit(&roots, &out)?;
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    assert_eq!(crate::cook(&roots, &out)?.unchanged, 3);
    let assets = Assets::open(&out)?;
    assert_eq!(assets.list(Kind::Sound, ""), ["click.wav"]);
    assert_eq!(assets.list(Kind::Echo, ""), ["echo/room.echo", "echo/stairs.wav"]);
    let known = assets.get::<Echo>("echo/stairs.wav")?;
    let Source::Recording(samples) = &known.source else { panic!("expected a recording") };
    assert_eq!(**samples, [[0.5; 2], [-0.25; 2], [0.; 2]]);
    let baked = assets.get::<Echo>("echo/room.echo")?;
    assert_eq!(baked.source, Source::Baked(Box::new(room())));
    assert!(baked.fit.valid() && known.fit.valid());
    let pack = folder.path().join("assets.pack");
    write_pack(&out, &pack)?;
    let frozen = Assets::open(&pack)?;
    assert_eq!(frozen.get::<Echo>("echo/room.echo")?, baked);
    assert_eq!(frozen.get::<Echo>("echo/stairs.wav")?, known);

    fs::write(root.join("echo/stairs.echo"), room().encode()?)?;
    let collision = cook_for_edit(&roots, &out)?;
    assert_eq!(collision.failed.len(), 2);
    assert!(collision.failed["echo/stairs.wav"].cause.contains("stairs.echo"));
    fs::remove_file(root.join("echo/stairs.echo"))?;
    fs::write(root.join("echo/stairs.wav"), mono(RATE, &[0; 10]))?;
    let invalid = cook_for_edit(&roots, &out)?;
    let fault = &invalid.failed["echo/stairs.wav"];
    assert!(fault.file.ends_with("stairs.wav") && fault.cause.contains("silent") && !fault.fix.is_empty());
    assert_eq!(Assets::open(&out)?.get::<Echo>("echo/stairs.wav")?, known);

    let another = folder.path().join("another");
    fs::create_dir_all(another.join("echo"))?;
    fs::write(another.join("echo/stairs.wav"), mono(RATE, &[4096, -4096]))?;
    let two = [Root::new("", &root), Root::new("", another)];
    assert!(crate::cook(&two, &out)?.faults.is_empty());
    assert_ne!(Assets::open(&out)?.get::<Echo>("echo/stairs.wav")?, known);
    assert_eq!(frozen.get::<Echo>("echo/stairs.wav")?, known);
    Ok(())
}

#[test]
fn oversized_files_are_rejected_before_even_hashing_them() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("src");
    let out = folder.path().join("out");
    fs::create_dir_all(root.join("echo"))?;
    for (name, size) in [("echo/room.wav", MAX_WAV + 1), ("echo/hall.echo", Table::MAX_BYTES + 1)] {
        fs::File::create(root.join(name))?.set_len(size as u64)?;
    }
    let report = crate::cook(&[Root::new("", root)], &out)?;
    assert_eq!(report.failed.len(), 2);
    for (name, fault) in report.failed {
        assert!(std::path::Path::new(&fault.file).ends_with(name) && !fault.fix.is_empty());
    }
    let state = fs::read_to_string(out.join("state.json"))?;
    assert!(!state.contains("room.wav") && !state.contains("hall.echo"));
    Ok(())
}

#[test]
fn damaged_cooked_headers_lengths_and_values_are_refused() -> Result<()> {
    let source = mono(RATE, &[30000, -1000, 0]);
    let cooked = cook("echo/tap.wav", &source)?;
    let decode = |bytes: &[u8]| Echo::decode("echo/tap.wav", bytes);
    let good = decode(&cooked)?;
    let fit = good.fit;
    assert!(decode(&[&cooked[..], &[0]].concat()).is_err());
    for cut in 0..cooked.len() {
        assert!(decode(&cooked[..cut]).is_err());
    }
    let (header, data) = blob::unpack::<Header>(&cooked)?;
    for frames in [0, 2, 4, u32::MAX] {
        assert!(decode(&blob::pack(&Header::Recording { frames, fit }, data.clone())?).is_err());
    }
    for invalid in [Fit { decay: [31.; 3], ..fit }, Fit { delay: -1., ..fit }, Fit { late: 4.1, ..fit }] {
        assert!(decode(&blob::pack(&Header::Recording { frames: 3, fit: invalid }, data.clone())?).is_err());
    }
    for x in [f32::NAN, f32::INFINITY, 1.01, 0.] {
        assert!(decode(&blob::pack(&header, x.to_le_bytes().repeat(6))?).is_err());
    }
    assert!(decode(&blob::pack(&header, vec![0; FRAMES * 8 + 512])?).is_err());
    assert!(decode(&blob::pack(&Header::Baked, data)?).is_err());
    Ok(())
}

#[test]
fn the_first_late_bin_needs_frame_9600() {
    let mut table =
        Table { seconds: 0.2, early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0; 3], reflections: vec![] };
    table.late[3][0] = 255;
    assert!(table.encode().unwrap_err().cause.contains("no reflected sound"));
    table.seconds = 9601. / RATE as f32;
    let mut bytes = table.encode().unwrap();
    assert!(Fit::baked(&table).late > 0.);
    bytes[4..8].copy_from_slice(&0.2f32.to_le_bytes());
    assert!(Table::read(&bytes).is_err());
}

#[test]
fn fitted_reflection_power_matches_a_click_through_each_crossover() {
    let mut table = room();
    table.early = [[[0; 4]; 20]; 4];
    table.late = [[0; 92]; 4];
    let poles = [250., 1000., 4000.].map(|hz| 1. - real::expf(-std::f32::consts::TAU * hz / RATE as f32));
    for band in 0..5 {
        let gain = std::array::from_fn(|i| if i == band || band == 4 { 1. } else { 0. });
        table.reflections[0].gain = gain;
        let mut low = [0.; 3];
        let mut energy = 0.;
        for i in 0..2048 {
            let x = if i == 0 { 1. } else { 0. };
            for (y, p) in low.iter_mut().zip(poles) {
                *y += p * (x - *y);
            }
            let [a, b, c] = low;
            let output = [a, b - a, c - b, x - c].into_iter().zip(gain).map(|(v, g)| v * g).sum::<f32>();
            energy += output * output;
        }
        assert!((Fit::baked(&table).early - energy.sqrt()).abs() < 1e-5, "{band}");
    }
}

#[test]
fn noise_after_the_echo_does_not_make_it_longer() {
    let decay = |noise, echo, cut: f64| {
        let (mut samples, attack) = wav::read(&hall(48000, noise, 30, echo)).unwrap();
        samples.truncate((cut * 48000.) as usize);
        leave_out_direct(&mut samples, attack);
        Fit::recording(&samples, attack).decay
    };
    for (noise, echo) in [(-80., -10.), (-60., -10.), (-60., -20.), (-50., -10.), (-40., -5.), (-40., -10.)] {
        let found = decay(noise, echo, 9.);
        assert!(found.iter().all(|time| (time / 1.2 - 1.).abs() < 0.15), "noise {noise}, echoes {echo}: {found:?}");
    }
    // With 20 dB between the two, the bass has too few swings to tell.
    let found = decay(-40., -20., 9.);
    assert!(found[1..].iter().all(|time| (time / 1.2 - 1.).abs() < 0.2), "{found:?}");
    // A file that ends before its noise has none.
    for cut in [0.15, 0.3, 0.5, 0.8, 1.2] {
        let (samples, _) = wav::read(&hall(48000, -90., 30, -10.)).unwrap();
        assert_eq!(fit::noise(&samples[..(cut * 48000.) as usize]), None, "{cut} s");
    }
}

#[test]
fn a_damped_room_loses_its_second_dry_sound_and_a_noisy_radio_keeps_its_body() {
    let mut seed = 3u32;
    let mut white = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(u32::MAX) * 2. - 1.
    };
    let level = |db: f64| real::pow(10., db / 20.);
    let mut left = |tail: f64, noise: f64, body: f64| {
        let samples: Vec<_> = (0..24000)
            .map(|i| {
                let t = f64::from(i) / 48000.;
                let own =
                    0.6 * real::cos(12000. * t) * level(-t / 0.00004) + body * real::sin(1885. * t) * level(-1800. * t);
                let echo = if t > 0.008 { level(tail) * white() * level(-200. * t) } else { 0. };
                ((own + echo + level(noise) * white()).clamp(-1., 1.) * 32767.) as i16
            })
            .collect();
        let (whole, attack) = wav::read(&mono(RATE, &samples)).unwrap();
        let mut left = whole.clone();
        leave_out_direct(&mut left, attack);
        left != whole
    };
    // A clap close by. What comes back is 38 dB below it, and gone after 0.3 s.
    assert!(left(-38., -90., 0.));
    assert!(left(-38., -65., 0.));
    for noise in [-33., -50., -90.] {
        assert!(!left(-200., noise, 0.), "noise {noise} dB");
        // One that booms at 300 Hz.
        assert!(!left(-200., noise, 0.15), "noise {noise} dB");
    }
}

#[test]
fn each_of_two_microphones_far_apart_loses_its_own_impulse() {
    for apart in [0, 24, 240] {
        let mut samples = vec![[0i16; 2]; 48000];
        for (ear, late) in [(0, 0), (1, apart)] {
            samples[late][ear] = 30000;
            samples[late + 30][ear] = -9000;
            samples[late + 1500][ear] = 8000;
            samples[late + 9000][ear] = 4000;
        }
        // The second one stands in a shadow and hears an echo louder than its impulse.
        samples[apart][1] = 12000;
        let data: Vec<_> = samples.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
        let (whole, attack) = wav::read(&wave(1, 16, 2, RATE, &data)).unwrap();
        let mut left = whole.clone();
        leave_out_direct(&mut left, attack);
        for (ear, late) in [(0, 0), (1, apart)] {
            let sound: Vec<_> = (0..left.len()).filter(|&i| left[i][ear] != 0.).collect();
            assert_eq!(sound, [late + 1500, late + 9000], "ear {ear}, {apart} frames apart");
            assert_eq!(left[late + 1500][ear], whole[late + 1500][ear]);
        }
    }
}

#[test]
fn a_long_spring_is_an_echo_and_a_raw_sweep_is_none() {
    let tau = std::f64::consts::TAU;
    for long in [0.12, 0.25, 0.5] {
        for loud in [6000., 16000.] {
            // A click, then passes that each fall from high to low.
            let mut spring = vec![0f64; 144000];
            spring[0] = 30000.;
            for k in 0..6 {
                let from = 1440 + (k as f64 * (long + 0.02) * 48000.) as usize;
                for (i, x) in spring.iter_mut().skip(from).take((long * 48000.) as usize).enumerate() {
                    let t = i as f64 / 48000.;
                    *x = loud * real::pow(0.6, k as f64) * real::sin(tau * (4000. * t - 1800. * t * t / long));
                }
            }
            let spring: Vec<_> = spring.into_iter().map(|x| x as i16).collect();
            let heard = wav::read(&mono(RATE, &spring));
            assert!(heard.is_ok(), "{long} s at {loud}: {:?}", heard.err());
        }
    }
    for seconds in [1., 3., 5.] {
        for (low, high) in [(20., 20000.), (20., 200.), (200., 8000.), (1000., 100.)] {
            for (even, room) in [(true, false), (true, true), (false, false), (false, true)] {
                let mut sweep = vec![0f64; (seconds * 48000.) as usize + 24000];
                let turns = real::log(high / low);
                for (i, x) in sweep.iter_mut().take((seconds * 48000.) as usize).enumerate() {
                    let t = i as f64 / 48000.;
                    let cycles = match even {
                        true => low * t + 0.5 * (high - low) * t * t / seconds,
                        false => low * seconds / turns * (real::exp(t / seconds * turns) - 1.),
                    };
                    *x = 15000. * real::sin(tau * cycles);
                }
                if room {
                    for (late, gain) in [(3100, -0.2), (1300, 0.3), (480, 0.4)] {
                        (late..sweep.len()).rev().for_each(|i| sweep[i] += gain * sweep[i - late]);
                    }
                }
                let sweep: Vec<_> = sweep.into_iter().map(|x| x as i16).collect();
                let fault = wav::read(&mono(RATE, &sweep)).unwrap_err();
                assert!(fault.fix.contains("deconvolve"), "{low} to {high} Hz in {seconds} s: {fault}");
            }
        }
    }
}
