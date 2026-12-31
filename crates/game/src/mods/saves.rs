//! What a save says of its mods. A missing one is a fault until the player chooses to go on without it. Anything else that
//! has changed since is only told, like a changed scene file of the game.
use super::{Identity, Layers, code::Memory, manifest::MAX_MODS};
use crate::any::AnyGame;
use crate::base::Base;
use agentengine_assets::Kind;
use agentengine_core::{Fault, Result};
use agentengine_scene::Origin;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn invalid(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("use an intact save")
}

/// Sorted once per accepted set. A checksum catches damage to the list before it
/// can be used to delete anything. It does not authenticate a save.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Added {
    file: String,
    layers: Vec<String>,
    names: Vec<String>,
}

impl Layers {
    /// What a save has to say of the set, so that a player can go on without a mod of it.
    pub(crate) fn save_requirements(&self, base: &Base, header: &mut Value) {
        let ids: Vec<_> = self.active().map(|layer| &layer.identity).collect();
        if ids.is_empty() {
            return;
        }
        header["file_mods"] = json!(ids);
        let added = self.definitions.get_or_init(|| {
            let mut entries = Vec::new();
            base.scenes.additions(&base.types, |file, inputs, names| {
                let owners = inputs
                    .iter()
                    .filter_map(|path| self.documents.get(path))
                    .flatten()
                    .map(|(name, ..)| name.clone())
                    .collect::<BTreeSet<_>>();
                if !owners.is_empty() {
                    entries.push(Added {
                        file: file.into(),
                        layers: owners.into_iter().collect(),
                        names: names.iter().cloned().collect(),
                    });
                }
            });
            let models: BTreeSet<_> = self.assets().flat_map(|assets| assets.list(Kind::Model, "")).collect();
            let models: Vec<_> = models.into_iter().collect();
            if entries.is_empty() && models.is_empty() {
                return None;
            }
            let mut added = json!({"entries":entries, "check":checksum(&entries, &models)});
            if !models.is_empty() {
                added["models"] = json!(models);
            }
            Some(added)
        });
        if let Some(added) = added {
            header["file_entities"] = added.clone();
        }
    }
}

fn checksum(entries: &[Added], models: &[String]) -> String {
    blake3::hash(json!([entries, models]).to_string().as_bytes()).to_hex().to_string()
}

pub(crate) struct Recovery {
    pub omissions: Vec<String>,
    /// How the mods of now differ from those of the save, apart from the missing ones.
    pub changed: Option<Fault>,
    missing: BTreeSet<String>,
    absent: BTreeMap<String, Vec<String>>,
    /// The model files of all mods at the time of the save.
    models: Vec<String>,
}

