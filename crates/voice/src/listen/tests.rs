use super::*;
use crate::tests::{Wire, packets};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Tape {
    audio: [Vec<f32>; 8],
    joins: [f32; 8],
}

impl Ear for Tape {
    fn push(&mut self, speaker: u8, mono: &[f32]) {
        let s = usize::from(speaker);
        assert!(mono.iter().all(|sample| sample.is_finite() && sample.abs() <= 1.));
        if let Some(&end) = self.audio[s].last() {
            self.joins[s] = self.joins[s].max((end - mono[0]).abs());
        }
        self.audio[s].extend_from_slice(mono);
    }
    fn waiting(&self, _: u8) -> usize {
        0
    }
    fn clear(&mut self, speaker: u8) {
        self.audio[usize::from(speaker)].clear();
    }
}

fn steps(listener: &mut Listener, wire: &Wire, ear: &mut dyn Ear, count: usize) {
    for _ in 0..count {
        listener.step(wire, ear);
    }
}

fn play(input: &[Packet], omit: Option<usize>) -> (Speaker, Vec<f32>) {
    let wire = Wire::default();
    let mut ear = Tape::default();
    let mut listener = Listener::new();
    for (n, packet) in input.iter().enumerate() {
        if omit != Some(n) {
            wire.offer(packet.clone());
        }
        steps(&mut listener, &wire, &mut ear, 2);
    }
    steps(&mut listener, &wire, &mut ear, 30);
    assert!(listener.fault().is_none(), "{:?}", listener.fault());
    (listener.state()[0], std::mem::take(&mut ear.audio[0]))
}

fn packets_with_repair() -> (Vec<Packet>, usize) {
    let input = packets(40, true);
    let next = (3..input.len() - 2).find(|&i| redundancy(&input[i].data)).expect("fixture carries in-band FEC");
    (input, next)
}

#[test]
fn repair_uses_the_next_packet_twice_and_concealment_is_counted_separately() {
    let (input, next) = packets_with_repair();
    let gap = next - 1;
    let (report, audio) = play(&input, Some(gap));
    assert_eq!((report.lost, report.repaired, report.filled), (1, 1, 0));
    assert_eq!(report.decoded as usize, input.len() - 1);
    assert_eq!(audio.len(), FRAME * input.len());

    let mut decoder = OpusDecoder::new(RATE as i32, 1).unwrap();
    let mut pcm = [0.; FRAME];
    for (index, packet) in input.iter().take(next + 1).enumerate() {
        if index == gap {
            decoder.decode_fec(&input[next].data, FRAME, &mut pcm).unwrap();
        } else {
            decoder.decode(&packet.data, FRAME, &mut pcm).unwrap();
        }
        if index >= gap {
            let at = index * FRAME;
            assert_eq!(audio[at..at + FRAME], pcm.map(|v| v.clamp(-1., 1.)));
        }
    }
    let (report, _) = play(&packets(10, false), Some(4));
    assert_eq!((report.lost, report.repaired, report.filled), (1, 0, 1));
}

#[test]
fn one_hundred_ms_of_fading_concealment_then_silence() {
    let input = packets(6, false);
    let (report, audio) = play(&input[..5], None);
    assert_eq!((report.lost, report.repaired, report.filled), (5, 0, 5));
    assert_eq!(report.level, 0.);
    assert_eq!(audio.len(), 10 * FRAME);
    assert_eq!(*audio.last().unwrap(), 0.);
    assert!(audio[..5 * FRAME].iter().any(|v| v.abs() > 0.1));
}

#[test]
fn an_end_packet_stops_filling_and_the_next_talkspurt_has_its_own_deadline() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let mut one = packets(1, false).pop().unwrap();
    wire.offer(one.clone());
    steps(&mut listener, &wire, &mut ear, 100);
    assert_eq!(ear.audio[0].len(), FRAME);
    assert_eq!(listener.state()[0].level, 0.);
    assert_eq!(listener.state()[0].lost, 0);
    one.number = 50;
    wire.offer(one);
    steps(&mut listener, &wire, &mut ear, 2);
    assert_eq!(ear.audio[0].len(), FRAME);
    listener.step(&wire, &mut ear);
    assert_eq!(ear.audio[0].len(), 2 * FRAME);
    assert_eq!(ear.audio[0][..FRAME], ear.audio[0][FRAME..]);
    assert_eq!(listener.state()[0].lost, 0);
    assert_eq!(ear.audio[0][FRAME - 1], 0.);
}

#[test]
fn reorder_across_wrap_with_duplicates_and_a_late_first_arrival_never_rewinds() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let mut input = packets(7, false);
    for p in &mut input {
        p.number = p.number.wrapping_sub(2);
    }
    wire.offer(input[1].clone());
    wire.offer(input[0].clone());
    wire.offer(input[1].clone());
    steps(&mut listener, &wire, &mut ear, 2);
    for packet in &input[2..] {
        wire.offer(packet.clone());
        steps(&mut listener, &wire, &mut ear, 2);
    }
    steps(&mut listener, &wire, &mut ear, 8);
    let (_, ordered) = play(&input, None);
    assert_eq!(ear.audio[0], ordered);
    assert_eq!(listener.state()[0].duplicates, 1);
    assert_eq!(listener.state()[0].decoded, 7);
    let mut late = input[0].clone();
    late.number = late.number.wrapping_sub(1);
    wire.offer(late);
    steps(&mut listener, &wire, &mut ear, 8);
    assert_eq!(listener.state()[0].late, 1);
    assert_eq!(ear.audio[0], ordered);
}

