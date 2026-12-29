//! The motion file is checked before it can replace a working set in the manifest.
//! The animation loader consumes the same tables. Only it expands the tracks to poses.
use super::Motion;
use crate::Path;
use agentengine_core::{Result, Vec3};

/// One sample at 30 Hz. Forward is -Z.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub clip: u16,
    pub index: u32,
    pub planted: [bool; 2],
    pub last: bool,
    /// Smoothed place along the clip's path in world space, in metres.
    pub root: Vec3,
    /// Heading along that path in radians, positive to the left.
    pub yaw: f32,
}

/// One clip on the reference rig. Times between keys are 1/30 s.
#[derive(Debug)]
pub struct Clip<'a> {
    pub name: &'a str,
    pub samples: usize,
    pub events: Vec<(f32, &'a str)>,
    pub tracks: Vec<Track<'a>>,
}

/// One property of a single bone. Borrow the numbers in the file until the rig is built.
#[derive(Debug)]
pub struct Track<'a> {
    pub bone: &'a str,
    pub path: Path,
    data: &'a [[u8; 4]],
}

impl Track<'_> {
    pub fn values(&self) -> impl ExactSizeIterator<Item = f32> {
        self.data.iter().copied().map(f32::from_le_bytes)
    }
}

/// Checked rows and frame indices, plus the clips they describe.
#[derive(Debug, Default)]
pub struct Tables<'a> {
    pub clips: Vec<Clip<'a>>,
    pub frames: Vec<Frame>,
    pub features: Vec<[i16; 32]>,
    pub small: Vec<[[i16; 32]; 2]>,
    pub large: Vec<[[i16; 32]; 2]>,
    pub scale: [[f32; 2]; 27],
    pub feel: f32,
}

impl Motion {
    /// Bone names on the reference rig for version 1, independent of the order of its nodes.
    pub const BONES: [&'static str; 24] = [
        "root",
        "hips",
        "spine",
        "chest",
        "neck",
        "head",
        "head_top",
        "shoulder.l",
        "upper_arm.l",
        "forearm.l",
        "hand.l",
        "shoulder.r",
        "upper_arm.r",
        "forearm.r",
        "hand.r",
        "thigh.l",
        "shin.l",
        "foot.l",
        "toe.l",
        "thigh.r",
        "shin.r",
        "foot.r",
        "toe.r",
        "mannequin",
    ];
    pub const HZ: f32 = 30.;
    pub const MAX_FRAMES: usize = 60 * 60 * 30;
    pub const MAX_EVENTS: usize = Self::MAX_FRAMES * 2;

