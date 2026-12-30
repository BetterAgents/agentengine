#![doc = include_str!("../README.md")]

mod clean;
mod listen;
mod mic;
mod right;
mod stretch;
mod talk;
mod wait;

use agentengine_audio::Tap;
use agentengine_core::{Fault, Result};
pub use listen::{Listener, Speaker};
pub use mic::{Cpal, File, Tone};
pub use right::{Right, allowed};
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

const STEP: Duration = Duration::from_millis(10);
const TAIL: Duration = Duration::from_millis(200);
/// A game that stands still this long cannot report a release or a lost focus.
const ALIVE: Duration = Duration::from_secs(1);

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

    /// Read one worker block without waiting. Buffered devices discard old
    /// input after missed deadlines or an overrun. Return the sample count
    /// and whether capture was interrupted, so echo and codec history reset.
    fn read_block(&mut self, mono: &mut [f32], missed: bool) -> Result<(usize, bool)> {
        self.read(mono).map(|n| (n, missed))
    }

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
    /// On mute or slot reuse, detach this speaker's bounded queue, release
    /// any locks, then pass each removed packet to `discarded`. This lets
    /// the listener reject delayed copies without retaining the audio.
    /// Buffered lines must implement this and reject stale memberships
    /// before [`Self::next`]. Unbuffered lines have nothing to discard.
    fn clear(&self, _speaker: u8, _discarded: &mut dyn FnMut(Packet)) {}
}

/// Nonblocking destination for decoded mono samples, one stream per speaker.
pub trait Ear: Send {
    /// Start a 10 ms playout step before any queue measurements or pushes.
    /// An adapter with a separate hardware reserve can retire one logical
    /// block here. A sink reporting direct device reads needs no action.
    fn advance(&mut self) {}
    /// Append samples at [`RATE`].
    fn push(&mut self, speaker: u8, mono: &[f32]);
    /// Append the end of a talkspurt. A device that reserves audio for
    /// the next read can play these samples without waiting for more.
    fn push_last(&mut self, speaker: u8, mono: &[f32]) {
        self.push(speaker, mono);
    }
    /// Samples queued for this speaker on the clock described by
    /// [`Self::read_bound`]. If that clock feeds a separate device buffer,
    /// count its extra delay separately when measuring end to end.
    fn waiting(&self, speaker: u8) -> usize;
    /// Maximum samples at [`RATE`] the sink can drain before the next 10 ms
    /// worker step, summed across all callbacks. The default covers variable
    /// callbacks of up to 1024 samples. A steady 10 ms reader can return 480.
    fn read_bound(&self, _speaker: u8) -> usize {
        listen::RESERVE
    }
    /// Discard any audio still waiting for this slot. Required for buffered ears.
    fn clear(&mut self, _speaker: u8) {}
}

/// Options for the voice worker.
#[derive(Clone, Copy, Debug, Default)]
pub struct How {
    /// Detect speech automatically instead of requiring a held key.
    pub open: bool,
    /// The loudspeakers cannot reach the microphone. Leaves echo cancellation
    /// out, which would take a voice over loud music for an echo.
    pub headset: bool,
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
    /// Last capture, packet or playout problem.
    pub fault: Option<Fault>,
}

struct Input {
    mic: Option<Box<dyn Mic>>,
    tap: Option<Tap>,
    how: How,
}

// Do not hold this lock across codec work or while receiving packets.
struct Controls {
    input: Option<Input>,
    held: bool,
    open: bool,
    headset: bool,
    until: Option<Instant>,
    /// The last sign of life from the game.
    seen: Instant,
    discard: bool,
    clear: u8,
    stop: bool,
    state: State,
    ear: Box<dyn Ear>,
}

impl Controls {
    fn new(input: Input, ear: Box<dyn Ear>) -> Self {
        Self {
            open: input.how.open,
            headset: input.how.headset,
            input: Some(input),
            held: false,
            until: None,
            seen: Instant::now(),
            discard: false,
            clear: 0,
            stop: false,
            state: State::default(),
            ear,
        }
    }

    fn alive(&mut self, now: Instant) {
        if self.held && now.saturating_duration_since(self.seen) >= ALIVE {
            // The key may have been released meanwhile.
            self.held = self.open;
            self.discard = true;
        }
        self.seen = now;
    }

    fn talk(&mut self, on: bool, now: Instant) {
        self.alive(now);
        if on {
            // A stall may hide the entire interval between a release and
            // another press. Discard audio recorded during the closed gate.
            self.discard |= self.until.is_some_and(|end| now >= end);
            self.until = None;
            self.held = true;
        } else if self.held && !self.open {
            self.held = false;
            self.until = Some(now + TAIL);
        }
    }

