use super::*;
use agentengine_core::Vec3;

mod live;
mod transport;

/// 192 seconds of slowly swelling chords at 24 kHz, made for these tests.
const STEMS: [&str; 4] = ["low", "high", "low", "high"];

/// A stem of the score as a file, and in memory.
pub(crate) fn stem(name: &str) -> [Music; 2] {
    let path = format!("fixtures/{name}.ogg");
    let bytes: std::sync::Arc<[u8]> = std::fs::read(&path).unwrap().into();
    [path.as_str().into(), bytes.into()]
}
/// The whole score in both forms.
fn scores() -> [Vec<Music>; 2] {
    [0, 1].map(|form| STEMS.map(|name| stem(name)[form].clone()).into())
}

fn constant() -> Clip {
    Clip::generated(48000, vec![[0.5, -0.5]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap()
}

#[test]
fn ramps_seek_polyphony_and_buses() {
    let (mut c, m) = Mixer::new(48000);
    let mut out = Offline::new(m);
    let mut p = Player { bus: 2, polyphony: 2, ..Default::default() };
    c.bus(2, Bus { send: 1, ..Default::default() }).unwrap();
    assert!(c.bus(1, Bus { send: 2, ..Default::default() }).is_err());
    let a = c.play(p, constant()).unwrap();
    out.advance(513);
    assert_eq!(out.frames[512], [0.5, -0.5]);
    p.volume_db = linear_to_db(0.5);
    c.update(p).unwrap();
    c.seek(p.id, 0.01).unwrap();
    out.advance(256);
    out.advance(256);
    assert_eq!(a.position(), Some(992. / 48000.));
    assert_eq!(out.frames[513 + 256], [0.375, -0.375]);
    let b = c.play(p, constant()).unwrap();
    let d = c.play(p, constant()).unwrap();
    out.advance(513);
    assert!(!a.playing() && b.playing() && d.playing());
    assert_eq!(out.frames.last(), Some(&[0.5, -0.5]));
    c.bus(1, Bus { mute: true, ..Default::default() }).unwrap();
    out.advance(513);
    assert_eq!(out.frames.last(), Some(&[0.; 2]));
    c.stop(p.id).unwrap();
    out.advance(512);
    assert!(!b.playing() && !d.playing());
}

#[test]
fn free_voices_counts_pending_starts_and_fades_until_their_last_block() {
    let (mut c, mut m) = Mixer::new(48000);
    assert_eq!(c.free_voices(), VOICES);
    let clip = constant();
    let player = |id| Player { id, ..Player::default() };
    let loops = c.play_together((1..=VOICES as u32).map(|id| (player(id), clip.clone().into()))).unwrap();
    assert_eq!(c.free_voices(), 0);
    m.mix(&mut [[0.; 2]; 64]);
    let short = c.play(player(0), Clip::generated(48000, vec![[0.; 2]; 8]).unwrap()).unwrap();
    assert_eq!(c.free_voices(), 0);
    m.mix(&mut [[0.; 2]; 64]);
    assert!(!loops[0].playing() && !short.playing());
    // The mixer has returned both voices, but the controller has yet to collect them.
    assert_eq!(c.free_voices(), 1);
    let at = Some(Moment { id: 2, seconds: 0.05 });
    let waiting = c.play(Player { at, ..player(1) }, clip).unwrap();
    assert_eq!(c.free_voices(), 0);
    c.stop(3).unwrap();
    m.mix(&mut [[0.; 2]; 511]);
    assert_eq!(c.free_voices(), 0);
    m.mix(&mut [[0.; 2]; 1]);
    assert!(waiting.waiting() && !loops[2].playing());
    assert_eq!(c.free_voices(), 1);
}

#[test]
fn pressure_reclaims_and_recovers() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = constant();
    for _ in 0..1024 {
        c.play(Player::default(), clip.clone()).unwrap();
    }
    assert!(c.play(Player::default(), clip.clone()).is_err());
    m.mix(&mut [[0.; 2]; 512]);
    assert!(c.play(Player::default(), clip).is_ok());
}

#[test]
fn pcm_and_truncated_files() {
    assert_eq!(Clip::pcm(24000, 2, 8, &[0, 128]).unwrap().frames(), &[[0., -32768. / 32767.]]);
    // One channel at 24 kHz with one slice of 20 samples, whose residuals are all the smallest.
    let mut qoa = b"qoaf\0\0\0\x14\x01\0\x5d\xc0\0\x14\0\x20".to_vec();
    qoa.extend([0; 24]);
    assert_eq!(Clip::qoa(&qoa).unwrap().frames().len(), 20);
    for n in [0, 1, 8, 32, qoa.len() - 1] {
        assert!(Clip::qoa(&qoa[..n]).is_err());
    }
    assert!(Clip::wav(b"RIFF").is_err());
    assert!(Clip::pcm(24000, 2, 16, &[0, 128]).is_err());
    assert!(Clip::generated(0, vec![[0.; 2]]).is_err());
}

#[test]
fn stream_score_in_phase() {
    scores().into_iter().for_each(stream_in_phase);
}
fn stream_in_phase(score: Vec<Music>) {
    let (mut c, m) = Mixer::new(48000);
    let mut out = Offline::new(m);
    let stems = score
        .into_iter()
        .enumerate()
        .map(|(i, music)| (Player { id: i as u32, ..Default::default() }, Source::ogg(music, true, 0.).unwrap()));
    let handles = c.play_together(stems).unwrap();
    out.advance(8192);
    for h in handles {
        assert_eq!(h.position(), Some(4096. / 24000.));
    }
    assert!(out.frames.iter().flatten().any(|x| x.abs() > 1e-6));
}

#[test]
fn positional_32() {
    let (mut c, mut mixer) = Mixer::new(48000);
    let clip = constant();
    for id in 0..32 {
        let spatial = Spatial { position: Vec3::new(id as f32 - 16., 1., -18.), ..Default::default() };
        c.play(
            Player {
                id,
                spatial: Some(spatial),
                pitch: 0.87 + id as f32 / 100.,
                volume_db: -36.,
                ..Default::default()
            },
            clip.clone(),
        )
        .unwrap();
    }
    let mut block = [[0.; 2]; 480];
    let seconds =
        std::env::var("AGENTENGINE_MIX_SECONDS").ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).clamp(1, 60);
    let start = std::time::Instant::now();
    for _ in 0..100 * seconds {
        mixer.mix(&mut block);
        std::hint::black_box(&block);
    }
    eprintln!("32 spatial voices, {} frames in {:?}", 48000 * seconds, start.elapsed());
    assert!(block[479][0] > 0. && block[479][1] < 0.);
}

#[test]
fn offline_vorbis_seek_matches_prebuffered_start() {
    stem("low").into_iter().for_each(seek_matches_start);
}
fn seek_matches_start(music: Music) {
    let render = |start: f64, seek: bool| {
        let (mut c, m) = Mixer::new(24000);
        let mut out = Offline::new(m);
        let handle = c.play(Player::default(), Source::ogg(music.clone(), false, start).unwrap()).unwrap();
        if seek {
            c.seek(0, 0.25).unwrap();
        }
        out.advance(40000);
        assert_eq!(handle.position(), Some(46000. / 24000.));
        out.frames
    };
    assert_eq!(render(0.25, false), render(0., true));
}

