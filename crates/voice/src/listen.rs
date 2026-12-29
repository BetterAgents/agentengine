//! One playout clock, decoder and packet queue per slot. None of these follow game ticks.
use crate::{
    Ear, FRAME, Line, Packet, RATE,
    stretch::{Stretch, Timing},
    wait::{Arrival, Wait},
};
use agentengine_core::{Fault, Result};
use opus_pure::{OpusDecoder, packet};
use std::{collections::VecDeque, panic::AssertUnwindSafe};

const STEP: i64 = FRAME as i64 / 2;
const MS: i64 = RATE as i64 / 1000;
// Between worker steps the device can take a whole 1024-frame callback
// plus the end of a shorter block. Refill before it can empty the ring.
const CALLBACK: usize = 1024;
pub(super) const RESERVE: usize = CALLBACK + STEP as usize;
const INPUT: usize = 64;
const QUEUE: usize = 16;
const FILL: u8 = 5;

/// Playout measurements since this slot was last reset. Counts are in packets.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Speaker {
    /// Peak of the latest samples sent to the ear, after volume, from 0 to 1.
    pub level: f32,
    /// Last delay above the fastest observed transit, including samples waiting to play.
    pub delay_ms: u32,
    /// Jitter allowance plus one packet for repair, from 20 to 200 ms while active.
    pub target_ms: u32,
    /// Fresh packets accepted into the waiting buffer.
    pub received: u64,
    /// Packets successfully decoded in their own right.
    pub decoded: u64,
    /// Missing at playout, including those subsequently repaired.
    pub lost: u64,
    /// Recovered from redundancy in the next packet.
    pub repaired: u64,
    /// Concealed by the decoder without repair data.
    pub filled: u64,
    /// How many of those filled came late and played after all, as in the first
    /// words on a line with jitter. They cost delay and no speech.
    pub held: u64,
    /// First arrivals behind the playout cursor.
    pub late: u64,
    /// Repeated packets ignored without changing the delay estimate.
    pub duplicates: u64,
    /// Malformed headers or failed decodes.
    pub invalid: u64,
    /// Packets shed to keep the waiting buffer bounded.
    pub dropped: u64,
}

/// Reorders and decodes incoming packets. Drive it directly in a headless test
/// or let [`crate::Voice`] run it independently of the game.
pub struct Listener {
    slots: [Slot; 8],
    speakers: [Speaker; 8],
    volume: [f32; 8],
    clear: u8,
    now: i64,
    fault: Option<(u8, Fault)>,
}

impl Default for Listener {
    fn default() -> Self {
        Self::new()
    }
}

impl Listener {
    /// Start with no pending speech and unity volume for every slot.
    pub fn new() -> Self {
        Self { slots: Default::default(), speakers: Default::default(), volume: [1.; 8], clear: 0, now: 0, fault: None }
    }

    /// One 10 ms step. Incoming work is capped even if the line never empties.
    pub fn step(&mut self, line: &dyn Line, ear: &mut dyn Ear) {
        self.receive(line, ear);
        self.play(ear);
    }

    pub(super) fn receive(&mut self, line: &dyn Line, ear: &mut dyn Ear) {
        for speaker in 0..8 {
            if self.clear & (1 << speaker) != 0 {
                let index = usize::from(speaker);
                let slot = &mut self.slots[index];
                line.clear(speaker, &mut |packet| {
                    if !slot.vacant && packet.speaker == speaker && valid(&packet) {
                        slot.wait.discard(packet.number, self.now);
                    }
                });
                // Finish the old occupant's flush before accepting a new one,
                // even when reset and set arrived in the same step.
                if self.volume[index] != 0. {
                    slot.vacant = false;
                }
                ear.clear(speaker);
            }
        }
        self.clear = 0;

        let mut restarted = 0u8;
        let mut rejected = None;
        for _ in 0..INPUT {
            let Some(packet) = line.next() else { break };
            let speaker = packet.speaker;
            let index = usize::from(speaker);
            let Some(slot) = self.slots.get_mut(index) else {
                rejected = Some((speaker, "is outside 0 to 7"));
                continue;
            };
            if slot.vacant {
                continue;
            }
            let report = &mut self.speakers[index];
            if !valid(&packet) {
                if self.volume[index] != 0. {
                    report.invalid += 1;
                    rejected = Some((speaker, "sent an invalid packet"));
                }
                continue;
            }
            if self.volume[index] == 0. {
                slot.wait.discard(packet.number, self.now);
                continue;
            }
            if slot.accept(packet, self.now, report) && restarted & (1 << speaker) == 0 {
                restarted |= 1 << speaker;
                ear.clear(speaker);
            }
        }
        if let Some((speaker, cause)) = rejected {
            self.fault = Some((speaker, bad(speaker, cause)));
        }
    }

