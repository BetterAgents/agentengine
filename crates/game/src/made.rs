//! The meshes that components describe: see [`MeshSource`](agentengine_world::MeshSource). Each is made once for everybody
//! who draws, touches or measures it, and is known by the name of its type and the hash of its fields. So equal entities
//! share one, and nothing of it belongs to the state.
//!
//! For the rest of the engine it is a model with a name that no file has.
use crate::library::Library;
use crate::look::Mesh;
use agentengine_core::{Fault, jobs};
#[cfg(feature = "physics")]
use agentengine_reflect::{Reader, Value, serde_json};
#[cfg(feature = "physics")]
use agentengine_world::Types;
use agentengine_world::{Entity, MadeMesh, MeshType, World};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

const PREFIX: &str = "made:";
/// Changes after which one that nobody has any more is forgotten. Rooms and replays go back by a few ticks.
const KEEP: u64 = 64;
/// So many triangles are kept of those that nobody has any more.
const SPARE: usize = 200_000;

/// Whether the name of a model is that of a mesh that a component describes.
pub(crate) fn is_made(model: &str) -> bool {
    model.starts_with(PREFIX)
}

/// The mesh of one content.
pub(crate) struct Made {
    /// A model with the name of it.
    pub mesh: Mesh,
    /// Nothing after a mistake. It is told when it is made.
    pub shape: Option<MadeMesh>,
    /// It had a mistake, even if there is a shape.
    is_wrong: bool,
    used: Cell<u64>,
}

impl Made {
    pub fn name(&self) -> &str {
        if let Mesh::Model { file, .. } = &self.mesh { file } else { "" }
    }
    /// Whether nobody can touch it.
    pub fn is_empty(&self) -> bool {
        self.shape.as_ref().is_none_or(|shape| shape.parts.is_empty())
    }
}

