//! Mono samples supplied while a sound plays.
use crate::{
    Frame, LowPass, Source,
    dsp::{Coeff, Filter},
    source::ONE,
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

mod room;

struct Shared {
    /// The first sample that may still be heard. Only the producer moves it.
    keep: AtomicU64,
    stopped: AtomicBool,
    reserve: AtomicUsize,
    inserted: AtomicUsize,
}

/// The writing end of a [`live`] sound. Dropping it lets the queued audio
/// play out, then the sound fades to silence and finishes.
pub struct LiveIn {
    send: Producer<f32>,
    shared: Arc<Shared>,
    written: u64,
    capacity: usize,
    room: Option<room::Control>,
}

/// Make a mono sound at `rate` Hz with room for `seconds` of samples.
/// Rates are clamped to 1..=768000 Hz and capacity to 1..=1048576 samples.
/// The source stays alive through gaps, fading out and back in over 5 ms.
pub fn live(rate: u32, seconds: f32) -> (LiveIn, Source) {
    stream(rate, seconds, false)
}

/// Like [live], with private reflections that [LiveIn::clear] can silence
/// independently of the other sounds in a room. Starts dry. Use [LiveIn::room]
/// to change the sound of the space, leaving the shared room sends at zero.
pub fn live_room(rate: u32, seconds: f32) -> (LiveIn, Source) {
    stream(rate, seconds, true)
}

fn stream(rate: u32, seconds: f32, private: bool) -> (LiveIn, Source) {
    let rate = rate.clamp(1, 768_000);
    let capacity = ((seconds * rate as f32).round() as usize).clamp(1, 1 << 20);
    // Keep a second buffer's worth of space for a speaker change. The producer
    // can refill immediately, even before the callback has seen the clear.
    let (send, receive) = RingBuffer::new(2 * capacity);
    let shared = Arc::new(Shared {
        keep: AtomicU64::new(0),
        stopped: AtomicBool::new(false),
        reserve: AtomicUsize::new(0),
        inserted: AtomicUsize::new(0),
    });
    let (control, room) = if private {
        let (control, room) = room::new(rate);
        (Some(control), Some(room))
    } else {
        (None, None)
    };
    let input = LiveIn { send, shared: shared.clone(), written: 0, capacity, room: control };
    let reader = Reader {
        receive,
        shared,
        read: 0,
        end: u64::MAX,
        cleared: 0,
        silence: 0,
        fade: (rate as f32 * 0.005).round().max(1.) as u32,
        edge: Edge::default(),
        band: Band::default(),
        room,
    };
    (input, Source::live(rate, reader))
}

impl LiveIn {
    /// On a cold start at normal pitch, leave this many source samples
    /// for the next device read. The mixer prefixes only the shortfall
    /// in the current callback, up to 1,024 device frames. This costs
    /// no FIFO space. Zero (the default) starts immediately. Set zero
    /// before submitting the last block of a finite stream.
    pub fn reserve(&mut self, samples: usize) {
        self.shared.reserve.store(samples.min(self.capacity), Ordering::Release);
    }

    /// Take the number of silent source samples prefixed at the last
    /// start. Read after observing a decrease in [Self::waiting] to
    /// place meters on the same clock as the first real samples.
    pub fn take_silence(&mut self) -> usize {
        self.shared.inserted.swap(0, Ordering::AcqRel)
    }

    /// Select a private room and its send from 0 to 1. Reflections use
    /// a short pair of damped delays at the source rate. Moving between
    /// rooms crossfades their taps without delaying the original signal.
    pub fn room(&mut self, room: Option<crate::Reverb>, send: f32) -> agentengine_core::Result {
        self.room
            .as_mut()
            .ok_or_else(|| {
                agentengine_core::Fault::new("the live input has no private room")
                    .fix("make the input with live_room instead of live")
            })?
            .set(room, send)
    }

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
        self.shared.reserve.store(0, Ordering::Release);
        self.shared.inserted.store(0, Ordering::Release);
        self.shared.keep.store(self.written, Ordering::Release);
    }
}

pub(crate) struct Reader {
    receive: Consumer<f32>,
    shared: Arc<Shared>,
    read: u64,
    /// Exclusive sample index captured when the mixer schedules this block.
    end: u64,
    cleared: u64,
    silence: usize,
    fade: u32,
    edge: Edge,
    band: Band,
    room: Option<Box<room::Echo>>,
}

/// Limit live PCM to the output band before skipping any source samples.
/// The ratio includes pitch as well as the two sample rates.
#[derive(Default)]
struct Band {
    ratio: f32,
    wet: f32,
    filters: [Filter; 4],
}

impl Band {
    const WIDTH: f32 = 0.05;

    fn weight(ratio: f32) -> f32 {
        ((ratio - 1.) / Self::WIDTH).clamp(0., 1.)
    }

