//! Keep the capture separate from the mutable light. One file holds the immutable
//! surfaces and the masks of the first set of lamps. A travelling lamp never writes files.
use super::super::{
    Gpu, ProbeStore, Result, ScenePass,
    device::Resources,
    probes::{Name, Names, Still, hash},
};
use super::{MirrorReport, SIDE, TEXELS, Tools, capture::Set, layers, light::Job};
use crate::{Mirrors, Probes, RoomMirror, Scene, View, pose::sub};
use agentengine_core::Fault;
use agentengine_gpu::{initialized, wgpu::*};
use std::collections::VecDeque;

const MAGIC: &[u8; 8] = b"rooms 02";
const SEEN: usize = TEXELS * 12;
const MASK: usize = TEXELS * 4;

/// The measured lengths of the three axes. A zero means an open side.
#[derive(Clone, Copy)]
struct Walls([f32; 3]);

impl Walls {
    fn measure(room: &RoomMirror, words: &[u32]) -> Result<Self> {
        let mut backs = 0;
        let mut nearest = u16::MAX;
        let mut extent = [0u16; 6];
        let mut open = [0; 6];
        for (i, p) in words.chunks_exact(3).enumerate() {
            // Positive half depths are ordered as unsigned integers.
            let depth = ((p[1] >> 24) | ((p[2] >> 24) << 8)) as u16;
            let face = i / (TEXELS / 6);
            if depth == 0 {
                open[face] += 1;
            } else if depth & 0x8000 != 0 {
                backs += 1;
            } else {
                nearest = nearest.min(depth);
                extent[face] = extent[face].max(depth);
            }
        }
        if backs * 100 > 15 * TEXELS || nearest < super::super::packing::half(0.002) {
            return Err(Fault::new(format!(
                "mirror room {} has its eye {:?} in or against a wall",
                room.key, room.eye
            ))
            .fix("Move the eye into free space inside the room and check that the walls face inwards"));
        }
        let metres = |bits: u16| f32::from_bits((u32::from(bits) << 13) + 0x3800_0000);
        Ok(Self(std::array::from_fn(|i| {
            let j = 2 * i;
            if extent[j] == 0 || extent[j + 1] == 0 || open[j].max(open[j + 1]) > TEXELS / 12 {
                0.
            } else {
                metres(extent[j]) + metres(extent[j + 1])
            }
        })))
    }

