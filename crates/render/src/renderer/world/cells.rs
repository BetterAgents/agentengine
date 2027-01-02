//! Share one set of cell resources across cameras. The address of a mesh or image is only
//! used to find a live allocation. Ties use the order in which the scene first requested it.
mod buffers;
pub(in crate::renderer) mod copies;
mod layout;
#[cfg(test)]
mod tests;

use super::super::{Batch, materials::Textures};
use super::{Pages, assembly, residency as r};
use crate::{Content, DrawCell, Material, Mesh, Node, NodeId, NodeMap, NodeSet, Pose, Scene, Texture, Uniform, View};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, wgpu::Buffer};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamBudget {
    /// Transfer allowance across all the cameras in one displayed picture.
    pub per_picture: u64,
    /// Resident cell data plus the full allocation of each partial buffer.
    pub resident: u64,
    /// Free this much extra space on eviction, when there is enough unpinned data.
    pub margin: u64,
}
impl Default for StreamBudget {
    fn default() -> Self {
        Self { per_picture: 2 << 20, resident: 768 << 20, margin: 64 << 20 }
    }
}

#[derive(Debug, Default)]
pub struct StreamReport {
    pub all: r::Bytes,
    pub by_kind: BTreeMap<r::Kind, r::Bytes>,
    pub by_cell: BTreeMap<Arc<str>, r::Bytes>,
    /// Pixels out of sixteen assigned to each selected representation,
    /// before frustum culling. Includes cells that share all their resources.
    pub coverage: BTreeMap<Arc<str>, u32>,
    pub cached: r::Bytes,
    pub pending: usize,
    /// Cell lists made for newly visible or edited nodes in this picture.
    pub lists: usize,
    /// Lists in the views prepared this picture, including one for objects outside cells.
    pub list_total: usize,
    /// Direct instance rows written to the per-view buffers. These do not
    /// add to the shared transfer budget in `all`.
    pub rows: usize,
    /// CPU time spent building lists, across the views of this picture.
    pub list_time: std::time::Duration,
    /// Objects taken from unchanged lists, including passes and assembly groups.
    pub reused: usize,
}

impl From<r::Fault> for Fault {
    fn from(fault: r::Fault) -> Self {
        let fix = fault.fix();
        Fault::new(fault.to_string()).fix(fix)
    }
}

pub(in crate::renderer) struct Group {
    pub buffer: Buffer,
    pub bounds: [f64; 6],
}

/// Immutable parts available to a view. A node can have several material passes.
#[derive(Default)]
pub(in crate::renderer) struct Frame {
    layout: Arc<layout::Layout>,
    assemblies: Arc<Vec<(NodeId, r::Key)>>,
    pub rows: Arc<NodeMap<(Arc<Vec<crate::Instance>>, Arc<Group>)>>,
    pub keys: Arc<Vec<r::Key>>,
    pub pending: usize,
    /// No view can bind a prefix of a cell. Other cells can still finish in order
    /// of priority, including when a large, more distant job is in progress.
    pub waiting: HashSet<Arc<str>>,
    /// Resources stay available when another level represents this cell.
    pub hidden: HashSet<Arc<str>>,
    /// A dissolving wall has holes, even when only one pixel in sixteen is missing.
    pub fading: HashSet<Arc<str>>,
    /// Only nodes in the overlap have a dither mask.
    pub coverage: NodeMap<u16>,
    pub layers: u32,
    pub stamp: (u64, u64, u64),
}

