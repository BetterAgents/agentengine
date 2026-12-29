//! One overwrite ring for the final mix, with an independent read head per tap.
use crate::Frame;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};

// A third of a second at 48 kHz. The callback always has space, even when
// a reader goes away in the middle of a write.
const CAPACITY: usize = 16384;

pub(crate) struct Monitor {
    rate: AtomicU32,
    load: AtomicU32,
    connected: AtomicBool,
    readers: AtomicUsize,
    ring: OnceLock<Ring>,
}

struct Ring {
    /// Each slot publishes the sequence number and sample in one atomic store.
    /// A slow reader cannot mistake a newer lap for the one it asked for.
    samples: Box<[AtomicU64]>,
    written: AtomicU64,
    /// A device change discards all outstanding samples at the previous rate.
    first: AtomicU64,
}

impl Monitor {
    pub fn new(rate: u32) -> Self {
        Self {
            rate: AtomicU32::new(rate),
            load: AtomicU32::new(0),
            connected: AtomicBool::new(true),
            readers: AtomicUsize::new(0),
            ring: OnceLock::new(),
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate.load(Ordering::Acquire)
    }

    pub fn set_rate(&self, rate: u32) {
        if rate != self.rate() {
            if let Some(ring) = self.ring.get() {
                ring.first.store(ring.written.load(Ordering::Relaxed), Ordering::Release);
            }
            self.rate.store(rate, Ordering::Release);
        }
    }

    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Ordering::Relaxed))
    }

    pub fn measure(&self, frames: usize, seconds: f32) {
        if frames != 0 {
            let duration = frames as f32 / self.rate() as f32;
            // Smooth over a quarter second, weighting short callbacks accordingly.
            let previous = self.load();
            let load = previous + (seconds - previous * duration) / (0.25 + duration);
            self.load.store(load.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn tap(self: &Arc<Self>) -> Tap {
        // Only the controller initializes the ring. OnceLock::get on the audio
        // thread never waits, and the mixer never drops a reader's last Arc.
        let ring = self.ring.get_or_init(|| Ring {
            samples: (0..CAPACITY).map(|_| AtomicU64::new(0)).collect(),
            written: AtomicU64::new(0),
            first: AtomicU64::new(0),
        });
        self.readers.fetch_add(1, Ordering::Release);
        Tap { monitor: self.clone(), next: ring.written.load(Ordering::Acquire), lost: 0 }
    }

    pub fn write(&self, output: &[Frame]) {
        if self.readers.load(Ordering::Acquire) == 0 {
            return;
        }
        let Some(ring) = self.ring.get() else { return };
        let mut at = ring.written.load(Ordering::Relaxed);
        for &[left, right] in output {
            let sample = (left + right) * 0.5;
            ring.samples[at as usize % CAPACITY].store(at << 32 | u64::from(sample.to_bits()), Ordering::Relaxed);
            at += 1;
        }
        ring.written.store(at, Ordering::Release);
    }

    /// Order publication against shutdown on one atomic. If the controller
    /// wins, the final drain sees the commands. Otherwise it must withdraw
    /// the producer, since the drain may have finished before publication.
    pub fn published(&self) -> bool {
        self.connected.compare_exchange(true, true, Ordering::Release, Ordering::Relaxed).is_ok()
    }

    pub fn disconnect(&self) {
        self.connected.swap(false, Ordering::AcqRel);
    }
}

/// A mono copy of the final, limited output for removing loudspeaker echo.
/// Taps are independent. Each can fall behind by up to 16384 frames.
pub struct Tap {
    monitor: Arc<Monitor>,
    next: u64,
    lost: u64,
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.monitor.readers.fetch_sub(1, Ordering::Release);
    }
}

impl Tap {
    fn range(&self) -> (&Ring, u64, u64) {
        let ring = self.monitor.ring.get().expect("the controller made the ring before the tap");
        let end = ring.written.load(Ordering::Acquire);
        let begin = end.saturating_sub(CAPACITY as u64).max(ring.first.load(Ordering::Acquire));
        (ring, begin.max(self.next), end)
    }

    /// Copy up to `mono.len()` frames and return how many were available.
    /// Overrun discards the oldest frames. A new device rate starts a fresh queue.
    pub fn read(&mut self, mono: &mut [f32]) -> usize {
        let (ring, begin, end) = self.range();
        let mut at = begin;
        for out in mono {
            if at >= end {
                break;
            }
            let word = ring.samples[at as usize % CAPACITY].load(Ordering::Relaxed);
            if (word >> 32) as u32 != at as u32 {
                // The writer overtook us during this read. Pick up the newest
                // complete block on the next call, without splicing across a gap.
                break;
            }
            *out = f32::from_bits(word as u32);
            at += 1;
        }
        self.lost += begin - self.next;
        self.next = at;
        (at - begin) as usize
    }

    /// Total frames this tap missed to overruns and changes of sample rate.
    pub fn lost(&self) -> u64 {
        let (_, begin, _) = self.range();
        self.lost + (begin - self.next)
    }

    /// Current sample rate of the output, in Hz.
    pub fn rate(&self) -> u32 {
        self.monitor.rate()
    }

    /// False once the mixer is gone. Buffered frames are still readable.
    pub fn connected(&self) -> bool {
        self.monitor.connected.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_overtaken_mid_block_never_splices_two_laps() {
        let monitor = Arc::new(Monitor::new(48000));
        let mut tap = monitor.tap();
        let mut read = 0;
        let mut mono = [0.; 97];
        let mut drain = |tap: &mut Tap| {
            let n = tap.read(&mut mono);
            for (i, &sample) in mono[..n].iter().enumerate() {
                assert_eq!(sample, (tap.next - n as u64 + i as u64) as f32);
            }
            read += n as u64;
        };
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut block = [[0.; 2]; 512];
                for i in 0..2048 {
                    for (j, x) in block.iter_mut().enumerate() {
                        *x = [(i * 512 + j) as f32; 2];
                    }
                    monitor.write(&block);
                }
            });
            for _ in 0..12000 {
                drain(&mut tap);
            }
        });
        for _ in 0..CAPACITY.div_ceil(97) {
            drain(&mut tap);
        }
        assert_eq!(read + tap.lost(), 2048 * 512);
        assert!(read > 0);
    }
}