#[test]
fn offset_and_pause_are_per_play_and_per_player() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = Clip::generated(48000, (0..48000).map(|i| if i < 4800 { [1.; 2] } else { [0.; 2] }).collect::<Vec<_>>())
        .unwrap();
    let p = Player { start_seconds: Some(0.5), polyphony: 2, ..Default::default() };
    let first = c.play(p, clip.clone()).unwrap();
    let mut block = [[0.; 2]; 480];
    m.mix(&mut block);
    assert!(block.iter().all(|&v| v == [0.; 2]));
    let second = c.play(Player { start_seconds: Some(0.), ..p }, clip).unwrap();
    m.mix(&mut block);
    assert_eq!(block[2], [1.; 2]);
    assert_eq!(first.position(), Some(0.52));
    assert_eq!(second.position(), Some(0.01));
    c.pause(p.id, true).unwrap();
    let mut fade = [[0.; 2]; 512];
    m.mix(&mut fade);
    assert_eq!(fade[511], [1. / 512.; 2]);
    m.mix(&mut block);
    assert_eq!(first.position(), Some((24960. + 512.) / 48000.));
    assert_eq!(second.position(), Some((480. + 512.) / 48000.));
    assert!(block.iter().all(|&v| v == [0.; 2]));
    c.pause(p.id, false).unwrap();
    m.mix(&mut block);
    assert_eq!(first.position(), Some((25440. + 512.) / 48000.));
    assert_eq!(second.position(), Some((960. + 512.) / 48000.));
}

#[test]
fn stalled_stems_rejoin_the_same_sample() {
    scores().into_iter().for_each(stall);
}
fn stall(score: Vec<Music>) {
    let sources = Source::ogg_group(score.clone(), true, 0.).unwrap().recv().unwrap().unwrap();
    let (mut c, m) = Mixer::new(48000);
    let handles = c
        .play_together(sources.into_iter().enumerate().map(|(i, s)| (Player { id: i as u32, ..Default::default() }, s)))
        .unwrap();
    let mut silent = Silent(m);
    silent.advance(48000 * 4);
    for handle in &handles {
        assert_eq!(handle.position(), Some(4.));
    }
    c.seek_together(&[0, 1, 2, 3], 100.).unwrap();
    silent.advance(48000);
    for handle in &handles {
        assert_eq!(handle.position(), Some(101.));
    }
    let mut recovered = Offline::new(silent.0);
    recovered.advance(4800);
    for handle in &handles {
        assert_eq!(handle.position(), Some(101.1));
    }
    let (mut control, m) = Mixer::new(48000);
    for (i, music) in score.into_iter().enumerate() {
        control.play(Player { id: i as u32, ..Default::default() }, Source::ogg(music, true, 101.).unwrap()).unwrap();
    }
    let mut reference = Offline::new(m);
    reference.advance(4800);
    // The first eight output frames still interpolate pre-recovery history.
    assert_eq!(&recovered.frames[8..], &reference.frames[8..]);
}

#[test]
fn a_filter_flushes_only_subnormal_samples() {
    use crate::dsp::{Coeff, Filter};
    let mut filter = Filter::default();
    filter.configure(Coeff::SAME, 0);
    filter.reset_history([-0.; 2]);
    let normal = f32::MIN_POSITIVE;
    let tiny = f32::from_bits(1);
    let last = f32::from_bits(normal.to_bits() - 1);
    let mut frames = [[-0., 0.], [tiny, -tiny], [-last, last], [normal, -normal]];
    filter.apply(&mut frames);
    let expected = [[-0., 0.], [0.; 2], [0.; 2], [normal, -normal]];
    assert_eq!(frames.map(|f| f.map(f32::to_bits)), expected.map(|f| f.map(f32::to_bits)));
}

#[test]
fn filter_tail_decays_to_zero() {
    use crate::dsp::{Coeff, Filter};
    for coeff in [Coeff::low(48000, LowPass { cutoff_hz: 960., ..Default::default() }), Coeff::shelf(48000, 5000., 0.1)]
    {
        let mut f = Filter::default();
        f.configure(coeff, 0);
        f.process([1.; 2]);
        for _ in 0..48000 {
            assert!(!f.process([0.; 2])[0].is_subnormal());
        }
        assert_eq!(f.process([0.; 2]), [0.; 2]);
    }
}

#[test]
fn pause_and_resume_fade_over_one_godot_mix_block() {
    let (mut c, mut m) = Mixer::new(48000);
    let playback = c.play(Player::default(), constant()).unwrap();
    m.mix(&mut [[0.; 2]; 512]);
    let mut block = [[0.; 2]; 768];
    for paused in [true, false] {
        c.pause(0, paused).unwrap();
        // A callback boundary partway through a fade must not restart it.
        m.mix(&mut block[..277]);
        m.mix(&mut block[277..]);
        for (i, &frame) in block.iter().enumerate() {
            let t = i.min(512) as f32 / 512.;
            let amplitude = if paused { 0.5 * (1. - t) } else { 0.5 * t };
            assert_eq!(frame, [amplitude, -amplitude], "paused {paused}, frame {i}");
        }
        let frames = if paused { 1024. } else { 1792. };
        assert_eq!(playback.position(), Some(frames / 48000.));
    }
}

#[test]
fn vorbis_restarts_at_eof_and_wraps_the_transport() {
    scores().into_iter().for_each(restart_and_wrap);
}
fn restart_and_wrap(score: Vec<Music>) {
    let (mut c, m) = Mixer::new(24000);
    let mut out = Offline::new(m);
    let playback = c.play(Player::default(), Source::ogg(score[0].clone(), true, 191.).unwrap()).unwrap();
    assert_eq!(playback.duration(), 192.);
    out.advance(24000 * 3);
    assert_eq!(playback.position(), Some(2.));
    c.seek(0, 250.).unwrap();
    out.advance(2048);
    assert_eq!(playback.position(), Some(2048. / 24000.));
    let restarted = &out.frames[72000..];
    assert!(restarted.iter().flatten().any(|v| v.abs() > 1e-6));
    let render = |start| {
        let stems = Source::ogg_group(score.clone(), true, start).unwrap().recv().unwrap().unwrap();
        assert_eq!(stems.len(), 4);
        stems
            .into_iter()
            .map(|stem| {
                let (mut c, m) = Mixer::new(24000);
                let mut out = Offline::new(m);
                assert_eq!(stem.duration(), 192.);
                let handle = c.play(Player::default(), stem).unwrap();
                assert_eq!(handle.position(), Some(0.));
                out.advance(2048);
                assert_eq!(handle.position(), Some(2048. / 24000.));
                out.frames
            })
            .collect::<Vec<_>>()
    };
    let from_zero = render(0.);
    assert_eq!(from_zero[0], restarted);
    for start in [192., 193., 250.] {
        assert_eq!(render(start), from_zero);
    }
}