impl Frame {
    pub fn waiting_for(&self, scene: &Scene, id: NodeId) -> bool {
        !(self.waiting.is_empty() && self.hidden.is_empty())
            && scene.cell(id).is_some_and(|c| self.waiting.contains(&c.name) || self.hidden.contains(&c.name))
    }
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Source {
    Mesh(usize, usize),
    Image(usize),
    Assembly(u64, u64),
    Copies(NodeId, u64),
    /// A single untinted copy at the local origin, e.g. one patch of a
    /// repeated grid. Its bounds depend on the mesh and its row on the
    /// custom values. The node supplies its own world transform at draw time.
    Local(usize, [u32; 4]),
}
enum Data {
    // The strong references keep addresses valid until removal from the lookup table.
    Mesh(Mesh, buffers::Upload),
    #[cfg(feature = "models")]
    Pages(Box<super::pages::Upload>),
    Copies(Mesh, Arc<Vec<crate::Instance>>, buffers::Upload),
    Image(Texture),
    Assembly(Box<assembly::Upload>),
}

struct Entry {
    source: Source,
    job: r::Job,
    data: Data,
    prepared: bool,
}

impl Entry {
    fn finish(&mut self, gpu: &Gpu, textures: &mut Textures, exact: bool) -> Result<Option<usize>> {
        match &mut self.data {
            Data::Mesh(_, upload) | Data::Copies(_, _, upload) => upload.finish(gpu, exact),
            Data::Assembly(upload) => upload.finish(gpu, exact),
            #[cfg(feature = "models")]
            Data::Pages(upload) => upload.finish(exact),
            Data::Image(image) if textures.finish(image, exact)? => {
                Ok(Textures::bytes(gpu, image)?.map(|(bytes, _)| bytes))
            }
            Data::Image(_) => Ok(None),
        }
    }
}

struct Input {
    material: Material,
    revision: u64,
    /// The images contributed by this material in NodeData::keys.
    images: std::ops::Range<usize>,
}

struct NodeData {
    cell: u64,
    revision: u64,
    inputs: Vec<Input>,
    keys: Vec<r::Key>,
    center: [f64; 3],
}
impl NodeData {
    fn current(&self, revision: u64) -> bool {
        self.revision == revision && self.inputs.iter().all(|i| i.material.revision() == i.revision)
    }
}

/// The table owns every handle whose bytes the scheduler counts.
#[derive(Default)]
struct Table {
    aliases: HashMap<Source, r::Key>,
    entries: BTreeMap<r::Key, Entry>,
    next: u64,
}

impl Table {
    fn release(&mut self, key: r::Key, textures: &mut Textures) {
        if let Some(entry) = self.entries.remove(&key) {
            self.aliases.remove(&entry.source);
            if let Data::Image(image) = entry.data {
                textures.cancel(&image);
                textures.evict(&image);
            }
        }
    }
    fn copy(
        &mut self,
        gpu: &Gpu,
        pages: &mut Pages,
        textures: &mut Textures,
        action: r::Action,
        exact: bool,
    ) -> Result<Option<(u64, bool)>> {
        #[cfg(not(feature = "models"))]
        let _ = exact;
        let r::Action::Upload { job, range, bytes } = action else {
            let r::Action::Evict(key) = action else { unreachable!() };
            self.release(key, textures);
            return Ok(None);
        };
        let entry = self.entries.get_mut(&job.key).expect("active cell upload");
        let mut available = range.end - range.start;
        if let Data::Image(image) = &entry.data {
            let (copied, done) = textures.advance_image(gpu, image, available as usize)?;
            return Ok(Some((copied as u64, done)));
        }
        // Native texture blocks may leave the frame budget at a non-word boundary.
        available -= available % 4;
        if available == 0 {
            return Ok(Some((0, false)));
        }
        let end = range.start + available;
        let range = range.start as usize..end as usize;
        match &mut entry.data {
            Data::Mesh(mesh, upload) => {
                upload.write(gpu, range, bytes as usize)?;
                if let Some(part) = &upload.geometry {
                    pages.surfaces.insert((mesh.key(), job.key.part as usize, true), Arc::downgrade(part));
                }
            }
            Data::Copies(_, _, upload) => upload.write(gpu, range, bytes as usize)?,
            #[cfg(feature = "models")]
            Data::Pages(upload) => {
                let done = upload.write(gpu, available as usize, exact)?;
                if let Some(part) = &upload.geometry {
                    pages.surfaces.insert((upload.mesh.key(), 0, true), Arc::downgrade(part));
                }
                return Ok(Some(done));
            }
            Data::Assembly(upload) => upload.write(gpu, range)?,
            Data::Image(_) => unreachable!(),
        }
        Ok(Some((available, end == bytes)))
    }
}

pub(in crate::renderer) struct Cells {
    queue: r::Queue,
    table: Table,
    nodes: NodeMap<NodeData>,
    names: BTreeMap<Arc<str>, u64>,
    next: u64,
    /// After a failure, even the last published scene must renew all claims.
    pub valid: bool,
    pub frame: Arc<Frame>,
    pub limits: StreamBudget,
    pub report: StreamReport,
}

#[derive(Clone, Copy)]
struct Priority {
    cell: u64,
    door: bool,
    distance: u64,
}
impl Priority {
    fn request(self, key: r::Key, bytes: u64) -> r::Request {
        r::Request { key, cell: self.cell, door: self.door, distance: self.distance, bytes }
    }
}

struct Gather<'a> {
    gpu: &'a Gpu,
    textures: &'a mut Textures,
    table: &'a mut Table,
    queue: &'a mut r::Queue,
    priority: Priority,
    previous: Option<&'a NodeData>,
    node: NodeData,
}

