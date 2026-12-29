//! Lossless input for convolution. A channel never sets its own trim, scale or clock.
use super::{MAX_WAV, RATE};
use agentengine_core::{Fault, Result, math::real};
use std::f64::consts::PI;
use std::sync::OnceLock;

const METADATA: usize = 64 * 1024;

fn invalid(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("export a mono or stereo WAV as 8, 16, 24 or 32-bit PCM or 32-bit float at 8 to 192 kHz")
}

fn word(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn long(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

struct Wave<'a> {
    data: &'a [u8],
    rate: usize,
    stride: usize,
    width: usize,
    float: bool,
}

impl<'a> Wave<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > MAX_WAV {
            return Err(
                Fault::new("room recording exceeds 16 MiB").fix("trim the recording and remove unused metadata")
            );
        }
        let (header, mut rest) = bytes.split_first_chunk::<12>().ok_or_else(|| invalid("incomplete WAV header"))?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" || long(&header[4..]) as usize != bytes.len() - 8 {
            return Err(invalid("wrong WAV signature or RIFF length"));
        }
        let (mut fmt, mut data) = (None, None);
        let mut metadata = 12;
        let mut chunks = 0;
        while !rest.is_empty() {
            let (header, tail) = rest.split_first_chunk::<8>().ok_or_else(|| invalid("incomplete WAV chunk header"))?;
            let size = long(&header[4..]) as usize;
            let (chunk, tail) = tail.split_at_checked(size).ok_or_else(|| invalid("truncated WAV chunk"))?;
            rest = if size % 2 == 1 && !tail.is_empty() { &tail[1..] } else { tail };
            metadata += 8 + usize::from(size % 2 == 1);
            chunks += 1;
            if &header[..4] == b"data" {
                if data.replace(chunk).is_some() {
                    return Err(invalid("more than one WAV data chunk"));
                }
            } else {
                metadata += size;
                if &header[..4] == b"fmt " && fmt.replace(chunk).is_some() {
                    return Err(invalid("more than one WAV format"));
                }
            }
            if metadata > METADATA || chunks > 256 {
                return Err(Fault::new("more than 64 KiB of WAV metadata or 256 chunks")
                    .fix("export just the impulse response without markers or artwork"));
            }
        }
        let fmt =
            fmt.filter(|f| matches!(f.len(), 16 | 18 | 40)).ok_or_else(|| invalid("missing or invalid WAV format"))?;
        let data = data.ok_or_else(|| invalid("missing WAV samples"))?;
        let channels = word(&fmt[2..]);
        let rate = long(&fmt[4..]) as usize;
        let stride = usize::from(word(&fmt[12..]));
        let bits = word(&fmt[14..]);
        let mut tag = word(fmt);
        if tag == 0xfffe {
            // Extensible WAVE_FORMAT_PCM / IEEE_FLOAT with the standard speaker layout.
            if fmt.len() != 40
                || word(&fmt[16..]) != 22
                || word(&fmt[18..]) != bits
                || !matches!((channels, long(&fmt[20..])), (_, 0) | (1, 4) | (2, 3))
                || fmt[26..] != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]
            {
                return Err(invalid("invalid or unsupported extended WAV format"));
            }
            tag = word(&fmt[24..]);
        } else if fmt.len() != 16 && (fmt.len() != 18 || word(&fmt[16..]) != 0) {
            return Err(invalid("unexpected WAV format extension"));
        }
        if !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32)) {
            return Err(invalid(format!("unsupported WAV format {tag} with {bits} bits")));
        }
        if !(1..=2).contains(&channels) || !(8000..=192000).contains(&rate) {
            return Err(invalid(format!("room recording has {channels} channels at {rate} Hz")));
        }
        let width = usize::from(bits / 8);
        if stride != usize::from(channels) * width
            || long(&fmt[8..]) as usize != rate * stride
            || data.is_empty()
            || !data.len().is_multiple_of(stride)
        {
            return Err(invalid("WAV length, byte rate or frame alignment disagrees with the format"));
        }
        Ok(Self { data, rate, stride, width, float: tag == 3 })
    }

    fn sample(&self, bytes: &[u8]) -> f32 {
        match self.width {
            1 => (f32::from(bytes[0]) - 128.) / 128.,
            2 => f32::from(word(bytes) as i16) / 32768.,
            3 => i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) as f32 / 2147483648.,
            _ if self.float => f32::from_bits(long(bytes)),
            _ => (long(bytes) as i32) as f32 / 2147483648.,
        }
    }

    fn frames(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.data
            .chunks_exact(self.stride)
            .map(|frame| [self.sample(frame), self.sample(&frame[self.stride - self.width..])])
    }
}

fn loudest([l, r]: [f32; 2]) -> f32 {
    l.abs().max(r.abs())
}

