//! A choice to continue without a missing mod never approves a replacement or a change of order.
use super::{Identity, Layers, manifest::MAX_MODS};
use crate::any::AnyGame;
use crate::base::Base;
use agentengine_core::{Fault, Result};
use agentengine_scene::Origin;
#[cfg(any(feature = "physics", feature = "physics-flat"))]
use agentengine_world::Entity;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn invalid(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("use an intact save and enable its original file mods in the same order")
}

/// The player's current physics can contain a runtime replacement for a
/// delivered model. Keep that fact apart from the geometry and state hashes.
#[cfg(feature = "physics")]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileModels {
    digest: String,
    #[serde(deserialize_with = "model_names")]
    pub(crate) names: Vec<String>,
    /// One fixed-width fingerprint per name. An unrelated edit must not
    /// discard the other deliveries. Older records have no fingerprints.
    #[serde(default)]
    sources: String,
    #[serde(default, deserialize_with = "model_names", skip_serializing_if = "Vec::is_empty")]
    pub(crate) pending: Vec<String>,
}

#[cfg(feature = "physics")]
impl FileModels {
    // Escaping quotes and backslashes can double the text on the wire.
    const COUNT: usize = 100_000;
    const TEXT: usize = 4 << 20;
    const NAME: usize = 4096;

    pub(crate) fn supplied(&self, name: &str) -> bool {
        self.names.binary_search_by(|known| known.as_str().cmp(name)).is_ok()
            || self.pending.binary_search_by(|known| known.as_str().cmp(name)).is_ok()
    }

    fn accepts(names: &[String], name: &str, left: &mut usize) -> bool {
        if names.len() >= Self::COUNT
            || name.is_empty()
            || name.len() > Self::NAME
            || name.len() > *left
            || name.chars().any(char::is_control)
            || names.last().is_some_and(|last| last.as_str() >= name)
        {
            return false;
        }
        *left -= name.len();
        true
    }

    pub(crate) fn capture<'a>(
        source: impl Fn(&str) -> [u8; 32],
        entries: impl Iterator<Item = (&'a String, bool)>,
    ) -> Option<Self> {
        let (mut names, mut pending, mut sources) = (Vec::new(), Vec::new(), String::new());
        let mut left = Self::TEXT;
        for (name, given) in entries {
            if names.len() + pending.len() >= Self::COUNT {
                return None;
            }
            let list = if given { &mut names } else { &mut pending };
            if !Self::accepts(list, name, &mut left) {
                return None;
            }
            list.push(name.clone());
            if given {
                sources.push_str(blake3::Hash::from(source(name)).to_hex().as_str());
            }
        }
        let mut result = Self { names, pending, sources, digest: String::new() };
        result.digest = result.checksum();
        Some(result)
    }

    fn checksum(&self) -> String {
        let mut hash = blake3::Hasher::new();
        hash.update(b"AMOD1-models");
        for names in [&self.names, &self.pending] {
            hash.update(&(names.len() as u64).to_le_bytes());
            for name in names {
                hash.update(&(name.len() as u64).to_le_bytes());
                hash.update(name.as_bytes());
            }
        }
        hash.update(self.sources.as_bytes());
        hash.finalize().to_hex().to_string()
    }

    pub(crate) fn decode(result: serde_json::Result<Self>) -> Result<Self> {
        let models = Self::recorded(result)?;
        if models.names.is_empty() && models.pending.is_empty() {
            return Err(invalid("empty file model deliveries"));
        }
        Ok(models)
    }

    pub(crate) fn recorded(result: serde_json::Result<Self>) -> Result<Self> {
        let models = result.map_err(|_| invalid("invalid file model deliveries"))?;
        let hex = |s: &str| s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
        if models.digest.len() != 64
            || !hex(&models.digest)
            || models.sources.len() > Self::COUNT * 64
            || !hex(&models.sources)
            || !models.sources.len().is_multiple_of(64)
        {
            return Err(invalid("invalid file model digest"));
        }
        if models.names.len() + models.pending.len() > Self::COUNT
            || models.names.iter().chain(&models.pending).map(String::len).sum::<usize>() > Self::TEXT
            || models.pending.iter().any(|name| models.names.binary_search(name).is_ok())
        {
            return Err(invalid("invalid or excessive file model names"));
        }
        Ok(models)
    }

    /// An older or damaged list is never evidence for retaining a model.
    pub(crate) fn intact(&self) -> bool {
        self.sources.len() == 64 * self.names.len() && self.checksum() == self.digest
    }

