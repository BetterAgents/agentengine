//! Snapshot of the visible resources and their slots for a draw list.
mod lists;
use super::{probes::Input, world::Stream};
use crate::{Content, Environment, Instance, LampShadow, Light, Material, Mesh, NodeId, Pose, Scene, Shadow, View};
pub(super) use lists::{Lists, NEVER, Use};
use std::{
    cell::OnceCell,
    collections::HashMap,
    sync::{Arc, OnceLock},
};
pub(super) fn mesh_bounds(mesh: &Mesh) -> [f64; 6] {
    local_box(mesh.bounds())
}
fn local_box(b: agentengine_core::Aabb) -> [f64; 6] {
    let mut base = [0.; 6];
    base[..3].copy_from_slice(&b.position.to_array().map(f64::from));
    base[3..].copy_from_slice(&b.size.to_array().map(f64::from));
    base
}

/// Local bounds of the active copies before applying the node transform.
pub(super) fn multimesh_bounds(mesh: &Mesh, items: &[Instance]) -> [f64; 6] {
    let mut base = mesh_bounds(mesh);
    if items.is_empty() {
        return base;
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for item in items {
        let bounds = crate::pose::Bounds::new(&item.transform.into(), &base, 0.);
        for axis in 0..3 {
            lo[axis] = lo[axis].min(bounds.min[axis]);
            hi[axis] = hi[axis].max(bounds.max[axis]);
        }
    }
    base[..3].copy_from_slice(&lo);
    base[3..].copy_from_slice(&crate::pose::sub(hi, lo));
    base
}
/// From where to where a node is drawn, and the margins of both ends.
fn range(node: &crate::Node) -> ([f64; 2], [f64; 2]) {
    let r = node.range.unwrap_or_default();
    ([r.begin, if r.end > 0. { r.end } else { f64::INFINITY }], [r.begin_margin, r.end_margin])
}
/// How far its materials move a point of the mesh.
fn reach(node: &crate::Node, mesh: &Mesh) -> f64 {
    let all = (0..mesh.surfaces().len()).filter_map(|i| node.surface_material(mesh, i));
    all.fold(0., |most, material| material.reach.max(most)).into()
}
/// Whether a node only waits to be shown. Its mesh is made ready, but no list needs it.
pub fn asleep(node: &crate::Node) -> bool {
    node.range.is_some_and(|r| r.begin >= crate::Visibility::NEVER.begin)
}
#[derive(Clone)]
pub struct Object {
    pub id: NodeId,
    pub pose: Pose,
    pub mesh: usize,
    pub assembly: bool,
    pub slots: Option<std::sync::Arc<Vec<u32>>>,
    pub pass: usize,
    pub edited: u64,
    /// Rows allocated to this group when the dense draw list was made.
    room: usize,
    pub generation: u64,
    pub bounds_override: Option<agentengine_core::Aabb>,
    pub multimesh: Option<Arc<Vec<Instance>>>,
    pub live_copies: bool,
    /// The copies as the card takes them, for as long as they stay as they are.
    pub(super) rows: OnceLock<Arc<super::world::Rows>>,
    /// How much the copies stretch their mesh, for as long.
    pub(super) stretches: OnceLock<Arc<super::world::sun::Stretches>>,
    /// Copies that changed and are not on the card yet.
    pub changed: Vec<std::ops::Range<usize>>,
    /// Draws an older mesh until the node's own is ready.
    pub waiting: bool,
    pub materials: Vec<Option<usize>>,
    pub aabb: [f64; 6],
    pub layers: u32,
    pub lamp_mask: u32,
    pub cast_shadow: Shadow,
    pub plain_normals: bool,
    pub sorting_offset: f64,
    pub extra_cull_margin: f64,
    pub lod_bias: f64,
    pub priority: i32,
    pub range: [f64; 2],
    pub margins: [f64; 2],
}
/// A visible lamp.
#[derive(Clone, Copy)]
pub struct Lamp {
    pub id: NodeId,
    pub pose: Pose,
    pub layers: u32,
    pub light: Light,
    /// What `Node::casts` says.
    pub casts: Option<LampShadow>,
}
impl Lamp {
    fn new(scene: &Scene, id: NodeId, node: &crate::Node, pose: Pose, light: &Light) -> Self {
        Self { id, pose, layers: scene.lamp_mask(id), light: *light, casts: node.casts }
    }
    /// The shadow it asks for in either way.
    pub fn shadow(&self) -> Option<LampShadow> {
        self.casts.or_else(|| self.light.spot.is_some_and(|s| s.shadow).then(LampShadow::default))
    }
}
fn visit(input: Input<'_>, layers: u32, stream: &Stream, mut see: impl FnMut(NodeId, &crate::Node, Pose, usize)) {
    if let Some(frame) = &stream.cells {
        frame.visit(input.scene, layers, see);
    } else {
        input.visit(layers, |id, node, pose| see(id, node, pose, 0));
    }
}

#[derive(Clone, Default)]
pub struct Batch {
    pub rooms: Option<Arc<crate::Rooms>>,
    pub blockers: Option<Arc<crate::Blockers>>,
    pub panels: super::probes::Panels,
    pub probe_input: Option<Arc<super::probes::Visible>>,
    pub lists: Option<Box<Lists>>,
    pub cells: Option<Arc<super::world::cells::Frame>>,
    pub assemblies: super::world::assembly::Assemblies,
    pub origin: [f64; 3],
    pub meshes: Vec<Mesh>,
    pub instances: Vec<Object>,
    pub materials: Vec<Material>,
    pub lamps: Vec<Lamp>,
    pub sky: Option<usize>,
    pub post: Option<usize>,
    pub environment: Environment,
    /// For light that is kept for other pictures, so that what a page shows only now is not in it.
    pub kept: bool,
}
impl Batch {
    pub fn new(
        scene: &Scene,
        view: &View,
        stream: &Stream,
        assemblies: super::world::assembly::Assemblies,
        previous: Option<&Self>,
    ) -> Self {
        Self::collect(Input::plain(scene), view, stream, assemblies, previous)
    }

    pub(super) fn collect(
        input: Input<'_>,
        view: &View,
        stream: &Stream,
        assemblies: super::world::assembly::Assemblies,
        previous: Option<&Self>,
    ) -> Self {
        let scene = input.scene;
        // Copies are most of a list, and nearly all of them are the same as before.
        let mut known: HashMap<NodeId, &Object> = HashMap::new();
        for o in previous
            .into_iter()
            .filter(|_| stream.cells.is_none())
            .flat_map(|b| &b.instances)
            .filter(|o| o.multimesh.is_some() && o.pass == 0)
        {
            known.insert(o.id, o);
        }
        let origin = view.origin();
        // One more thing or one less is what mostly makes a new list.
        let instances = Vec::with_capacity(previous.map_or(0, |b| b.instances.len() + 8));
        let mut result = Self {
            rooms: scene.rooms.clone(),
            blockers: scene.blockers.clone(),
            cells: stream.cells.clone(),
            origin,
            environment: view.environment.clone(),
            instances,
            ..Self::default()
        };
        let mut lists = stream.cells.as_ref().map(|_| lists::Builder::new(previous));
        let old = previous.filter(|_| lists.is_some());
        let mut old_mesh = vec![usize::MAX; old.map_or(0, |b| b.meshes.len())];
        let mut old_material = vec![usize::MAX; old.map_or(0, |b| b.materials.len())];
        let mut meshes = HashMap::new();
        let mut register = |mesh: &Mesh| {
            *meshes.entry(mesh.key()).or_insert_with(|| {
                result.meshes.push(mesh.clone());
                result.meshes.len() - 1
            })
        };
        let mut materials = HashMap::new();
        let mut material = |m: &Material| {
            *materials.entry((m.key(), m.priority, m.polish)).or_insert_with(|| {
                result.materials.push(m.clone());
                result.materials.len() - 1
            })
        };
        visit(input, view.layers, stream, |id, node, pose, order| {
            if view.environment.mirror.is_some() && !scene.reflected(id) {
                return;
            }
            if stream.sealed && asleep(node) {
                return;
            }
            let pose = pose.relative(origin);
            let edited = scene.revision(id).unwrap_or_default();
            if let Content::Light(l) = &node.content {
                if view.environment.mirror.is_none() {
                    result.lamps.push(Lamp::new(scene, id, node, pose, l));
                }
                return;
            }
            if let Some(list) = &mut lists
                && let Some(segment) = list.begin(scene.cell(id).map(|c| &c.name), id, edited)
                && let Some(old) = old
            {
                for o in &old.instances[segment.clone()] {
                    let mut link = o.clone();
                    let index = &mut old_mesh[o.mesh];
                    if *index == usize::MAX {
                        *index = register(&old.meshes[o.mesh]);
                    }
                    link.mesh = *index;
                    for i in link.materials.iter_mut().flatten() {
                        let index = &mut old_material[*i];
                        if *index == usize::MAX {
                            *index = material(&old.materials[*i]);
                        }
                        *i = *index;
                    }
                    link.pose = pose;
                    result.instances.push(link);
                }
                list.add(&result.instances, order, Some(segment));
                return;
            }
            let known = known.get(&id).filter(|o| o.edited == edited);
            let mut groups = Vec::new();
            let assembly = matches!(node.content, Content::Assembly(_));
            match &node.content {
                Content::Mesh(mesh) => match stream.deferred.get(&id) {
                    Some(None) => return,
                    Some(Some(before)) => groups.push((before, None, None)),
                    None => groups.push((mesh, None, None)),
                },
                Content::MultiMesh(multimesh) => {
                    let items = stream
                        .cells
                        .as_ref()
                        .and_then(|f| f.rows.get(&id))
                        .map(|(rows, _)| rows.clone())
                        .or_else(|| known.and_then(|o| o.multimesh.clone()));
                    groups.push((
                        &multimesh.mesh,
                        Some(items.unwrap_or_else(|| Arc::new(multimesh.active().to_vec()))),
                        None,
                    ))
                }
                Content::Assembly(_) => {
                    for g in assemblies.groups(id) {
                        groups.push((&g.mesh, None, Some(g)));
                    }
                }
                _ => return,
            };
            for (mesh, multi, group) in groups {
                let key = register(mesh);
                let mut aabb = local_box(node.bounds.unwrap_or_else(|| mesh.bounds()));
                if let Some(g) = group
                    && node.bounds.is_none()
                {
                    aabb = g.bounds();
                }
                if let Some(items) = &multi
                    && node.bounds.is_none()
                {
                    aabb = stream.cells.as_ref().and_then(|f| f.rows.get(&id)).map_or_else(
                        || known.map_or_else(|| multimesh_bounds(mesh, items), |o| o.aabb),
                        |(_, slot)| slot.bounds,
                    );
                }
                let mut pass = 0;
                let (range, margins) = range(node);
                let rows = OnceLock::new();
                if let Some(old) = known.filter(|o| o.pose == pose).and_then(|o| o.rows.get()) {
                    rows.get_or_init(|| old.clone());
                }
                let same =
                    known.filter(|o| o.multimesh.as_ref().zip(multi.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b)));
                let stretches = same.map(|o| o.stretches.clone()).unwrap_or_default();
                let mut passes: Vec<_> = (0..mesh.surfaces().len()).map(|i| node.surface_material(mesh, i)).collect();
                loop {
                    let indices = passes.iter().map(|m| m.map(&mut material)).collect();
                    result.instances.push(Object {
                        edited,
                        generation: if let Content::Assembly(a) = &node.content { a.generation } else { 0 },
                        bounds_override: node.bounds,
                        id,
                        assembly,
                        slots: group.map(|g| g.slots.clone()),
                        room: multi.as_ref().map_or(0, |v| v.len()),
                        pass,
                        mesh: key,
                        multimesh: multi.clone(),
                        live_copies: multi.is_some() && scene.live_copies(id),
                        rows: rows.clone(),
                        stretches: stretches.clone(),
                        changed: vec![],
                        waiting: stream.deferred.contains_key(&id),
                        materials: indices,
                        pose,
                        aabb,
                        layers: node.layers,
                        lamp_mask: scene.lamp_mask(id),
                        cast_shadow: node.shadow,
                        plain_normals: node.plain_normals(),
                        sorting_offset: node.sorting_offset,
                        extra_cull_margin: node.extra_cull_margin + reach(node, mesh),
                        lod_bias: node.lod_bias,
                        priority: node.priority,
                        margins,
                        range,
                    });
                    pass += 1;
                    for p in &mut passes {
                        *p = p.and_then(|v| v.next_pass.as_deref());
                    }
                    if passes.iter().all(Option::is_none) {
                        break;
                    }
                }
            }
            if let Some(list) = &mut lists {
                list.add(&result.instances, order, None);
            }
        });
        result.lists = lists.map(|list| list.finish(&result.instances));
        result.assemblies = assemblies;
        result.sky = view.environment.behind().map(&mut material);
        result.post = view.environment.post().map(material);
        if stream.cells.is_some() {
            result.probe_input = previous.and_then(|old| old.probe_input.clone());
            result.update_panels(scene, view);
        }
        result
    }

    /// Only when adopting a draw list, never while following a pending view.
    pub fn update_panels(&mut self, scene: &Scene, view: &View) {
        let env = &view.environment;
        let (Some(lists), Some(cells)) = (&self.lists, &self.cells) else { return };
        let old = self.probe_input.take();
        let objects = &self.instances;
        // Nothing waits outside cells.
        let shown = |id, listed: &dyn Fn(std::ops::Range<usize>) -> bool| {
            let Some(cell) = scene.cell(id) else { return scene.get(id).is_some() };
            // The lists have no lamps.
            if scene.get(id).is_some_and(|node| matches!(node.content, Content::Light(_))) {
                return !cells.waiting_for(scene, id);
            }
            lists.cell(Some(&cell.name)).is_some_and(|i| listed(lists.cells[i].nodes.clone()))
        };
        self.panels = super::probes::Panels::visible(env, |id| {
            shown(id, &|nodes| objects[nodes].iter().any(|object| object.id == id))
        });
        // A picture has a few panels, but rays ask for each mesh.
        let places: OnceCell<crate::NodeMap<usize>> = OnceCell::new();
        self.probe_input = super::probes::Visible::adopt(scene, view, old, |id| {
            let places = || places.get_or_init(|| objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect());
            shown(id, &|nodes| places().get(&id).is_some_and(|i| nodes.contains(i)))
        });
    }

    /// A visible cell still needs its old mesh and rows while the replacement
    /// uploads. Only the sky and the lens at the end of the list belong to the view.
    pub fn with_environment(&self, env: &Environment) -> (Self, usize) {
        let mut batch = self.clone();
        batch.environment.clone_from(env);
        // A new world packs the current rows together, even when it
        // follows an older list while another cell is loading.
        for o in &mut batch.instances {
            o.room = o.multimesh.as_ref().map_or(0, |items| items.len());
        }
        let used = self.instances.iter().flat_map(|o| o.materials.iter().flatten()).max().map_or(0, |&i| i + 1);
        batch.materials.truncate(used);
        let mut material = |m: &Material| {
            if let Some(index) =
                batch.materials.iter().position(|v| v.same(m) && v.priority == m.priority && v.polish == m.polish)
            {
                return index;
            }
            batch.materials.push(m.clone());
            batch.materials.len() - 1
        };
        batch.sky = env.behind().map(&mut material);
        batch.post = env.post().map(material);
        (batch, used)
    }
}

