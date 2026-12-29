use super::*;
use agentengine_core::Basis;

#[test]
fn gaps_fade_for_five_milliseconds_even_when_input_returns_early() {
    let (mut c, mut m) = Mixer::new(48000);
    let (mut input, source) = live(48000, 0.05);
    let play = c.play(Player::default(), source).unwrap();
    assert_eq!(loudness(&mixed(&mut m, 777)), 0.);
    assert!(play.playing());
    assert_eq!(input.push(&[0.5; 1000]), 1000);
    let first = mixed(&mut m, 1000 + 120 + 2);
    assert_eq!(first[1][0], 0.);
    assert!((first[2][0] - 0.5 / 240.).abs() < 1e-7);
    assert_eq!(first[241][0], 0.5);
    assert_eq!(first.last(), Some(&[0.25; 2]));
    assert_eq!(input.waiting(), 0);
    assert_eq!(input.push(&[-0.5; 500]), 500);
    let next = mixed(&mut m, 1000);
    assert!(jump(&[first, next.clone()].concat()) < 0.0032);
    assert_eq!(next[241], [-0.5; 2]);
    assert!(next[740][0] < 0.);
    assert_eq!(next[741], [0.; 2]);
    assert!(play.playing());
    drop(input);
    assert_eq!(loudness(&mixed(&mut m, 512)), 0.);
    assert!(!play.playing());
}

#[test]
fn a_reused_speaker_discards_a_full_queue_and_every_private_delay_line() {
    let (mut c, mut m) = Mixer::new(48000);
    let (mut input, source) = live(24000, 0.05);
    let air = Air::behind(0.8);
    let spatial = Some(Spatial { position: Vec3::RIGHT * 20., ..Spatial::default() });
    let play = c.play(Player { spatial, air, ..Player::default() }, source).unwrap();
    assert_eq!(input.push(&[1.; 2400]), 1200);
    assert!(loudness(&mixed(&mut m, 1000)) > 0.01);
    assert_eq!(input.waiting(), 700);
    assert_eq!(input.push(&[1.; 900]), 500);
    assert_eq!(input.push(&[1.]), 0);
    input.clear();
    assert_eq!(input.waiting(), 0);
    assert_eq!(input.push(&[0.; 1200]), 1200);
    assert_eq!(loudness(&mixed(&mut m, 2400)), 0.);
    assert_eq!(input.waiting(), 0);
    assert_eq!(input.push(&[-0.7; 1000]), 1000);
    assert!(mixed(&mut m, 1000)[999][0] < 0.);
    input.clear();
    assert_eq!(loudness(&mixed(&mut m, 2300)), 0.);
    c.stop(0).unwrap();
    mixed(&mut m, 513);
    assert!(!play.playing());
    assert!(!input.connected());
    assert_eq!(input.push(&[1.; 12]), 0);
    assert_eq!(input.waiting(), 0);
}

#[test]
fn live_downsampling_rejects_tones_above_the_device_band() {
    // Both would land on 4 kHz if the reader simply kept every third sample.
    let amplitude = |hz: f64| {
        let (mut c, mut m) = Mixer::new(16000);
        let (mut input, source) = live(48000, 0.25);
        let wave: Vec<_> =
            (0..12000).map(|i| (std::f64::consts::TAU * hz * f64::from(i) / 48000.).sin() as f32 * 0.5).collect();
        assert_eq!(input.push(&wave), wave.len());
        c.play(Player::default(), source).unwrap();
        let out = mixed(&mut m, 4000);
        let mut bins = [0.; 4];
        for (i, frame) in out[800..].iter().enumerate() {
            bins[i % 4] += frame[0];
        }
        (bins[0] - bins[2]).hypot(bins[1] - bins[3]) / 1600.
    };
    let pass = amplitude(4000.);
    let alias = amplitude(12000.);
    assert!((pass - 0.5).abs() < 0.005, "passband {pass}");
    assert!(alias < 0.01 * pass, "alias {alias} with passband {pass}");
}

#[test]
fn a_live_pitch_close_to_unity_does_not_switch_filters_with_the_fractional_clock() {
    let (mut c, mut m) = Mixer::new(48000);
    let (mut input, source) = live(48000, 0.3);
    let wave: Vec<_> = (0..12000).map(|i| (std::f64::consts::TAU * f64::from(i) / 48.).sin() as f32 * 0.5).collect();
    assert_eq!(input.push(&wave), wave.len());
    // The step alternates between unity and one 16.16 unit above it.
    let pitch = 1. + 0.75 / 65536.;
    let play = c.play(Player { pitch, ..Player::default() }, source).unwrap();
    let out = mixed(&mut m, 3000);
    let steady = (std::f32::consts::PI / 48.).sin();
    let largest = jump(&out[512..]);
    assert!(loudness(&out[512..]) > 0.34);
    assert!(largest < 1.03 * steady, "constant pitch step {largest}");
    let mut previous = pitch;
    for target in [0.98, 1.02, 0.98, 1.1, 0.9] {
        play.set_air(Air { pitch: target, ..Air::default() });
        let out = mixed(&mut m, 1600);
        assert!(loudness(&out) > 0.34);
        let largest = jump(&out);
        let limit = 1.03 * previous.max(target) * steady;
        assert!(largest < limit, "glide to {target} stepped by {largest}, limit {limit}");
        previous = target;
    }
}