fn images(gpu: &Gpu, material: &Material, mut add: impl FnMut(Source, usize, Texture) -> Result<()>) -> Result<()> {
    fn visit(gpu: &Gpu, value: Uniform, add: &mut impl FnMut(Source, usize, Texture) -> Result<()>) -> Result<()> {
        match value {
            Uniform::Array(values) => {
                for value in values {
                    visit(gpu, value, add)?;
                }
            }
            Uniform::Texture(image) => {
                let Some((bytes, _)) = Textures::bytes(gpu, &image)? else { return Ok(()) };
                let (Texture::Image(p) | Texture::Mipmapped(p, _)) = &image else { unreachable!() };
                add(Source::Image(Arc::as_ptr(p) as usize), bytes, image)?;
            }
            _ => (),
        }
        Ok(())
    }
    for (_, field) in material.fields() {
        visit(gpu, field, &mut add)?;
    }
    Ok(())
}

impl Gather<'_> {
    fn add(
        &mut self,
        source: Source,
        kind: r::Kind,
        bytes: usize,
        make: impl FnOnce(&mut Textures) -> Result<Data>,
    ) -> Result<()> {
        let key = *self.table.aliases.entry(source).or_insert_with(|| {
            self.table.next += 1;
            r::Key { kind, id: self.table.next, part: if let Source::Mesh(_, i) = source { i as u32 } else { 0 } }
        });
        if let Some(job) = self.queue.request(self.priority.request(key, bytes as u64)) {
            let data = match make(self.textures) {
                Ok(data) => data,
                Err(fault) => {
                    self.queue.cancel(job);
                    self.table.aliases.remove(&source);
                    return Err(fault);
                }
            };
            self.table.entries.insert(key, Entry { source, job, data, prepared: false });
        }
        self.node.keys.push(key);
        Ok(())
    }
    fn mesh(&mut self, node: &Node, mesh: &Mesh) -> Result<()> {
        for (i, s) in mesh.surfaces().iter().enumerate() {
            #[cfg(feature = "models")]
            if let Some(source) = mesh.pages() {
                let gpu = self.gpu;
                self.add(Source::Mesh(mesh.key(), i), r::Kind::Page, source.resident(&gpu.device) as usize, |_| {
                    Ok(Data::Pages(Box::new(super::pages::Upload::new(mesh.clone(), gpu)?)))
                })?;
            }
            if !mesh.is_paged() && mesh.bent().is_none() {
                let bytes = 40 * s.positions.len()
                    + 8 * (s.indices.len() + s.lods.iter().map(|l| l.indices.len()).sum::<usize>());
                self.add(Source::Mesh(mesh.key(), i), r::Kind::Mesh, bytes, |_| {
                    Ok(Data::Mesh(mesh.clone(), buffers::Upload::mesh(mesh.clone(), i)))
                })?;
            }
            let mut pass = node.surface_material(mesh, i);
            while let Some(material) = pass {
                if !self.node.inputs.iter().any(|i| i.material.same(material)) {
                    let gpu = self.gpu;
                    let revision = material.revision();
                    let start = self.node.keys.len();
                    images(gpu, material, |source, bytes, image| {
                        self.add(source, r::Kind::Texture, bytes, |textures| {
                            textures.start(gpu, &image)?;
                            Ok(Data::Image(image))
                        })
                    })?;
                    self.node.inputs.push(Input {
                        material: material.clone(),
                        revision,
                        images: start..self.node.keys.len(),
                    });
                }
                pass = material.next_pass.as_deref();
            }
        }
        Ok(())
    }

    fn gather(&mut self, id: NodeId, node: &Node, live_copies: bool) -> Result<()> {
        match &node.content {
            Content::Mesh(mesh) => self.mesh(node, mesh)?,
            Content::MultiMesh(m) => {
                self.mesh(node, &m.mesh)?;
                if !live_copies && !m.active().is_empty() {
                    let bytes = m.active().len() * size_of::<super::Instance>();
                    // Edits to the parent transform, visibility and uniforms leave the
                    // local copy data alone. Keep even a partly written buffer in that case.
                    let old = self.previous.and_then(|node| {
                        node.keys.iter().find_map(|key| {
                            let entry = self.table.entries.get(key)?;
                            let Data::Copies(mesh, rows, _) = &entry.data else { return None };
                            (mesh.same(&m.mesh) && m.active() == rows.as_slice()).then_some(entry.source)
                        })
                    });
                    let source = old.unwrap_or_else(|| match m.active() {
                        [one]
                            if one.color == agentengine_core::Color::WHITE
                                && one.transform == agentengine_core::Transform3D::IDENTITY =>
                        {
                            Source::Local(m.mesh.key(), one.custom.map(f32::to_bits))
                        }
                        _ => Source::Copies(id, self.node.revision),
                    });
                    self.add(source, r::Kind::MultiMesh, bytes, |_| {
                        let items = Arc::new(m.active().to_vec());
                        let upload = buffers::Upload::copies(m.mesh.clone(), items.clone());
                        Ok(Data::Copies(m.mesh.clone(), items, upload))
                    })?;
                }
            }
            Content::Assembly(a) => {
                let mut seen = HashSet::new();
                for part in a.slots().iter().flatten() {
                    if seen.insert(part.mesh.key()) {
                        self.mesh(node, &part.mesh)?;
                    }
                }
                let bytes = a.slots().len() * (size_of::<super::Instance>() + 32);
                let features = self.gpu.features;
                self.add(Source::Assembly(a.identity.0, a.revision()), r::Kind::Assembly, bytes, |_| {
                    Ok(Data::Assembly(Box::new(assembly::Upload::start(a, features))))
                })?;
            }
            _ => (),
        }
        Ok(())
    }
}