/// Bytes that are no music, or not all of it, and a file that is not there.
#[test]
fn damaged_music_is_a_fault() {
    let whole = std::fs::read("fixtures/low.ogg").unwrap();
    for length in [0, 3, 100, 5000, whole.len() / 2] {
        let cut = std::sync::Arc::new(whole[..length].to_vec());
        assert!(Source::ogg(cut.clone(), true, 0.).is_err(), "{length} bytes");
        assert!(Source::ogg_group(vec![cut.into()], true, 0.).unwrap().recv().unwrap().is_err(), "{length} bytes");
    }
    let fault = Source::ogg("nowhere.ogg", true, 0.).err().unwrap();
    assert_eq!(fault.file, "nowhere.ogg");
}

#[test]
fn open_air_impulse_decays_on_a_headset() {
    let (mut control, mut mixer) = Mixer::new(16000);
    let filter = LowPass { cutoff_hz: 20000., ..Default::default() };
    control.bus(1, Bus { filter: Some(filter), ..Default::default() }).unwrap();
    let mut samples = vec![[0.; 2]; 2048];
    samples[0] = [0.01; 2];
    control.play(Player { bus: 1, ..Default::default() }, Clip::generated(16000, samples).unwrap()).unwrap();
    let mut out = [[0.; 2]; 4096];
    mixer.mix(&mut out);
    assert!(out.iter().any(|frame| frame[0] > 0.001));
    assert!(out.iter().flatten().all(|s| s.abs() < 0.02));
    assert_eq!(out.last(), Some(&[0.; 2]));
}

#[test]
fn weather_and_spatial_filters_follow_the_output_rate() {
    for (stages, spatial) in
        [(1, None), (4, None), (0, Some(Spatial { position: Vec3::new(0., 0., -30.), ..Spatial::default() }))]
    {
        let (mut control, mut mixer) = Mixer::new(48000);
        if stages != 0 {
            let filter = LowPass { cutoff_hz: 20000., stages, ..Default::default() };
            control.bus(1, Bus { filter: Some(filter), ..Default::default() }).unwrap();
        }
        let player = Player { bus: 1, volume_db: -24., spatial, ..Default::default() };
        let voice = control.play(player, constant()).unwrap();
        for rate in [48000, 16000, 8000, 11025, 22050, 32000, 40000, 44100, 96000, 192000, 8000, 48000] {
            // Cpal::refresh transfers the live mixer, including its delay lines.
            mixer.rate = rate;
            let mut out = [[0.; 2]; 4096];
            mixer.mix(&mut out);
            assert!(voice.playing());
            assert!(out.iter().flatten().all(|s| s.abs() < 1.), "{rate} Hz, {stages} stages");
            assert!(out.last().unwrap()[0] > 0.001);
        }
    }
}

fn tone(hz: f32, seconds: f32) -> Clip {
    let frames = (seconds * 48000.) as usize;
    let wave = |i: usize| [0.5 * (i as f32 * hz * std::f32::consts::TAU / 48000.).sin(); 2];
    Clip::generated(48000, (0..frames).map(wave).collect::<Vec<_>>())
        .unwrap()
        .looping(LoopMode::Forward, 0, frames)
        .unwrap()
}

fn mixed(mixer: &mut Mixer, frames: usize) -> Vec<Frame> {
    let mut out = vec![[0.; 2]; frames];
    // Like a device whose blocks fit nothing.
    out.chunks_mut(441).for_each(|block| mixer.mix(block));
    out
}

fn loudness(frames: &[Frame]) -> f32 {
    (frames.iter().flatten().map(|x| x * x).sum::<f32>() / frames.len() as f32 / 2.).sqrt()
}

/// The largest step from one sample to the next: a click is one that no tone in the sound can make.
fn jump(frames: &[Frame]) -> f32 {
    frames.windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs()).fold(0., f32::max)
}

#[test]
fn a_wall_takes_the_high_tones_and_some_of_the_rest() {
    let heard = |hz: f32, wall: f32| {
        let (mut c, mut m) = Mixer::new(48000);
        let air = Air::behind(wall);
        c.play(Player { air, ..Player::default() }, tone(hz, 1.)).unwrap();
        loudness(&mixed(&mut m, 24000)[4800..])
    };
    let lost = |hz: f32, wall: f32| linear_to_db(heard(hz, wall) / heard(hz, 0.));
    for wall in [0.25, 0.5, 1.] {
        let [low, middle, high] = [120., 1000., 5000.].map(|hz| lost(hz, wall));
        eprintln!("wall {wall}: 120 Hz {low:.1} dB, 1 kHz {middle:.1} dB, 5 kHz {high:.1} dB");
        assert!((low + 14. * wall).abs() < 1.5, "{low}");
        assert!(high <= middle && middle <= low);
    }
    assert!(lost(5000., 1.) < -45. && lost(1000., 1.) < -22.);
}

#[test]
fn what_lies_in_between_changes_without_a_click() {
    let (mut c, mut m) = Mixer::new(48000);
    let play = c.play(Player::default(), tone(200., 1.)).unwrap();
    let calm = jump(&mixed(&mut m, 9600));
    let mut worst = 0f32;
    let mut before = [0.; 2];
    for wall in [1., 0., 0.4, 1., 0.2, 0.] {
        play.set_air(Air::behind(wall));
        let part = mixed(&mut m, 1500);
        worst = worst.max(jump(&part)).max((part[0][0] - before[0]).abs().min(jump(&part)));
        before = *part.last().unwrap();
    }
    eprintln!("largest step {calm:.4}, and {worst:.4} while a wall comes and goes");
    assert!(worst < calm * 1.4, "{worst} and {calm}");
    // Without a wall it is again what it was, to the bit but for the way through the filter.
    let (mut c, mut same) = Mixer::new(48000);
    c.play(Player::default(), tone(200., 1.)).unwrap();
    mixed(&mut same, 9600 + 6 * 1500);
    m.mix(&mut [[0.; 2]; 4096]);
    same.mix(&mut [[0.; 2]; 4096]);
    assert_eq!(mixed(&mut m, 512), mixed(&mut same, 512));
}

#[test]
fn a_room_send_preserves_the_history_for_the_next_wall() {
    let (mut c, mut m) = Mixer::new(48000);
    let air = Air { rooms: [0., 0.5], ..Air::default() };
    let play = c.play(Player { air, ..Player::default() }, constant()).unwrap();
    mixed(&mut m, 64);
    play.set_air(Air::default());
    mixed(&mut m, 64);

    // Keep the gain at unity to hear just the filter. A low pass preserves
    // a constant signal throughout its ramp only with the full history.
    play.set_air(Air { cutoff_hz: 450., ..Air::default() });
    assert_eq!(mixed(&mut m, 512), vec![[0.5, -0.5]; 512]);
}