#[test]
fn live_keeps_the_source_clock_at_fractional_rates_and_through_device_changes() {
    // 16.16 rounding without carrying the remainder drifts several samples.
    for rate in [16000, 44100, 48000] {
        let (mut c, mut m) = Mixer::new(48000);
        let (mut input, source) = live(rate, 5.);
        let play = c.play(Player::default(), source).unwrap();
        let mut total = 0;
        for device in [48000, 44100, 96000, 32000] {
            m.rate = device;
            assert_eq!(input.push(&vec![0.2; rate as usize]), rate as usize);
            let out = mixed(&mut m, device as usize);
            total += rate;
            // The cursor consumes through the last output sample's time,
            // including the first source sample at time zero.
            let used = total - rate.div_ceil(device) + 1;
            assert_eq!(play.position(), Some(f64::from(used) / f64::from(rate)), "{rate} -> {device}");
            assert_eq!(input.waiting(), (total - used) as usize);
            assert!((out.last().unwrap()[0] - 0.2).abs() < 1e-6);
        }
    }
}

#[test]
fn live_rejects_more_input_after_disconnect_and_finishes_the_last_packet() {
    let (mut c, mut m) = Mixer::new(48000);
    let (mut input, source) = live(48000, 0.02);
    let play = c.play(Player::default(), source).unwrap();
    assert_eq!(input.push(&[f32::NAN, f32::INFINITY]), 2);
    assert_eq!(input.push(&[0.4; 400]), 400);
    drop(input);
    let out = mixed(&mut m, 800);
    assert_eq!(out[3], [0.; 2]);
    assert_eq!(out[403], [0.4; 2]);
    assert!(out[642][0] > 0.);
    assert_eq!(out[643][0], 0.);
    assert!(out.iter().flatten().all(|x| x.is_finite()));
    assert!(!play.playing());
    let (mut input, source) = live(0, f32::NAN);
    assert_eq!(input.push(&[0.25; 4]), 1);
    drop(source);
    assert_eq!(input.push(&[1.]), 0);
    assert!(!input.connected());
}

#[test]
fn taps_copy_the_limited_mix_and_lose_only_the_oldest_unread_frames() {
    const CAPACITY: usize = 16384;
    let (mut c, mut m) = Mixer::new(48000);
    let mut slow = c.tap();
    let mut fast = c.tap();
    let mut mono = vec![0.; 999];
    assert_eq!(slow.read(&mut mono), 0);
    for id in 0..3 {
        c.play(Player { id, ..Player::default() }, tone(777., 1.)).unwrap();
    }
    let mut out = vec![[0.; 2]; 2 * CAPACITY + 123];
    for block in out.chunks_mut(999) {
        m.mix(block);
        assert_eq!(fast.read(&mut mono), block.len());
        for (&sample, &[l, r]) in mono.iter().zip(block.iter()) {
            assert_eq!(sample, (l + r) * 0.5);
            assert!(sample.abs() <= 1.);
        }
    }
    assert_eq!(fast.lost(), 0);
    assert_eq!(slow.lost(), (out.len() - CAPACITY) as u64);
    let mut got = vec![0.; CAPACITY + 1];
    assert_eq!(slow.read(&mut got), CAPACITY);
    assert_eq!(slow.read(&mut mono), 0);
    assert_eq!(slow.lost(), (out.len() - CAPACITY) as u64);
    for (sample, frame) in got.iter().zip(&out[out.len() - CAPACITY..]) {
        assert_eq!(*sample, frame[0]);
    }

    m.mix(&mut out[..37]);
    m.rate = 44100;
    c.listener(Listener { basis: Basis::FLIP_X, ..Default::default() }).unwrap();
    m.mix(&mut out[..101]);
    assert!(fast.connected());
    assert_eq!(fast.rate(), 44100);
    assert_eq!(fast.lost(), 37);
    assert_eq!(fast.read(&mut mono), 101);
    assert_eq!(mono[0], out[0][0]);
    let mut fresh = c.tap();
    assert_eq!(fresh.read(&mut mono), 0);
    drop(m);
    assert!(!slow.connected());
    assert_eq!(slow.read(&mut mono), 101);
    assert_eq!(slow.read(&mut mono), 0);
    assert_eq!(slow.lost(), (out.len() - CAPACITY + 37) as u64);
}