fn center(node: &Node) -> [f64; 3] {
    let local = |p: agentengine_core::Vec3| p.to_array().map(f64::from);
    if let Some(b) = node.bounds {
        return local(b.get_center());
    }
    match &node.content {
        Content::Mesh(m) => local(m.bounds().get_center()),
        Content::MultiMesh(m) => m.active().first().map_or([0.; 3], |i| local(i.transform.origin)),
        Content::Assembly(a) => {
            a.slots().iter().flatten().next().map_or([0.; 3], |p| local(p.instance.transform.origin))
        }
        _ => [0.; 3],
    }
}

impl Cells {
    pub fn new(limits: StreamBudget) -> Result<Self> {
        if limits.per_picture < 16 || limits.margin > limits.resident || limits.resident < 16 {
            return Err(Fault::new("Invalid streaming budget")
                .fix("Allow at least a 16-byte block per picture and keep the margin within the resident limit"));
        }
        Ok(Self {
            limits,
            queue: r::Queue::new(limits.resident, limits.margin),
            table: Table::default(),
            nodes: NodeMap::default(),
            names: BTreeMap::new(),
            next: 0,
            valid: false,
            frame: Arc::default(),
            report: StreamReport::default(),
        })
    }

    fn request(
        &mut self,
        gpu: &Gpu,
        textures: &mut Textures,
        scene: &Scene,
        views: &[&View],
        DrawCell { name, door }: &DrawCell,
        (id, node, pose): (NodeId, &Node, Pose),
    ) -> Result<()> {
        let cell = *self.names.entry(name.clone()).or_insert_with(|| {
            self.next += 1;
            self.next
        });
        let revision = scene.revision(id).unwrap_or_default();
        let known = self.nodes.get_mut(&id).filter(|n| n.current(revision));
        let center = known.as_ref().map_or_else(|| center(node), |n| n.center);
        let place = pose.apply(center);
        let distance = views
            .iter()
            .filter(|v| node.layers & v.layers != 0)
            .map(|v| {
                let delta = crate::pose::sub(place, v.camera.origin);
                crate::pose::length(delta).to_bits()
            })
            .min()
            .unwrap_or(u64::MAX);
        let priority = Priority { cell, door: *door, distance };
        if let Some(known) = known {
            known.cell = cell;
            for &key in &known.keys {
                let job = self.queue.request(priority.request(key, 0));
                debug_assert!(job.is_none());
            }
            return Ok(());
        }
        let mut gather = Gather {
            gpu,
            textures,
            table: &mut self.table,
            queue: &mut self.queue,
            priority,
            previous: self.nodes.get(&id),
            node: NodeData { cell, revision, inputs: Vec::new(), keys: Vec::new(), center },
        };
        gather.gather(id, node, scene.live_copies(id))?;
        self.nodes.insert(id, gather.node);
        Ok(())
    }