#[test]
fn a_room_answers_what_is_sent_to_it() {
    let burst = Clip::generated(48000, tone(500., 0.2).frames().to_vec()).unwrap();
    let after = |rooms: [f32; 2]| {
        let (mut c, mut m) = Mixer::new(48000);
        c.room(0, Some(Place::Network(Reverb::CAVE))).unwrap();
        c.play(Player { air: Air { rooms, ..Air::default() }, ..Player::default() }, burst.clone()).unwrap();
        let out = mixed(&mut m, 48000);
        [&out[..9600], &out[14400..24000], &out[38400..]].map(loudness)
    };
    assert_eq!(after([0.; 2])[1..], [0.; 2]);
    // Nobody is in the second room.
    assert_eq!(after([0., 1.])[1..], [0.; 2]);
    let [_, soon, late] = after([1., 0.]);
    assert!(soon > 0.02 && late < soon && late > soon * 0.02, "{soon} {late}");
    let half = after([0.5, 0.])[1];
    assert!((half / soon - 0.5).abs() < 0.02, "{half} of {soon}");
    // A bus that is shut does not come back as an echo.
    let (mut c, mut m) = Mixer::new(48000);
    c.room(0, Some(Place::Network(Reverb::CAVE))).unwrap();
    c.bus(1, Bus { mute: true, ..Bus::default() }).unwrap();
    mixed(&mut m, 1024);
    let air = Air { rooms: [1., 0.], ..Air::default() };
    c.play(Player { bus: 1, air, ..Player::default() }, burst).unwrap();
    assert_eq!(loudness(&mixed(&mut m, 24000)), 0.);
}

#[test]
fn rooms_cross_over_and_change_without_a_click() {
    let (mut c, mut m) = Mixer::new(48000);
    let air = |rooms: [f32; 2]| Air { rooms, ..Air::default() };
    c.room(0, Some(Place::Network(Reverb::HALL))).unwrap();
    let play = c.play(Player { air: air([1., 0.]), ..Player::default() }, tone(220., 1.)).unwrap();
    mixed(&mut m, 96000);
    let calm = jump(&mixed(&mut m, 9600));
    let mut worst = 0f32;
    // From the hall to a cave in the other slot, then another place in the first one while it sounds.
    c.room(1, Some(Place::Network(Reverb::CAVE))).unwrap();
    for step in 0..=60 {
        play.set_air(air([1. - step as f32 / 60., step as f32 / 60.]));
        worst = worst.max(jump(&mixed(&mut m, 800)));
    }
    for room in [Some(Reverb::STREET), Some(Reverb::FOREST), None, Some(Reverb::SMALL_ROOM)] {
        play.set_air(air([1., 1.]));
        c.room(0, room.map(Place::Network)).unwrap();
        for _ in 0..12 {
            worst = worst.max(jump(&mixed(&mut m, 800)));
        }
    }
    eprintln!("largest step {calm:.4}, and {worst:.4} while the rooms change");
    // Two rooms are louder than one, but there is no jump.
    assert!(worst < calm * 2.2, "{worst} and {calm}");
    // Everything that was in use has come back, but for the two rooms and the voice.
    c.room(0, None).unwrap();
    c.room(1, None).unwrap();
    c.stop(0).unwrap();
    mixed(&mut m, 96000);
    let mut out = mixed(&mut m, 4800);
    assert_eq!(loudness(&out), 0.);
    // A device with another rate gets a room of its own, and the same one twice costs nothing.
    c.room(0, Some(Place::Network(Reverb::HALL))).unwrap();
    mixed(&mut m, 512);
    m.rate = 44100;
    mixed(&mut m, 512);
    c.room(0, Some(Place::Network(Reverb::HALL))).unwrap();
    out = mixed(&mut m, 9600);
    assert!(out.iter().flatten().all(|x| x.is_finite()));
    assert!(c.room(2, None).is_err());
    assert!(c.room(0, Some(Place::Network(Reverb { size: [0., 1., f32::NAN], ..Reverb::HALL }))).is_err());
}

#[test]
fn a_moment_is_met_to_the_sample() {
    // The leader goes round every 1000 frames. Whoever waits for its frame 300 begins with a needle.
    let quiet = Clip::generated(48000, vec![[0.; 2]; 1000]).unwrap().looping(LoopMode::Forward, 0, 1000).unwrap();
    let needle = |other: f32| {
        let mut frames = vec![[0.; 2]; 4000];
        frames[0] = [other; 2];
        Clip::generated(48000, frames).unwrap()
    };
    let found = |out: &[Frame]| {
        let places = out.iter().enumerate().filter(|(_, f)| f[0].abs() > 0.1).map(|(i, _)| i);
        places.collect::<Vec<_>>()
    };
    for (wait, seconds, wanted) in [(0, 0.00625, 300), (500, 0.9, 200), (700, 20.00625, 300)] {
        let (mut c, mut m) = Mixer::new(48000);
        c.play(Player { id: 1, ..Player::default() }, quiet.clone()).unwrap();
        mixed(&mut m, wait);
        let at = Some(Moment { id: 1, seconds });
        let waiting = c.play(Player { id: 2, at, ..Player::default() }, needle(0.5)).unwrap();
        c.play(Player { id: 3, at, ..Player::default() }, needle(0.25)).unwrap();
        assert_eq!(waiting.position(), Some(0.));
        let out = mixed(&mut m, 3000);
        // Two frames of the cubic filter lie before each voice, also before the leader.
        let places = found(&out);
        assert_eq!(places.len(), 1, "{places:?}");
        assert_eq!((places[0] + wait) % 1000, wanted + 2, "{seconds} s");
        assert_eq!(out[places[0]], [0.75; 2]);
    }
    // Without the leader, the moment is now.
    let (mut c, mut m) = Mixer::new(48000);
    let at = Some(Moment { id: 1, seconds: 5. });
    c.play(Player { id: 2, at, ..Player::default() }, needle(0.5)).unwrap();
    assert_eq!(found(&mixed(&mut m, 100)), [2]);
}

#[test]
fn replacement_now_does_not_wait_for_a_stinger_on_the_old_clock() {
    let (mut c, mut m) = Mixer::new(48000);
    let player = |id| Player { id, ..Player::default() };
    let track = Clip::generated(48000, vec![[0.; 2]; 96000]).unwrap();
    let a = c.play(player(1), track.clone()).unwrap();
    mixed(&mut m, 4800);
    let at = Some(Moment { id: 1, seconds: 1. });
    let sting = c.play(Player { at, ..player(2) }, constant()).unwrap();
    mixed(&mut m, 4800);
    assert!(sting.waiting());
    let mut next = vec![(player(3), track.into())];
    let b = c.replace_together(&[1], None, 0.02, &mut next).unwrap().unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 64]));
    assert!(a.playing() && sting.waiting());
    assert_eq!(b[0].position(), Some(64. / 48000.));
}

#[test]
fn replacement_an_ordinary_group_can_put_its_clock_last() {
    for clock_first in [false, true] {
        let (mut c, mut m) = Mixer::new(48000);
        let at = Some(Moment { id: 1, seconds: 300. / 48000. });
        let mut needle = vec![[0.; 2]; 1024];
        needle[0] = [0.5; 2];
        let attack = (Player { id: 2, at, ..Player::default() }, Source::from(Clip::generated(48000, needle).unwrap()));
        let quiet =
            (Player { id: 1, ..Player::default() }, Source::from(Clip::generated(48000, vec![[0.; 2]; 1024]).unwrap()));
        let group = if clock_first { [quiet, attack] } else { [attack, quiet] };
        let handles = c.play_together(group).unwrap();
        let mut out = [[0.; 2]; 512];
        crate::allocation::no_heap(|| m.mix(&mut out));
        assert_eq!(out.iter().position(|frame| frame[0].abs() > 0.1), Some(302));
        assert_eq!(handles[usize::from(clock_first)].position(), Some(212. / 48000.));
    }
}

