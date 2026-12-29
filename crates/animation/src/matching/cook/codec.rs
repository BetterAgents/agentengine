//! AEMO v1. A count and the clips, then frames, features, boxes, scales, feel and a checksum.
//! All columns after the clips have lengths implied by their sample counts.
#[cfg(test)]
use super::LIMIT;
use super::{Frame, HZ, Motions, Sample, Take, path::Variant};
use crate::{Clip, Event, Skeleton, mannequin};
use agentengine_assets::{Interpolation, Motion, Path};
use agentengine_core::{Fault, Result};
use std::sync::Arc;

// Even the shortest name needs a String and an allocation after decoding. Bound the number
// of those allocations separately from the file size, across all clips in the set.
const MAX_EVENTS: usize = Motion::MAX_EVENTS;

fn tables(rows: usize) -> usize {
    // Frame, feature row, pairs of bounds, scales and feel.
    rows * (23 + 64) + (rows.div_ceil(16) + rows.div_ceil(64)) * 128 + 27 * 8 + 4
}

fn too_large() -> Fault {
    Fault::new("a motion set exceeds 256 MiB").fix("split the set, shorten event names or request fewer variations")
}

#[derive(Clone, Copy)]
struct Room {
    bytes: usize,
    events: usize,
}

impl Room {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or_else(too_large)?;
        Ok(())
    }

    fn name(&mut self, name: &str) -> Result<()> {
        if name.is_empty() || name.len() > usize::from(u16::MAX) {
            return Err(Fault::new("invalid motion name").fix("use names of 1 to 65535 bytes"));
        }
        self.charge(2 + name.len())
    }
}

pub(super) struct Writer {
    bytes: Vec<u8>,
    pub clips: u16,
    rows: usize,
    room: Room,
}

impl Writer {
    pub fn new() -> Self {
        let mut bytes = b"AEMO".to_vec();
        bytes.extend(Motion::VERSION.to_le_bytes());
        bytes.extend([0; 34]); // source digest, clip count
        let room = Room { bytes: Motion::MAX_BYTES - bytes.len() - tables(0) - Motion::TRAILER, events: MAX_EVENTS };
        Self { bytes, clips: 0, rows: 0, room }
    }

    fn name(&mut self, name: &str) {
        self.bytes.extend((name.len() as u16).to_le_bytes());
        self.bytes.extend(name.as_bytes());
    }

    pub fn clip(
        &mut self,
        name: &str,
        skeleton: &Skeleton,
        samples: &[Sample],
        take: &Take,
        variant: Variant,
        frames: &[Frame],
    ) -> Result<()> {
        // Preflight the entire clip, including its share of the final tables, before writing any bytes.
        let mut room = self.room;
        let n = samples.len();
        room.charge(tables(self.rows + n) - tables(self.rows))?;
        room.name(name)?;
        room.charge(4 + 2 + 2)?; // sample, event and track counts
        let mut events = Vec::new();
        variant.events(take, frames, |time, name| {
            if events.len() == usize::from(u16::MAX) {
                return Err(
                    Fault::new("more than 65535 events in one clip").fix("split the recording into shorter clips")
                );
            }
            room.events = room.events.checked_sub(1).ok_or_else(|| {
                Fault::new(format!("more than {MAX_EVENTS} events in one motion set"))
                    .fix("split the set or request fewer variations")
            })?;
            room.charge(4)?;
            room.name(name)?;
            events.push((time, name));
            Ok(())
        })?;
        // Keep only tracks which differ from rest. Names let a new mannequin insert bones without shifting a track.
        let mut tracks = Vec::new();
        for (bone, rest) in skeleton.rest.bones.iter().enumerate() {
            let values = || samples.iter().map(|s| s.pose.bones[bone]);
            let changed = [
                values().any(|v| v.position != rest.position),
                values().any(|v| v.rotation != rest.rotation),
                values().any(|v| v.scale != rest.scale),
            ];
            for (tag, changed) in changed.into_iter().enumerate() {
                if changed {
                    room.name(&skeleton.bones[bone].name)?;
                    room.charge(1 + n * [12, 16, 12][tag])?;
                    tracks.push((bone, tag));
                }
            }
        }
        let needed = Motion::MAX_BYTES - room.bytes;
        if needed > self.bytes.capacity() {
            let capacity = needed.max(2 * self.bytes.capacity()).min(Motion::MAX_BYTES);
            self.bytes.try_reserve_exact(capacity - self.bytes.len()).map_err(|_| {
                Fault::new("cannot allocate the motion set").fix("split the recordings into smaller sets")
            })?;
        }
        self.name(name);
        self.bytes.extend((n as u32).to_le_bytes());
        self.bytes.extend((events.len() as u16).to_le_bytes());
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (time, name) in events {
            self.bytes.extend(time.to_le_bytes());
            self.name(name);
        }
        self.bytes.extend((tracks.len() as u16).to_le_bytes());
        for (bone, tag) in tracks {
            self.name(&skeleton.bones[bone].name);
            self.bytes.push(tag as u8);
            for sample in samples {
                let v = sample.pose.bones[bone];
                match tag {
                    0 => self.bytes.extend(v.position.to_array().into_iter().flat_map(f32::to_le_bytes)),
                    1 => self.bytes.extend(v.rotation.to_array().into_iter().flat_map(f32::to_le_bytes)),
                    _ => self.bytes.extend(v.scale.to_array().into_iter().flat_map(f32::to_le_bytes)),
                }
            }
        }
        self.room = room;
        self.rows += n;
        self.clips += 1;
        debug_assert_eq!(needed, self.bytes.len() + tables(self.rows) + Motion::TRAILER);
        Ok(())
    }

