use agentengine_core::{Fault, Result};

const MAGIC: &[u8; 4] = b"AER1";
const HEADER: usize = 9;
const ENERGY: usize = 691;
const TAPS: usize = 24;
const TAP: usize = 32;

/// One early echo, excluded from the energy table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reflection {
    /// Seconds after the direct sound, from 0 to 0.2.
    pub delay: f32,
    /// Linear gains from 0 to 4 at 125, 500, 2000 and 8000 Hz.
    pub gain: [f32; 4],
    /// World direction towards the reflection, of length at most 1.
    pub from: [f32; 3],
}

/// The answer of a scene, for the bake of the engine itself, which is not there yet. Do not write one
/// by hand. A file is exactly `700 + 32 * count` bytes. All floats are little-endian f32.
///
/// * `AER1`, duration in seconds, then one byte giving the number of reflections (0 to 24).
/// * 691 bytes in field order, innermost index fastest. Zero means silence. Other levels
///   are `-96 + 0.376 * byte` dB, independent of bin length. Bands are 125, 500, 2000 and
///   8000 Hz. Sum powers across directions.
/// * For each reflection, eight floats in order of delay, four gains and direction X, Y, Z.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// Length of the rendered response, up to six seconds.
    pub seconds: f32,
    /// Band, 10 ms bin, then direction (+X, +Z, -X, -Z).
    pub early: [[[u8; 4]; 20]; 4],
    /// Band, then bins starting at `0.2 * 1.0435^index` seconds.
    pub late: [[u8; 92]; 4],
    /// Direction of the tail in world axes. Length 127 puts all of it there.
    pub from: [i8; 3],
    /// Separate, directional early reflections.
    pub reflections: Vec<Reflection>,
}

fn bad(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("use a recording of the place instead, as a WAV of the same name")
}

impl Table {
    /// Largest valid `.echo` file.
    pub const MAX_BYTES: usize = HEADER + ENERGY + TAPS * TAP;

    fn check(&self) -> Result<()> {
        if !(self.seconds > 0. && self.seconds <= 6.) {
            return Err(bad(format!("invalid baked echo length {} s, expected up to 6", self.seconds)));
        }
        if self.reflections.len() > TAPS {
            return Err(bad(format!("{} reflections, at most {TAPS}", self.reflections.len())));
        }
        // Round each component of a unit direction to the nearest byte.
        if self.from.map(|x| i32::from(x).pow(2)).iter().sum::<i32>() > 128 * 128 {
            return Err(bad(format!("invalid tail direction {:?}", self.from)));
        }
        for (index, tap) in self.reflections.iter().enumerate() {
            if !(0. ..=0.2).contains(&tap.delay)
                || !tap.gain.iter().all(|g| (0. ..=4.).contains(g))
                || !tap.from.iter().all(|x| x.is_finite())
                || tap.from.map(|x| f64::from(x).powi(2)).iter().sum::<f64>() > 1.000001_f64.powi(2)
            {
                return Err(bad(format!("invalid reflection {index} in the baked response")));
            }
        }
        if !super::Fit::baked(self).valid() {
            return Err(bad("no reflected sound reaches this point"));
        }
        Ok(())
    }

    /// Validate and encode the response in the format used by the cooker.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut bytes = Vec::with_capacity(HEADER + ENERGY + TAP * self.reflections.len());
        bytes.extend(MAGIC);
        bytes.extend(self.seconds.to_le_bytes());
        bytes.push(self.reflections.len() as u8);
        bytes.extend(self.early.as_flattened().as_flattened());
        bytes.extend(self.late.as_flattened());
        bytes.extend(self.from.map(|x| x as u8));
        for tap in &self.reflections {
            for x in [tap.delay].into_iter().chain(tap.gain).chain(tap.from) {
                bytes.extend(x.to_le_bytes());
            }
        }
        Ok(bytes)
    }

    /// Read a complete source file, rejecting unknown versions, extra data and invalid taps.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let length = || bad(format!("wrong baked response length ({} bytes)", bytes.len()));
        let (header, rest) = bytes.split_first_chunk::<HEADER>().ok_or_else(length)?;
        if !header.starts_with(MAGIC) {
            return Err(bad("unknown baked response format or version"));
        }
        let count = usize::from(header[8]);
        if count > TAPS || rest.len() != ENERGY + TAP * count {
            return Err(length());
        }
        let seconds = f32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let (levels, taps) = rest.split_at(ENERGY);
        let mut early = [[[0; 4]; 20]; 4];
        let mut late = [[0; 92]; 4];
        early.as_flattened_mut().as_flattened_mut().copy_from_slice(&levels[..320]);
        late.as_flattened_mut().copy_from_slice(&levels[320..688]);
        let from = [levels[688], levels[689], levels[690]].map(|x| x as i8);
        let reflections = taps
            .as_chunks::<TAP>()
            .0
            .iter()
            .map(|tap| {
                let words = tap.as_chunks::<4>().0;
                let number = |i: usize| f32::from_le_bytes(words[i]);
                Reflection { delay: number(0), gain: [1, 2, 3, 4].map(number), from: [5, 6, 7].map(number) }
            })
            .collect();
        let table = Self { seconds, early, late, from, reflections };
        table.check()?;
        Ok(table)
    }
}