#[test]
fn a_large_jump_discards_decoder_history_and_pending_audio() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let mut input = packets(3, false);
    wire.offer(input[0].clone());
    steps(&mut listener, &wire, &mut ear, 3);
    assert_eq!(ear.audio[0].len(), FRAME);
    input[2].number = 300;
    wire.offer(input[2].clone());
    listener.step(&wire, &mut ear);
    assert!(ear.audio[0].is_empty());
    steps(&mut listener, &wire, &mut ear, 10);
    let (_, fresh) = play(&input[2..], None);
    assert_eq!(ear.audio[0], fresh);
    assert_eq!(listener.state()[0].lost, 0);
}

#[test]
fn mute_leave_and_immediate_reuse_flush_the_line_decoder_and_ear_only_for_that_slot() {
    for leave in [false, true] {
        let wire = Wire::default();
        let mut listener = Listener::new();
        let mut ear = Tape::default();
        let old = packets(5, true);
        wire.offer(old[0].clone());
        steps(&mut listener, &wire, &mut ear, 2);
        wire.offer(old[1].clone());
        wire.offer(old[2].clone());
        listener.step(&wire, &mut ear);
        assert!(!ear.audio[0].is_empty());
        assert!(listener.state()[0].level > 0.);
        assert!(!listener.slots[0].packets.is_empty());
        wire.offer(old[3].clone());
        wire.offer(Packet { speaker: 7, ..old[4].clone() });
        if leave {
            listener.reset(0);
        } else {
            listener.set(0, 0.);
        }
        assert_eq!(listener.state()[0], Speaker::default());
        listener.set(0, 1.);
        steps(&mut listener, &wire, &mut ear, 6);
        assert_eq!(listener.state()[0], Speaker::default());
        assert!(ear.audio[0].is_empty());
        assert!(!ear.audio[7].is_empty());
        let mut new = packets(1, false);
        if !leave {
            // Even the unplayed packets discarded on mute are behind the cutoff.
            wire.offer(old[2].clone());
            wire.offer(old[3].clone()); // still on the line when mute arrived
            steps(&mut listener, &wire, &mut ear, 6);
            assert!(ear.audio[0].is_empty());
            new[0].number = 5;
        }
        wire.offer(new[0].clone());
        steps(&mut listener, &wire, &mut ear, 6);
        assert_eq!(ear.audio[0], play(&new, None).1);
        assert_eq!(listener.state()[0].decoded, 1);
        assert_eq!(listener.state()[0].filled, 0);

        listener.set(0, f32::NAN);
        listener.set(8, 1.);
        listener.reset(255);
        steps(&mut listener, &wire, &mut ear, 1);
        wire.offer(old[4].clone());
        steps(&mut listener, &wire, &mut ear, 6);
        assert!(ear.audio[0].is_empty());
    }
}

#[test]
fn muting_the_replacement_before_its_first_step_retains_only_its_cutoff() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let packet = packets(1, false).pop().unwrap();
    let offer = |number| wire.offer(Packet { number, ..packet.clone() });
    offer(1200);
    steps(&mut listener, &wire, &mut ear, 4);
    listener.reset(0);
    listener.set(0, 1.);
    offer(10);
    listener.set(0, 0.);
    listener.set(0, 1.);
    listener.step(&wire, &mut ear);
    offer(10);
    steps(&mut listener, &wire, &mut ear, 4);
    assert_eq!(listener.state()[0].received, 0);
    assert!(ear.audio[0].is_empty());
    offer(11);
    steps(&mut listener, &wire, &mut ear, 4);
    assert_eq!(listener.slots[0].played, Some(11));
    assert_eq!(ear.audio[0].len(), FRAME);
}

#[test]
fn delayed_copies_after_unmute_do_not_replay_even_after_a_long_pause() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let packet = packets(1, false).pop().unwrap();
    let offer = |number| wire.offer(Packet { number, ..packet.clone() });
    offer(73);
    steps(&mut listener, &wire, &mut ear, 5);
    assert_eq!(ear.audio[0].len(), FRAME);
    listener.set(0, 0.);
    listener.set(0, 1.);
    listener.step(&wire, &mut ear); // both adapters have flushed
    listener.skip(600);
    offer(73);
    offer(72);
    steps(&mut listener, &wire, &mut ear, 6);
    assert!(ear.audio[0].is_empty());
    assert_eq!(listener.state()[0].received, 0);
    offer(380);
    offer(73); // an apparent jump back by over five seconds
    steps(&mut listener, &wire, &mut ear, 5);
    assert_eq!(listener.state()[0].decoded, 1);
    assert_eq!(listener.slots[0].played, Some(380));
}

#[test]
fn the_unmute_flush_keeps_the_newest_valid_number_across_wrap() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let packet = packets(1, false).pop().unwrap();
    let offer = |number| wire.offer(Packet { number, ..packet.clone() });
    offer(65535);
    listener.set(0, 0.);
    listener.step(&wire, &mut ear);
    // All four are still queued on the line when the volume comes back.
    offer(1);
    offer(0);
    wire.offer(Packet { number: 2, data: vec![0], ..packet.clone() });
    wire.offer(Packet { number: 3, level: 16, ..packet.clone() });
    listener.set(0, 1.);
    listener.step(&wire, &mut ear);
    assert_eq!(listener.state()[0], Speaker::default());
    assert!(listener.fault().is_none());

    for number in [65535, 0, 1] {
        offer(number);
    }
    steps(&mut listener, &wire, &mut ear, 5);
    assert!(ear.audio[0].is_empty());
    offer(2);
    steps(&mut listener, &wire, &mut ear, 5);
    assert_eq!(listener.state()[0].received, 1);
    assert_eq!(listener.slots[0].played, Some(2));
    assert_eq!(ear.audio[0].len(), FRAME);
}

