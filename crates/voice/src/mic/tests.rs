use super::*;
use std::sync::atomic::AtomicUsize;

fn prepared(name: &str, active: Arc<AtomicUsize>, rate: u32) -> Input {
    let (mut send, read) = buffer(1, Resample::new(rate).unwrap());
    send(&vec![16384i16; rate as usize / 100]);
    Input {
        name: name.into(),
        id: format!("{name} (one)"),
        play: Box::new(move || {
            active.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }),
        read,
    }
}

impl Cpal {
    fn read_with(&mut self, mono: &mut [f32], open: impl FnOnce(&Self) -> Result<Option<Opening>>) -> Result<usize> {
        self.read_block_with(mono, false, open).map(|(n, _)| n)
    }
}

fn ready(input: Result<Input, Error>) -> Result<Option<Opening>> {
    let (send, receive) = mpsc::sync_channel(1);
    assert!(send.send(input).is_ok());
    Ok(Some(receive))
}

fn unexpected(_: &Cpal) -> Result<Option<Opening>> {
    panic!("unexpected device request")
}

// Each authorized open provides a fresh callback. A late invocation on a
// closed stream can only write to its old, disconnected ring.
type Callback = Box<dyn FnMut(&[f32]) + Send>;

pub(crate) fn simulated() -> (Box<dyn Mic>, Receiver<Callback>) {
    struct Device(Cpal, mpsc::Sender<Callback>);

    impl Mic for Device {
        fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
            self.read_block(mono, false).map(|(n, _)| n)
        }

        fn read_block(&mut self, mono: &mut [f32], missed: bool) -> Result<(usize, bool)> {
            self.0.read_block_with(mono, missed, |_| {
                let (record, read) = buffer(1, Resample::new(RATE)?);
                self.1.send(Box::new(record)).unwrap();
                ready(Ok(Input { name: "test".into(), id: "test".into(), play: Box::new(|| Ok(())), read }))
            })
        }

        fn close(&mut self) {
            self.0.close();
        }
    }

    let (send, receive) = mpsc::channel();
    (Box::new(Device(Cpal::default(), send)), receive)
}

#[test]
fn talk_named_inputs_are_unambiguous_even_when_one_disconnects() {
    let input = |device| Choice { name: "headset".into(), id: format!("headset ({device})"), device };
    let pair = || vec![input(1), input(2)];
    let list = pair();
    assert_eq!(list[0].label(&list), "headset (1)");
    let error = Choice::select(pair(), "headset").unwrap_err();
    assert!(error.to_string().contains("headset (1)"));
    assert_eq!(Choice::select(pair(), "headset (2)").unwrap().device, 2);
    assert_eq!(Choice::select(vec![input(2)], "headset (2)").unwrap().device, 2);
    assert!(Choice::select(vec![input(1)], "headset (2)").is_err());
    let error = Choice::select(vec![input(1)], "hedset").unwrap_err();
    assert!(error.to_string().contains("did you mean `headset`"));
}

#[test]
fn talk_does_not_start_a_late_or_denied_microphone() {
    let mut mic = Cpal::default();
    let mut block = [0.; 480];
    let (send, receive) = mpsc::sync_channel(1);
    let starts = Arc::new(AtomicUsize::new(0));
    assert_eq!(mic.device(), "default microphone");
    assert!(matches!(mic.state, DeviceState::Off));
    assert_eq!(mic.read_with(&mut [], unexpected).unwrap(), 0);
    assert_eq!(
        mic.read_with(&mut block, |source| {
            assert!(source.selected.is_none());
            Ok(Some(receive))
        })
        .unwrap(),
        0
    );
    assert_eq!(mic.read_with(&mut block, unexpected).unwrap(), 0);
    mic.close();
    assert!(send.send(Ok(prepared("input", starts.clone(), RATE))).is_err());
    assert_eq!(starts.load(Ordering::Relaxed), 0);

    let error = mic.read_with(&mut block, |_| ready(Err(ErrorKind::PermissionDenied.into()))).unwrap_err();
    assert!(error.fix.contains("privacy") && error.cause.contains("microphone"));
    mic.close();
    assert_eq!(mic.read_with(&mut block, unexpected).unwrap(), 0);
    assert!(matches!(mic.state, DeviceState::Denied));
}

