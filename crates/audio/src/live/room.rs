//! A pair of short, damped, unequal delays private to one live reader.
//! The writer prepares coefficients. The callback reads one publication
//! per block and never waits for the writer or retires a heap object.
use crate::{Frame, Reverb};
#[cfg(test)]
mod tests;
use agentengine_core::{Fault, Result};
use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicU64, Ordering, fence},
};

#[derive(Clone, Copy, Default, PartialEq)]
struct Shape {
    taps: [u32; 2],
    feedback: Frame,
    early: f32,
    late: f32,
    low: f32,
}

impl Shape {
    fn new(rate: u32, room: Reverb, send: f32) -> Self {
        let [width, height, depth] = room.size;
        // Limit memory independently of the room dimensions and decay.
        // Unequal paths keep a centred voice from ringing at just one pitch.
        let seconds = [0.5 * (width + height), 0.53 * (depth + height)]
            .map(|metres| (room.delay + metres / 343.).clamp(0.003, 0.125));
        let taps = seconds.map(|delay| (delay * rate as f32).round().max(1.) as u32);
        let feedback = seconds.map(|delay| 0.001_f32.powf(delay / room.decay[1]).min(0.997));
        let walls = room.walls.iter().sum::<f32>() * 0.25;
        let cutoff = room.top * (room.decay[2] / room.decay[1]).min(1.);
        Self {
            taps,
            feedback,
            early: room.early * walls * send,
            late: room.late * walls * send * (1. - feedback[0] * feedback[1]).sqrt(),
            low: 1. - (-std::f32::consts::TAU * cutoff / rate as f32).exp(),
        }
    }

    fn words(self) -> [u32; 7] {
        let [a, b] = self.taps;
        let [x, y] = self.feedback.map(f32::to_bits);
        [a, b, x, y, self.early.to_bits(), self.late.to_bits(), self.low.to_bits()]
    }

    fn unpack([a, b, x, y, early, late, low]: [u32; 7]) -> Self {
        Self {
            taps: [a, b],
            feedback: [x, y].map(f32::from_bits),
            early: f32::from_bits(early),
            late: f32::from_bits(late),
            low: f32::from_bits(low),
        }
    }
}

#[derive(Default)]
struct Latest {
    version: AtomicU64,
    words: [AtomicU32; 7],
}

pub(super) struct Control {
    latest: Arc<Latest>,
    rate: u32,
    previous: Option<(Reverb, f32)>,
}

impl Control {
    pub fn set(&mut self, room: Option<Reverb>, send: f32) -> Result {
        if !(0. ..=1.).contains(&send) {
            return Err(Fault::new("invalid live room send").fix("use a fraction between 0 and 1"));
        }
        let next = room.map(|r| (r, send));
        if next == self.previous {
            return Ok(());
        }
        let shape = if let Some(r) = room {
            r.check()?;
            Shape::new(self.rate, r, send)
        } else {
            Shape::default()
        };
        self.previous = next;
        // The sole producer can replace any number of pending changes.
        // Publish the odd version before touching any part of the shape.
        let version = self.latest.version.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::Release);
        for (dst, word) in self.latest.words.iter().zip(shape.words()) {
            dst.store(word, Ordering::Relaxed);
        }
        self.latest.version.store(version.wrapping_add(2), Ordering::Release);
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    dry: f32,
    diffuse: Frame,
}

pub(super) struct Echo {
    latest: Arc<Latest>,
    seen: u64,
    history: Box<[Sample]>,
    cursor: usize,
    valid: usize,
    low: Frame,
    old: Shape,
    new: Shape,
    wanted: Shape,
    left: u32,
    fade: u32,
}

pub(super) fn new(rate: u32) -> (Control, Box<Echo>) {
    let latest = Arc::<Latest>::default();
    let control = Control { latest: latest.clone(), rate, previous: None };
    let echo = Box::new(Echo {
        latest,
        seen: 0,
        history: vec![Sample::default(); rate.div_ceil(8) as usize].into_boxed_slice(),
        cursor: 0,
        valid: 0,
        low: [0.; 2],
        old: Shape::default(),
        new: Shape::default(),
        wanted: Shape::default(),
        left: 0,
        fade: (rate / 50).max(1),
    });
    (control, echo)
}

impl Echo {
    pub fn begin(&mut self, clear: bool) {
        let version = self.latest.version.load(Ordering::Acquire);
        if version != self.seen && version & 1 == 0 {
            let words = self.latest.words.each_ref().map(|word| word.load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            if self.latest.version.load(Ordering::Relaxed) == version {
                self.seen = version;
                self.wanted = Shape::unpack(words);
            }
        }
        if clear {
            self.reset();
            self.left = 0;
        }
        if self.valid == 0 && self.left == 0 {
            self.new = self.wanted;
            self.old = self.new;
        }
    }

    fn reset(&mut self) {
        // No callback-sized memset. A tap can only read cells written
        // since this boundary, even if the next occupant changes the room.
        self.valid = 0;
        self.low = [0.; 2];
    }

    fn tap(&self, shape: Shape, side: usize) -> (f32, f32) {
        let back = shape.taps[side] as usize;
        if back == 0 || back > self.valid {
            return (0., 0.);
        }
        let at = (self.cursor + self.history.len() - back) % self.history.len();
        let cell = self.history[at];
        let tail = cell.diffuse[1 - side];
        (shape.early * cell.dry + shape.late * tail, tail * shape.feedback[side])
    }

    pub fn sample(&mut self, dry: f32) -> Frame {
        if self.left == 0 {
            if self.wanted != self.new {
                self.old = self.new;
                self.new = self.wanted;
                self.left = self.fade;
            } else if self.new.taps[0] == 0 {
                return [dry; 2];
            }
        }
        let weight = self.left as f32 / self.fade as f32;
        let blend = |new: f32, old: f32| new + weight * (old - new);
        let low = blend(self.new.low, self.old.low);
        let mut frame = [dry; 2];
        for side in 0..2 {
            let (mut wet, mut feedback) = self.tap(self.new, side);
            if self.left > 0 {
                let (previous, tail) = self.tap(self.old, side);
                wet = blend(wet, previous);
                feedback = blend(feedback, tail);
            }
            self.low[side] += low * (dry + feedback - self.low[side]);
            frame[side] += wet;
        }
        self.history[self.cursor] = Sample { dry, diffuse: self.low };
        self.cursor = (self.cursor + 1) % self.history.len();
        self.valid = (self.valid + 1).min(self.history.len());
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 && self.new.taps[0] == 0 {
                self.reset();
            }
        }
        frame
    }
}