/// All that were made, in memory only.
#[derive(Default)]
pub(crate) struct Store {
    all: HashMap<(&'static str, u64), Rc<Made>>,
    names: HashMap<String, Rc<Made>>,
    /// Of the types in the world that was looked through last.
    versions: Vec<u64>,
    turn: u64,
    /// Of the world that [`check`] and [`fit`] have looked through last.
    checked: Vec<u64>,
    #[cfg(feature = "physics")]
    fitted: Vec<u64>,
    told: BTreeSet<String>,
    /// Whose mistake has been told and is still there. One that changes in every tick would fill the log.
    wrong: HashSet<(&'static str, Entity)>,
}

impl Store {
    #[cfg(test)]
    pub fn triangles(&self) -> usize {
        self.all.values().filter_map(|made| made.shape.as_ref()).map(MadeMesh::triangles).sum()
    }
    /// Take what was made for an entity. Answers with a mistake that has to be told.
    fn add(&mut self, key: (&'static str, u64), entity: Entity, made: Making) -> (Rc<Made>, Option<Fault>) {
        let (shape, fault) = made;
        let file = format!("{PREFIX}{}/{:016x}", key.0, key.1);
        let mesh = Mesh::Model { file: file.clone(), part: String::new() };
        let made = Rc::new(Made { mesh, shape, is_wrong: fault.is_some(), used: Cell::new(self.turn) });
        self.all.insert(key, made.clone());
        self.names.insert(file, made.clone());
        let is_new = self.is_wrong(key.0, entity, fault.is_some());
        (made, fault.filter(|_| is_new))
    }
    /// Whether an entity has a mistake now and had none.
    fn is_wrong(&mut self, kind: &'static str, entity: Entity, wrong: bool) -> bool {
        if wrong {
            return self.wrong.insert((kind, entity));
        }
        if !self.wrong.is_empty() {
            self.wrong.remove(&(kind, entity));
        }
        false
    }
    /// Forget what nobody has had for long, and the oldest of it if it is much.
    fn forget(&mut self) {
        // The world before this one can be that of another room.
        let is_spare = |made: &Made| made.used.get() + 1 < self.turn;
        let mut spare: Vec<(u64, String, usize)> = Vec::new();
        for made in self.all.values().filter(|made| is_spare(made)) {
            let size = made.shape.as_ref().map_or(0, MadeMesh::triangles);
            spare.push((made.used.get(), made.name().to_owned(), size));
        }
        spare.sort_unstable_by(|a, b| b.cmp(a));
        let mut sum = 0;
        for (used, name, size) in spare {
            sum += size;
            if used + KEEP < self.turn || sum > SPARE {
                self.names.remove(&name);
            }
        }
        if self.names.len() < self.all.len() {
            self.all.retain(|_, made| self.names.contains_key(made.name()));
        }
    }
}

/// A mesh, a mistake, or both.
type Making = (Option<MadeMesh>, Option<Fault>);

fn make(world: &World, kind: &MeshType, entity: Entity) -> Making {
    let made = match kind.make(world, entity) {
        Ok(made) => made,
        Err(fault) => return (None, Some(fault)),
    };
    // What a clock or the order of a `HashMap` decides is another state on each computer.
    let is_firm = !cfg!(debug_assertions) || kind.make(world, entity).as_ref() == Ok(&made);
    let fault = (!is_firm).then(|| {
        let cause = format!("the mesh of `{}` is another one each time, with the same fields", world.label(entity));
        let fix = "leave out clocks, random numbers of its own and the order of a `HashMap`: use a `BTreeMap`, and a field \
                   for the seed";
        Fault::new(cause).fix(format!("look at `fn mesh` of `{}`. {fix}", kind.name))
    });
    (Some(made), fault)
}

/// Make all that this world needs and nobody has made, on all threads. Costs nothing if no such component has changed.
pub(crate) fn prepare(world: &World, library: &Library) {
    let kinds = world.mesh_types();
    if kinds.is_empty() {
        return;
    }
    let versions = versions(world);
    let mut wanted = Vec::new();
    let mut faults = Vec::new();
    {
        let mut store = library.made();
        let store = &mut *store;
        if store.versions == versions {
            return;
        }
        store.versions = versions;
        store.turn += 1;
        let mut asked = HashSet::new();
        for kind in kinds {
            kind.each(world, &mut |entity, hash| {
                if other(world, kind, entity).is_some() {
                    return;
                }
                match store.all.get(&(kind.name, hash)).cloned() {
                    Some(known) => {
                        known.used.set(store.turn);
                        store.is_wrong(kind.name, entity, known.is_wrong);
                    }
                    None if asked.insert((kind.name, hash)) => wanted.push((kind, hash, entity)),
                    None => {}
                }
            });
        }
        store.forget();
        store.wrong.retain(|(_, entity)| world.contains(*entity));
    }
    let made = match &wanted[..] {
        [] => Vec::new(),
        [(kind, _, entity)] => vec![make(world, kind, *entity)],
        all => jobs::map(all, |(kind, _, entity)| make(world, kind, *entity)),
    };
    for ((kind, hash, entity), made) in wanted.iter().zip(made) {
        faults.extend(library.made().add((kind.name, *hash), *entity, made).1);
    }
    faults.into_iter().for_each(|fault| library.fault(fault));
}

/// The mesh that counts, if an entity has this one and another one.
fn other(world: &World, kind: &MeshType, entity: Entity) -> Option<&'static str> {
    if world.has::<Mesh>(entity) {
        return Some("mesh");
    }
    world.mesh_source(entity).map(|first| first.name).filter(|first| *first != kind.name)
}

/// Tell about entities with two meshes. Not on a worker: there is something to draw.
pub(crate) fn check(world: &World, library: &Library) {
    let kinds = world.mesh_types();
    if kinds.is_empty() {
        return;
    }
    let versions = versions(world);
    if library.made().checked == versions {
        return;
    }
    for kind in kinds {
        kind.entities(world, &mut |entity| {
            let Some(other) = other(world, kind, entity) else { return };
            let cause = format!("`{}` has two meshes, `{other}` and `{}`", world.label(entity), kind.name);
            if library.made().told.insert(cause.clone()) {
                let fix = format!("only `{other}` is used: remove it, or give the other one an entity of its own");
                library.fault(Fault::new(cause).fix(fix));
            }
        });
    }
    library.made().checked = versions;
}
fn versions(world: &World) -> Vec<u64> {
    world.mesh_types().iter().map(|kind| kind.version(world)).chain([world.version::<Mesh>()]).collect()
}

/// What a component of this entity describes, if it has one and no `mesh`.
pub(crate) fn of(world: &World, entity: Entity, library: &Library) -> Option<Rc<Made>> {
    if world.mesh_types().is_empty() || world.has::<Mesh>(entity) {
        return None;
    }
    let kind = world.mesh_source(entity)?;
    let key = (kind.name, kind.hash(world, entity)?);
    if let Some(known) = library.made().all.get(&key) {
        return Some(known.clone());
    }
    // Somebody asks between two ticks.
    let (made, fault) = library.made().add(key, entity, make(world, kind, entity));
    fault.into_iter().for_each(|fault| library.fault(fault));
    Some(made)
}

/// By the name of the model.
pub(crate) fn named(model: &str, library: &Library) -> Option<Rc<Made>> {
    if is_made(model) { library.made().names.get(model).cloned() } else { None }
}

/// The mesh of an entity, whether it is a `mesh` or a component describes it. Everybody who wants to know what is seen of an
/// entity asks here, and not for its [`Mesh`].
pub(crate) fn mesh_of<'a>(world: &'a World, entity: Entity, library: &Library) -> Option<Cow<'a, Mesh>> {
    match world.get::<Mesh>(entity) {
        Some(own) => Some(Cow::Borrowed(own)),
        None => of(world, entity, library).map(|made| Cow::Owned(made.mesh.clone())),
    }
}
/// All that components describe, by the number of the entity.
pub(crate) fn described(world: &World, library: &Library) -> Vec<(Entity, Mesh)> {
    prepare(world, library);
    let mut all = BTreeMap::new();
    for kind in world.mesh_types() {
        kind.entities(world, &mut |entity| {
            all.insert(entity.index(), entity);
        });
    }
    all.into_values().filter_map(|entity| Some((entity, of(world, entity, library)?.mesh.clone()))).collect()
}
pub(crate) fn has_mesh(world: &World, entity: Entity) -> bool {
    world.has::<Mesh>(entity) || world.mesh_source(entity).is_some()
}
/// Another number after every change of anything that has a mesh. See [`World::version`].
pub(crate) fn version(world: &World) -> u64 {
    let mix = |all: u64, kind: &MeshType| all.wrapping_mul(0x0100_0000_01b3).rotate_left(17) ^ kind.version(world);
    world.mesh_types().iter().fold(world.version::<Mesh>(), mix)
}

