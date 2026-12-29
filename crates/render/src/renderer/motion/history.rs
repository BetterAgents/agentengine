//! Keep the rows of a presented picture. The draw list owns the allocator.
//! Reservations can have gaps, move, or be reused by a different node.
use super::super::{Batch, Call, Gpu, Graph, Rows};
use super::{Tools, binding, buffer};
use crate::{Mesh, MotionVectors, NodeId, pose::*};
use agentengine_gpu::wgpu::*;
use std::{collections::HashMap, ops::Range, sync::Arc};

// Instance in include/frame.wgsl. The buffer may have unused bytes at the end.
const STRIDE: u64 = 80;
const NEW: u32 = 1;
const BENT: u32 = 2;
const COMPACT: u32 = 4;
const EXPLICIT: u32 = 8;

struct Surface {
    mesh: Mesh,
    slots: Option<Arc<Vec<u32>>>,
    pass: usize,
    count: usize,
}
struct Reservation {
    at: Range<u32>,
    copies: u32,
    assembly: Option<u64>,
    surfaces: Vec<Surface>,
}
impl Reservation {
    fn same(&self, old: &Self) -> bool {
        self.at.len() == old.at.len()
            && self.copies == old.copies
            && self.assembly == old.assembly
            && self.surfaces.len() == old.surfaces.len()
            && self
                .surfaces
                .iter()
                .zip(&old.surfaces)
                .all(|(a, b)| a.mesh.same(&b.mesh) && a.pass == b.pass && a.count == b.count && a.slots == b.slots)
    }
}

struct Index {
    revision: u64,
    by_id: HashMap<NodeId, Reservation>,
    assemblies: Vec<Range<u32>>,
    tags: Vec<u32>,
}

impl Index {
    fn new(world: &impl Rows, batch: &Batch) -> Self {
        let mut by_id = HashMap::new();
        let mut assemblies = vec![];
        let mut tags = vec![0; (world.rows().size() / STRIDE) as usize];
        for object in &batch.instances {
            let Some(at) = world.row_of(object.id) else { continue };
            let mesh = &batch.meshes[object.mesh];
            let node = by_id.entry(object.id).or_insert_with(|| {
                if object.assembly {
                    assemblies.push(at.clone());
                }
                Reservation {
                    at: at.clone(),
                    assembly: batch.assemblies.identity(object.id),
                    copies: object.multimesh.as_ref().map_or(1, |items| items.len() as u32),
                    surfaces: vec![],
                }
            });
            let count = object.materials.iter().filter(|m| object.pass == 0 || m.is_some()).count();
            node.surfaces.push(Surface { mesh: mesh.clone(), slots: object.slots.clone(), pass: object.pass, count });
            let mask = (u32::from(object.assembly) * COMPACT) | (u32::from(mesh.bent().is_some()) * BENT);
            if mask != 0 {
                tags[at.start as usize..at.end as usize].fill(mask);
            }
        }
        Self { revision: world.revision(), by_id, assemblies, tags }
    }

    fn clear_assemblies(&self, graph: &mut Graph, rows: &Buffer) {
        // The scatter only writes visible rows. Never read the tail left by
        // yesterday's larger set of visible copies.
        for at in &self.assemblies {
            graph.encoder.clear_buffer(rows, u64::from(at.start) * STRIDE, Some(at.len() as u64 * STRIDE));
        }
    }
}

/// 'saved' has the canonical slot order. 'earlier' matches the current draw order.
pub(super) struct History {
    index: Index,
    saved: Buffer,
    pub earlier: Buffer,
    flags: Buffer,
    offset: Buffer,
    temporary: bool,
    moving: Vec<Range<u32>>,
}

impl History {
    pub fn new(gpu: &Gpu, world: &impl Rows, batch: &Batch) -> Self {
        let index = Index::new(world, batch);
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC;
        let size = world.rows().size();
        let flags = buffer(gpu, "motion row flags", (size / STRIDE) * 4, BufferUsages::STORAGE);
        gpu.queue.write_buffer(&flags, 0, bytemuck::cast_slice(&index.tags));
        Self {
            index,
            saved: buffer(gpu, "motion history", size, usage),
            earlier: buffer(gpu, "previous transforms", size, BufferUsages::STORAGE),
            flags,
            offset: buffer(gpu, "change of origin", 16, BufferUsages::UNIFORM),
            temporary: false,
            moving: vec![],
        }
    }

