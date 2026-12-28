//! Mono samples supplied while a sound plays.
use crate::{Frame, Source};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

struct Shared {
    /// The first sample that may still be heard. Only the producer moves it.
    keep: AtomicU64,
    stopped: AtomicBool,
}

/// The writing end of a [`live`] sound. Dropping it lets the queued audio
/// play out, then the sound fades to silence and finishes.
pub struct LiveIn {
    send: Producer<f32>,
    shared: Arc<Shared>,
    written: u64,
    capacity: usize,
}

/// Make a mono sound at `rate` Hz with room for `seconds` of samples.
/// Rates are clamped to 1..=768000 Hz and capacity to 1..=1048576 samples.
/// The source stays alive through gaps, fading out and back in over 5 ms.
pub fn live(rate: u32, seconds: f32) -> (LiveIn, Source) {
    let rate = rate.clamp(1, 768_000);
    let capacity = ((seconds * rate as f32).round() as usize).clamp(1, 1 << 20);
    // Keep a second buffer's worth of space for a speaker change. The producer
    // can refill immediately, even before the callback has seen the clear.
    let (send, receive) = RingBuffer::new(2 * capacity);
    let shared = Arc::new(Shared { keep: AtomicU64::new(0), stopped: AtomicBool::new(false) });
    let input = LiveIn { send, shared: shared.clone(), written: 0, capacity };
    let reader = Reader {
        receive,
        shared,
        read: 0,
        cleared: 0,
        fade: (rate as f32 * 0.005).round().max(1.) as u32,
        edge: Edge::default(),
    };
    (input, Source::live(rate, reader))
}

impl LiveIn {
    /// Offer mono PCM and return the prefix accepted. Retry the rest after
    /// the mixer consumes some, or [clear](Self::clear) to discard stale input.
    /// Values outside -1 to 1 are clipped. Non-finite samples become silence.
    /// A stopped sound accepts nothing.
    pub fn push(&mut self, mono: &[f32]) -> usize {
        if !self.connected() {
            return 0;
        }
        let free = self.send.slots();
        let n = mono.len().min(self.capacity - self.pending(free)).min(free);
        let Ok(chunk) = self.send.write_chunk_uninit(n) else { return 0 };
        let count = chunk.fill_from_iter(mono[..n].iter().map(|&x| if x.is_finite() { x.clamp(-1., 1.) } else { 0. }));
        self.written += count as u64;
        count
    }

    fn pending(&self, free: usize) -> usize {
        let since = self.written - self.shared.keep.load(Ordering::Relaxed);
        (2 * self.capacity - free).min(since as usize)
    }

    /// Samples queued at the source rate, excluding those already discarded.
    pub fn waiting(&self) -> usize {
        if self.connected() { self.pending(self.send.slots()) } else { 0 }
    }

    /// Whether the source can still accept audio.
    pub fn connected(&self) -> bool {
        !self.send.is_abandoned() && !self.shared.stopped.load(Ordering::Acquire)
    }

    /// Discard queued audio now. The next block also forgets interpolation,
    /// filter and fade history, so a new speaker can use this input immediately.
    /// There is space for one full refill before the next block. If several
    /// changes fill that reserve, retry the newest input after the mixer runs.
    pub fn clear(&mut self) {
        self.shared.keep.store(self.written, Ordering::Release);
    }
}

pub(crate) struct Reader {
    receive: Consumer<f32>,
    shared: Arc<Shared>,
    read: u64,
    cleared: u64,
    fade: u32,
    edge: Edge,
}

#[derive(Default)]
struct Edge {
    sound: bool,
    last: f32,
    start: f32,
    left: u32,
}

impl Reader {
    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::Release);
    }

    /// Skip a whole obsolete generation in constant time. No ownership of
    /// either end of the ring changes hands on the audio thread.
    pub fn clear(&mut self, paused: bool) -> bool {
        let keep = self.shared.keep.load(Ordering::Acquire);
        if self.cleared == keep && !paused {
            return false;
        }
        self.cleared = keep;
        // The live producer has its own clock. Samples made while a voice is
        // paused are already stale when it resumes.
        let n = if paused { self.receive.slots() } else { keep.saturating_sub(self.read) as usize };
        if n != 0
            && let Ok(chunk) = self.receive.read_chunk(n)
        {
            chunk.commit_all();
            self.read += n as u64;
        }
        self.edge = Edge::default();
        true
    }

    pub fn next(&mut self) -> Option<Frame> {
        let sample = self.receive.pop().ok();
        self.read += u64::from(sample.is_some());
        let edge = &mut self.edge;
        if edge.sound != sample.is_some() {
            // Resume from the audible value even when a short gap interrupts a fade.
            edge.sound = sample.is_some();
            edge.left = self.fade;
            edge.start = edge.last;
        }
        if !edge.sound && edge.left == 0 && self.receive.is_abandoned() && self.receive.is_empty() {
            return None;
        }
        let value = sample.unwrap_or(0.);
        edge.last = if edge.left == 0 {
            value
        } else {
            edge.left -= 1;
            value + (edge.start - value) * (edge.left as f32 / self.fade as f32)
        };
        Some([edge.last; 2])
    }
}