#[test]
fn mute_tracks_wrap_and_reset_allows_a_new_occupant_to_start_at_zero() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let packet = packets(1, false).pop().unwrap();
    let offer = |number| wire.offer(Packet { number, ..packet.clone() });
    offer(65534);
    steps(&mut listener, &wire, &mut ear, 4);
    listener.set(0, 0.);
    listener.step(&wire, &mut ear);
    offer(0);
    offer(65535); // an out-of-order arrival must not move the cutoff backwards
    wire.offer(Packet { number: 5, level: 16, ..packet.clone() });
    steps(&mut listener, &wire, &mut ear, 3);
    assert_eq!(listener.state()[0], Speaker::default());
    listener.set(0, 1.);
    listener.step(&wire, &mut ear);
    offer(65535);
    offer(0);
    offer(1);
    steps(&mut listener, &wire, &mut ear, 5);
    assert_eq!(listener.state()[0].received, 1);
    assert_eq!(listener.slots[0].played, Some(1));

    listener.reset(0);
    listener.step(&wire, &mut ear);
    offer(42); // nobody occupies the slot
    listener.step(&wire, &mut ear);
    listener.set(0, 1.);
    listener.step(&wire, &mut ear);
    offer(0);
    steps(&mut listener, &wire, &mut ear, 5);
    assert_eq!(listener.state()[0].decoded, 1);
    assert_eq!(listener.slots[0].played, Some(0));
    assert_eq!(ear.audio[0].len(), FRAME);
}

#[test]
fn gain_and_speaking_meter_come_from_the_samples_not_the_packet_level() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Tape::default();
    let packet = packets(1, false).pop().unwrap();
    for (speaker, level) in [(0, 0), (1, 15)] {
        wire.offer(Packet { speaker, level, ..packet.clone() });
    }
    listener.set(1, 0.5);
    steps(&mut listener, &wire, &mut ear, 3);
    assert!(listener.state()[0].level > 0.01);
    assert_eq!(listener.state()[1].level, listener.state()[0].level * 0.5);
    assert!(ear.audio[0].iter().zip(&ear.audio[1]).all(|(a, b)| a * 0.5 == *b));
}

#[test]
fn malformed_metadata_and_bad_opus_are_silent_and_name_the_slot() {
    let good = packets(1, false).pop().unwrap();
    for bad in [
        Packet { speaker: 255, ..good.clone() },
        Packet { level: 16, ..good.clone() },
        Packet { data: vec![], ..good.clone() },
        Packet { data: vec![0; 251], ..good.clone() },
        Packet { data: vec![0], ..good.clone() },             // 10 ms
        Packet { data: vec![12, 1], ..good.clone() },         // stereo
        Packet { data: vec![11, 0x41, 255], ..good.clone() }, // 20 ms, impossible padding
    ] {
        let wire = Wire::default();
        let mut listener = Listener::new();
        let mut ear = Tape::default();
        let speaker = bad.speaker;
        wire.offer(bad);
        steps(&mut listener, &wire, &mut ear, 8);
        let fault = listener.fault().unwrap();
        assert!(fault.cause.contains(&format!("slot {speaker}")) && !fault.fix.is_empty());
        assert!(ear.audio.iter().all(Vec::is_empty));
        if speaker < 8 {
            assert_eq!(listener.state()[usize::from(speaker)].invalid, 1);
        }
        wire.offer(Packet { speaker: 1, ..good.clone() });
        steps(&mut listener, &wire, &mut ear, 4);
        assert!(ear.audio[1].iter().any(|v| v.abs() > 0.01));
    }
}

struct Random(u32);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) % limit
    }
}

fn arrivals(input: &[Packet], jitter: bool, loss: u32, bursts: bool) -> Vec<Vec<Packet>> {
    let mut rng = Random(9);
    let mut bad = false;
    let mut batches = vec![Vec::new(); input.len() * 2 + 40];
    for (i, packet) in input.iter().enumerate() {
        let at = i * 2 + if jitter { rng.below(9) as usize } else { 0 }; // 0 through 80 ms
        bad = i > 0 && !packet.last && rng.below(100) < if bursts && bad { 50 } else { loss };
        if !bad {
            batches[at].push(packet.clone());
            if jitter && rng.below(10) == 0 {
                batches[at + rng.below(5) as usize].push(packet.clone());
            }
        }
    }
    batches
}

#[test]
fn seeded_jitter_reordering_duplicates_and_bursts_stay_inside_the_delay_budget() {
    let input = packets(1500, true);
    for (loss, bursts) in [(0, false), (5, false), (12, false), (5, true)] {
        let mut listener = Listener::new();
        let mut ear = Tape::default();
        let wire = Wire::default();
        let mut peak = 0;
        let mut previous = None;
        let mut reordered = false;
        let mut highest = 0;
        for batch in arrivals(&input, true, loss, bursts) {
            for packet in batch {
                reordered |= packet.number < highest;
                highest = highest.max(packet.number);
                wire.offer(packet);
            }
            listener.step(&wire, &mut ear);
            let cursor = listener.slots[0].played;
            assert!(cursor >= previous);
            previous = cursor;
            peak = peak.max(listener.state()[0].delay_ms);
        }
        let report = listener.state()[0];
        assert!(listener.fault().is_none(), "{:?}", listener.fault());
        assert!(reordered && report.duplicates > 50);
        assert_eq!(previous, Some(input.len() as i64 - 1));
        assert_eq!(report.target_ms, 100);
        assert!(peak <= 80 + 40, "peak {peak} ms for {report:?}");
        assert_eq!(report.dropped, 0);
        assert_eq!(report.lost, report.repaired + report.filled);
        if loss == 0 {
            assert!(report.filled * 100 < input.len() as u64, "{report:?}");
            assert_eq!(report.received + report.late, input.len() as u64);
        } else {
            assert!(report.lost > 30 && report.repaired > 0 && report.filled > 0, "{report:?}");
        }
        assert!(ear.joins[0] < 0.16, "step {} with loss {loss} and bursts {bursts}", ear.joins[0]);
    }
}

