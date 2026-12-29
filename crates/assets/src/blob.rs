//! The container of every cooked asset.
//!
//! `ACB1`, then one zstd frame holding the data, a JSON header that describes
//! it, and the length of that header. The header comes last so that the data
//! can be handed over without copying it.
use agentengine_core::{Fault, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;

const MAGIC: &[u8; 4] = b"ACB1";
/// Larger claims come from a damaged file.
const LIMIT: usize = 1 << 31;
/// Measured on the whole game: level 9 takes 2.5 times as long and saves less
/// than 1%, level 3 takes half as long and costs 3%.
const LEVEL: i32 = 5;

/// Count the whole frame the reader will have to open, even for data that compresses well.
fn check_size(data: usize, header: usize) -> Result<()> {
    if data.saturating_add(header).saturating_add(4) > LIMIT {
        return Err(Fault::new("the cooked asset would expand to more than 2 GiB")
            .fix("reduce its size or split it into smaller assets, for example fewer layers per texture array"));
    }
    Ok(())
}

pub(crate) fn pack(header: &impl Serialize, mut data: Vec<u8>) -> Result<Vec<u8>> {
    let header = serde_json::to_vec(header).map_err(|e| Fault::new(e.to_string()))?;
    check_size(data.len(), header.len())?;
    let length = (header.len() as u32).to_le_bytes();
    if data.capacity() - data.len() < header.len() + length.len() {
        data = [data.as_slice(), &header, &length].concat();
    } else {
        data.extend_from_slice(&header);
        data.extend_from_slice(&length);
    }
    let mut bytes = MAGIC.to_vec();
    bytes.extend(zstd::bulk::compress(&data, LEVEL)?);
    Ok(bytes)
}

pub(crate) fn unpack<H: DeserializeOwned>(bytes: &[u8]) -> Result<(H, Vec<u8>)> {
    unpack_with_limit(bytes, LIMIT)
}

/// Some formats, such as a page of geometry, have a much smaller upper bound.
pub(crate) fn unpack_with_limit<H: DeserializeOwned>(bytes: &[u8], limit: usize) -> Result<(H, Vec<u8>)> {
    let damaged = || Fault::new("damaged cooked file").fix("cook the assets again");
    let frame = bytes.strip_prefix(MAGIC).ok_or_else(damaged)?;
    let size = zstd::bulk::Decompressor::upper_bound(frame).filter(|n| *n <= limit).ok_or_else(damaged)?;
    let mut data = zstd::bulk::decompress(frame, size).map_err(|_| damaged())?;
    let (rest, length) = data.split_last_chunk::<4>().ok_or_else(damaged)?;
    let start = rest.len().checked_sub(u32::from_le_bytes(*length) as usize).ok_or_else(damaged)?;
    let header = serde_json::from_slice(&rest[start..])
        .map_err(|e| Fault::new(format!("cooked by another version: {e}")).fix("cook the assets again"))?;
    data.truncate(start);
    Ok((header, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_limit_includes_the_header_and_its_length() {
        assert!(check_size(LIMIT - 36, 32).is_ok());
        assert!(check_size(LIMIT - 35, 32).is_err());
        assert!(check_size(usize::MAX, 32).is_err());
        // 4098 fits 6 by 6 blocks but not 4 by 4. The plain fallback would be too large.
        assert!(check_size(32 * 4098 * 4098 * 4, 32).is_err());
    }

    #[test]
    fn round_trip_and_damage() {
        let bytes = pack(&vec![1u32, 2], vec![7; 1000]).unwrap();
        assert_eq!(unpack::<Vec<u32>>(&bytes).unwrap(), (vec![1, 2], vec![7; 1000]));
        assert!(unpack::<String>(&bytes).unwrap_err().cause.contains("another version"));
        assert!(unpack::<Vec<u32>>(&bytes[..bytes.len() - 3]).is_err());
        assert!(unpack::<Vec<u32>>(b"nonsense").is_err());
        assert!(unpack::<Vec<u32>>(b"").is_err());
    }
}