    pub(super) fn play(&mut self, ear: &mut dyn Ear) {
        ear.advance();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let speaker = index as u8;
            let report = &mut self.speakers[index];
            if let Err(fault) = slot.play(self.now, speaker, self.volume[index], report, ear) {
                report.invalid += 1;
                report.level = 0.;
                slot.stream = None;
                self.fault = Some((speaker, fault));
            }
        }
        self.now += STEP;
    }

    pub(super) fn skip(&mut self, steps: i64) {
        self.now += steps * STEP;
        if steps > 0 {
            for slot in &mut self.slots {
                // Two queue measurements no longer span one worker step.
                slot.callback_lag = None;
                slot.previous_bound = 0;
            }
        }
    }

    /// Set volume from 0 to 2. Zero and non-finite values discard this speaker's
    /// speech but keep the packet number so a delayed copy cannot play on unmute.
    pub fn set(&mut self, speaker: u8, volume: f32) {
        let index = usize::from(speaker);
        let Some(&old) = self.volume.get(index) else { return };
        let volume = crate::gain(volume);
        if old != 0. && volume == 0. {
            self.mute(speaker);
        } else if old == 0. && volume != 0. {
            self.clear |= 1 << speaker;
        }
        self.volume[index] = volume;
    }

    // The worker already flushed the former occupant in Voice::reset.
    // Repeating that flush on activation would drop the first new packet.
    pub(super) fn update(&mut self, speaker: u8, gain: f32, reset: bool, muted: bool) {
        let index = usize::from(speaker);
        if reset {
            self.reset(speaker);
        }
        if muted {
            self.mute(speaker);
        }
        if self.slots[index].vacant {
            self.slots[index].vacant = gain == 0.;
            self.clear &= !(1 << speaker);
            self.volume[index] = gain;
        } else {
            self.set(speaker, gain);
        }
    }

    // Only a transition from audible to muted reaches here. That proves
    // there is an occupant, even if the preceding reset has yet to flush.
    fn mute(&mut self, speaker: u8) {
        let index = usize::from(speaker);
        let slot = &self.slots[index];
        // What was concealed for a packet that may still come has been heard, too.
        let wait = slot.wait.muted(slot.played.map(|played| played + i64::from(slot.held)));
        self.slots[index] = Slot { wait, ..Slot::default() };
        self.volume[index] = 0.;
        self.flush(speaker);
    }

    /// Forget a departing speaker and mute this slot until [`Self::set`].
    /// The next step clears both adapters before accepting any new packets.
    pub fn reset(&mut self, speaker: u8) {
        let index = usize::from(speaker);
        let Some(slot) = self.slots.get_mut(index) else { return };
        *slot = Slot { vacant: true, ..Slot::default() };
        self.volume[index] = 0.;
        self.flush(speaker);
    }

    fn flush(&mut self, speaker: u8) {
        self.speakers[usize::from(speaker)] = Speaker::default();
        self.clear |= 1 << speaker;
        if self.fault.as_ref().is_some_and(|(id, _)| *id == speaker) {
            self.fault = None;
        }
    }

    /// Measurements indexed by the host's slot, including the host in slot zero.
    pub fn state(&self) -> &[Speaker; 8] {
        &self.speakers
    }

    /// The last rejected packet or decoder problem, without the packet contents.
    pub fn fault(&self) -> Option<&Fault> {
        self.fault.as_ref().map(|(_, fault)| fault)
    }
}

fn valid(packet: &Packet) -> bool {
    packet.level <= 15
        && (1..=250).contains(&packet.data.len())
        && packet::channels(&packet.data).ok() == Some(1)
        && packet::samples_48k(&packet.data).ok() == Some(FRAME)
}