    fn authorized(&self, now: Instant) -> bool {
        !self.stop
            && self.input.is_none()
            && !self.discard
            && now.saturating_duration_since(self.seen) < ALIVE
            && (self.held || self.until.is_some_and(|end| now < end))
    }

    fn clear(&mut self, speaker: u8) {
        self.clear |= 1 << speaker;
        self.state.speakers[usize::from(speaker)] = Speaker::default();
        self.ear.clear(speaker);
    }
}

// Keep applying the slot changes and taking packets on the same side of
// a reset. This lock covers only the bounded receive pass, never decoding.
struct Incoming {
    line: Arc<dyn Line>,
    volume: [f32; 8],
    reset: u8,
    // Mutes of the current occupant only, including after a pending reset.
    muted: u8,
}

impl Incoming {
    fn new(line: Arc<dyn Line>) -> Self {
        Self { line, volume: [1.; 8], reset: 0, muted: 0 }
    }

    fn receive(&mut self, listener: &mut Listener, ear: &mut dyn Ear) {
        for (index, gain) in self.volume.into_iter().enumerate() {
            let bit = 1 << index;
            listener.update(index as u8, gain, self.reset & bit != 0, self.muted & bit != 0);
        }
        self.reset = 0;
        self.muted = 0;
        listener.receive(self.line.as_ref(), ear);
    }
}

/// Controls for the worker that runs the microphone and playback every 10 ms.
/// Dropping the handle stops the worker and joins its thread.
pub struct Voice {
    controls: Arc<Mutex<Controls>>,
    incoming: Arc<Mutex<Incoming>>,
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
        let controls = Arc::new(Mutex::new(Controls::new(Input { mic, tap, how }, ear)));
        let incoming = Arc::new(Mutex::new(Incoming::new(line)));
        let receive = incoming.clone();
        let shared = controls.clone();
        let worker =
            thread::Builder::new().name("voice".into()).spawn(move || run(&shared, &receive)).map_err(|error| {
                Fault::new(format!("cannot start the voice worker ({error})"))
                    .fix("free a thread or disable voice for this room")
            })?;
        Ok(Self { controls, incoming, worker: Some(worker) })
    }

    /// Whether the talk key is held. The first press also arms open-mic mode.
    pub fn talk(&self, on: bool) {
        let now = Instant::now();
        self.controls.lock().unwrap().talk(on, now);
    }

    /// Call this with every step or picture of the game. After a second without
    /// it the microphone closes, since nobody can report a release or a lost
    /// focus. Push to talk then needs a fresh press.
    pub fn alive(&self) {
        let now = Instant::now();
        self.controls.lock().unwrap().alive(now);
    }

    /// Change [`How::headset`] while the microphone stays as it is. Speech
    /// that is being sent can click once.
    pub fn headset(&self, on: bool) {
        self.controls.lock().unwrap().headset = on;
    }

    /// Replace or disable capture, discarding its gate and pending speech
    /// without interrupting listening. A new source needs a fresh talk press.
    pub fn input(&self, mic: Option<Box<dyn Mic>>, tap: Option<Tap>, how: How) {
        let mut controls = self.controls.lock().unwrap();
        controls.held = false;
        controls.seen = Instant::now();
        controls.open = how.open;
        controls.headset = how.headset;
        controls.until = None;
        controls.discard = false;
        controls.state.level = 0.;
        controls.state.capture = Capture::default();
        controls.state.fault = None;
        let previous = controls.input.replace(Input { mic, tap, how });
        drop(controls);
        drop(previous);
    }

    /// Set one speaker's volume from 0 to 2. Zero mutes and clears queued speech.
    pub fn set(&self, speaker: u8, volume: f32) {
        let mut incoming = self.incoming.lock().unwrap();
        let Some(&old) = incoming.volume.get(usize::from(speaker)) else { return };
        let volume = gain(volume);
        if (old == 0.) != (volume == 0.) {
            if volume == 0. {
                incoming.muted |= 1 << speaker;
            }
            self.controls.lock().unwrap().clear(speaker);
        }
        incoming.volume[usize::from(speaker)] = volume;
    }

    /// Forget the old occupant of a slot. It stays muted until [`Self::set`].
    /// This drains the old line before returning. Enable the replacement
    /// only afterwards so its first packet and any later mute belong to it.
    pub fn reset(&self, speaker: u8) {
        if speaker < 8 {
            let mut incoming = self.incoming.lock().unwrap();
            incoming.volume[usize::from(speaker)] = 0.;
            incoming.reset |= 1 << speaker;
            incoming.muted &= !(1 << speaker);
            self.controls.lock().unwrap().clear(speaker);
            incoming.line.clear(speaker, &mut drop);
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
        controls.authorized(Instant::now()) && self.line.send(packet)
    }
    fn next(&self) -> Option<Packet> {
        self.line.next()
    }
    fn loss(&self) -> f32 {
        self.line.loss()
    }
    fn clear(&self, speaker: u8, discarded: &mut dyn FnMut(Packet)) {
        self.line.clear(speaker, discarded);
    }
}