#[derive(Default)]
struct Clock {
    queued: usize,
    sent: usize,
    bound: Option<usize>,
    end: f32,
    jump: f32,
}

impl Ear for Clock {
    fn push(&mut self, _: u8, mono: &[f32]) {
        self.queued += mono.len();
        self.sent += mono.len();
        self.jump = self.jump.max((mono[0] - self.end).abs());
        for pair in mono.windows(2) {
            self.jump = self.jump.max((pair[1] - pair[0]).abs());
        }
        self.end = *mono.last().unwrap();
    }
    fn waiting(&self, _: u8) -> usize {
        self.queued
    }
    fn read_bound(&self, _: u8) -> usize {
        self.bound.unwrap_or(RESERVE)
    }
    fn clear(&mut self, _: u8) {
        self.queued = 0;
    }
}

#[test]
fn a_missing_packet_is_repaired_or_filled_before_the_next_large_read() {
    let (input, next) = packets_with_repair();
    for repair in [false, true] {
        let wire = Wire::default();
        let mut listener = Listener::new();
        let mut ear = Clock::default();
        wire.offer(input[next - 2].clone());
        steps(&mut listener, &wire, &mut ear, 3);
        assert_eq!(ear.queued, FRAME);
        if repair {
            wire.offer(input[next].clone());
        }
        // No read in this step. The upcoming 1024-frame callback needs
        // part of the missing frame as well as all of the previous one.
        listener.step(&wire, &mut ear);
        assert!(ear.queued >= 1024);
        let report = listener.state()[0];
        assert_eq!(report.lost, 1);
        assert_eq!(report.repaired, u64::from(repair));
        assert_eq!(report.filled, u64::from(!repair));
    }
}

#[test]
fn a_smooth_device_leaves_one_last_step_for_repair() {
    let (input, next) = packets_with_repair();
    // Include a one-sample clock slip and seven then eight 64-sample
    // callbacks. There is exactly enough audio to wait one more step.
    for bound in [480, 481, 512] {
        let wire = Wire::default();
        let mut listener = Listener::new();
        let mut ear = Clock { bound: Some(bound), ..Clock::default() };
        wire.offer(input[next - 2].clone());
        steps(&mut listener, &wire, &mut ear, 2);
        assert_eq!(ear.queued, 0);
        listener.step(&wire, &mut ear);
        assert_eq!(ear.queued, FRAME);
        ear.queued -= FRAME - bound;
        listener.step(&wire, &mut ear);
        assert_eq!(listener.state()[0].lost, 0);
        ear.queued -= bound;
        wire.offer(input[next].clone());
        listener.step(&wire, &mut ear);
        assert_eq!(listener.state()[0].repaired, 1);
        assert_eq!(listener.state()[0].delay_ms, 20);
        assert_eq!(ear.queued, FRAME);
    }
}

#[test]
fn a_pause_before_the_deadline_leaves_time_for_repair() {
    let (input, next) = packets_with_repair();
    for read in [0, 448, 1024] {
        let wire = Wire::default();
        let mut listener = Listener::new();
        let mut ear = Clock { bound: Some(512), ..Clock::default() };
        wire.offer(input[next - 2].clone());
        steps(&mut listener, &wire, &mut ear, 3);
        assert_eq!(ear.queued, FRAME);
        ear.queued -= 512;
        ear.bound = Some(0);
        listener.step(&wire, &mut ear);
        assert_eq!(listener.state()[0].lost, 0);
        wire.offer(input[next].clone());
        ear.bound = Some(read);
        listener.step(&wire, &mut ear);
        let report = listener.state()[0];
        assert_eq!((report.lost, report.repaired, report.filled), (1, 1, 0));
        assert!(ear.queued >= read);
    }
}

fn callbacks(blocks: &[usize], batches: Vec<Vec<Packet>>, warmup: i64) -> (Speaker, u32, usize) {
    scheduled_callbacks(blocks, batches, warmup, 0, |_| false)
}

fn scheduled_callbacks(
    blocks: &[usize],
    batches: Vec<Vec<Packet>>,
    warmup: i64,
    primed: usize,
    announce: impl Fn(usize) -> bool,
) -> (Speaker, u32, usize) {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock { queued: primed, ..Clock::default() };
    let mut sizes = blocks.iter().copied().cycle();
    let mut size = sizes.next().unwrap();
    let mut callback = size;
    let mut shortfall = 0;
    let mut peak = 0;
    for (tick, batch) in batches.into_iter().enumerate() {
        // Sum whole callbacks at their exact cumulative sample times.
        let mut read = 0;
        while callback <= (tick + 1) * STEP as usize {
            read += size;
            size = sizes.next().unwrap();
            callback += size;
        }
        ear.bound = announce(tick).then_some(read);
        for packet in batch {
            wire.offer(packet);
        }
        listener.step(&wire, &mut ear);
        peak = peak.max(listener.state()[0].delay_ms);
        assert!(ear.queued <= RESERVE + 2 * FRAME);
        let slot = &listener.slots[0];
        if slot.stream.is_some() {
            shortfall += read.saturating_sub(ear.queued);
            // A single packet cannot prime a larger callback on its own.
            // Under jitter allow the window time to learn the line.
            if slot.played.unwrap() >= warmup {
                assert!(ear.queued >= read, "tick {tick}, need {read}, have {}", ear.queued);
            }
        }
        ear.queued = ear.queued.saturating_sub(read);
    }
    let report = listener.state()[0];
    assert_eq!(report.dropped, 0);
    assert_eq!(report.lost, report.repaired + report.filled);
    assert!(ear.jump < 0.16, "callback join {}", ear.jump);
    let frames = (report.decoded + report.lost) as usize;
    assert!(
        ear.sent <= frames * FRAME * 115 / 100 && ear.sent >= frames * FRAME * 85 / 100,
        "{} samples from {frames} frames",
        ear.sent
    );
    (report, peak, shortfall)
}