pub(crate) fn requirements(saved: &mut Value, active: &[Identity], allow_missing: bool) -> Result<Recovery> {
    let entries = saved.get_mut("file_entities").map(Value::take);
    let saved = saved.get_mut("file_mods");
    let list = match saved {
        None => &mut Vec::new(),
        Some(Value::Array(list)) if list.len() <= MAX_MODS => list,
        Some(_) => return Err(invalid("invalid file mod list in this save")),
    };
    let mut seen = BTreeSet::new();
    let mut omitted = Vec::new();
    let mut missing_names = BTreeSet::new();
    let (mut then, mut changes) = (Vec::new(), Vec::new());
    for entry in list {
        let id: Identity = serde_json::from_value(entry.take())
            .map_err(|error| invalid(format!("invalid file mod in this save: {error}")))?;
        id.check().map_err(|fault| invalid(fault.cause))?;
        if !seen.insert(id.name.to_ascii_lowercase()) {
            return Err(invalid(format!("duplicate file mod `{}` in this save", id.name)));
        }
        let Some(current) = active.iter().find(|layer| layer.name == id.name) else {
            let missing = format!("missing file mod `{}` version {}", id.name, id.version);
            if !allow_missing {
                return Err(Fault::new(missing).fix("restore the missing mod or explicitly choose to load without it"));
            }
            missing_names.insert(id.name);
            omitted.push(missing);
            continue;
        };
        if current.version != id.version {
            changes.push(format!("`{}` was version {} and is {}", id.name, id.version, current.version));
        } else if current.digest != id.digest {
            changes.push(format!("`{}` has other files", id.name));
        }
        then.push(id.name);
    }
    let (common, added): (Vec<_>, Vec<_>) = active.iter().partition(|id| then.contains(&id.name));
    if !common.iter().map(|id| &id.name).eq(&then) {
        let now: Vec<_> = common.iter().map(|id| id.name.as_str()).collect();
        changes.push(format!("the order is now `{}`", now.join("`, `")));
    }
    changes.extend(added.iter().map(|id| format!("`{}` was added", id.name)));
    let changed = (!changes.is_empty()).then(|| {
        let cause = "warning: the mods have changed since this state was saved, and it goes on with those of now";
        Fault::new(format!("{cause}: {}", changes.join(", "))).fix("`scene NAME` or `run` begins anew with them")
    });
    let (mut absent, mut supplied) = (BTreeMap::new(), Vec::new());
    if let Some(value) = entries {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Definitions {
            entries: Vec<Added>,
            #[serde(default)]
            models: Vec<String>,
            check: String,
        }
        let broken = || invalid("invalid file entity definitions in this save");
        let Definitions { entries, models, check } = serde_json::from_value(value).map_err(|_| broken())?;
        if entries.is_empty() && models.is_empty()
            || !entries.windows(2).all(|pair| pair[0].file < pair[1].file)
            || !models.windows(2).all(|pair| pair[0] < pair[1])
            || checksum(&entries, &models) != check
        {
            return Err(broken());
        }
        for row in entries {
            let ordered = |list: &[String]| !list.is_empty() && list.windows(2).all(|pair| pair[0] < pair[1]);
            let known = |name: &String| missing_names.contains(name) || active.iter().any(|id| id.name == *name);
            if !(row.file.starts_with("scenes/") || row.file.starts_with("prefabs/"))
                || !row.file.ends_with(".toml")
                || row.file.split('/').any(|s| matches!(s, "" | "." | ".."))
                || !ordered(&row.layers)
                || !row.layers.iter().all(known)
                || !ordered(&row.names)
            {
                return Err(broken());
            }
            if row.layers.iter().any(|name| missing_names.contains(name)) {
                absent.insert(row.file, row.names);
            }
        }
        supplied = models;
    }
    Ok(Recovery { omissions: omitted, changed, missing: missing_names, absent, models: supplied })
}

impl Recovery {
    /// What the mods had kept, without that of a missing one.
    pub(crate) fn keeps(&mut self, saved: &Value) -> Result<Option<Memory>> {
        let (keeps, bodies) = (saved.get("mod_keeps"), saved.get("mod_bodies"));
        if keeps.is_none() && bodies.is_none() {
            return Ok(None);
        }
        // What a missing mod has brought into play is still there.
        let mut memory = Memory::saved(keeps, bodies)?;
        for name in &self.missing {
            if memory.keeps.remove(name).is_some() {
                self.omissions.push(format!("omitted what mod `{name}` had kept"));
            }
        }
        Ok(Some(memory))
    }
}