    fn abandon(&mut self, job: r::Job, textures: &mut Textures) {
        if self.queue.cancel(job) {
            self.table.release(job.key, textures);
            self.nodes.retain(|_, node| !node.keys.contains(&job.key));
        }
    }

    fn collect(&mut self, gpu: &Gpu, textures: &mut Textures, exact: bool) -> Result<()> {
        for entry in self.table.entries.values_mut().filter(|e| !e.prepared) {
            let job = entry.job;
            let result = entry.finish(gpu, textures, exact).and_then(|size| {
                if let Some(bytes) = size {
                    self.queue.ready(job, bytes as u64)?;
                    entry.prepared = true;
                }
                Ok(())
            });
            if let Err(fault) = result {
                self.abandon(job, textures);
                return Err(fault);
            }
        }
        Ok(())
    }

    /// Material edits need not touch the scene. An eye or wind uniform can change
    /// every picture without changing any of the images. Check each edit once.
    fn changed_images(&mut self, gpu: &Gpu) -> HashSet<u64> {
        let mut changed = HashSet::new();
        let mut edited = HashMap::new();
        for node in self.nodes.values_mut() {
            for input in &mut node.inputs {
                let revision = input.material.revision();
                if revision == input.revision {
                    continue;
                }
                let keys = edited.entry((input.material.key(), revision)).or_insert_with(|| {
                    let mut keys = Vec::new();
                    images(gpu, &input.material, |source, _, _| {
                        keys.push(self.table.aliases.get(&source));
                        Ok(())
                    })
                    .ok()?;
                    Some(keys)
                });
                // Let the ordinary traversal report invalid images in scene order.
                if keys
                    .as_ref()
                    .is_some_and(|keys| keys.iter().copied().eq(node.keys[input.images.clone()].iter().map(Some)))
                {
                    input.revision = revision;
                } else {
                    changed.insert(node.cell);
                }
            }
        }
        changed
    }

