//! Read the same source formats as the cooker without linking the model and texture loaders.
use agentengine_core::{Fault, Result};
use lewton::inside_ogg::OggStreamReader;
use std::io::Cursor;

#[path = "../../assets/src/ogg.rs"]
mod ogg;
#[allow(dead_code)] // Only the decoder is needed here.
#[path = "../../assets/src/qoa.rs"]
mod qoa;

pub struct Recording {
    pub samples: Vec<f32>,
    pub rate: u32,
}

pub(super) fn format(rate: u32, channels: usize, frames: u64) -> Result<()> {
    if !(8000..=192000).contains(&rate) || !(1..=2).contains(&channels) {
        return Err(
            Fault::new(format!("{channels} channels at {rate} Hz")).fix("export mono or stereo at 8000 to 192000 Hz")
        );
    }
    if frames < u64::from(rate).div_ceil(50) {
        return Err(Fault::new("less than 20 ms of sound").fix("supply the complete spoken line"));
    }
    if frames > u64::from(rate) * 120 {
        return Err(Fault::new("over two minutes of sound").fix("split the speech into individual lines"));
    }
    Ok(())
}

pub fn decode(extension: &str, bytes: &[u8]) -> Result<Recording> {
    let mut samples = Vec::new();
    let mut append = |channels, block: &[i16]| {
        samples.extend(
            block
                .chunks_exact(channels)
                .map(|frame| frame.iter().map(|&s| f32::from(s)).sum::<f32>() / (32768.0 * channels as f32)),
        );
    };
    let rate = match extension {
        "wav" => {
            let (rate, channels, data) = wave(bytes)?;
            for block in data.chunks(8192) {
                let pcm: Vec<_> = block.as_chunks::<2>().0.iter().copied().map(i16::from_le_bytes).collect();
                append(channels, &pcm);
            }
            rate
        }
        "ogg" => {
            let frames = ogg::length(bytes)?;
            let bad = |e| Fault::new(format!("damaged Vorbis sound: {e}")).fix("export the sound again");
            let mut reader = OggStreamReader::new(Cursor::new(bytes)).map_err(bad)?;
            let rate = reader.ident_hdr.audio_sample_rate;
            let channels = usize::from(reader.ident_hdr.audio_channels);
            format(rate, channels, frames)?;
            let mut left = frames as usize * channels;
            while left > 0
                && let Some(block) = reader.read_dec_packet_itl().map_err(bad)?
            {
                let count = left.min(block.len());
                append(channels, &block[..count]);
                left -= count;
            }
            if left > 0 {
                return Err(Fault::new("the Ogg file is shorter than it says").fix("export the sound again"));
            }
            rate
        }
        "qoa" => {
            let info = qoa::info(bytes).map_err(|e| e.fix("export the sound again"))?;
            format(info.rate, info.channels, info.frames as u64)?;
            for i in 0..info.frames.div_ceil(qoa::FRAME) {
                append(info.channels, &qoa::decode_frame(bytes, info, i));
            }
            info.rate
        }
        _ => return Err(Fault::new(format!("unknown sound format `{extension}`")).fix("use a .wav, .ogg or .qoa file")),
    };
    Ok(Recording { samples, rate })
}

fn wave(bytes: &[u8]) -> Result<(u32, usize, &[u8])> {
    let bad = |what| Fault::new(format!("{what} in a WAV file")).fix("save uncompressed 16-bit PCM");
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(bad("no RIFF header"));
    }
    let (mut spec, mut samples) = (None, None);
    let mut rest = &bytes[12..];
    while let Some(head) = rest.first_chunk::<8>() {
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let data = rest.get(8..8 + size).ok_or_else(|| bad("cut-off chunk"))?;
        match &head[..4] {
            b"fmt " if size >= 16 => {
                if data[..2] != [1, 0] || data[14..16] != [16, 0] {
                    return Err(bad("unsupported format"));
                }
                let channels = u16::from_le_bytes([data[2], data[3]]) as usize;
                let rate = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
                spec = Some((rate, channels));
            }
            b"data" => samples = Some(data),
            _ => {}
        }
        rest = rest.get(8 + size + size % 2..).unwrap_or_default();
    }
    let (rate, channels) = spec.ok_or_else(|| bad("no format"))?;
    let data = samples.ok_or_else(|| bad("no samples"))?;
    if channels == 0 || !data.len().is_multiple_of(2 * channels) {
        return Err(bad("incomplete frame"));
    }
    format(rate, channels, (data.len() / (2 * channels)) as u64)?;
    Ok((rate, channels, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_both_channels_and_reads_the_last_partial_frame() {
        let input = [5000i16, 7000].repeat(qoa::FRAME + 197);
        let file = qoa::encode(&input, 2, 48000);
        let line = decode("qoa", &file).unwrap();
        assert_eq!(line.rate, 48000);
        assert_eq!(line.samples.len(), input.len() / 2);
        assert!((line.samples[100] - 6000. / 32768.).abs() < 0.01);
    }
}
