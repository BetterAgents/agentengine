//! A room can answer with a measured impulse or with the energy and reflections of a scene.
//!
//! Put one of `echo/NAME.wav` and `echo/NAME.echo` below the asset root. A recording is mono
//! or stereo PCM (8, 16, 24 or 32 bits) or 32-bit float, at 8 to 192 kHz. Keep at most six
//! seconds after leading silence. Cooking converts both ears together and fits a cheaper
//! network of delays. The baked format is described on [`Table`].

mod fit;
mod table;
mod wav;

pub use fit::Fit;
pub use table::{Reflection, Table};

use crate::{Asset, Kind, blob};
use agentengine_core::{Fault, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Frames per second in every cooked recording.
pub const RATE: u32 = 48_000;
const FRAMES: usize = 6 * RATE as usize;
pub(crate) const MAX_WAV: usize = 16 * 1024 * 1024;

/// A room's answer and a fitted delay network for players that cannot convolve it.
#[derive(Clone, Debug, PartialEq)]
pub struct Echo {
    /// Parameters of the inexpensive approximation.
    pub fit: Fit,
    /// The complete response.
    pub source: Source,
}

impl Echo {
    /// Maximum uncompressed size of a cooked response, including its header.
    pub const MAX_BYTES: usize = FRAMES * 8 + 512;
}

/// The two sources share a name space and the same fitting and playback settings.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Stereo samples at [`RATE`] Hz. A mono recording gives both ears the same signal.
    Recording(Arc<[[f32; 2]]>),
    /// Traced levels and separate early reflections.
    Baked(Box<Table>),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Header {
    Recording { frames: u32, fit: Fit },
    Baked,
}

pub(crate) fn cook(name: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    if name.ends_with(".echo") {
        Table::read(bytes)?;
        return blob::pack(&Header::Baked, bytes.to_vec());
    }
    let (samples, delay) = wav::read(bytes)?;
    let fit = Fit::recording(&samples, delay);
    let header = Header::Recording { frames: samples.len() as u32, fit };
    let data = samples.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
    blob::pack(&header, data)
}

impl Asset for Echo {
    const KIND: Kind = Kind::Echo;

    fn decode(_path: &str, bytes: &[u8]) -> Result<Self> {
        let bad = || Fault::new("damaged cooked room response").fix("cook the original recording or bake again");
        // The only variable-length part is the sample data. Bound it before expanding the frame.
        let frame = bytes.get(4..).ok_or_else(bad)?;
        if frame.len() > zstd::compress_bound(Self::MAX_BYTES)
            || zstd::zstd_safe::find_frame_compressed_size(frame) != Ok(frame.len())
        {
            return Err(bad());
        }
        let (header, data) = blob::unpack_with_limit::<Header>(bytes, Self::MAX_BYTES)?;
        let size = zstd::zstd_safe::get_frame_content_size(frame).ok().flatten().ok_or_else(bad)?;
        if size > (data.len() + 512) as u64 {
            return Err(bad());
        }
        match header {
            Header::Recording { frames, fit } => {
                let frames = frames as usize;
                if !(1..=FRAMES).contains(&frames) || data.len() != frames * 8 || !fit.valid() {
                    return Err(bad());
                }
                let mut samples = Vec::with_capacity(frames);
                let mut peak = 0f32;
                for pair in data.as_chunks::<8>().0 {
                    let frame = pair.as_chunks::<4>().0;
                    let values = [frame[0], frame[1]].map(f32::from_le_bytes);
                    for value in values {
                        if !(-1. ..=1.).contains(&value) {
                            return Err(bad());
                        }
                        peak = peak.max(value.abs());
                    }
                    samples.push(values);
                }
                if peak == 0. {
                    return Err(bad());
                }
                Ok(Self { fit, source: Source::Recording(samples.into()) })
            }
            Header::Baked => {
                let table = Table::read(&data)?;
                Ok(Self { fit: Fit::baked(&table), source: Source::Baked(Box::new(table)) })
            }
        }
    }
}

#[cfg(test)]
mod tests;
