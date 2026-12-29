use crate::{
    Controls, FRAME, How, Line, Mic, Packet, Ports, RATE, STEP,
    clean::{BLOCK, Block, Clean, Reference, level},
};
use agentengine_audio::Tap;
use agentengine_core::{Fault, Result};
use opus_pure::{Application, OpusEncoder};
use std::{sync::MutexGuard, time::Instant};

const TAIL: u8 = (crate::TAIL.as_millis() / STEP.as_millis()) as u8;

// The timeline belongs to the room, including steps with no microphone.
// A standalone Talker drives an identical clock from its caller's steps.
#[derive(Clone, Copy, Default)]
pub(super) struct PacketClock {
    steps: u32,
    ended_early: bool,
}

impl PacketClock {
    pub fn skip(&mut self, steps: u32) {
        self.steps = self.steps.wrapping_add(steps);
        if steps != 0 {
            self.ended_early = false;
        }
    }
}

/// Local microphone diagnostics. Never sent to the line.
#[derive(Clone, Debug, Default)]
pub struct Capture {
    /// Name of the selected input.
    pub device: String,
    /// RMS level before processing, from 0 to 1.
    pub level: f32,
    /// An input sample reached full scale in the last 10 ms.
    pub clipping: bool,
    /// The speech detector heard a voice after removing echo.
    pub speech: bool,
    /// The input supplied only digital zeros for at least one second.
    /// Check the mute switch, selected source and microphone permissions.
    pub zeros: bool,
    /// The talk key is held, with its tail, and the input gives sound. Lower
    /// the music now, as its echo costs words. Never with an open microphone:
    /// what is left of the music's echo can count as speech there, and would
    /// keep the music low with nobody speaking.
    pub talking: bool,
}

/// Converts a microphone into 20 ms packets on the voice worker.
pub struct Talker {
    mic: Box<dyn Mic>,
    reference: Option<Reference>,
    clean: Option<Clean>,
    encoder: Option<OpusEncoder>,
    state: Capture,
    automatic: bool,
    headset: bool,
    armed: bool,
    tail: u8,
    // Since the press the input gave anything but zeros.
    sounds: bool,
    retry: u8,
    zeros: usize,
    clock: PacketClock,
    frame: [f32; FRAME],
}

impl Talker {
    /// Prepare a sender without opening the microphone. Even automatic
    /// detection needs one explicit press to begin reading.
    pub fn new(mic: Box<dyn Mic>, tap: Option<Tap>, how: How) -> Result<Self> {
        let state = Capture { device: mic.device().into(), ..Capture::default() };
        Ok(Self {
            mic,
            reference: tap.map(Reference::new).transpose()?,
            clean: None,
            encoder: None,
            state,
            automatic: how.open,
            headset: how.headset,
            armed: false,
            tail: 0,
            sounds: false,
            retry: 0,
            zeros: 0,
            clock: PacketClock::default(),
            frame: [0.; FRAME],
        })
    }

    /// Capture up to 10 ms. Hold the key to transmit, with a 200 ms tail
    /// on release. In automatic mode speech opens the gate after arming.
    /// Keep stepping through silence, line drops and device failures.
    pub fn step(&mut self, held: bool, line: &dyn Line) -> Result<()> {
        // Keep the render tap current even when the microphone is off.
        let reference = self.render(false);
        self.advance(held, line, reference)
    }

    /// Change [`How::headset`] while the microphone stays as it is.
    pub fn headset(&mut self, on: bool) {
        self.headset = on;
    }

    /// Diagnostics for the most recent step, with no audio samples.
    pub fn state(&self) -> &Capture {
        &self.state
    }

    fn render(&mut self, skipped: bool) -> Result<Option<Block>> {
        let recent = self.clean.is_none() || skipped;
        self.reference
            .as_mut()
            .map(|tap| {
                if recent {
                    tap.discard_partial();
                }
                tap.read(recent)
            })
            .transpose()
    }

    fn advance(&mut self, held: bool, line: &dyn Line, reference: Result<Option<Block>>) -> Result<()> {
        let mut clock = self.clock;
        let result = self.drive(&mut clock, held, line, reference, None, false);
        self.clock = clock;
        result
    }

    pub(super) fn live(&mut self, clock: &mut PacketClock, ports: &Ports<'_>, missed: u32) -> Result<()> {
        self.retry = self.retry.saturating_sub(missed.min(u8::MAX.into()) as u8);
        let reference = self.render(missed != 0);
        let controls = ports.controls.lock().unwrap();
        self.headset = controls.headset;
        let now = Instant::now();
        if !controls.authorized(now) {
            drop(controls);
            clock.skip(1);
            self.retry = self.retry.saturating_sub(1);
            self.close();
            return Ok(());
        }
        if let Some(end) = controls.until {
            let remaining = (end - now).as_nanos().div_ceil(STEP.as_nanos());
            self.tail = self.tail.min(remaining as u8);
        }
        self.drive(clock, controls.held, ports, reference, Some(controls), missed != 0)
    }

    fn drive(
        &mut self,
        clock: &mut PacketClock,
        held: bool,
        line: &dyn Line,
        reference: Result<Option<Block>>,
        permission: Option<MutexGuard<'_, Controls>>,
        missed: bool,
    ) -> Result<()> {
        self.armed |= self.automatic && held;
        if self.retry != 0 {
            clock.skip(1);
            self.retry -= 1;
            return Ok(());
        }
        if !self.armed && !held && self.tail == 0 {
            drop(permission);
            clock.skip(1);
            self.close();
            return Ok(());
        }

        let result = reference.and_then(|block| self.capture(held, line, block.as_ref(), clock, permission, missed));
        clock.steps = clock.steps.wrapping_add(1);
        if result.is_err() {
            // Drop the whole partial frame and all processor history. Never
            // keep trying a disconnected device on every worker step.
            self.close();
            self.retry = 100;
        }
        result
    }