#[test]
fn a_deadline_between_callbacks_prepares_for_two_reads_in_one_step() {
    let input = packets(32, false);
    let mut batches = arrivals(&input, false, 0, false);
    batches[4].clear();
    // No callbacks after sample 2352 until 3376 and 3824 both fall in
    // the step starting at 3360. The missing packet is due at 2880.
    let blocks = [432, 480, 480, 480, 480, 1024, 448];
    let (report, peak, shortfall) = scheduled_callbacks(&blocks, batches, 1, 0, |_| true);
    assert_eq!(shortfall, 0);
    assert_eq!((report.filled, report.decoded, report.target_ms), (1, 31, 20));
    assert!(peak <= 40, "{peak} ms");
}

#[test]
fn a_tighter_read_bound_preserves_lag_from_previous_callbacks() {
    let input = packets(32, false);
    let mut blocks = [480; 21];
    blocks[20] = 1024;
    // At tick 23 the 1024-sample callback has left 416 samples due.
    // The next read is exactly 480, regardless of that lag.
    let (report, peak, shortfall) =
        scheduled_callbacks(&blocks, arrivals(&input, false, 0, false), 1, 0, |tick| tick == 23);
    assert_eq!(shortfall, 0);
    assert_eq!((report.filled, report.decoded, report.target_ms), (0, 32, 20));
    assert!(peak <= 40, "{peak} ms");
}

#[test]
fn alternating_exact_and_default_bounds_do_not_lose_on_time_packets() {
    let input = packets(96, false);
    let mut rng = Random(89);
    let varying = (0..192).map(|_| 64 + rng.below(961) as usize).collect::<Vec<_>>();
    // A first read larger than a packet needs silence for the difference.
    for (blocks, primed) in
        [(&[512][..], 0), (&[1024], RESERVE - FRAME), (&[256, 768, 1024, 512, 1024], 0), (&varying, 0)]
    {
        for loss in [0, 12] {
            for phase in 0..2 {
                let batches = arrivals(&input, false, loss, false);
                let sent = batches.iter().map(Vec::len).sum::<usize>();
                let (report, peak, shortfall) =
                    scheduled_callbacks(blocks, batches, 1, primed, |tick| tick % 2 == phase);
                assert_eq!(shortfall, 0);
                assert_eq!(report.decoded as usize, sent, "{report:?}, first read {}, phase {phase}", blocks[0]);
                assert_eq!(report.filled as usize, input.len() - sent);
                assert!(peak <= 40, "{peak} ms");
            }
        }
    }
}

#[test]
fn a_wider_read_bound_cannot_skip_a_packet_before_its_earliest_arrival() {
    let input = packets(32, false);
    let batches = arrivals(&input, false, 0, false);
    let mut blocks = [480; 104];
    blocks[..2].fill(512);
    // With three exact bounds then the default, tick 3 has 1440 samples
    // for a possible 1504-sample read. Packet 2 cannot arrive until tick 4.
    // The larger callbacks also need the previous wave's unplayed tail.
    for sizes in [&blocks[..], &[704], &[768]] {
        for period in 1..=6 {
            for mask in 0..1usize << period {
                let (report, peak, shortfall) =
                    scheduled_callbacks(sizes, batches.clone(), 1, RESERVE - FRAME, |tick| {
                        mask & (1 << (tick % period)) != 0
                    });
                assert_eq!(
                    (report.lost, report.late, report.decoded, shortfall),
                    (0, 0, 32, 0),
                    "first read {}, period {period}, mask {mask:b}",
                    sizes[0]
                );
                assert!(peak <= 40, "{peak} ms with period {period}, mask {mask:b}");
            }
        }
    }
}

#[test]
fn steady_reads_do_not_grow_a_reserve_for_larger_callbacks() {
    let input = packets(32, false);
    let (report, peak, shortfall) = scheduled_callbacks(&[480], arrivals(&input, false, 0, false), 1, 0, |_| true);
    assert_eq!((report.decoded, report.lost, peak, shortfall), (32, 0, 20, 0));
}

#[test]
fn a_pause_in_output_reads_does_not_suspend_the_playout_deadline() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock::default();
    let input = packets(4, false);
    for tick in 0..=8 {
        if matches!(tick, 0 | 2 | 6) {
            wire.offer(input[tick / 2].clone());
        }
        if tick <= 6 {
            ear.queued = ear.queued.saturating_sub(480);
        }
        if tick == 6 {
            assert_eq!(ear.queued, 0);
        }
        ear.bound = Some(match tick {
            6 | 7 => 0,
            8 => 1024,
            _ => 480,
        });
        listener.step(&wire, &mut ear);
        if tick == 6 {
            assert_eq!(listener.state()[0].filled, 1);
        }
    }
    assert!(ear.queued >= 1024, "only {} queued", ear.queued);
    assert_eq!((listener.state()[0].filled, listener.state()[0].decoded), (1, 3));
}

#[test]
fn a_large_read_after_steady_callbacks_stays_inside_the_delay_budget() {
    let input = packets(32, false);
    for steady in [1, 2, 4, 7, 12, 20, 33] {
        for size in [512, 640, 768, 896, 1024] {
            let mut blocks = vec![480; steady];
            blocks.push(size);
            let (report, peak, shortfall) = callbacks(&blocks, arrivals(&input, false, 0, false), 1);
            assert_eq!(shortfall, 0, "{steady} steady then {size}");
            assert_eq!((report.filled, report.decoded, report.target_ms), (0, 32, 20), "{steady} steady then {size}");
            assert!(peak <= 40, "{peak} ms with {steady} steady then {size}");
        }
    }
}