// Estimate a half period only where zero crossings are regularly spaced.
// Interpolation avoids changes of a whole sample at low sample rates.
fn half_period(span: &[[f32; 2]], ear: usize, peak: f32, step: usize) -> Option<f64> {
    let (mut previous, mut count) = (None, 0.);
    let (mut sum, mut squares) = (0., 0.);
    let mut high = 0f32;
    for (i, pair) in span.windows(2).enumerate() {
        // Measure through the next step. Bass notes need longer, so keep
        // going until there are two full cycles to compare.
        if i + 1 >= step && count >= 4. {
            break;
        }
        let (a, b) = (pair[0][ear], pair[1][ear]);
        high = high.max(a.abs());
        if (a < 0.) == (b < 0.) {
            continue;
        }
        let at = i as f64 + f64::from(a) / (f64::from(a) - f64::from(b));
        if let Some(last) = previous.replace(at) {
            let period = at - last;
            sum += period;
            squares += period * period;
            count += 1.;
        }
    }
    // Ignore very quiet tails and require at least two cycles. Diffuse returns
    // have irregular spacing even when they are loud for a long time.
    if high < peak * 0.01 || count < 4. {
        return None;
    }
    let mean = sum / count;
    let variance = squares / count - mean * mean;
    (variance < (0.15 * mean).powi(2)).then_some(mean)
}

// Follow a monotone run, including sweeps too slow to notice in just six
// windows. A pair of fixed room modes can beat against one another. Require
// enough movement to resolve a whole extra cycle over the observed time.
fn moving(periods: impl Iterator<Item = Option<f64>>, step: usize) -> bool {
    let mut last = None;
    let (mut first, mut change, mut squares, mut steps) = (0., 0., 0., 0);
    for period in periods {
        let Some(half) = period else {
            last = None;
            continue;
        };
        let current = 0.5 / half; // cycles per frame
        let Some(previous) = last.replace(current) else {
            steps = 0;
            continue;
        };
        let delta = current - previous;
        if steps == 0 || delta * change <= 0. {
            first = previous;
            steps = 0;
            squares = 0.;
        }
        change = delta;
        squares += delta * delta;
        steps += 1;
        // Beats shift pitch abruptly near cancellation. For a sweep the
        // mean step in frequency must exceed its standard deviation.
        let shift = (current - first).abs();
        let observed = ((steps + 1) * step) as f64;
        if steps >= 5 && shift > 0.02 * first && observed * shift > 1. && 2. * shift * shift > steps as f64 * squares {
            return true;
        }
    }
    false
}

fn sweep(frames: &[[f32; 2]], rate: usize, peak: f32) -> bool {
    // Estimate the pitch every 20 ms. At 20 Hz it can take 125 ms to
    // observe five crossings, including the wait for the first one.
    let step = rate / 50;
    let Some(last) = frames.len().checked_sub(step) else { return false };
    (0..2).any(|ear| {
        let periods = (0..=last).step_by(step).map(|start| {
            let end = (start + rate / 8).min(frames.len());
            half_period(&frames[start..end], ear, peak, step)
        });
        moving(periods, step)
    })
}