    pub fn finish(mut self, set: &Motions, digest: &[u8; 32]) -> Vec<u8> {
        let out = &mut self.bytes;
        out[8..40].copy_from_slice(digest);
        out[40..42].copy_from_slice(&self.clips.to_le_bytes());
        for frame in &set.frames {
            out.extend(frame.clip.to_le_bytes());
            out.extend(frame.index.to_le_bytes());
            out.push(u8::from(frame.planted[0]) | u8::from(frame.planted[1]) << 1 | u8::from(frame.last) << 2);
            out.extend(frame.root.to_array().into_iter().flat_map(f32::to_le_bytes));
            out.extend(frame.yaw.to_le_bytes());
        }
        for row in set.features.iter().chain(set.small.iter().flatten()).chain(set.large.iter().flatten()) {
            out.extend(row.iter().copied().flat_map(i16::to_le_bytes));
        }
        out.extend(set.scale.into_iter().flatten().flat_map(f32::to_le_bytes));
        out.extend(set.feel.to_le_bytes());
        out.extend(Motion::checksum(out));
        self.bytes
    }
}

impl Motions {
    /// Turn checked search tables into clips for the mannequin. The same table reader
    /// runs at import time, before an asset can replace its last good version.
    pub fn read(name: &str, bytes: &[u8]) -> Result<Self> {
        let set = Motion::tables(name, bytes)?;
        let skeleton = Skeleton::of(mannequin());
        let mut clips = Vec::with_capacity(set.clips.len());
        for take in set.clips {
            let mut clip = Clip::empty(take.name, (take.samples - 1) as f32 / HZ);
            clip.events = take.events.into_iter().map(|(time, name)| Event { time, name: name.to_owned() }).collect();
            let times: Vec<_> = (0..take.samples).map(|i| i as f32 / HZ).collect();
            for track in take.tracks {
                let target = skeleton.bones.iter().position(|bone| bone.name == track.bone).ok_or_else(|| {
                    Fault::new(format!("the reference skeleton has no bone named `{}`", track.bone))
                        .at(name, 0)
                        .fix("use a motion set and mannequin from the same version of the engine")
                })?;
                let width = if track.path == Path::Rotation { 4 } else { 3 };
                let values: Vec<_> = track.values().collect();
                clip.push(times.clone(), target, track.path, Interpolation::Linear, &values, width);
            }
            clips.push(Arc::new(clip));
        }
        Ok(Self {
            clips,
            frames: set.frames,
            features: set.features,
            small: set.small,
            large: set.large,
            scale: set.scale,
            feel: set.feel,
        })
    }
}

#[test]
fn every_reference_bone_is_in_the_file_format() {
    let skeleton = Skeleton::of(mannequin());
    assert_eq!(Motion::BONES.len(), skeleton.len());
    for bone in &skeleton.bones {
        assert!(Motion::BONES.contains(&bone.name.as_str()), "{}", bone.name);
    }
    assert_eq!(HZ, Motion::HZ);
    assert_eq!(LIMIT, Motion::MAX_FRAMES);
}

#[test]
fn repeated_names_tracks_and_tables_are_charged_before_appending_a_clip() {
    let body = super::Body::new().unwrap();
    let mut take = body.model(&body.rig, "walk", None).unwrap();
    take.clip.events = vec![Event { time: 0.1, name: "x".repeat(1024) }];
    let variant = take.variants[0];
    let samples = body.sample(&take, variant, LIMIT).unwrap();
    let frames = vec![Frame::default(); samples.len()];
    let append = |w: &mut Writer| w.clip("walk", &body.rig.skeleton, &samples, &take, variant, &frames);
    let mut writer = Writer::new();
    let start = writer.bytes.len();
    append(&mut writer).unwrap();
    let encoded = writer.bytes.len() - start;
    let n = samples.len();
    assert_eq!(writer.bytes.len() + tables(n) + Motion::TRAILER + writer.room.bytes, Motion::MAX_BYTES);
    let before = writer.bytes.clone();
    let free = writer.room.bytes;
    writer.room.bytes = encoded + tables(2 * n) - tables(n) - 1;
    assert!(append(&mut writer).unwrap_err().cause.contains("256 MiB"));
    assert_eq!(writer.bytes, before);
    writer.room.bytes = free;
    writer.room.events = 0;
    assert!(append(&mut writer).unwrap_err().cause.contains("events"));
    assert_eq!(writer.bytes, before);
    writer.room.events = MAX_EVENTS;
    append(&mut writer).unwrap();

    assert!(writer.room.events < MAX_EVENTS);
}