fn bad(speaker: u8, cause: &str) -> Fault {
    Fault::new(format!("voice slot {speaker} {cause}"))
        .fix("send one 20 ms mono Opus packet of 1 to 250 bytes with level 0 to 15 from an active slot")
}

#[derive(Default)]
struct Slot {
    // Late traffic after a leave must not set a cutoff for the next occupant.
    vacant: bool,
    wait: Wait,
    packets: VecDeque<(i64, Packet)>,
    played: Option<i64>,
    // Packets' worth of concealment played while the next one could still come.
    held: u8,
    stream: Option<Box<Stream>>,
    // An unbuffered ear (e.g. a file) still needs sample-accurate deadlines.
    due: i64,
    buffered: bool,
    // Expected queue depth after the previous step, before the next read.
    queued: usize,
    // A packet spans two steps. Its reserve must allow for both reads.
    previous_bound: usize,
    // Smallest and largest possible number of samples already due but
    // still waiting for a device callback.
    callback_lag: Option<(usize, usize)>,
}

impl Slot {
    /// True if this packet began a new timeline and the ear must drop old samples.
    fn accept(&mut self, packet: Packet, now: i64, report: &mut Speaker) -> bool {
        let arrival = self.wait.arrive(packet.number, now);
        let seq = match arrival {
            Arrival::Restart(seq) => {
                self.packets.clear();
                self.stream = None;
                self.played = None;
                self.held = 0;
                self.due = now;
                self.buffered = false;
                self.queued = 0;
                report.level = 0.;
                report.delay_ms = 0;
                seq
            }
            Arrival::New(seq) if self.played.is_none_or(|played| seq > played) => seq,
            Arrival::Duplicate => {
                report.duplicates += 1;
                return false;
            }
            _ => {
                report.late += 1;
                return false;
            }
        };
        if self.packets.len() == QUEUE {
            report.dropped += 1;
            if self.packets[0].0 > seq {
                return false;
            }
            self.played = self.packets.pop_front().map(|(n, _)| n);
            self.stream = None;
            self.held = 0;
        }
        let index = self.packets.partition_point(|&(n, _)| n < seq);
        self.packets.insert(index, (seq, packet));
        report.received += 1;
        matches!(arrival, Arrival::Restart(_))
    }

    // Exclude samples already due from the estimated playout delay.
    fn available(&mut self, queued: usize, bound: usize) -> (usize, usize) {
        let step = STEP as usize;
        let consumed = self.queued.saturating_sub(queued);
        self.queued = queued;
        self.buffered |= queued != 0;

        if self.stream.is_none() {
            self.callback_lag = None;
            self.previous_bound = 0;
        } else if self.buffered {
            // Even a run of whole-step reads may precede a larger one.
            // After a read, less than one step can remain due. With no
            // read, everything due still fits inside one callback.
            let limit = if consumed == 0 { CALLBACK } else { step } - 1;
            let advance = |lag: usize| (lag + step).saturating_sub(consumed).min(limit);
            self.callback_lag = Some(self.callback_lag.map_or((0, limit), |(low, high)| (advance(low), advance(high))));
        }
        // A tighter bound can narrow the estimate for this step, but
        // the next read cannot erase lag established by earlier reads.
        let (low, high) = self.callback_lag.unwrap_or_default();
        let lag = bound.saturating_sub(step).clamp(low, high);
        (queued.saturating_sub(lag), queued.saturating_sub(low))
    }