/// Stereo samples from just before the impulse, and the frame where it has reached half the peak.
pub(super) fn read(bytes: &[u8]) -> Result<(Vec<[f32; 2]>, usize)> {
    let mut wave = Wave::parse(bytes)?;
    let mut peak = 0f32;
    for (i, frame) in wave.frames().enumerate() {
        if !frame.iter().all(|x| (-1. ..=1.).contains(x)) {
            return Err(Fault::new(format!("invalid WAV sample at frame {i}")).fix("use finite samples from -1 to 1"));
        }
        peak = peak.max(loudest(frame));
    }
    if peak < 1e-5 {
        return Err(Fault::new("the room recording is silent or below -100 dB")
            .fix("use a recording of a clear impulse and its echo"));
    }
    // Noise and the air before the direct sound are no part of the answer. Cut both ears together, a
    // millisecond before the first of them is above -30 dB, or where digital silence ends.
    let reaches = |level: f32| wave.frames().position(|frame| loudest(frame) > level).unwrap_or(0);
    let start = reaches(peak * 1e-5).max(reaches(peak * 0.0316).saturating_sub(wave.rate / 1000));
    let attack = wave.frames().position(|frame| loudest(frame) >= 0.5 * peak).unwrap_or(0) - start;
    wave.data = &wave.data[start * wave.stride..];
    let count = wave.data.len() / wave.stride;
    if count > wave.rate * 6 {
        return Err(Fault::new(format!(
            "room response lasts {:.4} s after trimming, at most 6",
            count as f64 / wave.rate as f64
        ))
        .fix("cut the tail to six seconds or less"));
    }

    // An impulse has a strong attack, followed by a falling envelope.
    let frames: Vec<_> = wave.frames().collect();
    let first = &frames[..(wave.rate / 100).min(count)];
    let late = attack > wave.rate / 200;
    let power =
        |span: &[[f32; 2]]| span.iter().map(|&f| f64::from(loudest(f)).powi(2)).sum::<f64>() / span.len() as f64;
    // Compare whole halves of each stretch of sound. Dips between beats
    // of two room modes belong to the same decay. Only split below -40 dB.
    let beginning = power(first);
    let quiet = (0.01 * f64::from(peak)).powi(2);
    let dense = 0.05 * f64::from(peak).powi(2);
    // Average at least one cycle at 20 Hz. Shorter slices can turn a
    // single falling bass mode into bursts separated by zero crossings.
    let envelope: Vec<_> = frames.chunks_exact(wave.rate / 20).map(power).collect();
    let sustained = envelope.split(|&p| p <= quiet).any(|run| {
        // A few separate reflections do not constitute a sustained signal.
        if !run.windows(3).any(|span| span.iter().all(|&p| p > dense)) {
            return false;
        }
        let mean = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
        let (before, after) = run.split_at(run.len() / 2);
        mean(after) > (0.5 * mean(before).max(beginning)).max(2. * dense)
    });
    let problem = if late {
        Some("the room recording has no loud start: more than 5 ms pass between -30 dB and half its peak")
    } else if sweep(&frames, wave.rate, peak) {
        Some("a swept tone continues after the loud start of the room recording")
    } else if sustained {
        Some("the room recording does not fade after its loud start")
    } else {
        None
    };
    if let Some(cause) = problem {
        let cut = (start + attack) as f64 / wave.rate as f64 - 0.001;
        let cut = if late { format!("cut the first {cut:.3} s, up to the impulse. ") } else { String::new() };
        return Err(Fault::new(cause).fix(format!(
            "{cut}Use the answer of the room to a clap, a shot or a balloon. For a sweep, deconvolve the recording with \
             the original sweep first. A sound to play belongs in another folder than `echo`"
        )));
    }
    if wave.rate == RATE as usize {
        return Ok((frames, attack));
    }
    let (mut out, delay) = convert(&frames, wave.rate, peak);
    let peak = out.iter().copied().map(loudest).fold(0., f32::max);
    if peak < 1e-10 {
        return Err(invalid("no audible impulse remains at 48 kHz"));
    }
    // Ringing at a steep edge may go past full scale. Preserve the ratio between ears.
    if peak > 1. {
        out.iter_mut().flatten().for_each(|x| *x /= peak);
    }
    Ok((out, delay + (attack * RATE as usize + wave.rate / 2) / wave.rate))
}

// A windowed sinc at the lower Nyquist frequency. Interpolate the same table for
// both channels and use the integer sample position to avoid accumulated drift.
fn convert(input: &[[f32; 2]], rate: usize, peak: f32) -> (Vec<[f32; 2]>, usize) {
    const RADIUS: usize = 16;
    const STEPS: usize = 1024;
    static WINDOW: OnceLock<Vec<f64>> = OnceLock::new();
    let weights = WINDOW.get_or_init(|| {
        (0..=RADIUS * STEPS)
            .map(|i| {
                if i == 0 {
                    return 1.;
                }
                let x = PI * i as f64 / STEPS as f64;
                (real::sin(x) / x) * (0.5 + 0.5 * real::cos(x / RADIUS as f64))
            })
            .collect()
    });
    let target = RATE as usize;
    let bandwidth = (target as f64 / rate as f64).min(1.);
    let reach = RADIUS as f64 / bandwidth;
    // A symmetric filter extends in both directions. Keep the same delay in
    // both ears, even for an impulse at the very first frame of the recording.
    // At the six-second limit reduce only the padding. A final return, even
    // at the very last input sample, must still fall inside the output.
    let length = |n: usize| (n as u64 * target as u64).div_ceil(rate as u64) as usize;
    let end = input.iter().rposition(|&frame| loudest(frame) > peak * 1e-5).map_or(0, |i| i + 1);
    let padding = (RADIUS * target).div_ceil(rate.min(target));
    let delay = padding.min(super::FRAMES - length(end));
    let count = (length(input.len()) + delay + padding).min(super::FRAMES);
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let time = ((i as i64 - delay as i64) * rate as i64) as f64 / target as f64;
        let start = input.len().min((time - reach).ceil() as usize);
        let end = input.len().min((time + reach).ceil() as usize);
        let mut pair = [0.; 2];
        for (j, frame) in input[start..end].iter().enumerate() {
            let step = (time - (start + j) as f64).abs() * bandwidth * STEPS as f64;
            let index = (step as usize).min(weights.len() - 2);
            let a = weights[index];
            let weight = (a + (weights[index + 1] - a) * (step - index as f64)) * bandwidth;
            pair[0] += weight * f64::from(frame[0]);
            pair[1] += weight * f64::from(frame[1]);
        }
        samples.push(pair.map(|x| x as f32));
    }
    (samples, delay)
}