    /// Before culling, with the new reservations already known.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        world: &impl Rows,
        batch: &Batch,
        vectors: &MotionVectors,
        previous: Option<&MotionVectors>,
        prior_origin: V3,
        reset: bool,
    ) {
        let mut changed = None;
        let revision = self.index.revision != world.revision() || self.saved.size() != world.rows().size();
        if revision {
            let mut next = Self::new(gpu, world, batch);
            if !reset && vectors.previous.is_none() {
                for (id, node) in &next.index.by_id {
                    let at = &node.at;
                    if let Some(old) = self.index.by_id.get(id).filter(|old| node.same(old)) {
                        graph.encoder.copy_buffer_to_buffer(
                            &self.saved,
                            u64::from(old.at.start) * STRIDE,
                            &next.saved,
                            u64::from(at.start) * STRIDE,
                            at.len() as u64 * STRIDE,
                        );
                    } else {
                        let tags = changed.get_or_insert_with(|| next.index.tags.clone());
                        for tag in &mut tags[at.start as usize..at.end as usize] {
                            *tag |= NEW;
                        }
                    }
                }
            }
            std::mem::swap(self, &mut next);
        }
        self.index.clear_assemblies(graph, world.rows());
        self.moving.clear();
        if reset {
            return;
        }
        let explicit = vectors.previous.as_ref();
        if let Some(sample) = explicit {
            // Only shots take this path. A pose is repeated for every surface
            // and further pass of the same copy.
            let tags = changed.get_or_insert_with(|| self.index.tags.clone());
            let mut rows = vec![[0f32; 20]; tags.len()];
            for &(id, copy, pose) in &sample.instances {
                let Some(node) = self.index.by_id.get(&id) else { continue };
                if copy >= node.copies || node.surfaces[0].slots.is_some() {
                    continue;
                }
                let model = pose.relative(prior_origin).rows();
                for i in node.at.clone().skip(copy as usize).step_by(node.copies as usize) {
                    rows[i as usize][..12].copy_from_slice(model.as_flattened());
                    tags[i as usize] |= EXPLICIT;
                }
            }
            gpu.queue.write_buffer(&self.saved, 0, bytemuck::cast_slice(&rows));
        }
        // A group's copy number can survive while its owner changes. This is
        // independent of the row allocator, including for identical transforms.
        let all = revision || explicit.is_some();
        let mut reject = |(id, copy)| {
            let Some(node) = self.index.by_id.get(&id) else { return };
            if copy >= node.copies || node.surfaces[0].slots.is_some() {
                return;
            }
            let tags = changed.get_or_insert_with(|| self.index.tags.clone());
            for i in node.at.clone().skip(copy as usize).step_by(node.copies as usize) {
                tags[i as usize] |= NEW;
            }
            if !all {
                self.moving.push(node.at.clone());
            }
        };
        for &key in &vectors.cuts {
            reject(key);
        }
        if explicit.is_none() {
            for (&key, owner) in &vectors.owners {
                if previous.and_then(|v| v.owners.get(&key)) != Some(owner) {
                    reject(key);
                }
            }
            if let Some(previous) = previous {
                for &key in previous.owners.keys() {
                    if !vectors.owners.contains_key(&key) {
                        reject(key);
                    }
                }
            }
        }
        if all {
            // A rebuild can merge stationary and moving runs differently.
            self.moving.push(0..self.index.tags.len() as u32);
        } else {
            self.moving.extend(world.moved().iter().filter_map(|&id| world.row_of(id)));
            self.moving.sort_unstable_by_key(|at| at.start);
            self.moving.dedup();
        }
        if self.temporary || changed.is_some() {
            let tags = changed.as_deref().unwrap_or(&self.index.tags);
            gpu.queue.write_buffer(&self.flags, 0, bytemuck::cast_slice(tags));
        }
        self.temporary = changed.is_some();
        let xyz = sub(batch.origin, prior_origin).map(|v| v as f32);
        let offset = [xyz[0], xyz[1], xyz[2], f32::from(explicit.is_some())];
        gpu.queue.write_buffer(&self.offset, 0, bytemuck::cast_slice(&offset));
    }

    pub fn moved(&self, call: &Call) -> bool {
        let at = &call.instances;
        let i = self.moving.partition_point(|r| r.end <= at.start);
        self.moving.get(i).is_some_and(|r| r.start < at.end)
    }

    /// After bend and culling, before the first pass that reads the previous rows.
    pub fn record(&self, device: &Device, graph: &mut Graph, current: &Buffer, tools: &Tools, reset: bool) {
        let count = (current.size() / STRIDE) as u32;
        let groups = count.div_ceil(64);
        let x = groups.min(device.limits().max_compute_workgroups_per_dimension);
        let dispatch = |graph: &mut Graph, label, pipeline: &ComputePipeline, entries: &[BindGroupEntry]| {
            let group = device.create_bind_group(&BindGroupDescriptor {
                label: Some(label),
                layout: &pipeline.get_bind_group_layout(0),
                entries,
            });
            let mut pass = graph.compute(label);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(x, groups.div_ceil(x), 1);
        };
        if !reset {
            dispatch(
                graph,
                "motion rows",
                &tools.align,
                &[
                    binding(0, current),
                    binding(1, &self.flags),
                    binding(2, &self.earlier),
                    binding(3, &self.saved),
                    binding(4, &self.offset),
                ],
            );
        }
        graph.encoder.copy_buffer_to_buffer(current, 0, &self.saved, 0, current.size());
        if !self.index.assemblies.is_empty() {
            self.index.clear_assemblies(graph, &self.saved);
            dispatch(
                graph,
                "motion copies",
                &tools.remember,
                &[binding(0, current), binding(1, &self.flags), binding(2, &self.saved)],
            );
        }
    }
}