    fn capture(
        &mut self,
        held: bool,
        line: &dyn Line,
        reference: Option<&Block>,
        clock: &mut PacketClock,
        permission: Option<MutexGuard<'_, Controls>>,
        missed: bool,
    ) -> Result<()> {
        let mut raw = [0.; BLOCK];
        // Serialize the nonblocking read with input changes. Release the
        // lock before processing. Ports rechecks permission at handoff.
        let read = self.mic.read_block(&mut raw, missed && self.clean.is_some());
        drop(permission);
        let tick = clock.steps;
        let sent = std::mem::take(&mut clock.ended_early);
        let gap = missed || matches!(read, Ok((_, true)));
        if tick.is_multiple_of(2) || gap {
            self.frame.fill(0.);
        }
        if gap {
            // Never encode a pre-stall half or replay the processor's
            // delayed speech over a fresh microphone and render block.
            self.clean = None;
            self.encoder = None;
            self.zeros = 0;
            if self.automatic {
                self.tail = 0;
            }
        }
        let echo = reference.is_some() && !self.headset;
        if self.clean.as_ref().is_some_and(|clean| clean.echo != echo) {
            self.clean = None;
        }
        let clean = self.clean.get_or_insert_with(|| Clean::new(echo));
        if self.state.device != self.mic.device() {
            self.mic.device().clone_into(&mut self.state.device);
        }
        let (n, _) = read?;
        // A callback overrun can happen without a missed worker deadline.
        // Discard any queued render up to the same boundary as the mic.
        let recent = if gap && let Some(tap) = &mut self.reference {
            let latest = if missed { None } else { Some(tap.read(true)?) };
            tap.discard_partial();
            latest
        } else {
            None
        };
        let reference = recent.as_ref().or(reference).filter(|_| echo);
        if n > BLOCK || !raw[..n].iter().all(|s| s.is_finite()) {
            return Err(Fault::new(format!("invalid samples from {}", self.state.device))
                .fix("supply up to 480 finite mono samples per read at 48000 Hz"));
        }
        raw[n..].fill(0.);
        self.zeros = if raw.iter().all(|&s| s == 0.) { self.zeros.saturating_add(n) } else { 0 };
        self.state.zeros = self.zeros >= RATE as usize;
        self.state.clipping = raw.iter().any(|s| s.abs() >= 0.999);
        for sample in &mut raw {
            *sample = sample.clamp(-1., 1.);
        }
        self.state.level = level(&raw);
        let mut out = [0.; BLOCK];
        self.state.speech = clean.process(raw, reference, &mut out)?;

        let trigger = if self.automatic { self.state.speech } else { held };
        self.sounds |= raw.iter().any(|&s| s != 0.);
        self.state.talking = !self.automatic && self.sounds && (held || self.tail > 0);
        if trigger && (n > 0 || self.tail > 0) {
            self.tail = TAIL;
        } else if self.tail > 0 {
            self.tail -= 1;
        } else {
            return Ok(());
        }
        let closing = self.tail == 0;
        let second = tick % 2 == 1;
        let offset = if second { BLOCK } else { 0 };
        self.frame[offset..offset + BLOCK].copy_from_slice(&out);
        // A new press can fall in the second half of a packet that was
        // already sent with zero padding when the previous tail expired.
        if (second || closing) && !sent {
            let encoded = self.send((tick / 2) as u16, closing, line)?;
            clock.ended_early = encoded && !second;
        }
        if closing && !self.automatic {
            self.close();
        }
        Ok(())
    }

    // Whether this number has been used, even if the line dropped it.
    fn send(&mut self, number: u16, closing: bool, line: &dyn Line) -> Result<bool> {
        let rms = level(&self.frame);
        let silent = rms < 0.00056; // -65 dBFS
        if silent && self.encoder.is_none() {
            return Ok(false);
        }
        let encoder = match &mut self.encoder {
            Some(encoder) => encoder,
            None => {
                let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip).map_err(codec_fault)?;
                encoder.bitrate_bps = 24_000;
                encoder.complexity = 5;
                encoder.use_inband_fec = true;
                self.encoder.insert(encoder)
            }
        };
        let loss = line.loss();
        encoder.packet_loss_perc = if loss.is_finite() { (loss.clamp(0., 1.) * 100.).round() as i32 } else { 0 };
        let mut bytes = [0; 250];
        let n = encoder.encode(&self.frame, FRAME, &mut bytes).map_err(codec_fault)?;
        // A single ending packet flushes the codec's delayed samples. There
        // is no empty marker and no retry of a packet the line dropped.
        let last = closing || silent;
        let level = if silent { 0 } else { (15. + 5. * rms.log10()).round().clamp(1., 15.) as u8 };
        line.send(&Packet { speaker: 0, level, number, last, data: bytes[..n].to_vec() });
        if last {
            self.encoder = None;
        }
        Ok(true)
    }

    pub(super) fn close(&mut self) {
        if self.clean.is_some() {
            self.mic.close();
            self.clean = None;
            self.frame.fill(0.);
            self.encoder = None;
            self.tail = 0;
            self.sounds = false;
            self.zeros = 0;
            self.state = Capture { device: std::mem::take(&mut self.state.device), ..Capture::default() };
        }
    }
}

impl Drop for Talker {
    fn drop(&mut self) {
        self.close();
    }
}

fn codec_fault(error: opus_pure::Error) -> Fault {
    Fault::new(format!("cannot encode speech: {error}")).fix("restart voice with mono audio at 48000 Hz")
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod trial;