#[test]
fn the_read_bound_can_grow_past_a_whole_queued_packet() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock { bound: Some(480), ..Clock::default() };
    let input = packets(3, false);
    wire.offer(input[0].clone());
    steps(&mut listener, &wire, &mut ear, 2);
    wire.offer(input[1].clone());
    listener.step(&wire, &mut ear);
    ear.queued -= 480;
    listener.step(&wire, &mut ear);
    ear.queued -= 480;
    assert_eq!(ear.queued, FRAME);
    ear.bound = Some(1024);
    listener.step(&wire, &mut ear);
    assert!(ear.queued >= 1024, "only {} queued", ear.queued);
    assert_eq!(listener.state()[0].filled, 1);
}

#[test]
fn widening_the_read_bound_after_smooth_playback_protects_the_next_callback() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock { bound: Some(480), ..Clock::default() };
    let input = packets(3, false);
    wire.offer(input[0].clone());
    steps(&mut listener, &wire, &mut ear, 2);
    wire.offer(input[1].clone());
    listener.step(&wire, &mut ear);
    for _ in 0..2 {
        ear.queued -= 480;
        listener.step(&wire, &mut ear);
    }
    assert_eq!(ear.queued, FRAME);
    assert_eq!(listener.state()[0].lost, 0);
    ear.queued -= 480;
    ear.bound = None;
    listener.step(&wire, &mut ear);
    assert!(ear.queued >= 896);
    assert_eq!(listener.state()[0].filled, 1);
}

#[test]
fn a_smooth_run_of_reads_can_end_with_a_large_callback_during_loss() {
    let input = packets(32, false);
    let mut batches = arrivals(&input, false, 0, false);
    batches[4].clear();
    let (report, peak, shortfall) = callbacks(&[512, 480, 480, 480, 896], batches, 1);
    assert_eq!(shortfall, 0);
    assert_eq!((report.filled, report.decoded), (1, 31));
    assert!(peak <= 40);
}

#[test]
fn loss_before_a_512_frame_read_or_a_change_in_callback_size_does_not_underrun() {
    let input = packets(32, false);
    for blocks in [&[512usize][..], &[512, 320, 960, 320, 960, 480], &[448, 384, 240, 480, 240, 896, 384]] {
        let mut batches = arrivals(&input, false, 0, false);
        // The 512-frame device needs the first 32 samples of the missing
        // packet at sample 5632, before the next worker step at 5760.
        batches[5 * 2].clear();
        let (report, peak, shortfall) = callbacks(blocks, batches, 1);
        assert_eq!(shortfall, 0, "{blocks:?}");
        assert_eq!((report.lost, report.filled, report.target_ms), (1, 1, 20));
        assert_eq!(report.decoded, input.len() as u64 - 1);
        assert!(peak <= 40);
    }
}

#[test]
fn burst_callbacks_have_a_reserve_without_adding_a_packet_to_the_jitter_target() {
    let plain = packets(700, false);
    let repair = packets(700, true);
    let mut rng = Random(43);
    let varying = (0..1536).map(|_| 64 + rng.below(961) as usize).collect::<Vec<_>>();
    for blocks in [&[512usize][..], &[1024], &[256, 768, 1024, 512, 1024], &varying] {
        for (jitter, loss, bursts) in
            [(false, 0, false), (true, 0, false), (false, 12, false), (true, 12, false), (true, 5, true)]
        {
            let input = if loss == 0 { &plain } else { &repair };
            let warmup = if jitter { 15 } else { 1 };
            let (report, peak, shortfall) = callbacks(blocks, arrivals(input, jitter, loss, bursts), warmup);
            let variation = if jitter { 80 } else { 0 };
            assert_eq!(report.target_ms, variation + 20);
            assert!(peak <= variation + 40, "{peak} ms with {} callback sizes, jitter {jitter}", blocks.len());
            assert!(shortfall * 100 < input.len() * FRAME, "{shortfall} missing samples");
            if loss == 0 {
                assert!(report.filled * 100 < input.len() as u64, "{report:?}, blocks {}, jitter {jitter}", blocks[0]);
                assert_eq!(report.decoded + report.late, input.len() as u64);
            } else {
                assert!(report.repaired > 0 && report.filled > 0, "{report:?} jitter {jitter}");
            }
        }
    }
}

#[test]
fn faster_and_slower_ears_and_senders_do_not_run_away_from_the_playout_clock() {
    let input = packets(2400, false);
    // Longer packet intervals and a faster output both need extra samples.
    for (interval, device) in [(1000, 1001), (1000, 999), (1001, 1000), (999, 1000)] {
        let wire = Wire::default();
        let mut listener = Listener::new();
        let mut ear = Clock::default();
        let mut next = 0;
        let mut peak = 0;
        let mut elapsed = 0;
        for tick in 0..(input.len() * 2 + 40) {
            let played = tick * STEP as usize * device / 1000;
            ear.queued = ear.queued.saturating_sub(played - elapsed);
            elapsed = played;
            if next < input.len() && (next * 2 * interval + 500) / 1000 == tick {
                wire.offer(input[next].clone());
                next += 1;
            }
            listener.step(&wire, &mut ear);
            assert!(
                ear.queued <= 3 * FRAME,
                "tick {tick}, interval {interval}, device {device}, {} {:?}",
                ear.queued,
                listener.state()[0]
            );
            peak = peak.max(listener.state()[0].delay_ms);
        }
        let report = listener.state()[0];
        assert_eq!(report.lost, 0, "interval {interval}, ear {device}, {report:?}");
        assert_eq!(report.decoded as usize, input.len());
        assert!(peak < 80, "{peak} ms at interval {interval}, ear {device}");
        if device * interval > 1_000_000 {
            assert!(ear.sent > FRAME * input.len());
        } else {
            assert!(ear.sent < FRAME * input.len());
        }
    }
}