    /// Read and check the entire set. A valid checksum alone does not prove
    /// that a track fits in its clip or a box covers every frame it can skip.
    pub fn tables<'a>(path: &str, bytes: &'a [u8]) -> Result<Tables<'a>> {
        Reader(Self::payload(path, bytes)?)
            .set()
            .ok_or_else(|| Self::fault(path, "damaged motion clips or search table"))
    }

    /// The smallest box containing all rows of a search block.
    pub fn bounds(rows: &[[i16; 32]]) -> [[i16; 32]; 2] {
        let Some(first) = rows.first() else { return [[0; 32]; 2] };
        let mut result = [*first; 2];
        for row in &rows[1..] {
            for (k, &x) in row.iter().enumerate() {
                result[0][k] = result[0][k].min(x);
                result[1][k] = result[1][k].max(x);
            }
        }
        result
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (value, tail) = self.0.split_first_chunk()?;
        self.0 = tail;
        Some(*value)
    }

    fn size(&mut self) -> Option<usize> {
        Some(usize::from(u16::from_le_bytes(self.take()?)))
    }

    fn number(&mut self) -> Option<f32> {
        let x = f32::from_le_bytes(self.take()?);
        x.is_finite().then_some(x)
    }

    fn name(&mut self) -> Option<&'a str> {
        let len = self.size()?;
        let (bytes, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        std::str::from_utf8(bytes).ok().filter(|s| !s.is_empty())
    }

    fn clip(&mut self, remaining: usize, events_left: &mut usize) -> Option<Clip<'a>> {
        let name = self.name()?;
        let samples = u32::from_le_bytes(self.take()?) as usize;
        if !(33..=remaining).contains(&samples) {
            return None;
        }
        let length = (samples - 1) as f32 / Motion::HZ;
        let count = self.size()?;
        *events_left = events_left.checked_sub(count)?;
        if self.0.len() < count * 7 {
            return None;
        }
        let mut events = Vec::with_capacity(count);
        let mut last = 0.;
        for _ in 0..count {
            let time = self.number()?;
            if !(last..=length).contains(&time) {
                return None;
            }
            events.push((time, self.name()?));
            last = time;
        }
        let mut seen = [[false; 3]; Motion::BONES.len()];
        let count = self.size()?;
        if count > seen.len() * 3 {
            return None;
        }
        let mut tracks = Vec::with_capacity(count);
        for _ in 0..count {
            let bone = self.name()?;
            let index = Motion::BONES.iter().position(|&key| key == bone)?;
            let tag = usize::from(self.take::<1>()?[0]);
            let (path, width) = *[(Path::Translation, 3), (Path::Rotation, 4), (Path::Scale, 3)].get(tag)?;
            if std::mem::replace(&mut seen[index][tag], true) {
                return None;
            }
            let (bytes, rest) = self.0.split_at_checked(samples * width * 4)?;
            self.0 = rest;
            let (data, _) = bytes.as_chunks::<4>();
            let track = Track { bone, path, data };
            if track.values().any(|v| !v.is_finite()) {
                return None;
            }
            if path == Path::Rotation
                && data.as_chunks::<4>().0.iter().any(|q| {
                    let squared = q.map(f32::from_le_bytes).iter().map(|x| x * x).sum::<f32>();
                    (squared - 1.0).abs() > 0.001
                })
            {
                return None;
            }
            tracks.push(track);
        }
        Some(Clip { name, samples, events, tracks })
    }

    fn row(&mut self) -> Option<[i16; 32]> {
        let mut row = [0; 32];
        for value in &mut row {
            *value = i16::from_le_bytes(self.take()?);
        }
        (row[27..] == [0; 5]).then_some(row)
    }

    fn set(mut self) -> Option<Tables<'a>> {
        let mut set = Tables::default();
        let count = self.size()?;
        if !(1..=Motion::MAX_FRAMES / 33).contains(&count) {
            return None;
        }

        let mut available = Motion::MAX_FRAMES;
        let mut events_left = Motion::MAX_EVENTS;
        for _ in 0..count {
            let clip = self.clip(available, &mut events_left)?;
            available -= clip.samples;
            set.clips.push(clip);
        }
        for (clip, take) in set.clips.iter().enumerate() {
            let n = take.samples;
            for index in 0..n {
                if self.size()? != clip || u32::from_le_bytes(self.take()?) as usize != index {
                    return None;
                }
                let flags = self.take::<1>()?[0];
                if flags > 7 || (flags & 4 != 0) != (index + 32 >= n) {
                    return None;
                }
                let root = Vec3::new(self.number()?, self.number()?, self.number()?);
                let yaw = self.number()?;
                set.frames.push(Frame {
                    clip: clip as u16,
                    index: index as u32,
                    root,
                    yaw,
                    planted: [flags & 1 != 0, flags & 2 != 0],
                    last: flags & 4 != 0,
                });
            }
        }
        for _ in &set.frames {
            set.features.push(self.row()?);
        }
        for (width, boxes) in [(16, &mut set.small), (64, &mut set.large)] {
            for rows in set.features.chunks(width) {
                let bounds = [self.row()?, self.row()?];
                if bounds != Motion::bounds(rows) {
                    return None;
                }
                boxes.push(bounds);
            }
        }
        for scale in &mut set.scale {
            *scale = [self.number()?, self.number()?];
            if scale[1] <= 0.0 {
                return None;
            }
        }
        set.feel = self.number()?;
        (self.0.is_empty() && (0.0..=1.0).contains(&set.feel)).then_some(set)
    }
}

#[test]
fn events_are_bounded_across_clips_before_their_names_are_copied() {
    let bytes = [1, 0, b'a', 33, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, b'e', 0, 0];
    let mut budget = 1;
    let mut reader = Reader(&bytes);
    assert!(reader.clip(33, &mut budget).is_some());
    assert_eq!(budget, 0);
    assert!(Reader(&bytes).clip(33, &mut budget).is_none());
}