#[test]
fn talk_cancelling_a_blocked_setup_never_opens_a_second_one_or_plays_the_first() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let mut mic = Cpal::default();
    let mut mono = [0.; 480];
    let active = Arc::new(AtomicUsize::new(0));
    let (send, receive) = mpsc::sync_channel(1);
    let mut outstanding = None;
    let pending = mic
        .read_with(&mut mono, |_| {
            Setup::start(&BUSY, |slot| {
                outstanding = Some(slot);
                Ok(receive)
            })
        })
        .unwrap();
    assert_eq!(pending, 0);
    mic.close();
    for i in 0..100 {
        if i == 50 {
            mic = Cpal::named("another");
        }
        let n = mic.read_with(&mut mono, |_| Setup::start(&BUSY, |_| panic!("second setup"))).unwrap();
        assert_eq!(n, 0);
        mic.close();
    }
    assert!(send.send(Ok(prepared("original", active.clone(), RATE))).is_err());
    drop(outstanding);
    assert_eq!(active.load(Ordering::Relaxed), 0);
    let n = mic
        .read_with(&mut mono, |source| {
            Setup::start(&BUSY, |_| {
                assert_eq!(source.selected.as_deref(), Some("another"));
                let (send, receive) = mpsc::sync_channel(1);
                assert!(send.send(Ok(prepared("another", active.clone(), RATE))).is_ok());
                Ok(receive)
            })
        })
        .unwrap();
    assert_eq!(n, 480);
    assert_eq!(active.load(Ordering::Relaxed), 1);
}

#[test]
fn talk_startup_failure_backs_off_and_revocation_discards_queued_samples() {
    let mut mic = Cpal::default();
    let mut mono = [0.; 480];
    assert!(mic.read_with(&mut mono, |_| Err(Fault::new("cannot start input").fix("free system resources"))).is_err());
    assert_eq!(mic.read_with(&mut mono, unexpected).unwrap(), 0);
    let DeviceState::Retry(next) = &mut mic.state else { panic!() };
    *next = Instant::now();
    let failed = mic.status.clone();
    let input = prepared("microphone", Arc::default(), RATE);
    assert_eq!(mic.read_with(&mut mono[..1], |_| ready(Ok(input))).unwrap(), 1);
    stream_error(&failed, ErrorKind::PermissionDenied);
    stream_error(&failed, ErrorKind::DeviceNotAvailable);
    mono.fill(0.);
    assert!(mic.read_with(&mut mono, unexpected).unwrap_err().fix.contains("privacy"));
    assert_eq!(mono, [0.; 480]);
    assert_eq!(mic.read_with(&mut mono, unexpected).unwrap(), 0);
}

#[test]
fn talk_denial_survives_closing_before_or_after_the_setup_result() {
    for close_first in [false, true] {
        let mut mic = Cpal::default();
        let mut mono = [0.; 480];
        let (send, receive) = mpsc::sync_channel(1);
        assert_eq!(mic.read_with(&mut mono, |_| Ok(Some(receive))).unwrap(), 0);
        let failed = mic.status.clone();
        if close_first {
            mic.close();
        }
        let result = prepare(&failed, || Err(ErrorKind::PermissionDenied.into()));
        assert_eq!(send.send(result).is_err(), close_first);
        mic.close();
        // A competing press may already have reached the setup slot.
        assert!(prepare(&failed, || panic!("second permission request")).is_err());
        let problem = mic.read_with(&mut mono, unexpected).unwrap_err();
        assert!(problem.fix.contains("privacy"));
        assert_eq!(mic.read_with(&mut mono, unexpected).unwrap(), 0);
        mic.close();
        assert_eq!(mic.read_with(&mut mono, unexpected).unwrap(), 0);
    }
}