#[test]
fn replacement_pins_only_the_clock_voice_of_a_polyphonic_id() {
    let (mut c, mut m) = Mixer::new(48000);
    let p = Player { id: 1, polyphony: 2, ..Player::default() };
    let old = c.play(p, constant()).unwrap();
    mixed(&mut m, 64);
    let clock = c.play(p, constant()).unwrap();
    mixed(&mut m, 64);
    let at = Some(Moment { id: 1, seconds: 2048. / 48000. });
    let sting = c.play(Player { id: 2, at, ..Player::default() }, constant()).unwrap();
    let next = c.play(p, constant()).unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 512]));
    assert!(!old.playing() && clock.playing() && next.playing() && sting.waiting());
    mixed(&mut m, 1536);
    assert_eq!(sting.position(), Some(64. / 48000.));
}

#[test]
fn replacing_a_group_waits_for_the_whole_queue_and_hits_one_sample_even_when_late() {
    // The first block after the queue clears is either before the beat or
    // just after it. In both cases the stop and both attacks stay together.
    for (wait, expected) in [(64, 174), (360, 2)] {
        let (mut c, mut m) = Mixer::new(48000);
        let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap();
        let old = c.play(Player { id: 1, ..Player::default() }, quiet).unwrap();
        mixed(&mut m, 64);
        let needle = |id, x: f32| {
            let mut frames = vec![[0.; 2]; 2048];
            frames[0] = [x; 2];
            (Player { id, ..Player::default() }, Source::from(Clip::generated(48000, frames).unwrap()))
        };
        let at = Some(Moment { id: 1, seconds: 300. / 48000. });
        let mut next = vec![needle(2, 0.5), needle(3, 0.25)];
        for _ in 0..1023 {
            c.pause(0, false).unwrap();
        }
        assert!(c.replace_together(&[1], at, 0., &mut next).unwrap().is_none());
        assert_eq!(next.len(), 2);
        mixed(&mut m, wait);
        assert!(old.playing());
        let handles = c.replace_together(&[1], at, 0., &mut next).unwrap().unwrap();
        assert!(next.is_empty());
        let heard = mixed(&mut m, 1024);
        let attacks: Vec<_> = heard.iter().enumerate().filter_map(|(i, f)| (f[0].abs() > 0.1).then_some(i)).collect();
        assert_eq!(attacks, [expected]);
        assert_eq!(heard[expected], [0.75; 2]);
        assert_eq!(handles[0].position(), handles[1].position());
        assert!(!old.playing());
    }
}

#[test]
fn replacement_keeps_its_clock_through_the_voice_limit() {
    for (count, independent) in [(64, false), (256, false), (256, true)] {
        let (mut c, mut m) = Mixer::new(48000);
        c.room(0, Some(Place::Network(Reverb::CATHEDRAL))).unwrap();
        c.room(1, Some(Place::Network(Reverb::CAVE))).unwrap();
        let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap();
        let air = Air { rooms: [0.7, 0.3], ..Air::behind(0.5) };
        let group = (1..=count).map(|id| (Player { id, air, ..Player::default() }, quiet.clone().into()));
        let before = c.play_together(group).unwrap();
        mixed(&mut m, 64);
        let at = Some(Moment { id: 1, seconds: 300. / 48000. });
        let mut next = vec![(Player { id: count + 1, ..Player::default() }, constant().into())];
        let stop = if independent { &[2][..] } else { &[1, 2][..] };
        let after = c.replace_together(stop, at, 0., &mut next).unwrap().unwrap();
        let mut first = [[0.; 2]; 128];
        crate::allocation::no_heap(|| m.mix(&mut first));
        assert!(before[0].playing() && before[1].playing());
        assert_eq!(after[0].position(), Some(0.));
        assert!(first.iter().all(|frame| *frame == [0.; 2]));
        if count == 256 {
            assert!(!before[2].playing());
            // Ordinary sounds can arrive while both groups wait for the bar.
            c.play(Player { id: count + 2, ..Player::default() }, quiet.clone()).unwrap();
        }
        let heard = mixed(&mut m, 1024);
        assert_eq!(heard.iter().position(|f| f[0] > 0.1), Some(110));
        assert_eq!(before[0].playing(), independent);
        assert!(!before[1].playing() && after[0].playing());
    }
}

#[test]
fn replacement_reserves_the_whole_overlap_across_concurrent_transitions() {
    concurrent(false);
}

#[test]
fn replacement_cannot_steal_an_earlier_groups_clock_by_reusing_its_id() {
    concurrent(true);
}

fn concurrent(sharing: bool) {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = constant();
    let play = |id| (Player { id, ..Player::default() }, Source::from(clip.clone()));
    let original = c.play_together([play(1), play(2)]).unwrap();
    mixed(&mut m, 64);
    let mut first: Vec<_> = (3..=if sharing { 3 } else { 255 }).map(play).collect();
    let mut second = if sharing { vec![play(1)] } else { vec![play(256), play(257)] };
    let a = Some(Moment { id: 1, seconds: 2048. / 48000. });
    let b = Some(Moment { id: 2, seconds: 3072. / 48000. });
    let next = c.replace_together(&[1], a, 0., &mut first).unwrap().unwrap();
    assert!(c.replace_together(&[2], b, 0., &mut second).unwrap().is_none());
    assert_eq!(second.len(), if sharing { 1 } else { 2 });
    // An immediate change must also wait for another group's reservation.
    let mut urgent = if sharing { vec![play(1)] } else { vec![play(256), play(257), play(258)] };
    assert!(c.replace_together(&[2], None, 0., &mut urgent).unwrap().is_none());
    assert_eq!(urgent.len(), if sharing { 1 } else { 3 });
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 1024]));
    assert!(original.iter().all(Playback::playing));
    assert!(next.iter().all(|p| p.position() == Some(0.)));
    assert!(c.replace_together(&[2], b, 0., &mut second).unwrap().is_none());
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 1536]));
    assert!(!original[0].playing() && original[1].playing());
    assert!(next.iter().all(Playback::playing));
    let last = c.replace_together(&[2], b, 0., &mut second).unwrap().unwrap();
    assert!(second.is_empty());
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 1024]));
    assert!(!original[1].playing());
    assert!(last.iter().all(Playback::playing));
}