/// Only prune scene and prefab entities whose definition really is absent. Runtime-spawned
/// children can outlive a missing parent. Never use recovery to ignore a malformed game state.
pub(crate) fn omit_unknown(base: &Base, state: &mut dyn AnyGame, recovery: &mut Recovery) -> Result<()> {
    let Some(world) = state.world() else { return Ok(()) };
    let missing: BTreeSet<_> = world
        .all::<Origin>()
        .filter_map(|(id, source)| {
            let names = recovery.absent.get(&source.file)?;
            names.binary_search(&source.name).ok()?;
            base.scenes.missing_instance(world, id, source).then_some(id)
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let world = state.world_mut().ok_or_else(|| {
        Fault::new("the game cannot remove unknown saved entities")
            .fix("restore the missing mods or implement Game::world_mut")
    })?;
    for &id in &missing {
        let children = world.children(id).to_vec();
        for child in children {
            if !missing.contains(&child) {
                let own = format!("{} from {}", world.label(child), world.label(id));
                recovery.omissions.push(format!("detached entity {own}"));
                world.attach(child, None)?;
            }
        }
        recovery.omissions.push(format!("omitted entity {}", world.label(id)));
    }
    for id in missing {
        world.despawn(id);
    }
    Ok(())
}

/// An existing stock entity can have gained its drawing and its
/// collision model from a missing layer. A saved physics still has those
/// triangles even after the file is gone. Keep the entity and other shapes.
pub(crate) fn omit_models(base: &Base, state: &mut dyn AnyGame, recovery: &mut Recovery) -> Result<()> {
    use crate::Mesh;

    let Some(world) = state.world() else { return Ok(()) };
    // A file is found by each end of its path, with or without the ending.
    let mut supplied = BTreeSet::new();
    for path in &recovery.models {
        let stem = path.rsplit_once('.').map_or(path.as_str(), |(stem, _)| stem);
        for full in [path.as_str(), stem] {
            supplied.insert(full);
            supplied.extend(full.match_indices('/').map(|(at, _)| &full[at + 1..]));
        }
    }
    let file = |name: &str| name.split_once('#').map_or(name, |(file, _)| file).to_owned();
    let supplied = |name: &str| supplied.contains(&*file(name));
    let mut seen = BTreeMap::new();
    let mut missing = |name: &str| {
        *seen.entry(name.to_owned()).or_insert_with(|| {
            let file = file(name);
            let gone = file != "mannequin" && base.library.path(Kind::Model, &file).is_none();
            #[cfg(feature = "physics")]
            let gone = gone
                || (name.contains('#')
                    && crate::bodies::triangles(name, &base.library).is_none_or(|(_, faces)| faces.is_empty()));
            gone
        })
    };
    let mut meshes = BTreeMap::new();
    for (id, mesh) in world.all::<Mesh>() {
        let Mesh::Model { file, part } = mesh else { continue };
        let name = if part.is_empty() { file.clone() } else { format!("{file}#{part}") };
        #[cfg(feature = "physics")]
        let needed = world.has::<Origin>(id) && world.has::<crate::Solid>(id);
        #[cfg(not(feature = "physics"))]
        let needed = false;
        if (needed || supplied(&name)) && missing(&name) {
            meshes.insert(id, name);
        }
    }
    #[cfg_attr(not(feature = "physics"), expect(unused_mut))]
    let mut colliders = BTreeMap::<_, String>::new();
    #[cfg(feature = "physics")]
    for (id, collider) in world.all::<crate::physics::Collider>() {
        let crate::physics::Shape::Model { name, .. } = &collider.shape else { continue };
        if !crate::ground::is_land(name) && (meshes.get(&id) == Some(name) || supplied(name)) && missing(name) {
            colliders.insert(id, name.clone());
        }
    }
    if meshes.is_empty() && colliders.is_empty() {
        return Ok(());
    }
    let world = state.world_mut().ok_or_else(|| {
        Fault::new("the game cannot omit missing models").fix("restore the missing mods or implement Game::world_mut")
    })?;
    for (&id, name) in &meshes {
        world.remove::<Mesh>(id);
        #[cfg(feature = "physics")]
        world.remove::<crate::Solid>(id);
        recovery.omissions.push(format!("omitted model `{name}` on {}", world.label(id)));
    }
    for (&id, name) in &colliders {
        #[cfg(feature = "physics")]
        world.remove::<crate::physics::Collider>(id);
        if meshes.get(&id) != Some(name) {
            recovery.omissions.push(format!("omitted collider `{name}` on {}", world.label(id)));
        }
    }
    Ok(())
}

/// Whatever stood on something that is gone has to notice. The next step builds all of it anew from
/// the components that are left.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
pub(crate) fn start_physics_over(state: &mut dyn AnyGame) {
    state.visit_mut(&mut |item| {
        #[cfg(feature = "physics")]
        if let Some(physics) = item.downcast_mut::<crate::physics::Physics>() {
            physics.start_over();
        }
        #[cfg(feature = "physics-flat")]
        if let Some(physics) = item.downcast_mut::<crate::physics::Physics2>() {
            physics.start_over();
        }
    });
}