#[test]
fn offline_tap_reads_mono_after_the_master_bus() {
    let (mut c, mixer) = Mixer::new(48000);
    let mut tap = c.tap();
    let mut out = Offline::new(mixer);
    c.bus(0, Bus { volume_db: -12., ..Default::default() }).unwrap();
    let frames = vec![[0.125, 0.5]; 5000];
    c.play(Player::default(), Clip::generated(48000, frames).unwrap()).unwrap();
    out.advance(4096);
    let mut mono = [0.; 4096];
    assert_eq!(tap.read(&mut mono), mono.len());
    for (x, [l, r]) in mono.iter().zip(out.frames) {
        assert_eq!(*x, (l + r) * 0.5);
    }
    assert!(mono[4095] < 0.1);
}

#[test]
fn paused_live_samples_do_not_play_on_resume() {
    let (mut c, mut m) = Mixer::new(48000);
    let (mut input, source) = live(48000, 0.05);
    c.play(Player::default(), source).unwrap();
    input.push(&[0.75; 2400]);
    mixed(&mut m, 700);
    c.pause(0, true).unwrap();
    mixed(&mut m, 512);
    assert_eq!(input.waiting(), 0);
    input.push(&[0.5; 1800]);
    assert_eq!(loudness(&mixed(&mut m, 130)), 0.);
    assert_eq!(input.waiting(), 0);
    input.push(&[0.25; 600]);
    c.pause(0, false).unwrap();
    assert_eq!(loudness(&mixed(&mut m, 1000)), 0.);
    assert_eq!(input.waiting(), 0);
    input.push(&[-0.2; 600]);
    assert!(mixed(&mut m, 400)[399][0] < -0.19);
}

#[test]
fn an_empty_live_voice_can_end_behind_a_closed_gate() {
    let (mut c, mut m) = Mixer::new(48000);
    let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap();
    c.play(Player { id: 1, ..Player::default() }, quiet).unwrap();
    c.pause(1, true).unwrap();
    let at = Some(Moment { id: 1, seconds: 0.01 });
    let (input, source) = live(48000, 0.05);
    let empty = c.play(Player { at, ..Player::default() }, source).unwrap();
    let (mut packet, source) = live(48000, 0.05);
    packet.push(&[0.25; 960]);
    let buffered = c.play(Player { id: 2, at, ..Player::default() }, source).unwrap();
    mixed(&mut m, 512);
    assert!(empty.playing() && buffered.playing());
    drop((input, packet));
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 77]));
    assert!(!empty.playing());
    assert!(buffered.playing());
    c.pause(1, false).unwrap();
    let out = mixed(&mut m, 2000);
    assert_eq!(out[1000], [0.25; 2]);
    assert!(!buffered.playing());
}

#[test]
fn a_paused_live_voice_can_finish_without_a_resume() {
    for after in [0., 1.] {
        let (mut c, mut m) = Mixer::new(48000);
        let (mut input, source) = live(48000, 0.05);
        let play = c.play(Player { after, ..Player::default() }, source).unwrap();
        input.push(&[0.5; 1100]);
        mixed(&mut m, 512);
        c.pause(0, true).unwrap();
        mixed(&mut m, 512);
        assert!(play.playing());
        input.push(&[0.5; 512]);
        drop(input);
        let mut out = [[0.; 2]; 77];
        crate::allocation::no_heap(|| m.mix(&mut out));
        assert_eq!(loudness(&out), 0.);
        assert!(!play.playing());
    }
}

#[test]
fn closing_a_mixer_while_collecting_a_group_rejects_the_whole_play() {
    let (mut c, m) = Mixer::new(48000);
    let (first, source) = live(48000, 0.1);
    let (last, other) = live(48000, 0.1);
    let group = std::iter::once((Player::default(), source)).chain(std::iter::once_with(|| {
        drop(m);
        (Player::default(), other)
    }));
    assert!(c.play_together(group).is_err());
    assert!(!first.connected() && !last.connected());
    c.collect();
    assert!(c.play(Player::default(), constant()).is_err());
}

#[test]
fn closing_a_mixer_disconnects_active_and_queued_inputs() {
    let (mut c, mut m) = Mixer::new(48000);
    let (active, source) = live(48000, 0.1);
    let play = c.play(Player::default(), source).unwrap();
    mixed(&mut m, 10);
    let (queued, source) = live(48000, 0.1);
    let pending = c.play(Player::default(), source).unwrap();
    let tap = c.tap();
    drop(m);
    assert!(!active.connected() && !queued.connected() && !tap.connected());
    assert!(!play.playing() && !pending.playing());
    assert!(c.play(Player::default(), constant()).is_err());
}