#[test]
fn replacement_cancelling_the_last_gate_frees_its_clock_in_the_same_drain() {
    for grouped in [false, true] {
        for mix_first in [false, true] {
            let (mut c, mut m) = Mixer::new(48000);
            let player = |id| Player { id, ..Player::default() };
            c.play(player(1), constant()).unwrap();
            let at = Some(Moment { id: 1, seconds: 2048. / 48000. });
            let waiting = c.play(Player { at, ..player(2) }, constant()).unwrap();
            if mix_first {
                mixed(&mut m, 64);
            }
            c.stop(2).unwrap();
            let next = if grouped {
                let mut group = vec![(player(1), constant().into()), (player(3), constant().into())];
                c.replace_together(&[], None, 0., &mut group).unwrap().unwrap()
            } else {
                vec![c.play(player(1), constant()).unwrap()]
            };
            crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 64]));
            assert!(!waiting.playing());
            assert!(next.iter().all(|p| p.position() == Some(64. / 48000.)));
        }
    }
}

#[test]
fn replacement_moves_a_stop_without_leaving_either_clock_reserved() {
    let (mut c, mut m) = Mixer::new(48000);
    let play = |id| (Player { id, ..Player::default() }, Source::from(constant()));
    let before = c.play_together([play(1), play(2), play(3)]).unwrap();
    let at = |id| Some(Moment { id, seconds: 2048. / 48000. });
    c.stop_at(&[2], at(1), 0.).unwrap();
    mixed(&mut m, 64);
    c.stop_at(&[2], at(3), 0.).unwrap();
    let first = c.play_together([play(1)]).unwrap();
    assert!(c.play_together([play(3)]).is_err());
    c.stop_after(2, 0.01, 0.).unwrap();
    let last = c.play_together([play(3)]).unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 1024]));
    assert!(before.iter().all(|p| !p.playing()));
    assert!(first[0].playing() && last[0].playing());
}

#[test]
fn replacement_keeps_the_original_play_as_clock_across_a_polyphonic_start() {
    let (mut c, mut m) = Mixer::new(48000);
    let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap();
    let play = |id| (Player { id, ..Player::default() }, Source::from(quiet.clone()));
    let old = c.play_together([play(1), play(2)]).unwrap();
    mixed(&mut m, 64);
    let at = |id, frame: u32| Some(Moment { id, seconds: f64::from(frame) / 48000. });
    let mut first = vec![(Player { id: 3, ..Player::default() }, constant().into())];
    let a = c.replace_together(&[1], at(1, 2048), 0., &mut first).unwrap().unwrap();
    let mut second = vec![play(1)];
    second[0].0.polyphony = 2;
    let b = c.replace_together(&[2], at(2, 512), 0., &mut second).unwrap().unwrap();
    let mut heard = [[0.; 2]; 2560];
    crate::allocation::no_heap(|| m.mix(&mut heard));
    // The first two frames of every voice prime the cubic filter.
    assert_eq!(heard.iter().position(|frame| frame[0] > 0.1), Some(2048 - 64 + 2));
    assert!(old.iter().all(|p| !p.playing()));
    assert_eq!(a[0].position(), Some((2560. + 64. - 2048.) / 48000.));
    assert_eq!(b[0].position(), Some((2560. + 64. - 512.) / 48000.));
}

#[test]
fn replacement_does_not_split_an_ordinary_group_when_only_one_slot_is_free() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = constant();
    let play = |id| (Player { id, ..Player::default() }, Source::from(clip.clone()));
    let old = c.play(Player { id: 1, ..Player::default() }, clip.clone()).unwrap();
    let at = Some(Moment { id: 1, seconds: 2048. / 48000. });
    let mut group: Vec<_> = (2..=255).map(play).collect();
    let waiting = c.replace_together(&[1], at, 0., &mut group).unwrap().unwrap();
    assert!(c.play_together([play(256), play(257)]).is_err());
    let last = c.play_together([play(256)]).unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 512]));
    assert!(old.playing() && last[0].playing() && waiting.iter().all(Playback::waiting));
    mixed(&mut m, 2048);
    let both = c.play_together([play(256), play(257)]).unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 64]));
    assert!(both.iter().all(Playback::playing));
}

#[test]
fn replacement_protects_the_clock_of_a_later_ordinary_stem() {
    for fading in [false, true] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap();
        let play = |id| (Player { id, ..Player::default() }, Source::from(clip.clone()));
        let old = c.play_together((1..=VOICES as u32).map(play)).unwrap();
        mixed(&mut m, 64);
        if fading {
            c.stop(2).unwrap();
            c.stop(3).unwrap();
        }
        let at = Some(Moment { id: 1, seconds: 2048. / 48000. });
        let later = (Player { id: 401, at, ..Player::default() }, constant().into());
        let both = c.play_together([play(400), later]).unwrap();
        let mut heard = [[0.; 2]; 2048];
        crate::allocation::no_heap(|| m.mix(&mut heard[..512]));
        assert!(old[0].playing() && both[0].playing() && both[1].waiting());
        crate::allocation::no_heap(|| m.mix(&mut heard[512..]));
        assert_eq!(heard.iter().position(|f| f[0] > 0.), Some(2048 - 64 + 2));
        assert!(old[0].playing() && both.iter().all(Playback::playing));
        assert!(!old[1].playing() && !old[2].playing());
    }
}

#[test]
fn replacement_can_exchange_a_waiting_group_at_capacity_without_an_early_attack() {
    let (mut c, mut m) = Mixer::new(48000);
    let quiet = Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap();
    let half = VOICES as u32 / 2;
    let ids = |first| (first..first + half).collect::<Vec<_>>();
    let group = |first| {
        ids(first)
            .into_iter()
            .map(|id| (Player { id, ..Player::default() }, Source::from(quiet.clone())))
            .collect::<Vec<_>>()
    };
    let leader = c.play_together(group(1)).unwrap();
    mixed(&mut m, 64);
    let at = Some(Moment { id: 1, seconds: 300. / 48000. });
    let mut first = group(half + 1);
    first[0].1 = constant().into();
    let waiting = c.replace_together(&ids(1), at, 0., &mut first).unwrap().unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 128]));
    assert!(waiting.iter().all(Playback::waiting));
    let mut edited = group(2 * half + 1);
    edited[0].1 = Clip::generated(48000, vec![[-0.25; 2]; 4096]).unwrap().into();
    let new = c.replace_together(&ids(half + 1), at, 0., &mut edited).unwrap().unwrap();
    let mut heard = [[0.; 2]; 1024];
    crate::allocation::no_heap(|| m.mix(&mut heard));
    assert!(waiting.iter().all(|p| !p.playing()));
    assert!(leader.iter().all(|p| !p.playing()));
    assert!(new.iter().all(|p| p.playing() && !p.waiting()));
    assert_eq!(heard.iter().position(|f| f[0].abs() > 0.1), Some(110));
    assert_eq!(heard[110], [-0.25; 2]);
}

#[test]
fn replacement_honours_an_independent_clock_for_a_stop_without_any_start() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = constant();
    let play = |id| (Player { id, ..Player::default() }, Source::from(clip.clone()));
    let old = c.play_together((1..=VOICES as u32).map(play)).unwrap();
    mixed(&mut m, 64);
    c.stop_at(&[2], Some(Moment { id: 1, seconds: 2048. / 48000. }), 0.).unwrap();
    c.play_together([play(300)]).unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 1024]));
    assert!(old[0].playing() && old[1].playing() && !old[2].playing());
    c.play_together([play(301)]).unwrap();
    mixed(&mut m, 1536);
    assert!(old[0].playing() && !old[1].playing());
    // With the stop completed, the oldest voice is eligible again.
    c.play_together([play(302), play(303)]).unwrap();
    mixed(&mut m, 64);
    assert!(!old[0].playing());
}

