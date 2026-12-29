use super::*;
use crate::reference::Cursor;

fn render(mixer: &mut Mixer, frames: usize, split: usize) -> Vec<Frame> {
    let mut out = vec![[0.; 2]; frames];
    for block in out.chunks_mut(split) {
        mixer.mix(block);
    }
    out
}

#[test]
fn pitch_glides_for_1024_frames_even_when_a_picture_interrupts_it() {
    let clip = tone(440., 0.1);
    let run = |split| {
        let (mut c, mut m) = Mixer::new(48000);
        let play = c.play(Player::default(), clip.clone()).unwrap();
        let mut frames = render(&mut m, 801, split);
        for (pitch, n) in [(1.1, 4096), (0.5, 387), (1.9, 777), (0.7, 3200)] {
            play.set_air(Air { pitch, ..Air::default() });
            frames.extend(render(&mut m, n, split));
        }
        frames
    };
    let whole = run(8192);
    let steady = jump(&whole[2000..4700]);
    assert!(jump(&whole[800..2000]) <= 1.03 * steady);
    for split in [1, 61, 441, 512] {
        assert_eq!(run(split), whole);
    }

    // An independent cursor with one step per output frame. Each change
    // starts from where the preceding line reached, even when it slows down.
    let mut source = Source::from(clip);
    let mut cursor = Cursor::default();
    let mut value = 1.;
    let mut expected = Vec::new();
    for (pitch, n) in [(1f32, 801), (1.1, 4096), (0.5, 387), (1.9, 777), (0.7, 3200)] {
        let start = value;
        for i in 0..n {
            value = start + (f64::from(pitch) - start) * i.min(1024) as f64 / 1024.;
            let step = Cursor::step(48000, value as f32, 48000);
            expected.push(cursor.sample(&mut source, step).unwrap());
        }
        value = start + (f64::from(pitch) - start) * n.min(1024) as f64 / 1024.;
    }
    assert_eq!(whole, expected);
}

#[test]
fn each_play_has_its_own_place_and_pitch() {
    let (mut c, mut m) = Mixer::new(48000);
    let spatial = Spatial { position: Vec3::LEFT, model: Attenuation::Disabled, filter_db: 0., ..Default::default() };
    let player = Player { spatial: Some(spatial), polyphony: 2, ..Default::default() };
    let air = Air { pitch: 0.5, from: Some(Vec3::RIGHT), ..Air::default() };
    let play = c.play(Player { air, ..player }, constant()).unwrap();
    let first = mixed(&mut m, 1024)[1023];
    assert!(first[0] < -first[1]);
    assert_eq!(play.position(), Some(512. / 48000.));
    play.set_air(Air::default());
    let move_back = mixed(&mut m, 513);
    assert_eq!(move_back[0], first);
    assert!((move_back[256][0] + move_back[256][1]).abs() < 0.00001);
    // The shelf has its own single-precision history on each channel.
    for i in 0..2 {
        assert!((move_back[512][i] + first[1 - i]).abs() < 1e-6);
    }
    let second = c.play(player, constant()).unwrap();
    mixed(&mut m, 1024);
    assert_eq!(second.position(), Some(1024. / 48000.));
    assert_ne!(play.position(), second.position());
}

#[test]
fn a_delayed_voice_starts_after_its_gate_with_its_attack_and_offset_intact() {
    for split in [1, 37, 512, 1555] {
        let (mut c, mut m) = Mixer::new(48000);
        let quiet = Clip::generated(48000, vec![[0.; 2]; 6000]).unwrap();
        c.play(Player { id: 1, after: 113. / 48000., ..Player::default() }, quiet).unwrap();
        let mut frames = vec![[0.; 2]; 501];
        frames[480] = [0.25; 2];
        let at = Some(Moment { id: 1, seconds: 653. / 48000. });
        let p = Player { at, after: 997. / 48000., start_seconds: Some(0.01), ..Player::default() };
        let play = c.play(p, Clip::generated(48000, frames).unwrap()).unwrap();
        let before = render(&mut m, 113 + 653 + 997, split);
        assert_eq!(loudness(&before), 0.);
        assert_eq!(play.position(), Some(0.01));
        let heard = render(&mut m, 64, split);
        assert_eq!(heard[2], [0.25; 2]);
        assert_eq!(heard.iter().filter(|f| f[0] != 0.).count(), 1);
        assert!(!play.playing());
    }
}

