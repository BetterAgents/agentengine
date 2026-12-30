//! Memory on the graphics card: the places of all particles, and what the shaders know about each emitter.
use crate::layout::{BLOCK, Kind, PARTICLE, POINT};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, wgpu::*};
use bytemuck::Zeroable;
use std::ops::Range;

/// Ranges of a buffer. The first one that fits is taken, so the same requests give the same places.
#[derive(Clone, Debug, Default)]
pub(crate) struct Room {
    free: Vec<Range<u32>>,
    /// Nothing was ever taken beyond this.
    pub end: u32,
}
impl Room {
    pub fn take(&mut self, count: u32) -> Range<u32> {
        if let Some(i) = self.free.iter().position(|r| r.end - r.start >= count) {
            let start = self.free[i].start;
            self.free[i].start += count;
            if self.free[i].is_empty() {
                self.free.remove(i);
            }
            return start..start + count;
        }
        // The last free range may touch the end.
        let start = match self.free.last() {
            Some(last) if last.end == self.end => self.free.pop().map_or(self.end, |r| r.start),
            _ => self.end,
        };
        self.end = start + count;
        start..self.end
    }
    pub fn give(&mut self, range: Range<u32>) {
        if range.is_empty() {
            return;
        }
        let at = self.free.partition_point(|r| r.start < range.start);
        self.free.insert(at, range);
        for i in (at.saturating_sub(1)..=at).rev() {
            if i + 1 < self.free.len() && self.free[i].end == self.free[i + 1].start {
                self.free[i].end = self.free[i + 1].end;
                self.free.remove(i + 1);
            }
        }
    }
}

/// Bytes for the particles and the tails of all emitters together: 2,097,152 particles without tails. It is what every
/// card allows for one buffer, and twice as much as the largest example takes. Each source has a block or more, so there
/// are no more than 32,768 of them.
pub(crate) const MOST_BYTES: u64 = 128 << 20;

/// What one emitter of one entity asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Need {
    pub capacity: u32,
    pub laps: u32,
    /// Points for each particle.
    pub tail: u32,
}
impl Need {
    fn places(&self) -> u32 {
        self.capacity.next_multiple_of(BLOCK)
    }
    fn points(&self) -> u64 {
        u64::from(self.places()) * u64::from(self.tail)
    }
    pub fn bytes(&self) -> u64 {
        u64::from(self.places()) * PARTICLE + self.points() * POINT
    }
}

/// Who has which part of the memory. It does not know the card.
#[derive(Clone, Debug)]
pub(crate) struct Space {
    places: Room,
    points: Room,
    used: u64,
    pub most: u64,
}
impl Space {
    pub fn new(most: u64) -> Self {
        Self { places: Room::default(), points: Room::default(), used: 0, most }
    }
    /// Whether there is room for all of these after the old ones are given back.
    pub fn has_room(&self, old: &[Stream], needs: &[Need]) -> bool {
        let own: u64 = old.iter().map(Stream::bytes).sum();
        let wanted: u64 = needs.iter().map(Need::bytes).sum();
        if self.used - own + wanted > self.most {
            return false;
        }
        // Neither buffer gets larger than all together, also with gaps in it.
        let fits = |places: u64, points: u64| places * PARTICLE <= self.most && points * POINT <= self.most;
        let places: u64 = needs.iter().map(|need| u64::from(need.places())).sum();
        let points: u64 = needs.iter().map(Need::points).sum();
        if fits(u64::from(self.places.end) + places, u64::from(self.points.end) + points) {
            return true;
        }
        let mut trial = self.clone();
        old.iter().for_each(|stream| trial.give(stream));
        for need in needs {
            let _ = trial.take(need);
        }
        fits(trial.places.end.into(), trial.points.end.into())
    }
    /// The places and the points. Ask [`has_room`](Self::has_room) before.
    pub fn take(&mut self, need: &Need) -> (Range<u32>, Range<u32>) {
        self.used += need.bytes();
        let points = if need.tail > 0 { self.points.take(need.points() as u32) } else { 0..0 };
        (self.places.take(need.places()), points)
    }
    pub fn give(&mut self, stream: &Stream) {
        self.used -= stream.bytes();
        self.places.give(stream.places.clone());
        self.points.give(stream.points.clone());
    }
}