impl Object {
    /// Around a mesh that has changed since the list was made, or around all its copies.
    pub fn bounds_of(&self, mesh: &Mesh) -> [f64; 6] {
        multimesh_bounds(mesh, self.multimesh.as_ref().map_or(&[], |items| items))
    }
}

pub(super) static TRACE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("AGENTENGINE_LISTS").is_some_and(|v| v == "1"));

/// The first check that prevented reuse. Only the final attempt counts.
#[derive(Debug, PartialEq)]
pub(super) enum Rebuild {
    View(&'static str),
    Material(usize),
    Members { at: usize, seen: NodeId },
    Lamps,
    Node(NodeId, &'static str),
}

impl Batch {
    /// The spotlight with a map of its own: the only lamp with a shadow, which asks for it with
    /// `Spot::shadow` alone.
    pub fn spot(&self) -> Option<(Pose, crate::Light)> {
        let mut all = self.lamps.iter().filter(|l| l.shadow().is_some());
        let first = all.next().filter(|l| l.casts.is_none())?;
        all.next().is_none().then_some((first.pose, first.light))
    }
    /// Whether lamps have their shadows in the atlas.
    pub fn atlas(&self) -> bool {
        self.lamps.iter().any(|l| l.shadow().is_some()) && self.spot().is_none()
    }
    /// Check edits through IndexMut/get_mut before accepting the fast path.
    /// The node transform can change independently of the instance array.
    pub fn moves(&mut self, scene: &Scene, layers: u32, stream: &Stream) -> Result<(), Rebuild> {
        let deferred = &stream.deferred;
        let mut i = 0;
        // Usually every lamp keeps its place and this allocates nothing.
        // Leave a changed suffix untouched until the entire list matches.
        let mut prefix = 0;
        let mut tail = Vec::new();
        let mut result = Ok(());
        visit(Input::plain(scene), layers, stream, |id, node, pose, _| {
            if result.is_err() || self.environment.mirror.is_some() && !scene.reflected(id) {
                return;
            }
            // One that was listed when it fell asleep stays until the next list.
            if stream.sealed && asleep(node) && self.instances.get(i).is_none_or(|s| s.id != id) {
                return;
            }
            let pose = pose.relative(self.origin);
            match &node.content {
                Content::Group => return,
                Content::Light(_) if self.environment.mirror.is_some() => return,
                Content::Light(l) => {
                    let next = Lamp::new(scene, id, node, pose, l);
                    if tail.is_empty()
                        && let Some(entry) = self.lamps.get_mut(prefix)
                        && entry.id == id
                    {
                        if entry.shadow().is_some() != next.shadow().is_some()
                            || entry.casts.is_some() != next.casts.is_some()
                        {
                            result = Err(Rebuild::Node(id, "lamp shadows"));
                            return;
                        }
                        *entry = next;
                        prefix += 1;
                    } else {
                        tail.push(next);
                    }
                    return;
                }
                Content::Assembly(a) if a.slots().is_empty() => return,
                Content::Mesh(_) if matches!(deferred.get(&id), Some(None)) => return,
                _ => (),
            }
            let begin = i;
            let before = deferred.get(&id).and_then(Option::as_ref);
            while self.instances.get(i).is_some_and(|s| s.id == id) {
                let last = self.instances.get(i + 1).is_none_or(|n| n.id != id || n.pass == 0);
                let src = &mut self.instances[i];
                i += 1;
                src.pose = pose;
                if pose.mirrored() {
                    result = Err(Rebuild::Node(id, "mirrored pose"));
                    return;
                }
                let edited = scene.revision(id).unwrap_or_default();
                if edited != src.edited
                    && stream.cells.is_some()
                    && scene.cell(id).is_some()
                    && (matches!(node.content, Content::Assembly(_))
                        || matches!(node.content, Content::MultiMesh(_))
                            && !scene.live_copies(id)
                            && !stream
                                .cells
                                .as_ref()
                                .and_then(|f| f.rows.get(&id))
                                .zip(src.multimesh.as_ref())
                                .is_some_and(|((rows, _), old)| Arc::ptr_eq(rows, old)))
                {
                    result = Err(Rebuild::Node(id, "streamed assembly or copies"));
                    return;
                }
                if edited == src.edited && !src.waiting {
                    continue;
                }
                let mesh = &self.meshes[src.mesh];
                (src.range, src.margins) = range(node);
                if let (Some(_), Some(bounds)) = (src.bounds_override, node.bounds) {
                    src.bounds_override = Some(bounds);
                    src.aabb = local_box(bounds);
                }
                let same = match &node.content {
                    Content::Mesh(m) => !src.assembly && src.multimesh.is_none() && before.unwrap_or(m).same(mesh),
                    Content::MultiMesh(m) => {
                        let Some(items) = &mut src.multimesh else {
                            result = Err(Rebuild::Node(id, "now a MultiMesh"));
                            return;
                        };
                        src.live_copies = scene.live_copies(id);
                        let active = m.active();
                        if mesh.is_paged()
                            && active
                                .first()
                                .is_some_and(|copy| copy.transform != agentengine_core::Transform3D::IDENTITY)
                        {
                            result = Err(Rebuild::Node(id, "transformed paged mesh"));
                            return;
                        }
                        // A single surface and pass has no interleaved history
                        // rows. Cell lists have their own allocator and may have
                        // moved a neighbour into the gap when following a view.
                        let fits = || {
                            stream.cells.is_none()
                                && pose == Pose::default()
                                && !active.is_empty()
                                && active.len() <= src.room
                                && !mesh.is_paged()
                                && src.pass == 0
                                && last
                                && src.materials.len() == 1
                        };
                        if mesh.same(&m.mesh) && (items.len() == active.len() || fits()) {
                            if items.len() != active.len() {
                                let copies = Arc::make_mut(items);
                                copies.clear();
                                copies.extend_from_slice(active);
                                src.changed.clear();
                                src.changed.push(0..active.len());
                            } else {
                                for (offset, after) in active.iter().enumerate() {
                                    if items[offset] != *after {
                                        Arc::make_mut(items)[offset] = *after;
                                        if let Some(last) = src.changed.last_mut()
                                            && last.end == offset
                                        {
                                            last.end += 1;
                                        } else {
                                            src.changed.push(offset..offset + 1)
                                        }
                                    }
                                }
                            }
                            if !src.changed.is_empty() {
                                src.rows = OnceLock::new();
                                src.stretches = OnceLock::new();
                                if node.bounds.is_none() {
                                    src.aabb = multimesh_bounds(mesh, active);
                                }
                            }
                            true
                        } else {
                            false
                        }
                    }
                    Content::Assembly(a) => src.assembly && a.generation == src.generation,
                    _ => false,
                };
                // The largest of copies that turn or grow is another one in every picture. An assembly has it on the card.
                if !src.assembly && !mesh.is_paged() {
                    src.lod_bias = node.lod_bias;
                }
                let reason = if !same {
                    Some(match &node.content {
                        Content::MultiMesh(m) if mesh.same(&m.mesh) => "active copy count",
                        Content::Assembly(_) => "assembly generation",
                        _ => "mesh or content type",
                    })
                } else if src.bounds_override != node.bounds {
                    Some("bounds")
                } else if src.layers != node.layers {
                    Some("layers")
                } else if src.lamp_mask != scene.lamp_mask(id) {
                    Some("lamp mask")
                } else if src.priority != node.priority {
                    Some("priority")
                } else if src.cast_shadow != node.shadow {
                    Some("shadow")
                } else if src.plain_normals != node.plain_normals() {
                    Some("normals")
                } else if src.lod_bias != node.lod_bias {
                    Some("LOD bias")
                } else if src.sorting_offset != node.sorting_offset {
                    Some("sorting offset")
                } else if src.extra_cull_margin != node.extra_cull_margin + reach(node, mesh) {
                    Some("cull margin or material reach")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    result = Err(Rebuild::Node(id, reason));
                    return;
                }
                for (j, index) in src.materials.iter().enumerate() {
                    let mut mat = node.surface_material(mesh, j);
                    for _ in 0..src.pass {
                        mat = mat.and_then(|m| m.next_pass.as_deref());
                    }

                    match (index, mat) {
                        (None, None) => (),
                        (Some(index), Some(m))
                            if m.same(&self.materials[*index])
                                && m.priority == self.materials[*index].priority
                                && m.polish == self.materials[*index].polish
                                && (!last || m.next_pass.is_none()) => {}
                        _ => {
                            result = Err(Rebuild::Node(id, "surface material or pass"));
                            return;
                        }
                    }
                }
                src.edited = edited;
                src.waiting = before.is_some();
            }
            // Without a part in any slot it draws nothing, and no list has it.
            if begin == i && !matches!(&node.content, Content::Assembly(a) if self.assemblies.is_vacant(id, a)) {
                result = Err(Rebuild::Members { at: i, seen: id });
            }
        });
        result?;
        if i != self.instances.len() {
            return Err(Rebuild::Node(self.instances[i].id, "no longer drawn"));
        }
        if prefix != self.lamps.len() || !tail.is_empty() {
            // One more shadow can send all the maps to the atlas. A plain
            // lamp only changes the lights that reach each surface.
            let shadows = |l: &Lamp| l.shadow().map(|_| l.casts.is_some());
            if !self.lamps[prefix..].iter().filter_map(shadows).eq(tail.iter().filter_map(shadows)) {
                return Err(Rebuild::Lamps);
            }
            self.lamps.truncate(prefix);
            self.lamps.extend(tail);
        }
        Ok(())
    }
}

#[test]
fn a_rebuild_names_the_first_changed_node_and_check() -> agentengine_core::Result<()> {
    use agentengine_core::Vec3;
    let mut scene = Scene::new();
    let mesh =
        Mesh::single(crate::Surface { positions: vec![Vec3::ZERO, Vec3::UP, Vec3::RIGHT], ..Default::default() })?;
    let a = scene.add(mesh.clone());
    let b = scene.add(mesh);
    let view = View::default();
    let stream = Stream::default();
    let mut batch = Batch::new(&scene, &view, &stream, Default::default(), None);
    scene[a].transform.origin.x = 2.;
    assert_eq!(batch.moves(&scene, view.layers, &stream), Ok(()));
    scene[b].priority = 1;
    scene[b].sorting_offset = 1.;
    assert_eq!(batch.moves(&scene, view.layers, &stream), Err(Rebuild::Node(b, "priority")));
    scene[a].visible = false;
    let before = batch.moves(&scene, view.layers, &stream).unwrap_err();
    let next = Batch::new(&scene, &view, &stream, Default::default(), None);
    assert_eq!(before.detail(&batch, &next), format!("removed {a:?}"));
    Ok(())
}

impl Rebuild {
    /// Only when tracing, compare whole lists so that a removed node is
    /// named instead of the neighbour that took its place.
    pub(super) fn detail(&self, old: &Batch, new: &Batch) -> String {
        fn change(before: Vec<NodeId>, after: Vec<NodeId>) -> String {
            let first = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
            match (before.get(first), after.get(first)) {
                (Some(id), _) if !after.contains(id) => format!("removed {id:?}"),
                (_, Some(id)) if !before.contains(id) => format!("added {id:?}"),
                (Some(a), Some(b)) => format!("order {a:?} -> {b:?}"),
                _ => String::new(),
            }
        }
        fn shadows(b: &Batch) -> impl Iterator<Item = &Lamp> {
            b.lamps.iter().filter(|l| l.shadow().is_some())
        }
        match self {
            Self::Members { at, seen } => {
                if !old.instances.iter().any(|o| o.id == *seen) {
                    return format!("new or unlisted {seen:?}");
                }
                match old.instances.get(*at) {
                    Some(o) if !new.instances.iter().any(|n| n.id == o.id) => format!("removed {:?}", o.id),
                    Some(o) => format!("expected {:?}, saw {seen:?}", o.id),
                    None => format!("unexpected {seen:?}"),
                }
            }
            Self::Lamps => {
                for a in &old.lamps {
                    if let Some(b) = new.lamps.iter().find(|b| b.id == a.id)
                        && (a.shadow().is_some() != b.shadow().is_some() || a.casts.is_some() != b.casts.is_some())
                    {
                        return format!("lamp shadows {:?}", a.id);
                    }
                }
                let lamps = |b: &Batch| shadows(b).map(|l| l.id).collect();
                change(lamps(old), lamps(new))
            }
            Self::View("cell topology") => {
                if let (Some(a), Some(b)) = (&old.cells, &new.cells) {
                    let what = change(a.surfaces().collect(), b.surfaces().collect());
                    if !what.is_empty() {
                        return what;
                    }
                }
                if let (Some(a), Some(b)) = (&old.lists, &new.lists) {
                    for (x, y) in a.cells.iter().zip(&b.cells) {
                        if x.name != y.name || x.nodes != y.nodes {
                            return format!("cell {:?} {:?} -> {:?} {:?}", x.name, x.nodes, y.name, y.nodes);
                        }
                    }
                }
                "scene hierarchy or membership changed outside the visible list".into()
            }
            Self::View("waiting cells" | "hidden cells") => {
                let (Some(a), Some(b)) = (&old.cells, &new.cells) else { return String::new() };
                let (a, b) = if matches!(self, Self::View("waiting cells")) {
                    (&a.waiting, &b.waiting)
                } else {
                    (&a.hidden, &b.hidden)
                };
                format!("{:?}", a.symmetric_difference(b).min())
            }
            Self::Material(i) => {
                let shader = old.materials[*i].shader();
                if let Some(o) = old.instances.iter().find(|o| o.materials.contains(&Some(*i))) {
                    format!("{shader} on {:?}", o.id)
                } else if old.sky == Some(*i) {
                    format!("{shader} on sky")
                } else {
                    format!("{shader} on post")
                }
            }
            _ => String::new(),
        }
    }
}

#[test]
fn a_plain_lamp_does_not_hide_the_cause_of_a_shadow_rebuild() {
    let mut scene = Scene::new();
    let plain = scene.add(Light::default());
    let shadow = scene.add(crate::Node::from(Light::default()).casts(LampShadow::default()));
    scene[plain].visible = false;
    let view = View::default();
    let stream = Stream::default();
    let make = |scene: &Scene| Batch::new(scene, &view, &stream, Default::default(), None);
    let mut batch = make(&scene);
    scene[plain].visible = true;
    scene[shadow].casts = None;
    let why = batch.moves(&scene, view.layers, &stream).unwrap_err();
    assert_eq!(why.detail(&batch, &make(&scene)), format!("lamp shadows {shadow:?}"));
}

#[test]
fn a_lamp_hidden_before_another_is_named_even_after_a_retry() {
    let mut scene = Scene::new();
    let a = scene.add(crate::Node::from(Light::default()).casts(LampShadow::default()));
    scene.add(Light::default());
    let view = View::default();
    let stream = Stream::default();
    let make = |scene: &Scene| Batch::new(scene, &view, &stream, Default::default(), None);
    let mut batch = make(&scene);
    scene[a].visible = false;
    for _ in 0..2 {
        let why = batch.moves(&scene, view.layers, &stream).unwrap_err();
        assert_eq!(why.detail(&batch, &make(&scene)), format!("removed {a:?}"));
    }
}

#[test]
fn a_sleeping_node_does_not_hide_the_edit_that_broke_reuse() -> agentengine_core::Result<()> {
    use agentengine_core::Vec3;
    let mut scene = Scene::new();
    let mesh =
        Mesh::single(crate::Surface { positions: vec![Vec3::ZERO, Vec3::UP, Vec3::RIGHT], ..Default::default() })?;
    let a = scene.add(mesh.clone());
    scene.add(mesh.clone());
    let view = View::default();
    let stream = Stream { sealed: true, ..Default::default() };
    let make = |scene: &Scene| Batch::new(scene, &view, &stream, Default::default(), None);
    let mut batch = make(&scene);
    scene[a].range = Some(crate::Visibility::NEVER);
    batch.moves(&scene, view.layers, &stream).unwrap();
    let c = scene.add(mesh);
    let why = batch.moves(&scene, view.layers, &stream).unwrap_err();
    assert_eq!(why.detail(&batch, &make(&scene)), format!("new or unlisted {c:?}"));
    Ok(())
}

#[test]
fn following_a_new_sky_repacks_the_active_prefix() -> agentengine_core::Result<()> {
    let mut scene = Scene::new();
    let mesh = crate::library::cuboid(agentengine_core::Vec3::ONE)?;
    let id = scene.add(crate::MultiMesh::new(mesh, vec![Instance::default(); 4]));
    scene.add(crate::library::cuboid(agentengine_core::Vec3::ONE)?);
    let view = View::default();
    let stream = Stream::default();
    let mut batch = Batch::new(&scene, &view, &stream, Default::default(), None);
    let Content::MultiMesh(m) = &mut scene[id].content else { unreachable!() };
    m.visible = Some(2);
    batch.moves(&scene, view.layers, &stream).unwrap();
    let (mut repacked, _) = batch.with_environment(&view.environment);
    let Content::MultiMesh(m) = &mut scene[id].content else { unreachable!() };
    m.visible = None;
    assert_eq!(repacked.moves(&scene, view.layers, &stream), Err(Rebuild::Node(id, "active copy count")));
    assert_eq!(batch.moves(&scene, view.layers, &stream), Ok(()));
    Ok(())
}