#[test]
fn a_clip_paused_before_its_first_mix_resumes_with_a_full_gain_ramp() {
    for gate in [0, 32] {
        let (mut c, mut m) = Mixer::new(48000);
        let at = (gate > 0).then(|| {
            let quiet = Clip::generated(48000, vec![[0.; 2]; 2048]).unwrap();
            c.play(Player { id: 1, ..Player::default() }, quiet).unwrap();
            Moment { id: 1, seconds: (701 + gate) as f64 / 48000. }
        });
        let play = c.play(Player { at, ..Player::default() }, constant()).unwrap();
        c.pause(0, true).unwrap();
        assert_eq!(loudness(&mixed(&mut m, 701)), 0.);
        assert_eq!(play.position(), Some(0.));
        c.pause(0, false).unwrap();
        let out = mixed(&mut m, gate + 513);
        for (i, &frame) in out[gate..].iter().enumerate().skip(2) {
            let expected = 0.5 * i as f32 / 512.;
            assert_eq!(frame, [expected, -expected]);
        }
    }
}

#[test]
fn pause_and_device_changes_preserve_the_remaining_delay() {
    let (mut c, mut m) = Mixer::new(48000);
    let play = c.play(Player { after: 0.1, ..Player::default() }, constant()).unwrap();
    mixed(&mut m, 2400);
    c.update(Player::default()).unwrap();
    c.pause(0, true).unwrap();
    m.rate = 24000;
    assert_eq!(loudness(&mixed(&mut m, 4000)), 0.);
    c.pause(0, false).unwrap();
    assert_eq!(loudness(&mixed(&mut m, 1200)), 0.);
    assert_eq!(play.position(), Some(0.));
    assert_eq!(mixed(&mut m, 2)[1], [0.5, -0.5]);
}

#[test]
fn stop_can_precede_arrival_or_follow_it_by_a_fraction_of_a_block() {
    for split in [7, 441, 1600] {
        let (mut c, mut m) = Mixer::new(48000);
        let p = Player { after: 900. / 48000., ..Player::default() };
        let play = c.play(p, constant()).unwrap();
        c.stop_after(0, 777. / 48000., 0.1).unwrap();
        assert_eq!(loudness(&render(&mut m, 2048, split)), 0.);
        assert!(!play.playing());
        let play = c.play(p, constant()).unwrap();
        render(&mut m, 213, split);
        c.stop_after(0, 900. / 48000., 0.025).unwrap();
        let heard = render(&mut m, 2100, split);
        assert_eq!(heard[900 - 213 + 2][0], 0.5);
        assert_eq!(heard[900][0], 0.5);
        assert!((heard[1500][0] - 0.25).abs() < 0.00001);
        assert!(heard[2099][0] > 0.);
        assert!(!play.playing());
        let play = c.play(p, constant()).unwrap();
        c.stop_after(0, 0.8, 1.).unwrap();
        c.stop(0).unwrap();
        assert_eq!(loudness(&render(&mut m, 2048, split)), 0.);
        assert!(!play.playing());
    }
}

#[test]
fn a_stop_after_receipt_expires_during_pause_even_before_arrival() {
    for after in [0., 1.] {
        let (mut c, mut m) = Mixer::new(48000);
        let play = c.play(Player { after, ..Player::default() }, constant()).unwrap();
        mixed(&mut m, 700);
        c.pause(0, true).unwrap();
        mixed(&mut m, 512);
        c.stop_after(0, 0.05, 0.1).unwrap();
        assert_eq!(loudness(&mixed(&mut m, 1200)), 0.);
        assert!(play.playing());
        m.rate = 24000;
        assert_eq!(loudness(&mixed(&mut m, 599)), 0.);
        assert!(play.playing());
        assert_eq!(loudness(&mixed(&mut m, 2)), 0.);
        assert!(!play.playing());
    }
}

#[test]
fn an_earlier_stop_at_cancels_a_gated_start() {
    let (mut c, mut m) = Mixer::new(48000);
    let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap();
    c.play(Player { id: 1, ..Player::default() }, quiet).unwrap();
    let moment = |seconds| Some(Moment { id: 1, seconds });
    let delayed = c.play(Player { at: moment(0.05), ..Player::default() }, constant()).unwrap();
    c.stop_at(&[0], moment(0.01), 0.1).unwrap();
    assert_eq!(loudness(&mixed(&mut m, 4000)), 0.);
    assert!(!delayed.playing());
    for (after, fade) in [(f32::NAN, 0.), (-0.1, 0.), (10.1, 1.), (0., f32::INFINITY), (0., 601.)] {
        assert!(c.stop_after(0, after, fade).is_err());
    }
}