    fn sample(&mut self, x: f32, rate: u32, ratio: f32) -> f32 {
        // Blend in a fixed filter over the first 5% above unity. Limit the
        // change to 1/128 per sample even on a sudden change of device.
        self.wet += (Self::weight(ratio) - self.wet).clamp(-1. / 128., 1. / 128.);
        if self.wet == 0. {
            self.ratio = 0.;
            return x;
        }
        let ratio = ratio.max(1. + Self::WIDTH);
        // Follow a glide in small steps above the transition band.
        if (ratio - self.ratio).abs() > 0.01 * ratio {
            // Eighth-order Butterworth, cutoff at 84% of output Nyquist.
            // The four Q values are 1 / (2 cos((2k + 1) pi / 16)).
            let cutoff_hz = 0.42 * rate as f32 / ratio;
            let q = [0.5097956, 0.6013449, 0.8999762, 2.5629156];
            for (filter, resonance) in self.filters.iter_mut().zip(q) {
                filter.configure(Coeff::low(rate, LowPass { cutoff_hz, resonance, stages: 1 }), 0);
                if self.ratio == 0. {
                    filter.reset_history([x; 2]);
                }
            }
            self.ratio = ratio;
        }
        let mut frame = [x; 2];
        for filter in &mut self.filters {
            frame = filter.process(frame);
        }
        if self.wet == 1. { frame[0] } else { x + (frame[0] - x) * self.wet }
    }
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

    pub fn drained(&self) -> bool {
        self.receive.is_abandoned() && self.receive.is_empty()
    }

    /// Freeze the eligible tail *before* reading the clear marker. A refill
    /// in this snapshot published its clear first. A later refill must wait
    /// for the next block, when the voice can reset all its filter history.
    pub fn begin(&mut self, paused: bool) -> bool {
        self.end = self.read + self.receive.slots() as u64;
        let keep = self.shared.keep.load(Ordering::Acquire);
        if let Some(room) = &mut self.room {
            room.begin(paused || self.cleared != keep);
        }
        if self.cleared == keep && !paused {
            return false;
        }
        self.cleared = keep;
        self.silence = 0;
        self.shared.inserted.store(0, Ordering::Release);
        // The live producer has its own clock. Samples made while a voice is
        // paused are already stale when it resumes.
        let skip_to = if paused { self.end.max(keep) } else { keep };
        let n = skip_to.saturating_sub(self.read) as usize;
        if n != 0
            && let Ok(chunk) = self.receive.read_chunk(n)
        {
            chunk.commit_all();
            self.read += n as u64;
        }
        self.edge = Edge::default();
        self.band.ratio = 0.;
        true
    }

    pub fn prepare(&mut self, remaining: usize, rate: u32, device: u32) {
        if self.edge.sound || self.read >= self.end || self.silence != 0 || remaining == 0 {
            return;
        }
        let reserve = self.shared.reserve.load(Ordering::Acquire);
        if reserve != 0 {
            // The FIFO snapshot already includes every block released
            // while the device was busy with its previous callback.
            let request = (remaining.min(1024) * rate as usize).div_ceil(device as usize);
            let queued = (self.end - self.read) as usize;
            self.silence = request.saturating_sub(queued.saturating_sub(reserve));
            self.shared.inserted.store(self.silence, Ordering::Release);
        }
    }

    // Keep the live filter's registers and stack out of ordinary clip reads.
    #[inline(never)]
    pub fn next(&mut self, rate: u32, ratio: f32, step: u64) -> Option<Frame> {
        // A reference cursor can supply just a step. In the mixer use the
        // continuous ratio, even when the clock alternates adjacent steps.
        let ratio = if ratio == 0. { step as f32 / ONE as f32 } else { ratio };
        let sample = if self.silence != 0 {
            self.silence -= 1;
            Some(0.)
        } else if self.read < self.end {
            let sample = self.receive.pop().ok();
            self.read += u64::from(sample.is_some());
            sample
        } else {
            None
        };
        if sample.is_none() && !self.edge.sound && self.edge.left == 0 && self.drained() {
            return None;
        }
        let edge = &mut self.edge;
        if edge.sound != sample.is_some() {
            // Resume from the audible value even when a short gap interrupts a fade.
            edge.sound = sample.is_some();
            edge.left = self.fade;
            edge.start = edge.last;
            self.band.ratio = 0.;
            self.band.wet = Band::weight(ratio);
        }
        let value = sample.map_or(0., |x| self.band.sample(x, rate, ratio));
        edge.last = if edge.left == 0 {
            value
        } else {
            edge.left -= 1;
            value + (edge.start - value) * (edge.left as f32 / self.fade as f32)
        };
        Some(match &mut self.room {
            Some(room) => room.sample(edge.last),
            None => [edge.last; 2],
        })
    }
}