    /// Collect all cameras first, so a reflection and its main view cannot each spend
    /// the full allowance. Old views waiting for submission pin their complete data.
    pub fn picture(
        &mut self,
        gpu: &Gpu,
        (pages, textures): (&mut Pages, &mut Textures),
        scene: &Scene,
        (views, window): (&[&View], [u32; 2]),
        exact: bool,
        pins: impl Iterator<Item = r::Key>,
    ) -> Result<()> {
        self.queue.begin_picture(self.limits.per_picture);
        for key in pins {
            self.queue.pin(key);
        }
        let layers = views.iter().fold(0, |mask, v| mask | v.layers);
        let stamp = scene.stamp();
        let old = &self.frame;
        let (layout, same) = if (old.stamp, old.layers) == (stamp, layers) {
            (old.layout.clone(), true)
        } else {
            let topology = (old.stamp.0, old.stamp.1, old.layers) == (stamp.0, stamp.1, layers);
            let (layout, same) = layout::Layout::new(scene, layers, topology.then_some(&old.layout));
            (Arc::new(layout), same)
        };
        let images = self.changed_images(gpu);
        let mut frame = Frame { stamp, layers, layout, ..Frame::default() };
        let mut renew = Vec::new();
        let mut keep = HashSet::new();
        let old = &self.frame;
        let unchanged = self.valid && same && images.is_empty() && old.waiting.is_empty();
        if !unchanged {
            for (name, members) in &frame.layout.groups.cells {
                if self.valid
                    && !old.waiting.contains(name)
                    && let Some(&cell) = self.names.get(name)
                    && !images.contains(&cell)
                    && (same || frame.layout.same(&old.layout, name, members))
                {
                    keep.insert(cell);
                } else {
                    renew.extend_from_slice(members);
                }
            }
        }
        let reuse = unchanged || (self.valid && renew.is_empty() && keep.len() == self.names.len());
        if reuse {
            self.queue.keep_resident();
            frame.rows = old.rows.clone();
            frame.assemblies = old.assemblies.clone();
            frame.keys = old.keys.clone();
        } else {
            // A failed wait or copy can change claims without publishing a
            // picture. Never use a partly renewed table for the next attempt.
            self.valid = false;
            if let Err(fault) = self.upload(gpu, pages, textures, scene, views, exact, &mut frame, renew, keep) {
                self.nodes.clear();
                return Err(fault);
            }
        }
        // Pins alone leave the totals unchanged once the last upload has
        // dropped out of the per-picture counts.
        if !reuse || self.report.all.uploaded != 0 {
            self.report = self.totals(frame.pending);
        } else {
            self.report.lists = 0;
            self.report.list_total = 0;
            self.report.rows = 0;
            self.report.list_time = std::time::Duration::ZERO;
            self.report.reused = 0;
            self.report.coverage.clear();
        }
        if let Some(blocks) = &scene.distant {
            let coverage = crate::distance::select(blocks, views, window, &frame.waiting, &mut frame.hidden);
            for name in self.names.keys() {
                if !frame.hidden.contains(name) && !frame.waiting.contains(name) {
                    let pixels = coverage.get(name).map_or(16, |m| m.count_ones());
                    if pixels != 16 {
                        frame.fading.insert(name.clone());
                    }
                    self.report.coverage.insert(name.clone(), pixels);
                }
            }
            for (name, mask) in coverage {
                if let Some(members) = frame.layout.groups.cells.get(&name) {
                    for &i in members {
                        frame.coverage.insert(frame.layout.members[i].id, mask);
                    }
                }
            }
        }
        self.valid = true;
        self.frame = Arc::new(frame);
        Ok(())
    }