/// What is most likely a mistake, for somebody who sees nothing where a mesh should be.
pub(crate) fn hints(world: &World, library: &Library, warnings: &mut Vec<Fault>) {
    let mut told = BTreeSet::new();
    for kind in world.mesh_types() {
        let mut seen = HashSet::new();
        kind.each(world, &mut |entity, hash| {
            if !seen.insert(hash) || told.contains(kind.name) || world.mesh_source(entity).is_none_or(|first| first.name != kind.name) {
                return;
            }
            let made = of(world, entity, library);
            if made.and_then(|made| made.shape.as_ref().map(MadeMesh::is_inside_out)) == Some(true) {
                told.insert(kind.name);
                let cause = format!("the mesh of `{}` can only be seen from inside", world.label(entity));
                let fix = "go through the corners of its triangles against the clock, seen from outside. A room can have it so";
                warnings.push(Fault::new(cause).fix(format!("look at `fn mesh` of `{}`: {fix}", kind.name)));
            }
        });
    }
}

/// Let everything that is [`Solid`](crate::Solid) stop others where it can be seen, and forget the triangles that nobody
/// has any more.
#[cfg(feature = "physics")]
pub(crate) fn fit(world: &mut World, library: &Library) {
    use crate::physics::{Body, Collider, Shape};
    if world.mesh_types().is_empty() {
        return;
    }
    let versions = |world: &World| {
        let mut all = versions(world);
        all.extend([world.version::<crate::Solid>(), world.version::<Body>(), world.version::<Collider>()]);
        all
    };
    if library.made().fitted == versions(world) {
        return;
    }
    prepare(world, library);
    let mut news = Vec::new();
    for (entity, _) in world.all::<crate::Solid>() {
        let known = world.get::<Collider>(entity);
        let own = known.and_then(|known| match &known.shape {
            Shape::Model { name, hull } if is_made(name) => Some((name.as_str(), *hull)),
            _ => None,
        });
        let Some(made) = of(world, entity, library).filter(|made| !made.is_empty()) else {
            // It had one, also of a `mesh`, or a mistake has just come into it. Nobody runs into what is not there.
            let is_source = known.is_some() && world.mesh_source(entity).is_some();
            if (own.is_some() || is_source) && !world.has::<Mesh>(entity) {
                news.push((entity, None));
            }
            continue;
        };
        let hull = world.has::<Body>(entity);
        if own != Some((made.name(), hull)) {
            let shape = Shape::Model { name: made.name().to_owned(), hull };
            news.push((entity, Some(Collider { shape, ..known.cloned().unwrap_or_default() })));
        }
    }
    for (entity, collider) in news {
        match collider {
            Some(collider) => drop(world.insert(entity, collider)),
            None => drop(world.remove::<Collider>(entity)),
        }
    }
    library.made().fitted = versions(world);
}