    fn check(&self, room: &RoomMirror) -> Result<()> {
        let size = sub(room.bounds[1], room.bounds[0]);
        for (axis, (&wall, side)) in self.0.iter().zip(size).enumerate() {
            if wall > 0. && side > 1.6 * f64::from(wall) + 0.25 {
                let key = room.key;
                let axis = ["X", "Y", "Z"][axis];
                return Err(Fault::new(format!(
                    "mirror room {key} is {side:.2} m along {axis}, but its walls measure {wall:.2} m"
                ))
                .fix(format!("Set the {axis} size close to {wall:.2} m or move the eye past the obstruction")));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Key(Name, Name);

impl Key {
    fn file(self) -> String {
        format!("{}-{}", self.0, self.1)
    }
}

pub(super) struct Bake {
    pub name: Key,
    walls: Walls,
    pub seen: Buffer,
    pub mask: Buffer,
    masked: u64,
}

impl Bake {
    fn write(name: &str, walls: &Walls, seen: &[u32], masked: u64, mask: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(44 + SEEN + MASK);
        bytes.extend(MAGIC);
        bytes.extend(hash(name.as_bytes()).to_le_bytes());
        bytes.extend(masked.to_le_bytes());
        bytes.extend(bytemuck::bytes_of(&walls.0));
        bytes.extend(bytemuck::cast_slice::<u32, u8>(seen));
        bytes.extend(mask);
        bytes.extend(hash(&bytes).to_le_bytes());
        bytes
    }

    fn read(gpu: &Gpu, name: Key, bytes: &[u8]) -> Result<Option<Self>> {
        if bytes.len() != 44 + SEEN + MASK || !bytes.starts_with(MAGIC) {
            return Ok(None);
        }
        let (body, check) = bytes.split_at(bytes.len() - 8);
        if hash(body).to_le_bytes() != check || hash(name.file().as_bytes()).to_le_bytes() != body[8..16] {
            return Ok(None);
        }
        let walls = Walls(bytemuck::pod_read_unaligned(&body[24..36]));
        if walls.0.iter().any(|n| !n.is_finite() || *n < 0.) {
            return Ok(None);
        }
        let masked = u64::from_le(bytemuck::pod_read_unaligned(&body[16..24]));
        let (seen, mask) = body[36..].split_at(SEEN);
        Ok(Some(Self {
            name,
            walls,
            masked,
            seen: initialized(gpu, "room surfaces", seen, BufferUsages::STORAGE)?,
            mask: initialized(gpu, "room masks", mask, BufferUsages::STORAGE)?,
        }))
    }
}

#[derive(Default)]
pub(in crate::renderer) struct Cache {
    names: Names,
    stamp: Option<(Name, Name)>,
    set: Option<Set>,
    saved: VecDeque<Bake>,
    /// Eyes that see no room, so nobody looks from there again until something has changed.
    wrong: VecDeque<(Key, Fault)>,
    /// Why rooms were left out, for whoever asks.
    pub(super) faults: Vec<Fault>,
}
impl Cache {
    pub(in crate::renderer) fn take_faults(&mut self) -> Vec<Fault> {
        std::mem::take(&mut self.faults)
    }
    pub(super) fn leave_out(&mut self, fault: Fault) {
        if !self.faults.contains(&fault) {
            self.faults.push(fault);
            self.faults.truncate(Mirrors::MAX_ROOMS);
        }
    }
}

pub(super) struct From<'a> {
    pub gpu: &'a Gpu,
    pub scene: &'a Scene,
    pub view: &'a View,
    pub pass: &'a ScenePass,
    pub store: Option<&'a dyn ProbeStore>,
}

impl Cache {
    /// The cheap stamp changes with a relevant edit, the long name only with
    /// the actual geometry, textures or shader text. Lights are separate.
    pub(super) fn follow(
        &mut self,
        from: &From,
        cache: &mut Resources,
        cells: Option<&super::Cells>,
        room: &RoomMirror,
    ) -> Result<Option<Still>> {
        let wanted = Probes { layers: layers(from.view), ..Default::default() };
        let mut still = Still::new(from.scene, &wanted);
        still.stamp.add(u64::from(wanted.layers));
        let changed = self.stamp.is_none_or(|(old, _)| old != still.stamp);
        // A replacement can keep an older, complete camera batch. Only the
        // current request knows which of the incoming walls are ready.
        if (changed || self.set.is_none())
            && let Some(cells) = cells
            && cells.frame.pending != 0
            && cells.frame.stamp == from.scene.stamp()
            && cells.waiting_for(from.gpu, &Set::batch(from.scene, from.view, room.eye))?
        {
            return Ok(None);
        }
        if changed {
            let text = tools(cache)?.text;
            let mut name = self
                .names
                .of(from.scene, &wanted, text, |shader| cache.programs.hash(from.gpu, &cache.shaders, shader))?;
            name.add(u64::from(wanted.layers));
            name.add(u64::from(SIDE));
            name.add(hash(MAGIC));
            if self.stamp.is_none_or(|(_, old)| old != name) {
                self.set = None;
            }
            self.stamp = Some((still.stamp, name));
        }
        Ok(Some(still))
    }

    fn set(&mut self, from: &From, cache: &mut Resources, room: &RoomMirror) -> Result<&Set> {
        if self.set.is_none() {
            self.set = Some(Set::new(from.gpu, from.scene, from.view, from.pass, cache, &self.names, room.eye)?);
        }
        Ok(self.set.as_ref().expect("made above"))
    }

    /// The inner fault is about this room alone.
    pub(super) fn get(
        &mut self,
        from: &From,
        cache: &mut Resources,
        room: &RoomMirror,
        job: &Job,
        mask_key: u64,
        report: &mut MirrorReport,
    ) -> Result<Result<&Bake>> {
        let gpu = from.gpu;
        let mut eye = Name::new(hash(MAGIC));
        for n in room.eye {
            eye.add(n.to_bits());
        }
        let name = Key(eye, self.stamp.expect("scene prepared").1);
        if let Some((_, fault)) = self.wrong.iter().find(|(key, _)| *key == name) {
            return Ok(Err(fault.clone()));
        }
        let mut known = self.saved.iter().position(|b| b.name == name).and_then(|at| self.saved.remove(at));
        if known.is_none()
            && let Some(bytes) = from.store.and_then(|store| store.load(&name.file()))
        {
            known = Bake::read(gpu, name, &bytes)?;
            report.loaded += usize::from(known.is_some());
        }
        let bake = if let Some(mut bake) = known {
            if bake.masked != mask_key {
                let set = self.set(from, cache, room)?;
                (bake.mask, _) = set.mask(gpu, from.pass, tools(cache)?, room, job, &bake.seen, false)?;
                bake.masked = mask_key;
                report.masked += 1;
            }
            bake
        } else {
            let set = self.set(from, cache, room)?;
            let tools = tools(cache)?;
            let words = set.capture(gpu, from.pass, tools, room)?;
            let walls = match Walls::measure(room, &words) {
                Ok(walls) => walls,
                Err(fault) => {
                    self.wrong.push_front((name, fault.clone()));
                    self.wrong.truncate(Mirrors::MAX_ROOMS);
                    return Ok(Err(fault));
                }
            };
            let seen = initialized(gpu, "room surfaces", bytemuck::cast_slice(&words), BufferUsages::STORAGE)?;
            let (mask, bytes) = set.mask(gpu, from.pass, tools, room, job, &seen, from.store.is_some())?;
            if let Some(store) = from.store {
                let file = name.file();
                store.save(&file, &Bake::write(&file, &walls, &words, mask_key, &bytes));
            }
            report.captured += 1;
            report.masked += 1;
            Bake { name, walls, seen, mask, masked: mask_key }
        };
        self.saved.push_front(bake);
        self.saved.truncate(Mirrors::MAX_ROOMS);
        Ok(self.saved[0].walls.check(room).map(|()| &self.saved[0]))
    }
}

pub(super) fn tools(cache: &Resources) -> Result<&Tools> {
    cache.programs.mirrors.as_deref().ok_or_else(|| {
        Fault::new("Room mirror pipelines were not loaded")
            .fix("Give the scene and its mirror rooms to Renderer::load before finish_loading")
    })
}
