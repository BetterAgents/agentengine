//! Count this test thread only. Decoder workers and concurrent tests may allocate.
use super::*;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
thread_local! {
    static COUNT:Cell<Option<(u64,u64)>>=const{Cell::new(None)};
}
struct Probe;
// SAFETY: The probe delegates unchanged allocation requests and matching
// pointer/layout pairs to System. Its TLS counters never allocate.
unsafe impl GlobalAlloc for Probe {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|c| c.set(c.get().map(|(a, d)| (a + 1, d))));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = COUNT.try_with(|c| c.set(c.get().map(|(a, d)| (a, d + 1))));
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Probe = Probe;

#[test]
fn callback_neither_allocates_nor_frees() {
    let (mut c, mut mixer) = Mixer::new(48000);
    let clip = Clip::generated(48000, vec![[0.25; 2]; 4096]).unwrap();
    let mut samples = [[0.; 2]; 480];
    let song = crate::tests::stem("low");
    let places = [Some(Reverb::CAVE), None, Some(Reverb::HALL), Some(Reverb::METAL_CORRIDOR)];
    let mut plays = Vec::new();
    for round in 0..300u32 {
        for id in 0..if round == 0 { 700 } else { 8 } {
            c.play(
                Player {
                    id: id + round % 3,
                    polyphony: 2,
                    spatial: (id % 2 == 0).then(Spatial::default),
                    bus: (id % 4) as usize,
                    ..Default::default()
                },
                clip.clone(),
            )
            .unwrap();
        }
        if round % 50 == 0 {
            // From a file and from memory in turns.
            let music = song[round as usize / 50 % 2].clone();
            c.play(Player { id: 1000, ..Default::default() }, Source::ogg(music, true, 0.).unwrap()).unwrap();
        }
        if round % 50 == 20 {
            c.seek(1000, 100.).unwrap();
        }
        if matches!(round % 50, 24 | 30) {
            c.pause(1000, round % 50 == 24).unwrap();
        }
        c.stop(round % 8).unwrap();
        c.listener(Default::default()).unwrap();
        let duck = Duck { by: 3, ..Duck::default() };
        c.bus(2, Bus { filter: Some(Default::default()), duck: [Some(duck), None], ..Default::default() }).unwrap();
        if round % 9 == 0 {
            c.room((round / 9) as usize % 2, places[round as usize / 27 % 4].map(Place::Network)).unwrap();
        }
        if round % 10 == 5 {
            let at = Some(Moment { id: 1000, seconds: f64::from(round) * 0.01 });
            let air = Air { rooms: [1., 0.5], ..Air::behind(0.2) };
            let player = Player { id: 2000 + round, at, air, glide: 0.1, bus: 3, ..Default::default() };
            plays.push(c.play(player, clip.clone()).unwrap());
            c.stop_at(&[2000 + round], at, 0.02).unwrap();
        }
        for play in &plays {
            play.set_air(Air { rooms: [0.5, 1.], ..Air::behind((round % 7) as f32 / 7.) });
        }
        COUNT.set(Some((0, 0)));
        mixer.mix(&mut samples);
        assert_eq!(COUNT.replace(None), Some((0, 0)), "callback {round}");
    }
}

pub(crate) fn no_heap(callback: impl FnOnce()) {
    COUNT.set(Some((0, 0)));
    callback();
    assert_eq!(COUNT.replace(None), Some((0, 0)));
}