#[test]
fn replacement_rejects_impossible_overlap_without_taking_a_source() {
    let (mut c, mut m) = Mixer::new(48000);
    let old = c.play(Player { id: 1, ..Player::default() }, constant()).unwrap();
    let at = Some(Moment { id: 1, seconds: 300. / 48000. });
    let mut group = vec![(Player { id: 1, ..Player::default() }, constant().into())];
    assert!(c.replace_together(&[1], at, 0., &mut group).is_err());
    assert_eq!(group.len(), 1);
    group[0].0.id = 999;
    let stop: Vec<_> = (1..=256).collect();
    assert!(c.replace_together(&stop, at, 0., &mut group).is_err());
    assert_eq!(group.len(), 1);
    mixed(&mut m, 2048);
    assert!(old.playing());
}

#[test]
fn replacement_can_share_an_id_when_the_voices_fit() {
    let (mut c, mut m) = Mixer::new(48000);
    let p = Player { id: 1, polyphony: 2, ..Player::default() };
    let old = c.play(p, constant()).unwrap();
    mixed(&mut m, 64);
    let at = Some(Moment { id: 1, seconds: 900. / 48000. });
    let mut group = vec![(p, constant().into())];
    let new = c.replace_together(&[1], at, 0., &mut group).unwrap().unwrap();
    mixed(&mut m, 600);
    assert!(old.playing());
    assert_eq!(new[0].position(), Some(0.));
    mixed(&mut m, 1024);
    assert!(!old.playing() && new[0].playing());
}

#[test]
fn ordinary_starts_still_retire_the_oldest_voice_when_full() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = constant();
    let old = c
        .play_together((0..VOICES as u32).map(|id| (Player { id, ..Player::default() }, clip.clone().into())))
        .unwrap();
    let extra = c.play(Player { id: VOICES as u32, ..Player::default() }, clip).unwrap();
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 64]));
    assert!(!old[0].playing() && old[1..].iter().all(Playback::playing));
    assert!(extra.playing());
}

#[test]
fn replacement_counts_all_voices_of_an_id_and_reclaims_only_on_the_controller() {
    let (mut c, mut m) = Mixer::new(48000);
    let p = Player { id: 1, polyphony: VOICES, ..Player::default() };
    let clip = constant();
    let before = c.play_together((0..VOICES - 1).map(|_| (p, clip.clone().into()))).unwrap();
    let at = Some(Moment { id: 1, seconds: 300. / 48000. });
    let mut group: Vec<_> = (2..=3).map(|id| (Player { id, ..Player::default() }, clip.clone().into())).collect();
    assert!(c.replace_together(&[1], at, 0., &mut group).is_err());
    assert_eq!(group.len(), 2);
    group.pop();
    let next = c.replace_together(&[1], at, 0., &mut group).unwrap().unwrap();
    assert!(c.play(Player { id: 4, ..Player::default() }, clip.clone()).is_err());
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 64]));
    assert!(before.iter().all(Playback::playing));
    assert_eq!(next[0].position(), Some(0.));
    crate::allocation::no_heap(|| m.mix(&mut [[0.; 2]; 1024]));
    assert!(before.iter().all(|p| !p.playing()));
    assert!(next[0].playing());
    // A retired group no longer needs its old slots.
    let mut group = vec![(p, clip.into())];
    assert!(c.replace_together(&[2], Some(Moment { id: 2, seconds: 0.04 }), 0., &mut group).unwrap().is_some());
}

#[test]
fn replacement_waits_for_return_slots_even_when_the_commands_fit() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = constant();
    for id in 1..=256 {
        c.play(Player { id, ..Player::default() }, clip.clone()).unwrap();
    }
    mixed(&mut m, 64);
    for id in 257..=1024 {
        c.play(Player { id, ..Player::default() }, clip.clone()).unwrap();
    }
    let mut group = vec![(Player { id: 1025, ..Player::default() }, clip.into())];
    assert!(c.replace_together(&[1], None, 0., &mut group).unwrap().is_none());
    assert_eq!(group.len(), 1);
    mixed(&mut m, 64);
    assert!(c.replace_together(&[1], None, 0., &mut group).unwrap().is_some());
    assert!(group.is_empty());
}

#[test]
fn replacement_rejects_bad_times_players_capacity_and_a_closed_mixer_before_taking_sources() {
    let (mut c, mut m) = Mixer::new(48000);
    let old = c.play(Player { id: 1, ..Player::default() }, constant()).unwrap();
    let mut group = vec![
        (Player { id: 2, ..Player::default() }, constant().into()),
        (Player { id: 3, ..Player::default() }, constant().into()),
    ];
    group[1].0.pitch = 0.;
    assert!(c.replace_together(&[1], None, 0., &mut group).is_err());
    group[1].0.pitch = 1.;
    assert!(c.replace_together(&[1], None, f32::NAN, &mut group).is_err());
    let invalid = Some(Moment { id: 1, seconds: -1. });
    assert!(c.replace_together(&[1], invalid, 0., &mut group).is_err());
    group[1].0.at = Some(Moment { id: 1, seconds: 1. });
    assert!(c.replace_together(&[1], None, 0., &mut group).is_err());
    group[1].0.at = None;
    assert!(c.replace_together(&[1; 1024], None, 0., &mut group).is_err());
    mixed(&mut m, 2048);
    assert!(old.playing());
    assert_eq!(group.len(), 2);
    drop(m);
    assert!(c.replace_together(&[1], None, 0., &mut group).is_err());
    assert_eq!(group.len(), 2);
}

#[test]
fn one_piece_follows_another_at_a_bar() {
    let (mut c, m) = Mixer::new(48000);
    let mut out = Offline::new(m);
    let group = |start| Source::ogg_group(stem("low").into(), true, start).unwrap().recv().unwrap().unwrap();
    let old = group(0.).into_iter().enumerate().map(|(i, s)| (Player { id: i as u32, ..Player::default() }, s));
    let old = c.play_together(old).unwrap();
    out.advance(12345);
    let at = Some(Moment { id: 0, seconds: 0.5 });
    let next = group(0.).into_iter().enumerate();
    let next = c.play_together(next.map(|(i, s)| (Player { id: 10 + i as u32, at, ..Player::default() }, s))).unwrap();
    c.stop_at(&[0, 1], at, 0.25).unwrap();
    out.advance(48000 / 2 - 12345);
    assert!(next.iter().all(|play| play.position() == Some(0.)));
    out.advance(6000);
    // Half a second after the bar was due, all have come as far as the clock, together.
    let places: Vec<_> = next.iter().map(|play| play.position().unwrap()).collect();
    assert!((places[0] - 0.125).abs() < 2. / 24000., "{places:?}");
    assert_eq!(places[0], places[1]);
    assert!(old.iter().all(Playback::playing));
    out.advance(12000);
    assert!(!old.iter().any(Playback::playing));
}