impl Ports<'_> {
    fn deliver(&self, speaker: u8, write: impl FnOnce(&mut dyn Ear)) {
        let mut controls = self.controls.lock().unwrap();
        if !controls.stop && controls.clear & (1 << speaker) == 0 {
            write(&mut *controls.ear);
        }
    }
}

impl Ear for Ports<'_> {
    fn advance(&mut self) {
        self.controls.lock().unwrap().ear.advance();
    }

    fn push(&mut self, speaker: u8, mono: &[f32]) {
        self.deliver(speaker, |ear| ear.push(speaker, mono));
    }
    fn push_last(&mut self, speaker: u8, mono: &[f32]) {
        self.deliver(speaker, |ear| ear.push_last(speaker, mono));
    }
    fn waiting(&self, speaker: u8) -> usize {
        self.controls.lock().unwrap().ear.waiting(speaker)
    }
    fn read_bound(&self, speaker: u8) -> usize {
        self.controls.lock().unwrap().ear.read_bound(speaker)
    }
    fn clear(&mut self, speaker: u8) {
        self.controls.lock().unwrap().ear.clear(speaker);
    }
}

#[derive(Default)]
struct CaptureWorker {
    clock: talk::PacketClock,
    talker: Option<Talker>,
    fault: Option<Fault>,
}

impl CaptureWorker {
    fn step(&mut self, ports: &Ports<'_>, missed: u32) {
        // Decoding can take time. Consume the latest input command only now.
        let (input, discard) = {
            let mut controls = ports.controls.lock().unwrap();
            (controls.input.take(), std::mem::take(&mut controls.discard))
        };
        if let Some(input) = input {
            self.talker = None;
            self.fault = None;
            if let Some(mic) = input.mic {
                // Construction leaves the device closed. The render tap
                // must nevertheless be consumed before the first press.
                match Talker::new(mic, input.tap, input.how) {
                    Ok(sender) => self.talker = Some(sender),
                    Err(problem) => self.fault = Some(problem),
                }
            }
        }
        self.clock.skip(missed);
        if let Some(sender) = &mut self.talker {
            if discard {
                sender.close();
            }
            if let Err(problem) = sender.live(&mut self.clock, ports, missed) {
                // The sender owns device backoff. Never rebuild it on every tick.
                self.fault = Some(problem);
            }
        } else {
            self.clock.skip(1);
        }
    }
}

// Count every elapsed deadline exactly once, keeping the original cadence.
fn due(next: &mut Instant, now: Instant) -> u32 {
    let Some(elapsed) = now.checked_duration_since(*next) else { return 0 };
    let ticks = elapsed.as_nanos() / STEP.as_nanos();
    let remainder = elapsed.as_nanos() % STEP.as_nanos();
    *next = now + STEP - Duration::from_nanos(remainder as u64);
    (ticks + 1).min(u32::MAX.into()) as u32
}

fn run(shared: &Mutex<Controls>, incoming: &Mutex<Incoming>) {
    let line = incoming.lock().unwrap().line.clone();
    let mut ports = Ports { controls: shared, line: line.as_ref() };
    let mut listener = Listener::new();
    let mut sender = CaptureWorker::default();
    let mut next = Instant::now();
    loop {
        let mut receiving = incoming.lock().unwrap();
        let mut controls = shared.lock().unwrap();
        if controls.stop {
            break;
        }
        let now = Instant::now();
        if now < next {
            drop(controls);
            drop(receiving);
            thread::park_timeout(next - now);
            continue;
        }
        // Keep intervals independent of processing cost. After a stall skip
        // missed deadlines instead of running a burst of capture calls.
        let missed = due(&mut next, now) - 1;
        listener.skip(i64::from(missed));
        controls.clear = 0;
        drop(controls);

        receiving.receive(&mut listener, &mut ports);
        drop(receiving);
        listener.play(&mut ports);
        let late = due(&mut next, Instant::now());
        listener.skip(i64::from(late));
        sender.step(&ports, missed.wrapping_add(late));
        let mut controls = shared.lock().unwrap();
        if controls.input.is_none() {
            if let Some(talker) = &sender.talker {
                controls.state.capture.clone_from(talker.state());
                controls.state.level = controls.state.capture.level;
            }
            controls.state.fault = sender.fault.as_ref().or_else(|| listener.fault()).cloned();
        }
        for (index, &report) in listener.state().iter().enumerate() {
            if controls.clear & (1 << index) == 0 {
                controls.state.speakers[index] = report;
            }
        }
    }
    for speaker in 0..8 {
        line.clear(speaker, &mut drop);
        Ear::clear(&mut ports, speaker);
    }
}

#[cfg(test)]
mod tests;