/// Where one emitter of one entity has its particles.
#[derive(Clone, Debug)]
pub(crate) struct Stream {
    /// Its index among the kinds.
    pub kind: u32,
    /// In places of particles.
    pub places: Range<u32>,
    pub points: Range<u32>,
    pub capacity: u32,
    pub laps: u32,
}
impl Stream {
    pub fn blocks(&self) -> u32 {
        (self.places.end - self.places.start) / BLOCK
    }
    fn bytes(&self) -> u64 {
        let long = |range: &Range<u32>| u64::from(range.end - range.start);
        long(&self.places) * PARTICLE + long(&self.points) * POINT
    }
}

pub(crate) struct Store {
    pub particles: Buffer,
    pub points: Buffer,
    pub kinds: Buffer,
    pub tables: Buffer,
    pub surfaces: Buffer,
    pub space: Space,
    pub list: Vec<Kind>,
    free_kinds: Vec<u32>,
    changed: bool,
    /// Grows whenever a buffer was replaced, so that bind groups are made again.
    pub revision: u64,
}

/// The largest buffer that shaders can use on this card.
fn largest(gpu: &Gpu) -> u64 {
    let limits = gpu.device.limits();
    limits.max_buffer_size.min(limits.max_storage_buffer_binding_size)
}
pub(crate) fn buffer(gpu: &Gpu, label: &str, bytes: u64, usage: BufferUsages) -> Result<Buffer> {
    let bytes = bytes.max(256).next_multiple_of(256);
    if bytes > largest(gpu) {
        return Err(Fault::new(format!("{label} need {} MB, more than this graphics card allows", bytes >> 20))
            .fix("Use fewer particles or emitters at the same time, or a `limit`"));
    }
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size: bytes,
        usage: usage | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    gpu.check()?;
    Ok(buffer)
}
/// Make a buffer larger if it has to be, without its content. True if it was replaced.
pub(crate) fn enlarge(gpu: &Gpu, old: &mut Buffer, label: &str, bytes: u64) -> Result<bool> {
    if old.size() >= bytes {
        return Ok(false);
    }
    let more = (bytes * 5 / 4).max(old.size() * 2);
    *old = buffer(gpu, label, more, old.usage()).or_else(|_| buffer(gpu, label, bytes, old.usage()))?;
    Ok(true)
}

const KEPT: BufferUsages = BufferUsages::STORAGE.union(BufferUsages::COPY_SRC);
const BOTH: BufferUsages = BufferUsages::STORAGE.union(BufferUsages::UNIFORM);