struct Flood {
    packet: Packet,
    reads: AtomicUsize,
}

impl Line for Flood {
    fn send(&self, _: &Packet) -> bool {
        false
    }
    fn next(&self) -> Option<Packet> {
        let number = self.reads.fetch_add(1, Ordering::Relaxed) as u16;
        Some(Packet { number, ..self.packet.clone() })
    }
    fn loss(&self) -> f32 {
        0.
    }
}

#[test]
fn an_infinite_line_and_a_stalled_ear_have_bounded_work_and_storage() {
    let line = Flood { packet: packets(2, false)[0].clone(), reads: AtomicUsize::default() };
    let mut listener = Listener::new();
    let mut ear = Clock { queued: usize::MAX, ..Clock::default() };
    for n in 1..=40 {
        listener.step(&line, &mut ear);
        assert_eq!(line.reads.load(Ordering::Relaxed), n * INPUT);
        assert_eq!(listener.slots[0].packets.len(), QUEUE);
    }
    assert_eq!(listener.state()[0].decoded, 0);
    assert!(listener.state()[0].dropped > 0);
    ear.queued = 0;
    listener.step(&line, &mut ear);
    assert_eq!(listener.state()[0].decoded, 1);
    assert_eq!(ear.sent, FRAME);
}

struct Sink;

impl Ear for Sink {
    fn waiting(&self, _: u8) -> usize {
        0
    }
    fn push(&mut self, _: u8, mono: &[f32]) {
        assert!(mono.len() <= 2 * FRAME);
        assert!(mono.iter().all(|sample| sample.is_finite() && sample.abs() <= 1.));
    }
}

#[test]
#[ignore = "exercise the decoder with random packets for 60 seconds"]
fn random_decode_for_sixty_seconds() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut rng = Random(0x5931_a8e7);
    let mut n = 0u64;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        let size = rng.below(254) as usize;
        let mut data: Vec<_> = (0..size).map(|_| rng.below(256) as u8).collect();
        if !data.is_empty() && n.is_multiple_of(2) {
            // Exercise valid mono 20 ms SILK, hybrid and CELT framing as well
            // as the unconstrained random bytes which mostly fail validation.
            const TOC: [u8; 9] = [8, 40, 72, 104, 120, 152, 184, 216, 248];
            data[0] = TOC[rng.below(TOC.len() as u32) as usize];
        }
        wire.offer(Packet { speaker: 0, number: n as u16, last: rng.below(40) == 0, level: 9, data });
        steps(&mut listener, &wire, &mut Sink, 2);
        if let Some(fault) = listener.fault() {
            assert!(!fault.cause.contains("panic"), "{fault} after packet {n}");
        }
        n += 1;
    }
    let report = listener.state()[0];
    assert!(report.decoded > 0 && report.invalid > 0);
    eprintln!("{n} generated packets, {report:?}");
}

// One word of 20 packets for each entry of `starts`, given in packets since
// joining. For each word the packets heard as sent or repaired, the packets'
// worth filled while waiting, and the longest time from the end of a packet
// at the speaker to its first sample in the ear, in ms.
fn words(seed: u32, jitter: u32, loss: u32, starts: &[u16]) -> Vec<[usize; 3]> {
    let mut rng = Random(seed);
    let word = packets(20, true);
    let mut arrivals = Vec::new();
    for packet in
        starts.iter().flat_map(|start| word.iter().map(move |p| Packet { number: start + p.number, ..p.clone() }))
    {
        let at = usize::from(packet.number) * 2 + rng.below(jitter / 10 + 1) as usize;
        if rng.below(100) >= loss {
            arrivals.push((at, packet));
        }
    }
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock::default();
    let mut words = vec![[0; 3]; starts.len()];
    for tick in 0..usize::from(starts[starts.len() - 1]) * 2 + 100 {
        for (_, packet) in arrivals.iter().filter(|(at, _)| *at == tick) {
            wire.offer(packet.clone());
        }
        let queued = ear.queued;
        let before = listener.state()[0];
        listener.step(&wire, &mut ear);
        let now = listener.state()[0];
        let [heard, held, delay] =
            &mut words[starts.iter().rposition(|&start| tick >= usize::from(start) * 2).unwrap()];
        *heard += (now.decoded + now.repaired - before.decoded - before.repaired) as usize;
        *held += (now.held - before.held) as usize;
        if now.decoded > before.decoded {
            let number = listener.slots[0].played.unwrap() as usize % 65536;
            *delay = (*delay).max(tick * 10 + queued / 48 - number * 20);
        }
        ear.queued = ear.queued.saturating_sub(STEP as usize);
    }
    words
}

