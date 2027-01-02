use crate::{LampShadow, Light, Material, Mesh, Pose};
use agentengine_core::{Aabb, Color, Fault, Result, Transform3D};
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
    ops::{Index, IndexMut},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    pub transform: Transform3D,
    pub color: Color,
    pub custom: [f32; 4],
}
impl Default for Instance {
    fn default() -> Self {
        Self { transform: Transform3D::IDENTITY, color: Color::WHITE, custom: [0.; 4] }
    }
}
#[derive(Clone, Debug)]
pub struct MultiMesh {
    pub mesh: Mesh,
    pub instances: Vec<Instance>,
    pub visible: Option<usize>,
}
impl MultiMesh {
    pub fn new(mesh: Mesh, instances: Vec<Instance>) -> Self {
        Self { mesh, instances, visible: None }
    }
    pub fn active(&self) -> &[Instance] {
        &self.instances[..self.visible.unwrap_or(usize::MAX).min(self.instances.len())]
    }
}
#[derive(Clone, Debug)]
pub struct Part {
    pub mesh: Mesh,
    pub instance: Instance,
}
#[derive(Debug)]
pub(crate) struct Identity(pub u64);
impl Default for Identity {
    fn default() -> Self {
        Self(Assembly::generation())
    }
}
#[derive(Debug, Default)]
pub struct Assembly {
    pub(crate) identity: Identity,
    parts: Vec<Option<Part>>,
    changes: Vec<(u64, usize)>,
    revision: u64,
    pub(crate) generation: u64,
}
impl Assembly {
    pub const MAX: usize = 200_000;
    pub fn new(parts: Vec<Part>) -> Result<Self> {
        if parts.len() > Self::MAX {
            return Err(Fault::new("Assembly exceeds 200,000 slots"));
        }
        Ok(Self { parts: parts.into_iter().map(Some).collect(), generation: Self::generation(), ..Self::default() })
    }
    fn generation() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
    pub fn slots(&self) -> &[Option<Part>] {
        &self.parts
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Replace, append at len, or vacate a stable slot.
    pub fn set(&mut self, slot: usize, part: Option<Part>) -> Result<()> {
        if slot >= Self::MAX || slot > self.parts.len() || (slot == self.parts.len() && part.is_none()) {
            return Err(Fault::new("Invalid assembly slot"));
        }
        // Changing just a lamp or paint value leaves geometry, bounds,
        // membership and draw order intact.
        let appearance = self
            .parts
            .get(slot)
            .and_then(Option::as_ref)
            .zip(part.as_ref())
            .is_some_and(|(a, b)| a.mesh.same(&b.mesh) && a.instance.transform == b.instance.transform);
        if slot == self.parts.len() {
            self.parts.push(part)
        } else {
            self.parts[slot] = part
        }
        if !appearance {
            self.generation = Self::generation();
        }
        self.revision += 1;
        if self.changes.len() >= Self::MAX {
            // A camera cut can edit thousands of slots in one frame. Keep
            // an overlapping tail for every view that drew the previous tick.
            self.changes.drain(..Self::MAX / 2);
        }
        self.changes.push((self.revision, slot));
        Ok(())
    }
    /// Vacate many slots at once. The renderer then takes the rest as a new assembly, which
    /// costs less than thousands of single edits.
    pub fn vacate(&mut self, gone: &[bool]) {
        let mut parts = std::mem::take(&mut self.parts);
        for (part, _) in parts.iter_mut().zip(gone).filter(|(_, gone)| **gone) {
            *part = None;
        }
        *self = Self { parts, generation: Self::generation(), ..Self::default() };
    }
    /// None requests a fresh upload if the renderer fell behind the retained edits.
    pub fn changes_since(&self, revision: u64) -> Option<&[(u64, usize)]> {
        let count = usize::try_from(self.revision.checked_sub(revision)?).ok()?;
        Some(&self.changes[self.changes.len().checked_sub(count)?..])
    }
}

#[derive(Debug, Default)]
pub enum Content {
    #[default]
    Group,
    Mesh(Mesh),
    MultiMesh(MultiMesh),
    Assembly(Assembly),
    Light(Light),
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shadow {
    Off,
    #[default]
    On,
    DoubleSided,
    Only,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Visibility {
    pub begin: f64,
    pub end: f64,
    pub begin_margin: f64,
    pub end_margin: f64,
}
impl Visibility {
    /// Never drawn, but the mesh gets ready. A node with this range costs no draw list.
    pub const NEVER: Self = Self { begin: 1e12, end: 0., begin_margin: 0., end_margin: 0. };
}
#[derive(Debug)]
pub struct Node {
    pub transform: Transform3D,
    pub visible: bool,
    pub layers: u32,
    pub shadow: Shadow,
    /// Of a `Light`: whether it casts shadows, and how they look. Any number of lamps can.
    pub casts: Option<LampShadow>,
    /// Godot turns the normals of copies by their plain matrix, and those of a node by the
    /// inverse transpose. Set this where the copies stand for nodes of Godot.
    pub upright_normals: bool,
    pub priority: i32,
    pub range: Option<Visibility>,
    pub bounds: Option<Aabb>,
    pub extra_cull_margin: f64,
    pub sorting_offset: f64,
    pub lod_bias: f64,
    pub material_override: Option<Material>,
    pub surface_overrides: Vec<Option<Material>>,
    pub content: Content,
}
impl Default for Node {
    fn default() -> Self {
        Self {
            transform: Transform3D::IDENTITY,
            visible: true,
            layers: 1,
            shadow: Shadow::On,
            casts: None,
            upright_normals: false,
            priority: 0,
            range: None,
            bounds: None,
            extra_cull_margin: 0.,
            sorting_offset: 0.,
            lod_bias: 1.,
            material_override: None,
            surface_overrides: vec![],
            content: Content::Group,
        }
    }
}
impl Node {
    pub fn at(mut self, transform: Transform3D) -> Self {
        self.transform = transform;
        self
    }
    /// Give a lamp shadows: `Node::from(Light { range: 8., ..Default::default() }).casts(LampShadow::default())`.
    pub fn casts(mut self, shadow: LampShadow) -> Self {
        self.casts = Some(shadow);
        self
    }
    pub(crate) fn plain_normals(&self) -> bool {
        !self.upright_normals && matches!(self.content, Content::MultiMesh(_) | Content::Assembly(_))
    }
    pub fn material(mut self, m: Material) -> Self {
        self.material_override = Some(m);
        self
    }
    pub fn surface_material<'a>(&'a self, mesh: &'a Mesh, index: usize) -> Option<&'a Material> {
        self.material_override
            .as_ref()
            .or_else(|| self.surface_overrides.get(index)?.as_ref())
            .or_else(|| mesh.surfaces().get(index)?.material.as_ref())
    }
}
macro_rules! node_from {
    ($($kind:ident),*)=>{$(impl From<$kind> for Node {
        fn from(value:$kind)->Self{Self{content:Content::$kind(value),..Self::default()}}
    })*}
}
node_from!(Mesh, MultiMesh, Assembly, Light);

/// Unique even across scenes and removal followed by reuse of the same slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId {
    index: usize,
    serial: u64,
}
/// Both numbers of a [`NodeId`] are counters of the scene, so one multiplication spreads them. A large map looks up every
/// node a few times for a new list.
#[derive(Clone, Copy, Default)]
pub(crate) struct ById(u64);
impl Hasher for ById {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(b.into()));
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}
pub(crate) type NodeMap<T> = HashMap<NodeId, T, BuildHasherDefault<ById>>;
pub(crate) type NodeSet = HashSet<NodeId, BuildHasherDefault<ById>>;

/// Nodes that enter and leave together. A place behind a door takes priority over open ground.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawCell {
    pub name: std::sync::Arc<str>,
    pub door: bool,
}

