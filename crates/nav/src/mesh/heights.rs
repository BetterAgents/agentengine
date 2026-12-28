//! Exact samples of a slope. Most of a row belongs to just one region. Keep its name
//! once, then the changes of slope along the row.
use super::regions::{Inside, NOWHERE, Regions};
use super::voxels::Places;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Heights {
    /// First run in each row. One more than there are rows.
    rows: Vec<u32>,
    runs: Vec<Run>,
    starts: Vec<u32>,
    bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    region: u16,
    /// Columns including the extra cell on each side, starting at zero.
    from: u8,
    to: u8,
    first: u32,
}

// A lookup needs only the start of a short stretch, even at the end of a long row.
const STRETCH: usize = 16;

impl Heights {
    pub(super) fn new(places: &Places, regions: &Regions, inside: Inside, flat: &[Option<f32>]) -> Self {
        let mut all = Self::default();
        let mut row = Vec::new();
        for z in -1..=inside.size {
            row.clear();
            all.rows.push(all.runs.len() as u32);
            for x in -1..=inside.size {
                for place in places.at(x + inside.border, z + inside.border) {
                    let region = regions.near[place];
                    if region != NOWHERE && flat[region as usize].is_none() {
                        row.push((region, (x + 1) as u8, places.floor[place].to_bits()));
                    }
                }
            }
            // Keep each floor together even under a bridge.
            row.sort_unstable_by_key(|&(region, x, _)| (region, x));
            for run in row.chunk_by(|a, b| a.0 == b.0 && a.1 + 1 == b.1) {
                all.push(run);
            }
        }
        all.rows.push(all.runs.len() as u32);
        all.starts.shrink_to_fit();
        all.bytes.shrink_to_fit();
        all.runs.shrink_to_fit();
        all.rows.shrink_to_fit();
        all
    }

    fn push(&mut self, run: &[(u16, u8, u32)]) {
        let (region, from, _) = run[0];
        self.runs.push(Run { region, from, to: from + run.len() as u8, first: self.starts.len() as u32 });
        for stretch in run.chunks(STRETCH) {
            self.starts.push(self.bytes.len() as u32);
            let (mut height, mut rise) = (stretch[0].2, 0u32);
            self.bytes.extend(height.to_le_bytes());
            // Subtract in the representation, never in metres. Along a triangle the
            // rise usually changes by only a bit or two. Give larger changes more bytes.
            for &(_, _, next) in &stretch[1..] {
                let step = next.wrapping_sub(height);
                let change = step.wrapping_sub(rise) as i32;
                let mut packed = ((change << 1) ^ (change >> 31)) as u32;
                while packed >= 128 {
                    self.bytes.push(packed as u8 | 128);
                    packed >>= 7;
                }
                self.bytes.push(packed as u8);
                (height, rise) = (next, step);
            }
        }
    }

    pub(super) fn floor(&self, region: u16, x: i32, z: i32) -> Option<f32> {
        let (x, z) = ((x + 1) as u8, (z + 1) as usize);
        let row = &self.runs[self.rows[z] as usize..self.rows[z + 1] as usize];
        let run = row.iter().find(|r| r.region == region && (r.from..r.to).contains(&x))?;
        let i = usize::from(x - run.from);
        let start = self.starts[run.first as usize + i / STRETCH] as usize;
        let bytes = &self.bytes[start..];
        let mut height = u32::from_le_bytes(bytes[..4].try_into().expect("the first sample"));
        let (mut rise, mut at) = (0u32, 4);
        for _ in 0..i % STRETCH {
            let (mut packed, mut shift) = (0u32, 0);
            loop {
                let byte = bytes[at];
                at += 1;
                packed |= u32::from(byte & 127) << shift;
                if byte < 128 {
                    break;
                }
                shift += 7;
            }
            let change = (packed >> 1) ^ (0u32.wrapping_sub(packed & 1));
            rise = rise.wrapping_add(change);
            height = height.wrapping_add(rise);
        }
        Some(f32::from_bits(height))
    }

    #[cfg(test)]
    pub(super) fn storage(&self) -> usize {
        (self.rows.capacity() + self.starts.capacity()) * size_of::<u32>()
            + self.runs.capacity() * size_of::<Run>()
            + self.bytes.capacity()
    }
}

#[test]
fn any_number_of_bits_keeps_every_sample() {
    let mut heights = Heights::default();
    let mut samples = Vec::new();
    for bits in 0..=32 {
        let top = ((1u64 << bits) - 1) as u32;
        let row: Vec<_> = (0..66).map(|x| (3, x, top.wrapping_mul(u32::from(x).pow(2)))).collect();
        heights.rows.push(heights.runs.len() as u32);
        heights.push(&row);
        samples.push(row);
    }
    heights.rows.push(heights.runs.len() as u32);
    for (z, row) in samples.iter().enumerate() {
        for &(region, x, bits) in row {
            assert_eq!(heights.floor(region, i32::from(x) - 1, z as i32 - 1).unwrap().to_bits(), bits);
        }
    }
}