#[test]
fn talk_a_stopped_stream_revoked_before_play_never_starts() {
    let mut mic = Cpal::default();
    let starts = Arc::new(AtomicUsize::new(0));
    let problem = mic
        .read_with(&mut [0.; 480], |source| {
            let input = prepared("headset", starts.clone(), RATE);
            stream_error(&source.status, ErrorKind::PermissionDenied);
            ready(Ok(input))
        })
        .unwrap_err();
    assert!(problem.fix.contains("privacy"));
    assert_eq!(starts.load(Ordering::Relaxed), 0);
}

#[test]
fn talk_closing_after_revocation_reports_it_before_any_new_request() {
    let mut mic = Cpal::named("headset");
    let mut mono = [0.; 480];
    let failed = mic.status.clone();
    let input = prepared("headset", Arc::default(), RATE);
    assert_eq!(mic.read_with(&mut mono[..1], |_| ready(Ok(input))).unwrap(), 1);
    stream_error(&failed, ErrorKind::PermissionDenied);
    mic.close();
    mic.close();
    let fault = mic.read_with(&mut mono, unexpected).unwrap_err();
    assert!(fault.fix.contains("privacy") && fault.cause.contains("headset"));
    mic.close();
    assert_eq!(mic.read_with(&mut mono, unexpected).unwrap(), 0);
}

#[test]
fn talk_a_driver_overrun_discards_pending_samples_without_hiding_a_revocation() {
    let mut mic = Cpal::default();
    let failed = mic.status.clone();
    let input = prepared("test", Arc::default(), RATE);
    let mut one = [0.];
    assert_eq!(mic.read_with(&mut one, |_| ready(Ok(input))).unwrap(), 1);
    stream_error(&failed, ErrorKind::Xrun);
    assert_eq!(mic.read_block_with(&mut one, false, unexpected).unwrap(), (0, true));
    assert_eq!(mic.read_block_with(&mut one, false, unexpected).unwrap(), (0, false));
    stream_error(&failed, ErrorKind::PermissionDenied);
    stream_error(&failed, ErrorKind::Xrun);
    assert!(mic.read_with(&mut one, unexpected).unwrap_err().fix.contains("privacy"));
}

#[test]
fn talk_reopens_the_same_device_after_loss_and_resets_the_rate() {
    let mut mic = Cpal::named("input");
    let mut block = [0.; 480];
    let starts = Arc::new(AtomicUsize::new(0));
    let failed = mic.status.clone();
    let n = mic
        .read_with(&mut block, |source| {
            assert_eq!(source.selected.as_deref(), Some("input"));
            ready(Ok(prepared("input", starts.clone(), 44100)))
        })
        .unwrap();
    assert_eq!(n, 480);
    assert!(block.iter().all(|&v| v == 0.5));
    stream_error(&failed, ErrorKind::Xrun);
    stream_error(&failed, ErrorKind::RealtimeDenied);
    assert_eq!(mic.read_with(&mut block, unexpected).unwrap(), 0);
    stream_error(&failed, ErrorKind::DeviceNotAvailable);
    let error = mic.read_with(&mut block, unexpected).unwrap_err();
    assert!(error.cause.contains("input") && error.fix.contains("reconnect"));
    mic.close();
    assert_eq!(mic.read_with(&mut block, unexpected).unwrap(), 0);
    let DeviceState::Retry(when) = &mut mic.state else { panic!() };
    *when = Instant::now();
    let n = mic
        .read_with(&mut block, |source| {
            assert_eq!(source.selected.as_deref(), Some("input (one)"));
            ready(Ok(prepared("input", starts.clone(), 96000)))
        })
        .unwrap();
    assert_eq!(n, 480);
    assert_eq!(starts.load(Ordering::Relaxed), 2);
    let DeviceState::Live(_, last) = &mut mic.state else { panic!() };
    *last -= Duration::from_secs(2);
    assert!(mic.read_block_with(&mut block, true, unexpected).is_err());
}

