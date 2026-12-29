//! A set of recorded movements. Animation reads the clips and the search table together.
mod tables;
use crate::{Asset, Kind, blob};
use agentengine_core::{Fault, Result};
pub use tables::{Clip, Frame, Tables, Track};

/// The bytes of a `.motion` file, including the version and the hash of its sources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Motion(pub Vec<u8>);

impl Motion {
    pub const VERSION: u32 = 1;
    /// Limit before compression, including all tracks, search tables and the checksum.
    pub const MAX_BYTES: usize = 256 << 20;
    /// Bytes of BLAKE3 following the last table.
    pub const TRAILER: usize = 16;

    /// A checksum of the header, source identity, clips and search data together.
    pub fn checksum(bytes: &[u8]) -> [u8; Self::TRAILER] {
        let mut sum = [0; Self::TRAILER];
        sum.copy_from_slice(&blake3::hash(bytes).as_bytes()[..Self::TRAILER]);
        sum
    }

    fn fault(path: &str, why: &str) -> Fault {
        let normalized = path.replace('\\', "/");
        let name = normalized.strip_prefix("motions/").unwrap_or(&normalized);
        let name = name.strip_suffix(".motion").unwrap_or(name);
        Fault::new(why).at(path, 0).fix(format!("cook again with `agentengine motions {name}`"))
    }

    /// The body after checking the envelope. Use [Self::tables] to interpret its contents.
    pub fn payload<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a [u8]> {
        let bad = |why: &str| Self::fault(path, why);
        let (version, _) = bytes
            .strip_prefix(b"AEMO")
            .and_then(|tail| tail.split_first_chunk::<4>())
            .ok_or_else(|| bad("missing motion header"))?;
        if u32::from_le_bytes(*version) != Self::VERSION {
            return Err(bad("this motion set was made by another version"));
        }
        if bytes.len() > Self::MAX_BYTES {
            return Err(Fault::new("motion set exceeds 256 MiB").at(path, 0).fix("split the clips into smaller sets"));
        }
        let (body, sum) = bytes.split_last_chunk::<{ Self::TRAILER }>().ok_or_else(|| bad("incomplete motion set"))?;
        // Magic, version and a 32-byte digest of the inputs precede the clip count.
        let payload = body.get(40..).filter(|data| data.len() > 2).ok_or_else(|| bad("incomplete motion set"))?;
        if Self::checksum(body) != *sum {
            return Err(bad("damaged motion set"));
        }
        Ok(payload)
    }
}

pub(crate) fn cook(path: &str, bytes: Vec<u8>) -> Result<Vec<u8>> {
    // Distributed sets can be one ordinary zstd frame with the .motion extension.
    // Only the cooker sees that frame. Both sources produce the same game blob.
    let bytes =
        if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) { expand(path, &bytes, Motion::MAX_BYTES)? } else { bytes };
    Motion::tables(path, &bytes)?;
    blob::pack(&(), bytes)
}

fn expand(path: &str, frame: &[u8], limit: usize) -> Result<Vec<u8>> {
    let bad = || {
        Fault::new("damaged compressed motion set")
            .at(path, 0)
            .fix("restore the original .motion file or compress it with zstd --check, keeping its size and checksum")
    };
    // Bit 2 of the zstd frame descriptor promises a content checksum.
    if !frame.get(4).is_some_and(|flags| flags & 4 != 0) {
        return Err(bad());
    }
    let size = zstd::zstd_safe::get_frame_content_size(frame).ok().flatten().ok_or_else(bad)?;
    if size > limit as u64 || frame.len() > zstd::compress_bound(limit) {
        return Err(Fault::new("compressed motion set exceeds its size limit")
            .at(path, 0)
            .fix(format!("split the clips into sets of at most {limit} bytes before compression")));
    }
    if zstd::zstd_safe::find_frame_compressed_size(frame) != Ok(frame.len()) {
        return Err(bad());
    }
    zstd::bulk::decompress(frame, size as usize).map_err(|_| bad())
}

impl Asset for Motion {
    const KIND: Kind = Kind::Motion;

    fn decode(path: &str, bytes: &[u8]) -> Result<Self> {
        // The unit header is JSON null followed by a four-byte length.
        let ((), data) = blob::unpack_with_limit(bytes, Motion::MAX_BYTES + 8)?;
        Self::payload(path, &data)?;
        Ok(Self(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_sets_need_one_intact_sized_frame() {
        let name = "motions/run.motion";
        let plain = [2_u8; 300];
        let mut encoder = zstd::bulk::Compressor::new(3).unwrap();
        encoder.include_checksum(true).unwrap();
        let mut frame = encoder.compress(&plain).unwrap();
        assert_eq!(expand(name, &frame, plain.len()).unwrap(), plain);
        assert!(expand(name, &frame, plain.len() - 1).unwrap_err().cause.contains("limit"));
        for i in 0..frame.len() {
            assert!(expand(name, &frame[..i], Motion::MAX_BYTES).is_err());
        }
        let extra = [frame.as_slice(), &frame].concat();
        assert!(expand(name, &extra, Motion::MAX_BYTES).is_err());
        *frame.last_mut().unwrap() ^= 1;
        assert!(expand(name, &frame, Motion::MAX_BYTES).is_err());
        encoder.include_checksum(false).unwrap();
        assert!(expand(name, &encoder.compress(&plain).unwrap(), Motion::MAX_BYTES).is_err());
        encoder.include_checksum(true).unwrap();
        encoder.include_contentsize(false).unwrap();
        assert!(expand(name, &encoder.compress(&plain).unwrap(), Motion::MAX_BYTES).is_err());
    }
}
