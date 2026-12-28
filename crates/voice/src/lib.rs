#![doc = include_str!("../README.md")]

mod clean;
mod listen;
mod mic;
mod stretch;
mod talk;
mod wait;

use agentengine_audio::Tap;
use agentengine_core::{Fault, Result};
pub use listen::{Listener, Speaker};
pub use mic::{Cpal, File, Tone};
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub use talk::{Capture, Talker};

/// Samples per second, mono, on both sides of the codec.
pub const RATE: u32 = 48_000;
/// One packet carries 20 ms of speech.
pub const FRAME: usize = 960;

fn gain(volume: f32) -> f32 {
    if volume.is_finite() { volume.clamp(0., 2.) } else { 0. }
}

/// Speech between a sender and the listeners chosen by the host.
#[derive(Clone, PartialEq, Eq)]
pub struct Packet {
    /// Slot assigned by the host, from 0 (the host) to 7. Independent of peer IDs.
    pub speaker: u8,
    /// Loudness from 0 to 15.
    pub level: u8,
    /// End of this stretch of speech.
    pub last: bool,
    /// Counts frames through silence, wrapping at 65536.
    pub number: u16,
    /// Opus, at most 250 bytes.
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Packet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Packet")
            .field("speaker", &self.speaker)
            .field("level", &self.level)
            .field("last", &self.last)
            .field("number", &self.number)
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// Input from a device or a sample source.
pub trait Mic: Send {
    /// Return the number of samples supplied at [`RATE`], without waiting for more.
    fn read(&mut self, mono: &mut [f32]) -> Result<usize>;

    /// Local name for the input meter. This must not start capture.
    fn device(&self) -> &str {
        "microphone"
    }

    /// Stop live capture and discard queued samples before the next press.
    fn close(&mut self) {}
}

/// The game's transport. Both directions are nonblocking.
pub trait Line: Send + Sync {
    /// False if the packet had to be dropped.
    fn send(&self, packet: &Packet) -> bool;
    /// Take one incoming packet if available.
    fn next(&self) -> Option<Packet>;
    /// Estimated fraction of packets lost.
    fn loss(&self) -> f32;
    /// Discard packets queued for this slot on mute or reuse. Buffered lines
    /// must implement this and reject stale memberships before `next`.
    fn clear(&self, _speaker: u8) {}
}

/// Nonblocking destination for decoded mono samples, one stream per speaker.
pub trait Ear: Send {
    /// Append samples at [`RATE`].
    fn push(&mut self, speaker: u8, mono: &[f32]);
    /// Samples queued for this speaker.
    fn waiting(&self, speaker: u8) -> usize;
    /// Discard any audio still waiting for this slot. Required for buffered ears.
    fn clear(&mut self, _speaker: u8) {}
}

/// Options for the voice worker.
#[derive(Clone, Copy, Debug, Default)]
pub struct How {
    /// Detect speech automatically instead of requiring a held key.
    pub open: bool,
}

/// What the worker can report without exposing recorded samples.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// Microphone level, from silence to 1.
    pub level: f32,
    /// Local capture diagnostics. Empty while listening only.
    pub capture: Capture,
    /// Playout for each of the eight voice slots.
    pub speakers: [Speaker; 8],
    /// Last capture problem, or the listener's latest packet fault.
    pub fault: Option<Fault>,
}

struct Input {
    mic: Option<Box<dyn Mic>>,
    tap: Option<Tap>,
    how: How,
}

// Only the latest commands matter, except that a mute must survive an
// unmute between worker steps. Do not hold this lock across codec work.
struct Controls {
    input: Option<Input>,
    held: bool,
    volume: [f32; 8],
    clear: u8,
    stop: bool,
    state: State,
    ear: Box<dyn Ear>,
}

impl Controls {
    fn clear(&mut self, speaker: u8) {
        self.clear |= 1 << speaker;
        self.state.speakers[usize::from(speaker)] = Speaker::default();
        self.ear.clear(speaker);
    }
}

/// Controls for the worker that runs the microphone and playback every 10 ms.
/// Dropping the handle stops the worker and joins its thread.
pub struct Voice {
    controls: Arc<Mutex<Controls>>,
    worker: Option<JoinHandle<()>>,
}

impl Voice {
    /// Start listening immediately. Capture waits for [`Self::talk`] even with
    /// an open microphone. The caller obtains local consent before arming it.
    pub fn start(
        mic: Option<Box<dyn Mic>>,
        line: Arc<dyn Line>,
        ear: Box<dyn Ear>,
        tap: Option<Tap>,
        how: How,
    ) -> Result<Self> {
        let controls = Arc::new(Mutex::new(Controls {
            input: Some(Input { mic, tap, how }),
            held: false,
            volume: [1.; 8],
            clear: 0,
            stop: false,
            state: State::default(),
            ear,
        }));
        let shared = controls.clone();
        let worker = thread::Builder::new().name("voice".into()).spawn(move || run(&shared, line.as_ref())).map_err(
            |error| {
                Fault::new(format!("cannot start the voice worker ({error})"))
                    .fix("free a thread or disable voice for this room")
            },
        )?;
        Ok(Self { controls, worker: Some(worker) })
    }