#[test]
fn two_responses_live_audio_and_taps_use_only_prepared_storage() {
    use agentengine_core::{Basis, Vec3};

    let table = Energy { early: [[[210; 4]; 20]; 4], late: [[200; 92]; 4], from: [0, 0, 0] };
    let taps: [Bounce; 24] = std::array::from_fn(|i| Bounce {
        delay: i as f32 / 115.,
        gain: [0.04, 0.03, 0.025, 0.01],
        from: if i % 2 == 0 { Vec3::RIGHT } else { Vec3::LEFT },
    });
    let full = Place::Response(Response::from_energy(&table, &taps, 48000, 6.).unwrap());
    let short = full.limited(1.);
    let (mut c, mut mixer) = Mixer::new(48000);
    c.room(0, Some(full.clone())).unwrap();
    c.room(1, Some(short.clone())).unwrap();
    assert_eq!(c.response_stats(0), Some((6., false)));
    assert_eq!(c.response_stats(1), Some((2., true)));

    let (mut input, source) = live(44100, 0.05);
    let air = Air { rooms: [1., 1.], ..Air::default() };
    let play = c.play(Player { air, ..Default::default() }, source).unwrap();
    let mut fast = c.tap();
    let slow = c.tap();
    let mut out = [[0.; 2]; 1583];
    let mut mono = [0.; 1583];
    // Run all eight phases of both tails. Then exercise both conversion
    // directions with two full six-second responses, and change rates mid-fade.
    let rates = [8000, 11025, 16000, 22050, 32000, 44100, 48000, 88200, 96000, 176400, 192000];
    for i in 0..720 {
        if i == 400 {
            c.room(1, Some(full.clone())).unwrap();
            assert_eq!(c.response_stats(1), Some((6., false)));
        }
        mixer.rate = match i {
            420..552 => rates[(i - 420) / 4 % rates.len()],
            580..614 => 44100,
            614..650 => 96000,
            _ => 48000,
        };
        let basis = if i % 7 < 3 { Basis::IDENTITY } else { Basis::FLIP_X };
        c.listener(Listener { basis, ..Listener::default() }).unwrap();
        if matches!(i, 574 | 600 | 603 | 606 | 637 | 680) {
            let rooms = match i {
                574 | 603 => [Some(short.clone()), Some(full.clone())],
                600 | 637 => [Some(full.clone()), Some(short.clone())],
                _ => [None, None],
            };
            for (slot, room) in rooms.into_iter().enumerate() {
                c.room(slot, room).unwrap();
                c.turn_room(slot, if i % 2 == 0 { Vec3::RIGHT } else { Vec3::LEFT }).unwrap();
            }
        }
        if i % 53 == 0 {
            input.clear();
        }
        input.push(&[0.01; 1500]);
        play.set_air(Air { pitch: if i % 3 == 0 { 1.1 } else { 0.9 }, ..air });
        let n = [441, 512, 1583, 1, 997, 128, 1536][i % 7];
        no_heap(|| {
            mixer.mix(&mut out[..n]);
            mixer.measured(n, 0.0001);
        });
        assert!(out[..n].iter().flatten().all(|v| v.is_finite()));
        assert_eq!(fast.read(&mut mono), n);
    }
    assert!(slow.lost() > 0);
    assert!(c.load().is_finite() && c.load() > 0.);
    drop((slow, fast, input));
    c.stop(0).unwrap();
    no_heap(|| mixer.mix(&mut out));
    assert!(!play.playing());
    c.collect();
}

#[test]
fn every_return_slot_can_be_full_while_the_controller_is_away() {
    let (mut c, mut mixer) = Mixer::new(48000);
    let clip = Clip::generated(48000, vec![[0.25; 2]; 8]).unwrap();
    let tap = c.tap();
    // Queue 1024 objects without a single collection in between callbacks.
    // Retire some by eviction and the rest by natural end.
    for id in 0..1024 {
        c.play(Player { id, ..Default::default() }, clip.clone()).unwrap();
    }
    assert!(c.play(Player::default(), clip.clone()).is_err());
    let mut out = vec![[0.; 2]; 50000];
    no_heap(|| mixer.mix(&mut out));
    assert_eq!(tap.lost(), (out.len() - 16384) as u64);
    drop(tap);
    no_heap(|| mixer.mix(&mut out));
    c.collect();
    // All 1024 reservations must be usable again.
    for id in 0..1024 {
        c.play(Player { id, ..Default::default() }, clip.clone()).unwrap();
    }
    drop(c);
    no_heap(|| mixer.mix(&mut out));
}

#[test]
fn retiring_a_stream_and_disconnecting_live_input_defer_all_destruction() {
    use std::{
        sync::{Arc, mpsc},
        time::Duration,
    };

    struct Recording {
        bytes: Vec<u8>,
        released: mpsc::SyncSender<()>,
    }
    impl AsRef<[u8]> for Recording {
        fn as_ref(&self) -> &[u8] {
            &self.bytes
        }
    }
    impl Drop for Recording {
        fn drop(&mut self) {
            let _ = self.released.try_send(());
        }
    }

    let (mut c, mut mixer) = Mixer::new(48000);
    let (released, notice) = mpsc::sync_channel(1);
    let recording = Arc::new(Recording { bytes: std::fs::read("fixtures/low.ogg").unwrap(), released });
    let mut source = Source::ogg(recording, true, 0.).unwrap();
    source.prefetch(4096);
    let song = c.play(Player::default(), source).unwrap();
    let (mut input, source) = live(48000, 0.05);
    input.push(&[0.05; 1000]);
    let speech = c.play(Player { id: 1, ..Default::default() }, source).unwrap();
    let mut out = [[0.; 2]; 1300];
    no_heap(|| mixer.mix(&mut out));
    assert_eq!(notice.try_recv(), Err(mpsc::TryRecvError::Empty));
    c.stop(0).unwrap();
    drop(input);
    no_heap(|| mixer.mix(&mut out));
    assert!(!song.playing() && !speech.playing());
    // The spent voice still owns the ring's reader. Only the stop signal
    // can release the looping decoder and its recording before collection.
    notice.recv_timeout(Duration::from_secs(10)).expect("the decoder should release the recording before collection");
    c.collect();
}