#[test]
fn a_moment_in_a_slowing_line_is_exact() {
    let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap();
    let air = Air { pitch: 2., ..Air::default() };
    let target = 901;
    let mut phase = 0;
    let mut time = 0;
    while phase < target * 65536 {
        phase += Cursor::step(48000, 2. - 1.5 * time as f32 / 1024., 48000);
        time += 1;
    }
    for split in [1, 93, 512] {
        let (mut c, mut m) = Mixer::new(48000);
        let leader = c.play(Player { id: 1, air, ..Player::default() }, quiet.clone()).unwrap();
        mixed(&mut m, 100);
        leader.set_air(Air { pitch: 0.5, ..Air::default() });
        let at = Some(Moment { id: 1, seconds: (200 + target) as f64 / 48000. });
        c.play(Player { at, ..Player::default() }, constant()).unwrap();
        let out = render(&mut m, 1100, split);
        assert_eq!(out.iter().position(|f| f[0] > 0.), Some(time + 2));
    }
}

#[test]
fn offline_prefetch_keeps_a_looping_stream_in_phase_through_rate_and_pitch_changes() {
    let music = stem("low")[1].clone();
    let render = |split: usize| {
        let (mut c, mixer) = Mixer::new(24000);
        let mut out = Offline::new(mixer);
        let source = Source::ogg(music.clone(), true, 191.99).unwrap();
        let mut player = Player { after: 37. / 24000., pitch: 256., ..Player::default() };
        let handle = c.play(player, source).unwrap();
        out.advance(37);
        assert_eq!(handle.position(), Some(191.99));
        // A high outstanding step survives the sudden change in base pitch.
        out.advance(1);
        for (base, pitch, frames) in [(0.7, 2., 789), (7., 0.5, 805), (2., 1.3, 1761), (256., 1.5, 256)] {
            player.pitch = base;
            c.update(player).unwrap();
            handle.set_air(Air { pitch, ..Air::default() });
            for i in (0..frames).step_by(split) {
                out.advance((frames - i).min(split));
            }
        }
        assert!(handle.position().unwrap() < 5.);
        assert!(loudness(&out.frames) > 0.);
        out.frames
    };
    let reference = render(1);
    for split in [63, 128, 512] {
        assert_eq!(render(split), reference);
    }
}

#[test]
fn a_second_stop_preserves_every_sample_of_a_legacy_fade() {
    let fade = |repeat, at| {
        let (mut c, mut m) = Mixer::new(48000);
        let play = c.play(Player::default(), constant()).unwrap();
        mixed(&mut m, 700);
        c.stop_at(&[0], at, 2.).unwrap();
        mixed(&mut m, 753);
        if repeat {
            c.stop(0).unwrap();
        }
        let out = mixed(&mut m, 96000 - 753 - 1);
        assert!(play.playing());
        mixed(&mut m, 1);
        assert!(!play.playing());
        out
    };
    let expected = fade(false, None);
    // A moment on a missing leader is also now, via the scheduled path.
    for at in [None, Some(Moment { id: 1, seconds: 3. })] {
        assert!(fade(true, at) == expected);
    }
    // A volume glide to silence already has the same target, too.
    let (mut c, mut m) = Mixer::new(48000);
    c.play(Player::default(), constant()).unwrap();
    mixed(&mut m, 700);
    c.update(Player { volume_db: f32::NEG_INFINITY, glide: 2., ..Player::default() }).unwrap();
    mixed(&mut m, 753);
    c.stop(0).unwrap();
    assert!(mixed(&mut m, expected.len()) == expected);
}

#[test]
fn an_immediate_arrival_fade_starts_before_a_second_stop_is_scheduled() {
    let (mut c, mut m) = Mixer::new(48000);
    let play = c.play(Player::default(), constant()).unwrap();
    mixed(&mut m, 700);
    c.stop_after(0, 0., 0.).unwrap();
    c.stop_after(0, 1., 0.).unwrap();
    assert_eq!(mixed(&mut m, 513)[512], [0.; 2]);
    assert!(!play.playing());
}

#[test]
fn a_forced_stop_shortens_an_arrival_fade_in_progress() {
    for after in [0., 0.01] {
        let (mut c, mut m) = Mixer::new(48000);
        let play = c.play(Player::default(), constant()).unwrap();
        mixed(&mut m, 700);
        c.stop_after(0, after, 2.).unwrap();
        assert!(mixed(&mut m, 750)[749][0] > 0.49);
        c.stop(0).unwrap();
        assert_eq!(mixed(&mut m, 513)[512][0], 0.);
        assert!(!play.playing());
    }
}

#[test]
fn a_moment_on_a_live_clock_includes_the_fractional_remainder() {
    let (mut c, mut m) = Mixer::new(48000);
    let (_input, source) = live(44100, 0.1);
    c.play(Player { id: 1, ..Player::default() }, source).unwrap();
    // 147 source samples take exactly 160 output frames.
    let at = Some(Moment { id: 1, seconds: 147. / 44100. });
    c.play(Player { at, ..Player::default() }, constant()).unwrap();
    let heard = mixed(&mut m, 512);
    assert_eq!(heard.iter().position(|f| f[0] != 0.), Some(162));
}