#[test]
fn a_volume_glides_as_long_as_it_should() {
    let (mut c, mut m) = Mixer::new(48000);
    let flat = Clip::generated(48000, vec![[0.5; 2]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap();
    let mut player = Player { glide: 0.5, ..Player::default() };
    c.play(player, flat).unwrap();
    mixed(&mut m, 4800);
    player.volume_db = -80.;
    c.update(player).unwrap();
    let out = mixed(&mut m, 24000);
    assert!((out[12000][0] - 0.25).abs() < 0.001, "{:?}", out[12000]);
    assert!(jump(&out) < 0.0001 && out[23999][0] < 0.0001);
}

#[test]
fn music_gives_way_to_speech() {
    let (mut c, mut m) = Mixer::new(48000);
    let duck = Duck { by: 3, depth_db: -12., ..Duck::default() };
    c.bus(1, Bus { duck: [Some(duck), None], ..Bus::default() }).unwrap();
    // One ear has the music, the other the speech.
    let side = |clip: Clip, ear: usize| {
        let frames: Vec<_> = clip.frames().iter().map(|f| if ear == 0 { [f[0], 0.] } else { [0., f[0]] }).collect();
        Clip::generated(48000, frames).unwrap()
    };
    let music = side(tone(200., 2.), 0).looping(LoopMode::Forward, 0, 96000).unwrap();
    c.play(Player { id: 1, bus: 1, ..Player::default() }, music).unwrap();
    let level = |out: &[Frame]| out.iter().map(|f| f[0].abs()).fold(0., f32::max);
    let before = mixed(&mut m, 24000);
    c.play(Player { id: 2, bus: 3, volume_db: -6., ..Player::default() }, side(tone(300., 1.), 1)).unwrap();
    let during = mixed(&mut m, 48000);
    let after = mixed(&mut m, 48000 * 5);
    let [loud, low, back] = [&before[..], &during[24000..], &after[48000 * 4..]].map(level);
    eprintln!("music at {loud:.3}, {:.1} dB under speech, then {back:.3}", linear_to_db(low / loud));
    assert!((linear_to_db(low / loud) + 12.).abs() < 0.3);
    assert!((back / loud - 1.).abs() < 0.01);
    assert!(jump(&during) <= jump(&before) * 1.01 && jump(&after) <= jump(&before) * 1.01);
    assert!(c.bus(4, Bus { duck: [Some(duck), None], ..Bus::default() }).is_err());
}

/// What a game with everything on costs: 64 positional voices behind walls, all sent to two rooms.
#[test]
fn sixty_four_voices_in_two_rooms() {
    let (mut c, mut mixer) = Mixer::new(48000);
    let time = |mixer: &mut Mixer| {
        let mut block = [[0.; 2]; 512];
        let seconds = std::env::var("AGENTENGINE_MIX_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(1usize);
        let blocks = 48000 * seconds.clamp(1, 60) / 512;
        let start = std::time::Instant::now();
        for _ in 0..blocks {
            mixer.mix(&mut block);
            std::hint::black_box(&block);
        }
        start.elapsed().as_secs_f64() * 1e6 / blocks as f64
    };
    c.room(0, Some(Place::Network(Reverb::CATHEDRAL))).unwrap();
    c.room(1, Some(Place::Network(Reverb::CAVE))).unwrap();
    let clip = tone(330., 1.);
    let play = |id: u32, air: Air| {
        let spatial = Spatial { position: Vec3::new(id as f32 - 32., 1., -18.), ..Default::default() };
        (
            Player { id, spatial: Some(spatial), pitch: 0.9, volume_db: -30., air, ..Player::default() },
            clip.clone().into(),
        )
    };
    let plays = c.play_together((0..64).map(|id| play(id, Air::default()))).unwrap();
    let plain = time(&mut mixer);
    plays.iter().for_each(|play| play.set_air(Air { rooms: [0.7, 0.3], ..Air::behind(0.5) }));
    let all = time(&mut mixer);
    eprintln!("a block of 512 frames has 10667 us: 64 voices {plain:.0} us, with walls and two rooms {all:.0} us");
    assert!(all < 10667. / 2.);
}

/// Eight tones that would be 2.4 times as loud as a loudspeaker can be, and one that is loud but not too loud.
#[test]
fn many_loud_sounds_are_turned_down_and_nothing_else_is() {
    let (mut control, mut mixer) = Mixer::new(48000);
    let tone = tone(220., 4.);
    let peak = |frames: &[Frame]| frames.iter().flatten().fold(0f32, |peak, value| peak.max(value.abs()));
    let mut alone = |count: u32, volume: f32| {
        for id in 0..count {
            let volume_db = linear_to_db(volume);
            control.play(Player { id, volume_db, ..Player::default() }, tone.clone()).unwrap();
        }
        let heard = mixed(&mut mixer, 24000);
        for id in 0..count {
            control.stop(id).unwrap();
        }
        // It goes, and what was turned down comes back.
        mixed(&mut mixer, 96000);
        heard
    };
    let one = peak(&alone(1, 1.));
    let calm = alone(1, 0.95 / one);
    let many = alone(8, 0.3 / one);
    let again = alone(1, 0.95 / one);
    eprintln!("eight tones: {:.3}, the largest step is {:.4} and {:.4}", peak(&many), jump(&many), jump(&calm));
    assert!(peak(&many) <= 1. && peak(&many[12000..]) > 0.97, "{}", peak(&many));
    // It is still a tone, and none that was cut off: what is left of it after the tone is taken away.
    let part = |shift: f32| {
        let wave = |i: usize| (i as f32 * 220. / 48000. * std::f32::consts::TAU + shift).sin();
        let own = &many[12000..24000];
        own.iter().enumerate().map(|(i, frame)| frame[0] * wave(i)).sum::<f32>() / own.len() as f32 * 2.
    };
    let pure = part(0.).hypot(part(std::f32::consts::FRAC_PI_2));
    let rest = (loudness(&many[12000..]).powi(2) - pure * pure / 2.).abs().sqrt();
    eprintln!("a tone of {pure:.3} and {rest:.4} of something else");
    assert!(rest < 0.05 * pure, "{rest} beside a tone of {pure}");
    assert_eq!(calm, again, "a sound below 1 was changed");
}

#[test]
fn air_is_validated_before_it_reaches_the_callback() {
    let (mut c, mut mixer) = Mixer::new(48000);
    let air = Air { gain: 0.25, ..Air::default() };
    let play = c.play(Player { air, ..Player::default() }, constant()).unwrap();
    for air in [
        Air { gain: f32::NAN, ..air },
        Air { cutoff_hz: -1., ..air },
        Air { pitch: 2.1, ..air },
        Air { from: Some(Vec3::new(1., f32::INFINITY, 0.)), ..air },
        Air { rooms: [1.1, 0.], ..air },
    ] {
        assert!(c.update(Player { air, ..Player::default() }).is_err());
        play.set_air(air);
    }
    for after in [-1., 10.1, f32::NAN] {
        assert!(c.update(Player { after, ..Player::default() }).is_err());
    }
    let heard = mixed(&mut mixer, 1024);
    assert_eq!(heard[1023], [0.125, -0.125]);
}