    pub(crate) fn matches(&self, index: usize, source: [u8; 32]) -> bool {
        self.sources.as_bytes().chunks_exact(64).nth(index) == Some(blake3::Hash::from(source).to_hex().as_bytes())
    }
}

#[cfg(feature = "physics")]
fn model_names<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Vec<String>, D::Error> {
    use serde::de::{Error, SeqAccess, Visitor};
    struct Names;
    impl<'de> Visitor<'de> for Names {
        type Value = Vec<String>;
        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("sorted file model names")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Vec<String>, A::Error> {
            let (mut names, mut left) = (Vec::new(), FileModels::TEXT);
            while let Some(name) = seq.next_element::<String>()? {
                if !FileModels::accepts(&names, &name, &mut left) {
                    return Err(A::Error::custom("invalid or excessive file model names"));
                }
                names.push(name);
            }
            Ok(names)
        }
    }
    input.deserialize_seq(Names)
}

#[cfg(all(test, feature = "physics"))]
#[test]
fn count_and_text_limits_apply_before_another_name_is_retained() {
    let names = (0..FileModels::COUNT).map(|i| format!("{i:06}")).collect::<Vec<_>>();
    let mut left = FileModels::TEXT;
    assert!(!FileModels::accepts(&names, "zz", &mut left));
    let mut left = 3;
    assert!(FileModels::accepts(&[], "abc", &mut left));
    assert!(!FileModels::accepts(&[], "d", &mut left));
    let mut payload = json!({"digest":"0".repeat(64),"names":names});
    payload["names"].as_array_mut().unwrap().push(json!("zz"));
    assert!(FileModels::decode(serde_json::from_value(payload)).is_err());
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
            (!entries.is_empty()).then(|| json!({"entries":entries, "check":checksum(&entries)}))
        });
        if let Some(added) = added {
            header["file_entities"] = added.clone();
        }
    }
}

fn checksum(entries: &[Added]) -> String {
    blake3::hash(json!(entries).to_string().as_bytes()).to_hex().to_string()
}

pub(crate) struct Recovery {
    pub omissions: Vec<String>,
    absent: BTreeMap<String, Vec<String>>,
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
    let mut next = 0;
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
        if current != &id {
            return Err(Fault::new(format!(
                "this save needs the original files of mod `{}` version {}",
                id.name, id.version
            ))
            .fix(format!("restore `{}` with digest {} and reopen the save", id.name, id.digest)));
        }
        if active.get(next) != Some(&id) {
            return Err(invalid(format!("the order of the file mods differs at `{}` version {}", id.name, id.version)));
        }
        next += 1;
    }
    if let Some(extra) = active.get(next) {
        return Err(invalid(format!("file mod `{}` version {} was not in this save", extra.name, extra.version)));
    }
    let mut absent = BTreeMap::new();
    if let Some(value) = entries {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Definitions {
            entries: Vec<Added>,
            check: String,
        }
        let broken = || invalid("invalid file entity definitions in this save");
        let Definitions { entries, check } = serde_json::from_value(value).map_err(|_| broken())?;
        if entries.is_empty()
            || !entries.windows(2).all(|pair| pair[0].file < pair[1].file)
            || checksum(&entries) != check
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
    }
    Ok(Recovery { omissions: omitted, absent })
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

/// An existing stock entity can have gained both its drawing and its
/// collision model from a missing layer. A saved physics still has those
/// triangles even after the file is gone. Keep the entity and other shapes.
#[cfg(feature = "physics")]
pub(crate) fn omit_models(
    base: &Base,
    state: &mut dyn AnyGame,
    records: Option<&FileModels>,
    recovery: &mut Recovery,
) -> Result<()> {
    use crate::physics::{Collider, Shape};
    use crate::{Mesh, Solid};
    use agentengine_assets::Kind;

    let Some(world) = state.world() else { return Ok(()) };
    let records = match records {
        Some(list) if list.intact() => Some(list),
        Some(list) if !list.sources.is_empty() || !list.pending.is_empty() => {
            return Err(invalid("damaged file model deliveries in this save"));
        }
        _ => None, // The older format did not identify individual files.
    };
    let supplied = |name: &str| records.is_some_and(|list| list.supplied(name));
    let mut seen = BTreeMap::new();
    let mut missing = |name: &str| {
        *seen.entry(name.to_owned()).or_insert_with(|| {
            let file = name.split_once('#').map_or(name, |(file, _)| file);
            (file != "mannequin" && base.library.path(Kind::Model, file).is_none())
                || (name.contains('#')
                    && crate::bodies::triangles(name, &base.library).is_none_or(|(_, faces)| faces.is_empty()))
        })
    };
    let mut meshes = BTreeMap::new();
    for (id, _) in world.all::<Solid>() {
        let Some(Mesh::Model { file, part }) = world.get::<Mesh>(id) else { continue };
        let name = if part.is_empty() { file.clone() } else { format!("{file}#{part}") };
        if (world.has::<Origin>(id) || supplied(&name)) && missing(&name) {
            meshes.insert(id, name);
        }
    }
    let mut colliders = BTreeMap::new();
    for (id, collider) in world.all::<Collider>() {
        let Shape::Model { name, .. } = &collider.shape else { continue };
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
        world.remove::<Solid>(id);
        recovery.omissions.push(format!("omitted model `{name}` on {}", world.label(id)));
    }
    for (&id, name) in &colliders {
        world.remove::<Collider>(id);
        if meshes.get(&id) != Some(name) {
            recovery.omissions.push(format!("omitted collider `{name}` on {}", world.label(id)));
        }
    }
    Ok(())
}