/// Before the line is known a late packet is waited for, and after a silence
/// its jitter is still known. A steady line pays nothing for either.
#[test]
fn the_first_word_after_joining_is_nearly_whole_and_the_one_after_a_silence_is_whole() {
    let sum = |runs: &[Vec<[usize; 3]>], word: usize, i: usize| runs.iter().map(|run| run[word][i]).sum::<usize>();
    let most = |runs: &[Vec<[usize; 3]>], word: usize| runs.iter().map(|run| run[word][2]).max().unwrap();
    for (jitter, loss) in [(0, 0), (0, 12), (80, 0), (80, 12)] {
        let runs: Vec<_> = (0..50).map(|seed| words(seed * 7919 + 1, jitter, loss, &[0, 320])).collect();
        let heard = [0, 1].map(|word| sum(&runs, word, 0));
        let least = runs.iter().flatten().map(|word| word[0]).min().unwrap();
        let report = format!("jitter {jitter}, loss {loss}: {heard:?} of 1000, least {least}");
        if jitter == 0 {
            assert!(sum(&runs, 0, 1) <= 1 && sum(&runs, 1, 1) == 0, "{report}");
            assert!(most(&runs, 0) <= 40 && most(&runs, 1) <= 40, "{report}");
        } else {
            // Without a pause inside, the second time.
            assert_eq!(sum(&runs, 1, 1), 0, "{report}");
            assert!(most(&runs, 0) < 150 && most(&runs, 1) < 150, "{report}");
        }
        if loss == 0 {
            // Only packets that a later one has overtaken can be missing.
            assert!(heard[0] >= 970 && heard[1] == 1000 && least >= 18, "{report}");
        }
    }
}

/// Each packet arrives at its tick, and the ear reads `block` samples whenever
/// so many are due. The last report, its longest delay and the target of each tick.
fn drive(mut arrivals: Vec<(usize, Packet)>, ticks: usize, block: usize) -> (Speaker, u32, Vec<u32>) {
    arrivals.sort_by_key(|(at, _)| *at);
    let mut arrivals = arrivals.into_iter().peekable();
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock { bound: Some(block + STEP as usize), ..Clock::default() };
    let (mut due, mut most, mut targets) = (0, 0, Vec::new());
    for tick in 0..ticks {
        while let Some((_, packet)) = arrivals.next_if(|(at, _)| *at == tick) {
            wire.offer(packet);
        }
        listener.step(&wire, &mut ear);
        most = most.max(listener.state()[0].delay_ms);
        targets.push(listener.state()[0].target_ms);
        due += STEP as usize;
        while due >= block {
            due -= block;
            ear.queued = ear.queued.saturating_sub(block);
        }
    }
    (listener.state()[0], most, targets)
}

/// `count` packets from number `start`, each later by so many ticks.
fn word(start: usize, count: usize, late: impl Fn(usize) -> usize) -> impl Iterator<Item = (usize, Packet)> {
    let numbered = move |(i, p)| ((start + i) * 2 + late(i), Packet { number: (start + i) as u16, ..p });
    packets(count, true).into_iter().enumerate().map(numbered)
}

#[test]
fn one_late_packet_does_not_keep_the_target_up_while_only_short_words_are_said() {
    // One packet comes 180 ms late. After seven seconds of silence follow steady words of so many packets, one
    // every `turn`. Only a pause of more than five seconds makes the listener begin anew.
    for (size, turn) in [(30, 350), (15, 200), (15, 240), (10, 150), (10, 200), (10, 240)] {
        let mut all: Vec<_> = word(0, 30, |i| if i == 10 { 18 } else { 0 }).collect();
        all.extend((0..8).flat_map(|n| word(350 + n * turn, size, |_| 0)));
        let (_, _, targets) = drive(all, 2 * (350 + 8 * turn), 480);
        let each: Vec<u32> = (0..8).map(|n| targets[2 * (350 + n * turn) + 16]).collect();
        assert!(each[0] >= 100 && each[7] <= 40, "{size} packets every {turn}: {each:?}");
        assert!(each.is_sorted_by(|a, b| a >= b), "{size} packets every {turn}: {each:?}");
    }
}

#[test]
fn a_target_from_before_a_silence_never_returns_once_the_line_is_learned() {
    // After the silence come two steady seconds, then 0.2 s every 4 s.
    let mut all: Vec<_> = word(0, 100, |i| if i % 4 == 1 { 14 } else { 0 }).collect();
    all.extend(word(400, 100, |_| 0));
    all.extend((0..6).flat_map(|n| word(700 + n * 200, 10, |_| 0)));
    let (_, _, targets) = drive(all, 2 * 1950, 480);
    let learned = targets[2 * 498];
    let later: Vec<u32> = (0..6).map(|n| targets[2 * (700 + n * 200) + 16]).collect();
    assert!(later.iter().all(|&target| target <= learned), "{learned}, {later:?}");
}

#[test]
fn a_mute_while_waiting_also_discards_what_was_concealed() {
    let wire = Wire::default();
    let mut listener = Listener::new();
    let mut ear = Clock { bound: Some(960), ..Clock::default() };
    let input = packets(20, true);
    for tick in 0..14 {
        if tick % 2 == 0 && tick < 8 {
            wire.offer(input[tick / 2].clone());
        }
        listener.step(&wire, &mut ear);
        ear.queued = ear.queued.saturating_sub(480);
    }
    assert!(listener.state()[0].filled > 0);
    listener.set(0, 0.);
    listener.set(0, 1.);
    listener.step(&wire, &mut ear);
    wire.offer(input[4].clone());
    steps(&mut listener, &wire, &mut ear, 10);
    assert_eq!(listener.state()[0].decoded, 0);
}

#[test]
fn a_lost_packet_on_a_line_with_a_little_jitter_leaves_one_gap_and_no_delay() {
    // One packet came 20 ms late. Another without repair is lost, and the next ones are there.
    for block in [480, 1024] {
        let run = |lose: Option<usize>| {
            let all = packets(40, false).into_iter().enumerate().filter(|(i, _)| Some(*i) != lose);
            drive(all.map(|(i, p)| (i * 2 + if i == 3 { 2 } else { 0 }, p)).collect(), 160, block)
        };
        let ((whole, before, _), (report, after, _)) = (run(None), run(Some(12)));
        let told = format!("block {block}: {before} to {after} ms, filled {} to {}", whole.filled, report.filled);
        assert!(report.filled <= whole.filled + 1 && after <= before + 20, "{told}");
    }
}