    fn upload(
        &mut self,
        gpu: &Gpu,
        pages: &mut Pages,
        textures: &mut Textures,
        scene: &Scene,
        views: &[&View],
        exact: bool,
        frame: &mut Frame,
        mut renew: Vec<usize>,
        keep: HashSet<u64>,
    ) -> Result<()> {
        // Cell names give the draw order, but the queue breaks priority
        // ties by first request in the scene, across all cameras.
        renew.sort_unstable();
        let mut seen = NodeSet::default();
        for &i in &renew {
            let member = &frame.layout.members[i];
            let id = member.id;
            seen.insert(id);
            let owner = scene.cell(id).expect("member of a draw cell");
            self.request(gpu, textures, scene, views, owner, (id, &scene[id], member.pose))?;
        }
        // Every owner has a name until here. Only a few of them change, so look for those.
        let mut changed: Vec<_> = self.names.values().copied().filter(|cell| !keep.contains(cell)).collect();
        changed.sort_unstable();
        let kept = |cell: u64| changed.binary_search(&cell).is_err();
        let mut gone = Vec::new();
        self.nodes.retain(|id, node| {
            let stays = kept(node.cell) || seen.contains(id);
            if !stays {
                gone.push(*id);
            }
            stays
        });
        self.names.retain(|name, _| frame.layout.groups.cells.contains_key(name));
        for job in self.queue.retire_except(kept) {
            self.table.release(job.key, textures);
        }
        self.collect(gpu, textures, exact)?;
        let mut failed = None;
        let upload = super::super::device::timing::Phase::Upload.start();
        let progress = self.queue.copy::<Fault>(exact, |action| {
            let job = match action {
                r::Action::Upload { job, .. } => Some(job),
                r::Action::Evict(_) => None,
            };
            self.table.copy(gpu, pages, textures, action, exact).inspect_err(|_| failed = job)
        });
        drop(upload);
        if let Some(job) = failed {
            self.abandon(job, textures);
        }
        let progress = progress?;
        if let Some(fault) = progress.blocked
            && progress.uploaded == 0
        {
            return Err(fault.into());
        }
        frame.pending = progress.pending;
        if progress.pending > 0 {
            let pending: HashSet<_> = self.queue.waiting().collect();
            frame.waiting.extend(self.names.iter().filter(|&(_, id)| pending.contains(id)).map(|(n, _)| n.clone()));
        }
        frame.keys = Arc::new(self.queue.claimed().collect());
        // After a failure no cell is kept, and nobody knows whose rows are left.
        let mut rows = if keep.is_empty() { NodeMap::default() } else { (*self.frame.rows).clone() };
        for id in gone.iter().chain(&seen) {
            rows.remove(id);
        }
        debug_assert!(rows.keys().all(|id| self.nodes.get(id).is_some_and(|node| keep.contains(&node.cell))));
        let mut assemblies = Vec::new();
        for &id in &seen {
            for &key in &self.nodes[&id].keys {
                if key.kind == r::Kind::Assembly {
                    assemblies.push((id, key));
                } else if key.kind == r::Kind::MultiMesh
                    && let Data::Copies(_, items, upload) = &self.table.entries[&key].data
                    && let Some(group) = &upload.rows
                {
                    rows.insert(id, (items.clone(), group.clone()));
                }
            }
        }
        assemblies.extend(
            self.frame
                .assemblies
                .iter()
                .copied()
                .filter(|(id, _)| self.nodes.get(id).is_some_and(|node| keep.contains(&node.cell))),
        );
        frame.rows = Arc::new(rows);
        frame.assemblies = Arc::new(assemblies);
        Ok(())
    }

    fn totals(&self, pending: usize) -> StreamReport {
        let totals = self.queue.totals();
        let mut report = StreamReport { all: totals.all, by_kind: totals.by_kind, pending, ..StreamReport::default() };
        report.cached = totals.by_cell.get(&None).copied().unwrap_or_default();
        let bytes = |(name, &cell): (&Arc<str>, _)| Some((name.clone(), *totals.by_cell.get(&Some(cell))?));
        report.by_cell = self.names.iter().filter_map(bytes).collect();
        report
    }

    pub fn retained(&self, frame: &Frame) -> bool {
        frame.keys.iter().all(|key| self.table.entries.contains_key(key))
    }

    /// An untagged copy can share a mesh or an image with a cell. Check the
    /// allocations it would use, even if the two materials have different handles.
    pub fn waiting_for(&self, gpu: &Gpu, batch: &Batch) -> Result<bool> {
        let pending = |source| self.table.aliases.get(&source).is_some_and(|key| self.queue.pending(key));
        for mesh in &batch.meshes {
            if (0..mesh.surfaces().len()).any(|i| pending(Source::Mesh(mesh.key(), i))) {
                return Ok(true);
            }
        }
        for material in &batch.materials {
            let mut waiting = false;
            images(gpu, material, |source, _, _| {
                waiting |= pending(source);
                Ok(())
            })?;
            if waiting {
                return Ok(true);
            }
        }
        Ok(batch.instances.iter().any(|object| {
            object.multimesh.is_some()
                && self.nodes.get(&object.id).is_some_and(|node| node.keys.iter().any(|key| self.queue.pending(key)))
        }))
    }

    pub fn adopt(&self, scene: &Scene, banks: &mut assembly::Assemblies) -> Result<()> {
        for &(id, key) in &*self.frame.assemblies {
            if !self.frame.waiting_for(scene, id)
                && let Data::Assembly(upload) = &self.table.entries[&key].data
            {
                banks.adopt(id, upload)?;
            }
        }
        Ok(())
    }
}