    /// Whether the talk key is held. The first press also arms open-mic mode.
    pub fn talk(&self, on: bool) {
        self.controls.lock().unwrap().held = on;
    }

    /// Replace or disable capture, discarding its gate and pending speech
    /// without interrupting listening. A new source needs a fresh talk press.
    pub fn input(&self, mic: Option<Box<dyn Mic>>, tap: Option<Tap>, how: How) {
        let mut controls = self.controls.lock().unwrap();
        controls.held = false;
        controls.state.level = 0.;
        controls.state.capture = Capture::default();
        controls.state.fault = None;
        let previous = controls.input.replace(Input { mic, tap, how });
        drop(controls);
        drop(previous);
    }

    /// Set one speaker's volume from 0 to 2. Zero mutes and clears queued speech.
    pub fn set(&self, speaker: u8, volume: f32) {
        let mut controls = self.controls.lock().unwrap();
        let Some(&old) = controls.volume.get(usize::from(speaker)) else { return };
        let volume = gain(volume);
        if (old == 0.) != (volume == 0.) {
            controls.clear(speaker);
        }
        controls.volume[usize::from(speaker)] = volume;
    }

    /// Forget the old occupant of a slot. It stays muted until [`Self::set`].
    pub fn reset(&self, speaker: u8) {
        if speaker < 8 {
            let mut controls = self.controls.lock().unwrap();
            controls.volume[usize::from(speaker)] = 0.;
            controls.clear(speaker);
        }
    }

    /// Read the latest report without any recorded audio.
    pub fn state(&self) -> State {
        self.controls.lock().unwrap().state.clone()
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.controls.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

// A mute or replacement can arrive during decoding or cleaning. Recheck
// immediately before the old samples would enter the mixer or the transport.
struct Ports<'a> {
    controls: &'a Mutex<Controls>,
    line: &'a dyn Line,
}

impl Line for Ports<'_> {
    fn send(&self, packet: &Packet) -> bool {
        let controls = self.controls.lock().unwrap();
        !controls.stop && controls.input.is_none() && self.line.send(packet)
    }
    fn next(&self) -> Option<Packet> {
        self.line.next()
    }
    fn loss(&self) -> f32 {
        self.line.loss()
    }
}

impl Ear for Ports<'_> {
    fn push(&mut self, speaker: u8, mono: &[f32]) {
        let mut controls = self.controls.lock().unwrap();
        if !controls.stop && controls.clear & (1 << speaker) == 0 {
            controls.ear.push(speaker, mono);
        }
    }
    fn waiting(&self, speaker: u8) -> usize {
        self.controls.lock().unwrap().ear.waiting(speaker)
    }
    fn clear(&mut self, speaker: u8) {
        self.controls.lock().unwrap().ear.clear(speaker);
    }
}

fn run(shared: &Mutex<Controls>, line: &dyn Line) {
    const STEP: Duration = Duration::from_millis(10);
    let mut ports = Ports { controls: shared, line };
    let mut listener = Listener::new();
    let mut source = None;
    let mut talker = None;
    let mut fault = None;
    let mut next = Instant::now();
    loop {
        let mut controls = shared.lock().unwrap();
        if controls.stop {
            break;
        }
        let now = Instant::now();
        if now < next {
            drop(controls);
            thread::park_timeout(next - now);
            continue;
        }
        // Keep intervals independent of processing cost. After a stall skip
        // missed deadlines instead of running a burst of capture calls.
        let missed = (now - next).as_millis() / STEP.as_millis();
        if missed > 0 {
            listener.skip(missed as i64);
            next = now;
        }
        next += STEP;
        let clear = std::mem::take(&mut controls.clear);
        let volume = controls.volume;
        let held = controls.held;
        let input = controls.input.take();
        drop(controls);

        for (index, gain) in volume.into_iter().enumerate() {
            if clear & (1 << index) != 0 {
                listener.reset(index as u8);
            }
            listener.set(index as u8, gain);
        }
        listener.step(line, &mut ports);
        if let Some(input) = input {
            talker = None;
            fault = None;
            source = input.mic.map(|mic| (mic, input.tap, input.how));
        }
        if held && let Some((mic, tap, how)) = source.take() {
            match Talker::new(mic, tap, how) {
                Ok(sender) => talker = Some(sender),
                Err(problem) => fault = Some(problem),
            }
        }
        if let Some(sender) = &mut talker
            && let Err(problem) = sender.step(held, &ports)
        {
            // The sender owns device backoff. Never rebuild it on every tick.
            fault = Some(problem);
        }
        let mut controls = shared.lock().unwrap();
        if controls.input.is_none() {
            if let Some(sender) = &talker {
                controls.state.capture.clone_from(sender.state());
                controls.state.level = controls.state.capture.level;
            }
            controls.state.fault = fault.as_ref().or_else(|| listener.fault()).cloned();
        }
        for (index, &report) in listener.state().iter().enumerate() {
            if controls.clear & (1 << index) == 0 {
                controls.state.speakers[index] = report;
            }
        }
    }
    for speaker in 0..8 {
        line.clear(speaker);
        Ear::clear(&mut ports, speaker);
    }
}

#[cfg(test)]
mod tests;