    fn play(&mut self, now: i64, speaker: u8, volume: f32, report: &mut Speaker, ear: &mut dyn Ear) -> Result {
        if self.stream.is_none() && now >= self.due {
            report.level = 0.;
        }
        // What we waited for is lost after all, and its time is already filled.
        while self.held > 0
            && let Some(seq) = self.played.map(|n| n + 1)
            && self.packets.front().is_none_or(|&(n, _)| n != seq)
            && (self.stream.is_none() || !self.wait.may_come(seq, now))
        {
            self.played = Some(seq);
            self.held -= 1;
        }
        let seq = if self.stream.is_some() {
            self.played.unwrap() + 1
        } else if let Some(&(seq, _)) = self.packets.front() {
            seq
        } else {
            return Ok(());
        };
        let target = self.wait.target();
        report.target_ms = (target / MS) as u32;
        let earliest = self.wait.earliest(seq);
        let deadline = earliest + target;
        let queued = ear.waiting(speaker);
        let bound = ear.read_bound(speaker);
        let (available, latest) = self.available(queued, bound);
        let previous = std::mem::replace(&mut self.previous_bound, bound);
        if queued >= RESERVE.max(bound) {
            return Ok(());
        }
        let at = now + queued as i64;
        let start = if self.stream.is_none() {
            deadline.max(self.due).max(at)
        } else if !self.buffered {
            self.due.max(at)
        } else {
            now + available as i64
        };
        let present = self.packets.front().is_some_and(|&(n, _)| n == seq);
        // The target includes one packet for repair. Before its deadline
        // wait only if we can cover the next read. At the deadline decode
        // even if the next callback is still more than a step away.
        if self.buffered && !present {
            let deficit = bound.saturating_sub(queued);
            if now < deadline && deficit == 0 {
                return Ok(());
            }
            // A wider read can reach a packet before even its fastest
            // arrival. Let the previous wave bridge that gap, counting
            // the full repeated period against the delay budget.
            let room = if now < earliest { deadline + FRAME as i64 - now - latest as i64 } else { 0 };
            let mut extra = [0.; FRAME];
            if now < deadline
                && let Some(stream) = &mut self.stream
                && let Some(tail) = stream.stretch.take(deficit, room, &mut extra)
            {
                report.level = 0.;
                for sample in tail.iter_mut() {
                    *sample = (*sample * stream.gain).clamp(-1., 1.);
                    report.level = report.level.max(sample.abs());
                }
                ear.push(speaker, tail);
                self.queued += deficit;
                self.due += deficit as i64;
                return Ok(());
            }
        } else if start >= now + STEP && (start > at || !present) {
            return Ok(());
        }
        // Skipping what is late would tear holes in the first words. Repair
        // them if possible, or play on and let the delay grow to the jitter.
        let repairs = self.packets.front().is_some_and(|(n, p)| *n == seq + 1 && redundancy(&p.data));
        let hold = !present && !repairs && self.wait.may_come(seq, now);
        if hold {
            self.held += 1;
        } else {
            self.played = Some(seq);
            report.held += u64::from(std::mem::take(&mut self.held));
        }
        let packet = present.then(|| self.packets.pop_front().unwrap().1);
        let following = self.packets.front().filter(|(n, _)| *n == seq + 1).map(|(_, p)| p);
        if self.stream.is_none() {
            self.stream = Some(Box::new(Stream::new(speaker)?));
        }
        let stream = self.stream.as_mut().unwrap();
        // A single read bound covers only half a packet. Until the final
        // step before repair, plan for the larger of the two recent reads.
        let jitter = target - FRAME as i64;
        let read = if now + STEP < deadline { bound.max(previous) } else { bound };
        let reserve = if self.buffered { (jitter - STEP).max(0) + read.min(RESERVE) as i64 } else { 0 };
        let delay = (start - earliest).max(0);
        if !hold {
            report.delay_ms = ((delay + stream.stretch.pending() as i64 + MS / 2) / MS) as u32;
        }
        let mut out = [0.; 2 * FRAME];
        // If the next packet cannot arrive by the next step, the ear
        // will have one step of this packet left, plus available audio.
        // When already stretching, keep enough tail for a full read.
        let tail = if self.buffered && now + STEP < earliest + FRAME as i64 {
            let remaining = queued.saturating_add(FRAME).saturating_sub(bound);
            RESERVE.saturating_sub(remaining.max(available.saturating_add(STEP as usize)))
        } else {
            0
        };
        // A later callback can reveal that less of the queue was already
        // due. Avoid stretching into that uncertain part of the budget.
        let timing = Timing { delay, target, reserve, tail, uncertainty: (latest - available) as i64 };
        let (len, last) = stream.render(speaker, packet.as_ref(), following, timing, volume, report, &mut out)?;
        self.due = start + len as i64;
        if last {
            ear.push_last(speaker, &out[..len]);
        } else {
            ear.push(speaker, &out[..len]);
        }
        self.queued += len;
        // A large callback may drain this entire packet before the next step.
        // Distinguish that case from a file sink with no playback clock.
        if !self.buffered {
            self.buffered = ear.waiting(speaker) != 0;
        }
        if last {
            self.stream = None;
        }
        Ok(())
    }
}