/// Enclosed spaces and the only ways of seeing through their walls.
/// The keys identify the nodes that are inside each room. Shells stay outside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rooms {
    pub boxes: Vec<crate::RoomBox>,
    pub openings: Vec<crate::Opening>,
    pub members: std::collections::HashMap<NodeId, usize>,
    /// The exact, opaque walls must all be on screen before a room can hide its contents.
    pub walls: Vec<(usize, std::sync::Arc<str>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockerBox {
    pub pose: crate::Pose,
    /// Full extents about the pose's origin.
    pub size: [f64; 3],
    /// True for a box inside a larger solid, false for a box drawn as is.
    pub inset: bool,
}

/// Shapes known to lie inside the opaque parts drawn by their owning nodes.
/// Use world space with the same origin as the scene. Keep a shape only
/// while its entire surface is present and opaque.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Blockers {
    /// One solid box per copy. A mesh with an inset box must stay entirely beyond the near plane.
    pub boxes: std::collections::HashMap<NodeId, Vec<BlockerBox>>,
    /// Grid patches with opaque top surfaces spanning their complete XZ
    /// rectangles. Their bounds must include every height at every level.
    pub ground: std::collections::HashSet<NodeId>,
}

struct Entry {
    revision: u64,
    id: NodeId,
    node: Node,
    reflected: bool,
    probe_mover: bool,
    live_copies: bool,
    lamp_mask: Option<u32>,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
}
#[derive(Default)]
pub struct Scene {
    pub(crate) identity: std::sync::Arc<Identity>,
    nodes: Vec<Option<Entry>>,
    free: Vec<usize>,
    roots: Vec<NodeId>,
    pub(crate) standby: Option<NodeId>,
    cells: Option<NodeMap<DrawCell>>,
    probe_owners: Option<NodeMap<NodeId>>,
    pub(crate) distant: Option<std::sync::Arc<[crate::DistantBlock]>>,
    pub(crate) rooms: Option<std::sync::Arc<Rooms>>,
    pub(crate) blockers: Option<std::sync::Arc<Blockers>>,
    revision: u64,
    topology: u64,
    /// Solid nodes that are drawn once more among what blends, at this priority. They cover what was painted on the
    /// scene before them, such as a decal on the ground that they stand on.
    pub again: Vec<(NodeId, i32)>,
}
impl Scene {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.nodes.len() - self.free.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Remove every node while keeping the scene and its render targets.
    /// All node handles expire, as if each root had been removed.
    pub fn clear(&mut self) {
        self.changed();
        self.nodes.clear();
        self.free.clear();
        self.roots.clear();
        self.standby = None;
        self.cells = None;
        self.probe_owners = None;
        self.distant = None;
        self.rooms = None;
        self.blockers = None;
        self.again.clear();
    }
    fn entry(&self, id: NodeId) -> Option<&Entry> {
        self.nodes.get(id.index)?.as_ref().filter(|n| n.id == id)
    }
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        Some(&self.entry(id)?.node)
    }
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let e = self.nodes.get_mut(id.index)?.as_mut().filter(|n| n.id == id)?;
        self.revision += 1;
        e.revision = self.revision;
        Some(&mut e.node)
    }
    pub fn revision(&self, id: NodeId) -> Option<u64> {
        self.entry(id).map(|e| e.revision)
    }
    /// Whether a live mirror draws this node. This leaves lights, shadows and ordinary views alone.
    /// A child keeps its own choice.
    pub fn set_reflected(&mut self, id: NodeId, reflected: bool) {
        if let Some(e) = self.nodes.get_mut(id.index).and_then(Option::as_mut)
            && e.id == id
            && e.reflected != reflected
        {
            e.reflected = reflected;
            self.revision += 1;
            e.revision = self.revision;
        }
    }
    /// Include this node on its probe layers only for live ray lighting.
    /// It never enters a stored bake. Children keep their own choice.
    pub fn set_probe_mover(&mut self, id: NodeId, moving: bool) {
        if let Some(e) = self.nodes.get_mut(id.index).and_then(Option::as_mut)
            && e.id == id
            && e.probe_mover != moving
        {
            e.probe_mover = moving;
            self.revision += 1;
            e.revision = self.revision;
        }
    }
    /// Draw the copies of this MultiMesh from each view's editable rows.
    /// The cell still streams the mesh and images. Changing the number of
    /// live copies writes the whole group outside the cell upload budget.
    pub fn set_live_copies(&mut self, id: NodeId, live: bool) {
        if let Some(e) = self.nodes.get_mut(id.index).and_then(Option::as_mut)
            && e.id == id
            && e.live_copies != live
        {
            e.live_copies = live;
            self.revision += 1;
            e.revision = self.revision;
        }
    }
    pub(crate) fn live_copies(&self, id: NodeId) -> bool {
        self.entry(id).is_some_and(|e| e.live_copies)
    }
    /// Whether this node is left out of the stored bake.
    pub fn probe_mover(&self, id: NodeId) -> bool {
        self.entry(id).is_some_and(|e| e.probe_mover)
    }
    /// Keep a probe-only copy with the camera node it represents during cell uploads.
    /// A removed owner stays absent until its copy is removed or explicitly rebound.
    pub fn set_probe_owner(&mut self, id: NodeId, owner: Option<NodeId>) {
        if self.entry(id).is_none() || self.probe_owner(id) == owner {
            return;
        }
        if let Some(owner) = owner {
            self.probe_owners.get_or_insert_with(Default::default).insert(id, owner);
        } else if let Some(owners) = &mut self.probe_owners {
            owners.remove(&id);
        }
        self.revision += 1;
    }
    /// The camera node this probe-only copy follows, if any.
    pub fn probe_owner(&self, id: NodeId) -> Option<NodeId> {
        self.probe_owners.as_ref()?.get(&id).copied()
    }
    /// Which local lamps can light this surface, or which surfaces a lamp can light.
    /// The two masks must share a bit. None uses the node's visibility layers as before.
    /// This affects direct local lighting only. A child keeps its own mask.
    pub fn set_lamp_mask(&mut self, id: NodeId, mask: Option<u32>) {
        if let Some(e) = self.nodes.get_mut(id.index).and_then(Option::as_mut)
            && e.id == id
            && e.lamp_mask != mask
        {
            e.lamp_mask = mask;
            self.revision += 1;
            e.revision = self.revision;
        }
    }
    pub(crate) fn lamp_mask(&self, id: NodeId) -> u32 {
        self.entry(id).map_or(0, |e| e.lamp_mask.unwrap_or(e.node.layers))
    }
    pub(crate) fn reflected(&self, id: NodeId) -> bool {
        self.entry(id).is_some_and(|e| e.reflected)
    }
    pub(crate) fn stamp(&self) -> (u64, u64, u64) {
        (self.identity.0, self.topology, self.revision)
    }
    fn changed(&mut self) {
        self.topology += 1;
        self.revision += 1;
    }
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.entry(id)?.parent
    }
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }
    /// Put these roots first, in the order given. Omitted roots keep their relative order.
    /// Reordering does not discard a node's resources or invalidate its handle.
    pub fn first(&mut self, roots: &[NodeId]) -> Result<()> {
        if self.roots.starts_with(roots) {
            return Ok(());
        }
        let mut selected = std::collections::HashSet::with_capacity(roots.len());
        if roots.iter().any(|&id| !selected.insert(id) || self.entry(id).is_none_or(|e| e.parent.is_some())) {
            return Err(Fault::new("Invalid scene order").fix("List each live root at most once"));
        }
        self.roots.retain(|id| !selected.contains(id));
        self.roots.splice(..0, roots.iter().copied());
        self.changed();
        Ok(())
    }
    /// Order these roots in their existing slots. Other roots stay in place.
    pub fn order(&mut self, roots: &[NodeId]) -> Result<()> {
        let selected = roots.iter().copied().collect::<std::collections::HashSet<_>>();
        let slots = self.roots.iter().enumerate().filter_map(|(i, id)| selected.contains(id).then_some(i));
        let slots: Vec<_> = slots.collect();
        if slots.len() != roots.len() {
            return Err(Fault::new("Invalid scene order").fix("List each live root at most once"));
        }
        if slots.iter().map(|&index| self.roots[index]).ne(roots.iter().copied()) {
            for (index, &root) in slots.into_iter().zip(roots) {
                self.roots[index] = root;
            }
            self.changed();
        }
        Ok(())
    }
    /// Replace the current room and door state. The geometry, upload lists and
    /// shadow casters are unchanged when a door opens.
    pub fn set_rooms(&mut self, rooms: Option<Rooms>) {
        let rooms = rooms.filter(|r| !r.members.is_empty());
        if self.rooms.as_deref() != rooms.as_ref() {
            self.rooms = rooms.map(std::sync::Arc::new);
            self.revision += 1;
        }
    }
    /// Replace the current opaque blockers without rebuilding the draw lists.
    pub fn set_blockers(&mut self, blockers: Option<Blockers>) {
        let blockers = blockers.filter(|b| !b.boxes.is_empty() || !b.ground.is_empty());
        if self.blockers.as_deref() != blockers.as_ref() {
            self.blockers = blockers.map(std::sync::Arc::new);
            self.revision += 1;
        }
    }
    /// Group this node's resources with the other members of a cell. A child has its own owner.
    pub fn set_cell(&mut self, id: NodeId, cell: Option<DrawCell>) {
        if self.cell(id) == cell.as_ref() || self.entry(id).is_none() {
            return;
        }
        if let Some(cell) = cell {
            self.cells.get_or_insert_with(Default::default).insert(id, cell);
        } else {
            self.drop_cell(id);
        }
        self.changed();
    }
    pub fn cell(&self, id: NodeId) -> Option<&DrawCell> {
        self.cells.as_ref()?.get(&id)
    }
    pub fn has_cells(&self) -> bool {
        self.cells.is_some()
    }
    /// The far and near names refer to the same groups as [Scene::set_cell].
    /// Install new groups when the file changes or a live cell comes or goes.
    pub fn set_distant(&mut self, blocks: Vec<crate::DistantBlock>) {
        if self.distant.as_deref().unwrap_or_default() != blocks {
            self.distant = (!blocks.is_empty()).then(|| blocks.into());
            self.changed();
        }
    }
    fn drop_cell(&mut self, id: NodeId) {
        if let Some(cells) = &mut self.cells {
            cells.remove(&id);
            if cells.is_empty() {
                self.cells = None;
            }
        }
    }
    /// Stream the entire visible subtree of a hidden group without drawing it.
    /// The next landing uses the same bounded queue as the visible scene.
    pub fn standby(&mut self, group: Option<NodeId>) {
        if self.standby != group {
            self.standby = group;
            self.changed();
        }
    }
    pub fn on_standby(&self) -> Option<NodeId> {
        self.standby
    }
    /// Walk the same set for warming and for the decision to switch. Only
    /// the root's visibility is ignored. Sleeping sheets become visible at
    /// handover and views can change layers at the same time.
    pub(crate) fn standby_meshes(&self, mut visit: impl FnMut(NodeId, &Mesh)) {
        let Some(root) = self.standby else { return };
        let mut stack = vec![root];
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = stack.pop() {
            let Some(node) = self.get(id) else { continue };
            if id != root && !node.visible {
                continue;
            }
            let mut take = |mesh: &Mesh| {
                if seen.insert(mesh.key()) {
                    visit(id, mesh)
                }
            };
            match &node.content {
                Content::Mesh(m) => take(m),
                Content::MultiMesh(m) => take(&m.mesh),
                Content::Assembly(a) => {
                    for part in a.slots().iter().flatten() {
                        take(&part.mesh)
                    }
                }
                _ => (),
            }
            stack.extend(self.children(id).iter().rev().copied());
        }
    }
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.entry(id).map_or(&[], |e| &e.children)
    }
    fn siblings(&mut self, parent: Option<NodeId>) -> &mut Vec<NodeId> {
        match parent {
            None => &mut self.roots,
            Some(p) => &mut self.nodes[p.index].as_mut().expect("live parent").children,
        }
    }
    fn insert(&mut self, parent: Option<NodeId>, node: Node) -> NodeId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let index = self.free.pop().unwrap_or_else(|| {
            self.nodes.push(None);
            self.nodes.len() - 1
        });
        let id = NodeId { index, serial: NEXT.fetch_add(1, Ordering::Relaxed) };
        self.changed();
        self.nodes[index] = Some(Entry {
            revision: self.revision,
            id,
            parent,
            node,
            reflected: true,
            probe_mover: false,
            live_copies: false,
            lamp_mask: None,
            children: Vec::new(),
        });
        self.siblings(parent).push(id);
        id
    }
    pub fn add(&mut self, node: impl Into<Node>) -> NodeId {
        self.insert(None, node.into())
    }
    pub fn child(&mut self, parent: NodeId, node: impl Into<Node>) -> Result<NodeId> {
        self.entry(parent).ok_or_else(|| Fault::new("Missing parent"))?;
        Ok(self.insert(Some(parent), node.into()))
    }
    pub fn reparent(&mut self, id: NodeId, parent: Option<NodeId>) -> Result<()> {
        let old = self.entry(id).ok_or_else(|| Fault::new("Missing node"))?.parent;
        if old == parent {
            return Ok(());
        }
        let mut cursor = parent;
        while let Some(p) = cursor {
            if p == id {
                return Err(Fault::new("Scene cycle"));
            }
            cursor = self.entry(p).ok_or_else(|| Fault::new("Missing parent"))?.parent;
        }
        self.changed();
        self.siblings(old).retain(|&n| n != id);
        self.siblings(parent).push(id);
        self.nodes[id.index].as_mut().expect("checked node").parent = parent;
        Ok(())
    }
    pub fn remove(&mut self, id: NodeId) -> bool {
        let Some(e) = self.entry(id) else { return false };
        let parent = e.parent;
        self.changed();
        self.siblings(parent).retain(|&n| n != id);
        let mut todo = vec![id];
        while let Some(n) = todo.pop() {
            self.drop_cell(n);
            if let Some(owners) = &mut self.probe_owners {
                owners.remove(&n);
            }
            if self.standby == Some(n) {
                self.standby = None;
            }
            let removed = self.nodes[n.index].take().expect("live child");
            todo.extend(removed.children);
            self.free.push(n.index);
        }
        true
    }
    /// Product in f64. Hidden and out-of-layer nodes still have a pose.
    pub fn world(&self, id: NodeId) -> Option<Pose> {
        let e = self.entry(id)?;
        let mut pose = Pose::from(e.node.transform);
        let mut parent = e.parent;
        while let Some(p) = parent {
            let e = self.entry(p)?;
            pose = Pose::from(e.node.transform).mul(&pose);
            parent = e.parent;
        }
        Some(pose)
    }
    /// Depth first in insertion order. Children inherit visibility, not layers.
    pub fn visit(&self, layers: u32, mut f: impl FnMut(NodeId, &Node, Pose)) {
        let mut stack = Vec::new();
        for &root in &self.roots {
            stack.push((root, Pose::default()));
            while let Some((id, parent)) = stack.pop() {
                let e = self.nodes[id.index].as_ref().expect("live tree");
                if !e.node.visible {
                    continue;
                }
                let pose = parent.mul(&Pose::from(e.node.transform));
                if e.node.layers & layers != 0 {
                    f(id, &e.node, pose)
                }
                stack.extend(e.children.iter().rev().map(|&c| (c, pose)));
            }
        }
    }
}
impl Index<NodeId> for Scene {
    type Output = Node;
    fn index(&self, id: NodeId) -> &Node {
        self.get(id).expect("stale scene node")
    }
}
impl IndexMut<NodeId> for Scene {
    fn index_mut(&mut self, id: NodeId) -> &mut Node {
        self.get_mut(id).expect("stale scene node")
    }
}