#[test]
fn talk_complete_frames_survive_wrap_and_overflow() {
    let (mut tx, mut rx) = RingBuffer::new(6);
    let mut rate = Resample::new(RATE).unwrap();
    let mut out = [0.; 4];
    write(&mut tx, &[0i16, 32767, 16384, 16384, 123], 2);
    assert_eq!(read(&mut rx, 2, &mut rate, &mut out[..1]), 1);
    assert!((out[0] - 0.5).abs() < 0.0001);
    write(&mut tx, &[0, -32768, -16384, 16384, 1, 2], 2);
    assert_eq!(read(&mut rx, 2, &mut rate, &mut out), 3);
    assert_eq!(out[..3], [0.5, -0.5, 0.]);
    assert_eq!(read(&mut rx, 2, &mut rate, &mut out), 0);
    let (mut tx, mut rx) = RingBuffer::new(4);
    write(&mut tx, &[f32::NAN, f32::INFINITY, 50., -100.], 1);
    assert_eq!(read(&mut rx, 1, &mut rate, &mut out), 4);
    assert_eq!(out, [0., 0., 1., -1.]);
}

#[test]
fn talk_partial_callbacks_form_one_contiguous_capture_block() {
    let (mut record, mut next) = buffer(2, Resample::new(44_100).unwrap());
    let mut mono = [0.; 480];
    record(&[8192i16; 640]);
    assert_eq!(next(&mut mono, false), (0, false));
    record(&[-8192; 242]);
    assert_eq!(next(&mut mono, false), (480, false));
    assert_eq!(mono[0], 0.25);
    assert_eq!(mono[479], -0.25);
    assert_eq!(mono.windows(2).filter(|p| p[0] >= 0. && p[1] < 0.).count(), 1);
    assert_eq!(next(&mut mono, false), (0, false));
}

#[test]
fn talk_recurring_1024_frame_callbacks_at_8_khz_keep_every_sample() {
    // The worker takes at most one block each 10 ms. A first callback
    // at 2.5 ms leaves 64, then 128 frames queued before the next one.
    for phase in 0..80 {
        let (mut record, mut next) = buffer(2, Resample::new(8000).unwrap());
        let mut mono = [0.; 480];
        let mut samples = 0;
        let mut callbacks = 0;
        for tick in 0..=130 {
            if callbacks < 10 && tick * 80 >= phase + callbacks * 1024 {
                callbacks += 1;
                record(&[callbacks as f32 / 16.; 2 * 1024]);
            }
            let (n, interrupted) = next(&mut mono, false);
            assert!(!interrupted, "phase {phase}, tick {tick}");
            let ready = samples + 480 <= callbacks * 1024 * 6;
            assert_eq!(n, if ready { 480 } else { 0 });
            if ready {
                samples += n;
                assert_eq!(mono[479], samples.div_ceil(1024 * 6) as f32 / 16.);
            }
        }
        assert_eq!(samples, 10 * 1024 * 6);
    }
}

#[test]
fn talk_a_large_regular_callback_fits_alongside_clock_correction() {
    let (mut record, mut read) = buffer(1, Resample::new(RATE).unwrap());
    let mut mono = [0.; 480];
    let mut next = 0;
    for tick in 0..=2000 {
        if tick * 480 >= next {
            record(&[0.25f32; 4096]);
            next += 4096;
        }
        let (n, interrupted) = read(&mut mono, false);
        assert!(!interrupted, "capture overrun at tick {tick}");
        if tick >= 200 {
            assert_eq!(n, 480, "capture starvation at tick {tick}");
            assert_eq!(mono, [0.25; 480]);
        }
    }
}