/// The key by which a save names the triangles of a mesh: the name of the model, the type and its fields.
#[cfg(feature = "physics")]
fn key_of(world: &World, entity: Entity, made: &Made) -> Option<String> {
    let kind = world.mesh_source(entity)?;
    let fields = kind.save(world, entity)?;
    Some(format!("{PREFIX}{}", serde_json::json!([made.name(), kind.name, fields])))
}

/// Give the physics the triangles that a collider of this entity names. The save has only the fields in their place.
/// Nothing happens if the component describes others by now.
#[cfg(feature = "physics")]
pub(crate) fn give(
    world: &World,
    entity: Entity,
    model: &str,
    physics: &mut crate::physics::Physics,
    library: &Library,
) {
    if physics.has_source(model) {
        return;
    }
    let made = of(world, entity, library).filter(|made| made.name() == model);
    let Some((made, shape)) = made.as_ref().and_then(|made| Some((made, made.shape.as_ref()?))) else { return };
    let Some(key) = key_of(world, entity, made) else { return };
    let (points, triangles) = triangles(shape);
    let mut ready = crate::physics::PreparedColliders::default().may_change();
    ready.add_model(model, points, triangles);
    ready.install_models_from(physics, &key);
}

/// What the function of the game makes now of a key in a save. It can be another one than when the save was made, or the
/// type is gone: then the physics takes what there is.
#[cfg(feature = "physics")]
pub(crate) fn again(types: &std::sync::Arc<Types>, key: &str) -> Option<crate::physics::PreparedColliders> {
    let mut ready = crate::physics::PreparedColliders::default().may_change();
    let [model, kind, fields]: [Value; 3] = serde_json::from_str(key.strip_prefix(PREFIX)?).ok()?;
    let (model, kind) = (model.as_str()?, kind.as_str()?);
    if let Some(kind) = types.mesh_types().iter().find(|own| own.name == kind) {
        let mut world = World::with_types(Types::clone(types));
        let entity = world.spawn_unnamed();
        let mut reader = Reader::tolerant().give(types.clone());
        world.set_component(entity, kind.name, &[], &fields, &mut reader);
        if let Some(made) = kind.make(&world, entity).ok().filter(|made| !made.parts.is_empty()) {
            let (points, triangles) = triangles(&made);
            ready.add_model(model, points, triangles);
        }
    }
    Some(ready)
}

/// The points and triangles for the physics, in one piece.
#[cfg(feature = "physics")]
pub(crate) fn triangles(made: &MadeMesh) -> (Vec<agentengine_core::Vec3>, Vec<[u32; 3]>) {
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for part in &made.parts {
        let first = points.len() as u32;
        points.extend_from_slice(&part.points);
        triangles.extend(part.triangles.iter().map(|corners| corners.map(|corner| first + corner)));
    }
    (points, triangles)
}