struct Stream {
    decoder: OpusDecoder,
    celt: bool,
    stretch: Stretch,
    missing: u8,
    gain: f32,
}

impl Stream {
    fn new(speaker: u8) -> Result<Self> {
        let decoder = OpusDecoder::new(RATE as i32, 1).map_err(|_| {
            Fault::new(format!("cannot start the voice decoder for slot {speaker}")).fix("use mono Opus at 48 kHz")
        })?;
        Ok(Self { decoder, celt: false, stretch: Stretch::default(), missing: 0, gain: 0. })
    }

    fn render(
        &mut self,
        speaker: u8,
        packet: Option<&Packet>,
        following: Option<&Packet>,
        timing: Timing,
        volume: f32,
        report: &mut Speaker,
        out: &mut [f32; 2 * FRAME],
    ) -> Result<(usize, bool)> {
        let mut pcm = [0.; FRAME];
        let repair = following.filter(|p| packet.is_none() && !self.celt && redundancy(&p.data));
        // The decoder is an external implementation. A failed or unwound
        // decode discards the entire stream, including its predictive state.
        let decoded = std::panic::catch_unwind(AssertUnwindSafe(|| {
            if let Some(p) = packet {
                self.decoder.decode(&p.data, FRAME, &mut pcm)
            } else if let Some(p) = repair {
                self.decoder.decode_fec(&p.data, FRAME, &mut pcm)
            } else {
                self.decoder.decode(&[], FRAME, &mut pcm)
            }
        }))
        .map_err(|_| bad(speaker, "triggered a decoder panic"))?;
        if decoded.ok() != Some(FRAME) || !pcm.iter().all(|v| v.is_finite()) {
            return Err(bad(speaker, "sent undecodable speech"));
        }
        for sample in &mut pcm {
            *sample = sample.clamp(-1., 1.);
        }
        if let Some(p) = packet {
            report.decoded += 1;
            self.celt = p.data[0] & 0x80 != 0;
            self.missing = 0;
        } else {
            report.lost += 1;
            if repair.is_some() {
                report.repaired += 1;
                self.missing = 0;
            } else {
                report.filled += 1;
                self.missing += 1;
            }
        }

        let last = packet.is_some_and(|p| p.last) || self.missing == FILL;
        let timing = (self.missing == 0).then_some(timing);
        let len = self.stretch.process(&pcm, timing, last, out);
        let gain = volume * (1. - f32::from(self.missing) / f32::from(FILL));
        let fade = 5 * MS as usize;
        let ramp = if self.missing == 0 { fade } else { len };
        report.level = 0.;
        for (i, sample) in out[..len].iter_mut().enumerate() {
            let mix = (i + 1).min(ramp) as f32 / ramp as f32;
            let mut scale = self.gain + (gain - self.gain) * mix;
            if last && self.missing == 0 {
                scale *= (len - i - 1).min(fade) as f32 / fade as f32;
            }
            *sample = (*sample * scale).clamp(-1., 1.);
            report.level = report.level.max(sample.abs());
        }
        self.gain = gain;
        Ok((len, last))
    }
}

// For a single 20 ms mono SILK or hybrid frame the first two payload
// bits are VAD and LBRR. decode_fec alone also succeeds without LBRR,
// synthesizing audio that should count as concealment, not a repair.
fn redundancy(data: &[u8]) -> bool {
    let Some((&toc, rest)) = data.split_first() else { return false };
    if toc & 0x80 != 0 {
        return false;
    }
    let payload = match toc & 3 {
        0 => rest.first(),
        3 if rest.first().is_some_and(|flags| flags & 63 == 1) => {
            // The 250-byte packet limit allows at most one padding length byte.
            if rest[0] & 64 == 0 {
                rest.get(1)
            } else {
                rest.get(1).filter(|&&pad| usize::from(pad) + 2 < rest.len()).and_then(|_| rest.get(2))
            }
        }
        _ => None,
    };
    payload.is_some_and(|byte| byte & 0x40 != 0)
}

#[cfg(test)]
mod tests;