#[test]
fn talk_capture_tracks_fast_and_slow_clocks_without_growing_delay() {
    // Start at 2.5 ms. At 8 kHz and +100 ppm, callback 355 arrives just
    // before worker tick 4531. A bigger ring alone only postpones the loss.
    for (hz, size, drift) in [
        (8000, 1024, 100),
        (11025, 512, 500),
        (44100, 256, 500),
        (48000, 1024, 100),
        (48000, 480, 500),
        (48000, 4096, 500),
        (48000, 4800, 500),
        (96000, 1024, 500),
    ] {
        for ppm in [drift, -drift] {
            let (mut record, mut read) = buffer(1, Resample::new(hz).unwrap());
            let mut mono = [0.; 480];
            let mut data = vec![0f32; size];
            let scale = 256. * hz as f32;
            let phase = u64::from(hz) / 400;
            let mut written = 0u64;
            let mut low = f32::MAX;
            let mut high = f32::MIN;
            // Simulate more than two whole steps of accumulated drift.
            let ticks = if drift == 100 { 24_000 } else { 6000 };
            for tick in 0..=ticks {
                let now = tick * u64::from(hz) * (1_000_000 + ppm) as u64 / 100_000_000;
                while phase + written <= now {
                    // The ramp encodes the original sample position. Read
                    // latency from the output, including any resampling.
                    for sample in &mut data {
                        written += 1;
                        *sample = written as f32 / scale;
                    }
                    record(&data);
                }
                let (n, interrupted) = read(&mut mono, false);
                assert!(!interrupted, "overrun at {hz} Hz, {ppm} ppm, tick {tick}");
                if tick >= 200 {
                    assert_eq!(n, 480, "starvation at {hz} Hz, {ppm} ppm, tick {tick}");
                }
                if tick >= 2000 {
                    let delay = (now - phase) as f32 - mono[479] * scale;
                    let ms = delay * 1000. / hz as f32;
                    low = low.min(ms);
                    high = high.max(ms);
                }
            }
            assert!(high <= 20. && high - low < 15., "{hz} Hz, {ppm} ppm, {low}..{high} ms");
        }
    }
}

#[test]
fn talk_capture_forgets_the_clock_correction_after_a_gap() {
    for missed in [false, true] {
        let (mut record, mut read) = buffer(1, Resample::new(RATE).unwrap());
        let mut mono = [0.; 480];
        for _ in 0..275 {
            record(&[0.5f32; 480]);
            assert_eq!(read(&mut mono, false), (480, false));
        }
        if !missed {
            record(&[1.; 16 * 480]);
        }
        // The clock has built up a reserve despite the exact 480-frame
        // callbacks. Neither it nor its old rate may survive the flush.
        assert_eq!(read(&mut mono, missed), (0, true));
        let ramp: [f32; 480] = std::array::from_fn(|i| i as f32 / 480.);
        for _ in 0..200 {
            record(&ramp);
            assert_eq!(read(&mut mono, false), (480, false));
            assert_eq!(mono, ramp);
        }
    }
}

#[test]
fn talk_recovers_after_a_full_low_rate_ring_and_reports_persistent_overruns() {
    let (mut record, read) = buffer(1, Resample::new(8000).unwrap());
    let input = Input { name: "test".into(), id: "test".into(), play: Box::new(|| Ok(())), read };
    let mut mic = Cpal::default();
    let mut mono = [0.; 480];
    record(&[0.25f32; 1024]);
    let first = mic.read_block_with(&mut mono, false, |_| ready(Ok(input))).unwrap();
    assert_eq!(first, (480, false));
    assert_eq!(mono, [0.25; 480]);
    // A second callback without enough intervening reads is a real gap.
    record(&[0.75; 1024]);
    assert_eq!(mic.read_block_with(&mut mono, false, unexpected).unwrap(), (0, true));
    record(&[-0.5; 80]);
    assert_eq!(mic.read_block_with(&mut mono, false, unexpected).unwrap(), (480, false));
    assert_eq!(mono, [-0.5; 480]);

    // Dropped samples alone must not refresh the last successful read.
    let DeviceState::Live(_, last) = &mut mic.state else { panic!() };
    *last -= Duration::from_secs(2);
    record(&[0.75; 2048]);
    let fault = mic.read_block_with(&mut mono, false, unexpected).unwrap_err();
    assert!(fault.cause.contains("test") && fault.fix.contains("buffer"), "{fault:?}");
    assert!(matches!(mic.state, DeviceState::Retry(_)));
}