/// A scene edit can precede the save by less than a tick. Keep the
/// instance IDs even if their colliders are already gone from the world
/// and can only be found in a saved simulation.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
#[derive(Default)]
pub(crate) struct PreviousColliders {
    instances: Vec<Entity>,
    #[cfg(feature = "physics")]
    space: Vec<(Entity, Option<String>)>,
    #[cfg(feature = "physics-flat")]
    flat: Vec<Entity>,
}

#[cfg(any(feature = "physics", feature = "physics-flat"))]
impl PreviousColliders {
    pub(crate) fn of(world: Option<&agentengine_world::World>) -> Self {
        #[cfg(feature = "physics")]
        use crate::physics::{Collider, Shape};
        let Some(world) = world else { return Self::default() };
        Self {
            instances: world.all::<Origin>().map(|(id, _)| id).collect(),
            #[cfg(feature = "physics")]
            space: world
                .all::<Collider>()
                .map(|(id, collider)| {
                    let model = match &collider.shape {
                        Shape::Model { name, .. } => Some(name.clone()),
                        _ => None,
                    };
                    (id, model)
                })
                .collect(),
            #[cfg(feature = "physics-flat")]
            flat: world.all::<crate::physics::Collider2>().map(|(id, _)| id).collect(),
        }
    }

    pub(crate) fn retire(mut self, state: &mut dyn AnyGame) {
        #[cfg(feature = "physics")]
        use crate::physics::{Collider, Physics, Shape};
        let Some(world) = state.world() else { return };
        self.instances.retain(|id| !world.contains(*id));
        let mut removed = !self.instances.is_empty();
        #[cfg(feature = "physics-flat")]
        {
            self.flat.retain(|id| !world.has::<crate::physics::Collider2>(*id));
            removed |= !self.flat.is_empty();
        }
        #[cfg(feature = "physics")]
        {
            self.space.retain(|(id, _)| !world.has::<Collider>(*id));
            removed |= !self.space.is_empty();
        }
        if !removed {
            return;
        }
        #[cfg(feature = "physics")]
        if !self.space.is_empty() {
            // Another collider can still use the same runtime model.
            let kept: BTreeSet<_> = world
                .all::<Collider>()
                .filter_map(|(_, c)| match &c.shape {
                    Shape::Model { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            for (_, model) in &mut self.space {
                if model.as_deref().is_some_and(|name| kept.contains(name)) {
                    *model = None;
                }
            }
        }
        // Leave spare simulations alone. Only sync a solver that still
        // has a collider for this exact generation of a removed entity.
        let mut projected = world.clone();
        state.visit_mut(&mut |item| {
            #[cfg(feature = "physics-flat")]
            if let Some(physics) = item.downcast_mut::<crate::physics::Physics2>()
                && self.flat.iter().chain(&self.instances).any(|id| physics.has_collider(*id))
            {
                physics.sync(&mut projected);
            }
            #[cfg(feature = "physics")]
            if let Some(physics) = item.downcast_mut::<Physics>() {
                let mut changed = self.instances.iter().any(|id| physics.has_collider(*id));
                let mut lost = BTreeSet::new();
                for (id, model) in &self.space {
                    if physics.has_collider(*id) {
                        changed = true;
                        if let Some(name) = model {
                            lost.insert(name.as_str());
                        }
                    }
                }
                if changed {
                    if !lost.is_empty() {
                        physics.keep_models(|name| !lost.contains(name));
                    }
                    physics.sync(&mut projected);
                }
            }
        });
    }
}