impl Store {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        Ok(Self {
            particles: buffer(gpu, "particles", 4096 * PARTICLE, KEPT)?,
            points: buffer(gpu, "particle tails", 4096, KEPT)?,
            kinds: buffer(gpu, "particle emitters", 16 * size_of::<Kind>() as u64, BOTH)?,
            tables: buffer(gpu, "particle colours", 256, BOTH)?,
            surfaces: buffer(gpu, "particle surfaces", 256, BufferUsages::STORAGE)?,
            space: Space::new(MOST_BYTES.min(largest(gpu) / 256 * 256)),
            list: Vec::new(),
            free_kinds: Vec::new(),
            changed: false,
            revision: 0,
        })
    }
    /// Places for an emitter. Ask [`Space::has_room`] before.
    pub fn take(&mut self, need: &Need) -> Stream {
        let kind = self.free_kinds.pop().unwrap_or_else(|| {
            self.list.push(Kind::zeroed());
            self.list.len() as u32 - 1
        });
        let (places, points) = self.space.take(need);
        Stream { kind, places, points, capacity: need.capacity, laps: need.laps }
    }
    pub fn give(&mut self, stream: Stream) {
        self.list[stream.kind as usize] = Kind::zeroed();
        self.free_kinds.push(stream.kind);
        // The lowest number comes first, whatever was given back first.
        self.free_kinds.sort_unstable_by(|a, b| b.cmp(a));
        self.space.give(&stream);
        self.changed = true;
    }
    pub fn set(&mut self, stream: &Stream, kind: Kind) {
        let old = &mut self.list[stream.kind as usize];
        if *old != kind {
            *old = kind;
            self.changed = true;
        }
    }
    /// Whether the next [`flush`](Self::flush) writes something.
    pub fn changed(&self) -> bool {
        self.changed
    }
    /// Make room for everything that was taken, and upload what changed. Living particles keep their places. With
    /// `leave` it goes on in copies, because a picture that is not submitted yet shows what is in these buffers.
    pub fn flush(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, leave: bool) -> Result<()> {
        let most = self.space.most;
        let grow = |old: &mut Buffer, label: &str, bytes: u64, encoder: &mut CommandEncoder| -> Result<bool> {
            let fits = old.size() >= bytes;
            if fits && !leave {
                return Ok(false);
            }
            let more = if fits { old.size() } else { (bytes * 5 / 4).max(old.size() * 2).min(most.max(bytes)) };
            let new = buffer(gpu, label, more, old.usage()).or_else(|_| buffer(gpu, label, bytes, old.usage()))?;
            encoder.copy_buffer_to_buffer(old, 0, &new, 0, old.size());
            *old = new;
            Ok(true)
        };
        let mut new = grow(&mut self.particles, "particles", u64::from(self.space.places.end) * PARTICLE, encoder)?;
        new |= grow(&mut self.points, "particle tails", u64::from(self.space.points.end) * POINT, encoder)?;
        let bytes: &[u8] = bytemuck::cast_slice(&self.list);
        if leave {
            self.kinds = buffer(gpu, "particle emitters", self.kinds.size(), self.kinds.usage())?;
            (new, self.changed) = (true, true);
        }
        if enlarge(gpu, &mut self.kinds, "particle emitters", bytes.len() as u64)? {
            (new, self.changed) = (true, true);
        }
        if std::mem::take(&mut self.changed) && !bytes.is_empty() {
            gpu.queue.write_buffer(&self.kinds, 0, bytes);
        }
        self.revision += u64::from(new);
        Ok(())
    }
    /// The colours and motions of all effects. `leave` is that of [`flush`](Self::flush).
    pub fn set_tables(&mut self, gpu: &Gpu, tables: &[[f32; 4]], surfaces: &[[f32; 4]], leave: bool) -> Result<()> {
        let (tables, surfaces) = (bytemuck::cast_slice(tables), bytemuck::cast_slice(surfaces));
        if leave {
            self.tables = buffer(gpu, "particle colours", self.tables.size(), self.tables.usage())?;
            self.revision += 1;
        }
        let mut new = enlarge(gpu, &mut self.tables, "particle colours", tables.len() as u64)?;
        new |= enlarge(gpu, &mut self.surfaces, "particle surfaces", surfaces.len() as u64)?;
        gpu.queue.write_buffer(&self.tables, 0, tables);
        gpu.queue.write_buffer(&self.surfaces, 0, surfaces);
        self.revision += u64::from(new);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn places_are_used_again() {
        let mut room = Room::default();
        let [a, b, c] = [100, 50, 70].map(|n| room.take(n));
        assert_eq!((a.clone(), b.clone(), c.clone()), (0..100, 100..150, 150..220));
        room.give(a);
        room.give(c);
        assert_eq!((room.take(60), room.take(60), room.take(100)), (0..60, 150..210, 210..310));
        room.give(b);
        assert_eq!(room.take(90), 60..150);
        assert_eq!(room.end, 310);
    }

    fn all(space: &mut Space, needs: &[Need]) -> Option<Vec<Stream>> {
        space.has_room(&[], needs).then(|| {
            let one = |need: &Need| {
                let (places, points) = space.take(need);
                Stream { kind: 0, places, points, capacity: need.capacity, laps: need.laps }
            };
            needs.iter().map(one).collect()
        })
    }
    #[test]
    fn all_together_have_a_limit() {
        let need = |capacity: u32, tail: u32| Need { capacity, laps: 0, tail };
        let mut space = Space::new(MOST_BYTES);
        assert!(!space.has_room(&[], &[need(1 << 20, 66)]), "tails count too");
        assert!(!space.has_room(&[], &[need(1 << 20, 0); 32]));
        let half = all(&mut space, &[need(1 << 20, 0)]).unwrap();
        let rest = all(&mut space, &[need(1 << 19, 0), need(1 << 19, 0)]).unwrap();
        assert!(all(&mut space, &[need(1, 0)]).is_none());
        // Its own places count for whoever asks for others.
        assert!(space.has_room(&half, &[need(1 << 18, 8)]) && !space.has_room(&half, &[need(1 << 20, 1)]));
        // Between the first and the last is room, but not in one piece.
        space.give(&half[0]);
        space.give(&rest[1]);
        assert!(!space.has_room(&[], &[need((1 << 20) + 64, 0)]));
        assert!(space.has_room(&[], &[need(1 << 20, 0), need(1 << 19, 0)]));
        // Many small ones.
        let mut space = Space::new(MOST_BYTES);
        assert_eq!((0..40_000).filter(|_| all(&mut space, &[need(1, 0)]).is_some()).count(), 32768);
    }
}