#[test]
fn talk_discards_stale_input_and_filter_history_after_missed_steps_and_overruns() {
    for hz in [8000, 11025, 44100, 48000, 96000] {
        for missed in [false, true] {
            let (mut record, mut next) = buffer(2, Resample::new(hz).unwrap());
            let mut block = [0.; 480];
            let frames = (hz as usize).div_ceil(100);
            record(&vec![0.5f32; 2 * frames]);
            assert_eq!(next(&mut block, false), (480, false));
            assert!(block[479] > 0.49);

            // A stall can leave a partial callback or a full input ring
            // followed by dropped frames, even across the end of the ring.
            let pending = if missed { 3 * frames + 1 } else { 16 * frames };
            record(&vec![0.75; 2 * pending]);
            assert_eq!(next(&mut block, missed), (0, true));
            assert_eq!(next(&mut block, false), (0, false));

            record(&vec![0.; 2 * frames]);
            assert_eq!(next(&mut block, false), (480, false));
            assert_eq!(block, [0.; 480], "rate {hz}, missed {missed}");
        }
    }
}

#[test]
fn talk_a_missed_tick_before_start_does_not_discard_the_first_callback() {
    let mut mic = Cpal::default();
    let mut mono = [0.; 480];
    let opening = prepared("input", Arc::default(), RATE);
    let first = mic.read_block_with(&mut mono, true, |_| ready(Ok(opening))).unwrap();
    assert_eq!(first, (480, false));
    assert_eq!(mono, [0.5; 480]);
}

#[test]
fn talk_rate_conversion_is_exact_across_callback_and_worker_splits() {
    for rate in [8000, 11025, 16000, 22050, 44100, 47995, 48000, 48005, 88200, 96000, 192000] {
        let samples = (0..rate).map(|i| (TAU * 440. * i as f32 / rate as f32).sin()).collect::<Vec<_>>();
        let mut one = vec![0.; RATE as usize + 1];
        let mut source = samples.iter().copied();
        let n = Resample::new(rate).unwrap().read(&mut one, || source.next());
        assert_eq!(n, RATE as usize, "{rate}");
        let (mut tx, mut rx) = RingBuffer::new(337);
        let mut convert = Resample::new(rate).unwrap();
        let mut many = Vec::new();
        let mut out = [0.; 113];
        for chunk in samples.chunks(139) {
            write(&mut tx, chunk, 1);
            loop {
                let n = read(&mut rx, 1, &mut convert, &mut out);
                many.extend_from_slice(&out[..n]);
                if n < out.len() {
                    break;
                }
            }
        }
        assert_eq!(many.len(), n, "{rate}");
        assert_eq!(many, one[..n]);
        // At rates above 48 kHz, the first output already lies on the positive slope.
        let rises =
            std::iter::once(0.).chain(many.iter().copied()).zip(&many).filter(|(a, b)| *a <= 0. && **b > 0.).count();
        assert_eq!(rises, 440, "{rate}");
    }
    assert!(Resample::new(0).is_err() && Resample::new(u32::MAX).is_err());
}

