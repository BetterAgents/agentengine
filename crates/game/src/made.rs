//! The meshes that components describe: see [`MeshSource`](agentengine_world::MeshSource). Each is made once for everybody
//! who draws, touches or measures it, and is known by the name of its type and the hash of its fields. So equal entities
//! share one, and nothing of it belongs to the state.
//!
//! For the rest of the engine it is a model with a name that no file has.
use crate::library::Library;
use crate::look::Mesh;
use agentengine_core::{Fault, jobs};
use agentengine_world::{Entity, MadeMesh, MeshType, World};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

const PREFIX: &str = "made:";
/// Changes after which one that nobody has any more is forgotten. Rooms and replays go back by a few ticks.
const KEEP: u64 = 64;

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
    told: BTreeSet<String>,
}

impl Store {
    fn add(&mut self, key: (&'static str, u64), shape: Option<MadeMesh>) -> Rc<Made> {
        let file = format!("{PREFIX}{}/{:016x}", key.0, key.1);
        let mesh = Mesh::Model { file: file.clone(), part: String::new() };
        let made = Rc::new(Made { mesh, shape, used: Cell::new(self.turn) });
        self.all.insert(key, made.clone());
        self.names.insert(file, made.clone());
        made
    }
}

fn make(world: &World, kind: &MeshType, entity: Entity) -> (Option<MadeMesh>, Option<Fault>) {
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
    let versions: Vec<u64> = kinds.iter().map(|kind| kind.version(world)).chain([world.version::<Mesh>()]).collect();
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
                let other = if world.has::<Mesh>(entity) {
                    "mesh"
                } else {
                    let first = world.mesh_source(entity).map_or(kind.name, |first| first.name);
                    if first == kind.name { "" } else { first }
                };
                if !other.is_empty() {
                    let cause = format!("`{}` has two meshes, `{other}` and `{}`", world.label(entity), kind.name);
                    if store.told.insert(cause.clone()) {
                        let fix =
                            format!("only `{other}` is used: remove it, or give the other one an entity of its own");
                        faults.push(Fault::new(cause).fix(fix));
                    }
                    return;
                }
                match store.all.get(&(kind.name, hash)) {
                    Some(known) => known.used.set(store.turn),
                    None if asked.insert((kind.name, hash)) => wanted.push((kind, hash, entity)),
                    None => {}
                }
            });
        }
        let old = |made: &Rc<Made>| made.used.get() + KEEP >= store.turn;
        store.all.retain(|_, made| old(made));
        store.names.retain(|_, made| old(made));
    }
    let made = match &wanted[..] {
        [] => Vec::new(),
        [(kind, _, entity)] => vec![make(world, kind, *entity)],
        all => jobs::map(all, |(kind, _, entity)| make(world, kind, *entity)),
    };
    for ((kind, hash, _), (shape, fault)) in wanted.iter().zip(made) {
        library.made().add((kind.name, *hash), shape);
        faults.extend(fault);
    }
    faults.into_iter().for_each(|fault| library.fault(fault));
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
    let (shape, fault) = make(world, kind, entity);
    fault.into_iter().for_each(|fault| library.fault(fault));
    Some(library.made().add(key, shape))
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
        kind.each(world, &mut |entity, _| {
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
        kind.each(world, &mut |entity, _| {
            if told.contains(kind.name) || world.mesh_source(entity).is_none_or(|first| first.name != kind.name) {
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
    prepare(world, library);
    let mut news = Vec::new();
    for (entity, _) in world.all::<crate::Solid>() {
        let known = world.get::<Collider>(entity);
        let own = known.and_then(|known| match &known.shape {
            Shape::Model { name, hull } if is_made(name) => Some((name.as_str(), *hull)),
            _ => None,
        });
        let Some(made) = of(world, entity, library).filter(|made| !made.is_empty()) else {
            // It had one, or a mistake has just come into it. Nobody runs into something that is not there.
            if own.is_some() && !world.has::<Mesh>(entity) {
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