pub(crate) fn wav(rate: u32, channels: u16, kind: u16, bits: u16, bytes: &[u8]) -> Vec<u8> {
    let stride = channels * bits / 8;
    let mut wav = b"RIFF....WAVEJUNK\x01\0\0\0x\0fmt \x10\0\0\0".to_vec();
    wav.extend(kind.to_le_bytes());
    wav.extend(channels.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * stride as u32).to_le_bytes());
    wav.extend(stride.to_le_bytes());
    wav.extend(bits.to_le_bytes());
    wav.extend(b"data");
    wav.extend((bytes.len() as u32).to_le_bytes());
    wav.extend(bytes);
    if !bytes.len().is_multiple_of(2) {
        wav.push(0);
    }
    let len = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&len.to_le_bytes());
    wav
}

#[test]
fn talk_wav_supports_pcm_and_float_and_checks_all_lengths() {
    for (kind, bits, sample) in [
        (1, 8, vec![192]),
        (1, 16, vec![0, 64]),
        (1, 24, vec![0, 0, 64]),
        (1, 32, vec![0, 0, 0, 64]),
        (3, 32, 0.5f32.to_le_bytes().to_vec()),
    ] {
        let mut bytes = wav(24000, 1, kind, bits, &sample);
        let mut file = File::wav(&bytes).unwrap();
        let mut out = [0.; 3];
        assert_eq!(file.read(&mut out).unwrap(), 2);
        assert_eq!(out, [0.5, 0.5, 0.]);
        assert_eq!(file.read(&mut out).unwrap(), 0);
        for n in 0..bytes.len() {
            if n >= 8 {
                bytes[4..8].copy_from_slice(&((n - 8) as u32).to_le_bytes());
            }
            let unpadded = bits % 16 == 8 && n + 1 == bytes.len();
            assert_eq!(File::wav(&bytes[..n]).is_ok(), unpadded, "{n}");
        }
    }
    let stereo = wav(48000, 2, 1, 16, &[0, 64, 0, 0]);
    let mut out = [0.];
    assert_eq!(File::wav(&stereo).unwrap().read(&mut out).unwrap(), 1);
    assert_eq!(out, [0.25]);
    assert!(File::wav(&wav(0, 1, 1, 16, &[0; 2])).is_err());
    assert!(File::wav(&wav(44100, 2, 1, 16, &[0; 3])).is_err());
    assert!(File::wav(&wav(44100, 1, 3, 32, &f32::NAN.to_le_bytes())).is_err());
    assert!(File::wav(&wav(44100, 1, 1, 0, &[0; 4])).is_err());
    let mut bad = stereo;
    bad[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(File::wav(&bad).is_err());
}

#[test]
fn talk_tone_checks_range_and_keeps_phase() {
    assert!(Tone::new(24000., 0.5).is_err());
    assert!(Tone::new(f32::NAN, 0.5).is_err());
    assert!(Tone::new(300., -1.).is_err());
    assert!(Tone::new(300., f32::NAN).is_err());
    let mut a = Tone::new(1234., 0.5).unwrap();
    let mut one = [0.; 480];
    a.read(&mut one).unwrap();
    for size in [1, 31, 64, 257] {
        let mut b = Tone::new(1234., 0.5).unwrap();
        let mut many = [0.; 480];
        for chunk in many.chunks_mut(size) {
            b.read(chunk).unwrap();
        }
        assert_eq!(one, many, "tone split into reads of {size} samples");
    }
    assert!(one.iter().all(|s| s.abs() <= 0.5));
}

#[allow(unsafe_code, reason = "test-only counter delegates all allocation and deallocation to System")]
mod allocation {
    use super::*;
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };

    thread_local! {
        static OPS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    #[global_allocator]
    static CHECK: Count = Count;
    struct Count;

    // SAFETY: The arguments pass unchanged to the system allocator. The
    // counter is local to this test thread and uses no heap memory.
    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = OPS.try_with(|n| n.set(n.get().map(|i| i + 1)));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            let _ = OPS.try_with(|n| n.set(n.get().map(|i| i + 1)));
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[test]
    fn talk_callback_neither_allocates_nor_frees() {
        let (mut record, mut next) = buffer(2, Resample::new(RATE).unwrap());
        let failed = AtomicU8::new(0);
        let data = [1f32; 4096];
        for _ in 0..50 {
            OPS.set(Some(0));
            record(&data);
            record(&data);
            record(&data);
            record(&data);
            stream_error(&failed, ErrorKind::DeviceNotAvailable);
            let count = OPS.replace(None);
            assert_eq!(count, Some(0));
            assert_eq!(next(&mut [0.; 480], false), (0, true));
        }
        assert_eq!(failed.load(Ordering::Acquire), DISCONNECTED);
    }
}

#[test]
fn talk_high_rate_input_does_not_fold_ultrasound_into_speech() {
    let rms = |hz: f32| {
        let mut source = (0..9600).map(|i| (TAU * hz * i as f32 / 96000.).sin());
        let mut mono = [0.; 4800];
        assert_eq!(Resample::new(96000).unwrap().read(&mut mono, || source.next()), 4800);
        crate::clean::level(&mono[100..])
    };
    assert!(rms(4000.) > 0.69);
    assert!(rms(40000.) < 0.005);
}

#[test]
fn talk_extensible_wav_checks_the_subtype_and_byte_rate() {
    let mut data = wav(48000, 1, 0xfffe, 32, &0.25f32.to_le_bytes());
    let extension = [22, 0, 32, 0, 4, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
    data.splice(46..46, extension);
    data[26..30].copy_from_slice(&40u32.to_le_bytes());
    let size = (data.len() - 8) as u32;
    data[4..8].copy_from_slice(&size.to_le_bytes());
    let mut out = [0.; 1];
    assert_eq!(File::wav(&data).unwrap().read(&mut out).unwrap(), 1);
    assert_eq!(out, [0.25]);
    data[69] ^= 1;
    assert!(File::wav(&data).is_err());
    data[69] ^= 1;
    data[38] ^= 1;
    assert!(File::wav(&data).is_err());
}

#[test]
fn talk_render_and_capture_blocks_keep_the_fractional_source_frame() {
    for rate in [8000, 11025, 44100, 47995, 48000, 48005, 96000] {
        let mut convert = Resample::new(rate).unwrap();
        let mut consumed = 0;
        for _ in 0..100 {
            let n = convert.needed(480);
            let mut source = std::iter::repeat_n(0.1, n);
            assert_eq!(convert.read(&mut [0.; 480], || source.next()), 480);
            assert_eq!(source.len(), 0);
            consumed += n;
        }
        assert_eq!(consumed, rate as usize);
    }
}

#[test]
fn talk_windows_reports_a_refusal_by_its_number_in_any_language() {
    // The kind and the text that cpal makes of E_ACCESSDENIED.
    let refusal = || Error::with_message(ErrorKind::BackendError, "Zugriff verweigert (os error -2147024891)");
    let mut mic = Cpal::default();
    let fault = mic.read_with(&mut [0.; 480], |_| ready(Err(refusal()))).unwrap_err();
    assert_eq!(fault.fix, crate::right::CHANGE);
    // It does not try again every second.
    assert!(matches!(mic.state, DeviceState::Denied));
    assert_eq!(mic.read_with(&mut [0.; 480], unexpected).unwrap(), 0);
    let other = Error::with_message(ErrorKind::BackendError, "(os error -2147024882)");
    let mut mic = Cpal::default();
    assert!(!mic.read_with(&mut [0.; 480], |_| ready(Err(other))).unwrap_err().fix.contains("privacy"));
    // As the system itself prints both of its numbers.
    #[cfg(windows)]
    for number in [-2147024891, 5] {
        let text = std::io::Error::from_raw_os_error(number).to_string();
        assert_eq!(kind(&Error::with_message(ErrorKind::BackendError, text)), ErrorKind::PermissionDenied);
    }
}
