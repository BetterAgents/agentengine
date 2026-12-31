//! The material shaders of a whole map, before even the first grid cell arrives.
//! Keep the index beside the pack so it does not change the assets compared by peers.
use crate::base::{Base, shown};
use crate::{Camera, Light, Material, Mesh, Sky, Sway, Trail, Water};
use agentengine_animation::Animator;
use agentengine_core::{Fault, Result};
use agentengine_land::{Decal, Grass, Scatter, Terrain, TerrainLook};
use agentengine_particles::Emitter;
use agentengine_reflect::{Component, Reader, Reflect, StateHash, Value, serde_json};
use agentengine_scene::Map;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(feature = "packaged"))]
use std::path::Path;

mod lighting;
pub(crate) use lighting::{Own, Reach};

const FILE: &str = "map-shaders.json";
// Change this when the choice of shaders changes, even if the file format stays the same.
const VERSION: u32 = 2;

// A material can come from another file, a model can have several finishes, and a
// neighbouring cell can wet a surface. Cover the family without opening any art.
const MODEL: &[&str] = &[
    "soft",
    "rich",
    "soft_model",
    "soft_model_double",
    "soft_model_cut",
    "soft_model_blend",
    "soft_model_wet",
    "soft_model_double_wet",
];
const VIEW: &[&str] = &["studio", "grade", "contact"];
const FAMILIES: &[(&str, &[&str])] = &[
    (Camera::NAME, VIEW),
    (Light::NAME, VIEW),
    (Emitter::NAME, VIEW),
    (Sky::NAME, &["gradient_sky", "stars", "picture_sky", "empty_sky"]),
    // A camera can fade any mesh between the eye and its target.
    (Mesh::NAME, &["soft", "rich", "veil"]),
    (Animator::NAME, MODEL),
    (Material::NAME, &["soft", "soft_glass", "rich", "rich_cut", "tinted", "film"]),
    (Sway::NAME, &["rich_sway", "rich_cut_sway"]),
    (Trail::NAME, &["trail", "trail_glow"]),
    (Terrain::NAME, &["terrain", "bank"]),
    (TerrainLook::NAME, &["bank"]),
    (Grass::NAME, &["grass"]),
    (Scatter::NAME, &["foliage", "foliage_wet", "canopy"]),
    (Decal::NAME, &["decal"]),
    (Water::NAME, &["water", "water_fall", "water_contact", "water_optics", "submerged"]),
];

#[cfg(feature = "mods")]
pub(crate) use crate::mods::Brings;
/// Without mods nothing comes that no file of the game tells.
#[cfg(not(feature = "mods"))]
pub(crate) enum Brings {}
#[cfg(not(feature = "mods"))]
impl Brings {
    pub fn has(&self, _: &str) -> bool {
        match *self {}
    }
    pub fn removes(&self) -> bool {
        match *self {}
    }
    pub fn prefabs(&self, _: &agentengine_scene::Scenes) -> Vec<String> {
        match *self {}
    }
}

/// Of a game without a map, where nobody has looked for what will come: the shaders of all that mods can bring.
pub(crate) fn brought(brings: &Brings) -> Vec<String> {
    let mut shaders = BTreeSet::new();
    add(&BTreeSet::new(), Some(brings), &mut shaders);
    shaders.into_iter().map(str::to_owned).collect()
}

/// Ask once on loading a map and again after a change to its files. A development
/// session can use ordinary files or a fixed set of cooked files in a live room.
pub(crate) fn names(base: &Base, map: &Map, brings: Option<&Brings>) -> Result<Vec<String>> {
    // Whoever has written the files does not know what a mod brings.
    if brings.is_some() {
        return collect(base, map, brings).map(|(shaders, _)| shaders);
    }
    // The exported list describes stock files. Collect the resolved prefabs while loading.
    #[cfg(feature = "mods")]
    if base.layers.is_some() {
        return collect(base, map, None).map(|(shaders, _)| shaders);
    }
    if cfg!(feature = "packaged") {
        return read(base, map);
    }
    let (shaders, _) = collect(base, map, None)?;
    Ok(shaders)
}

/// The renderer cannot know where a game writes what its map will show.
pub(crate) fn late(fault: Fault) -> Fault {
    let Some(what) = fault.cause.strip_prefix("Unloaded ").and_then(|cause| cause.strip_suffix(" in play")) else {
        return fault;
    };
    let fix = if what.starts_with("shader ") {
        "A map loads the materials in its cells before its first picture. Put something with this one into a cell"
    } else {
        "A map loads the light, air and effects of its cells before its first picture. Write what only the code adds \
         into a cell, or into a prefab with `spawned = true`"
    };
    Fault { fix: fix.into(), ..fault }
}

/// The shaders that these components can need, and those of what mods bring.
fn add(kinds: &BTreeSet<&str>, brings: Option<&Brings>, shaders: &mut BTreeSet<&'static str>) {
    let comes = |kind: &str| brings.is_some_and(|brings| brings.has(kind));
    for &(kind, family) in FAMILIES {
        if kinds.contains(kind) || comes(kind) {
            shaders.extend(family.iter().copied());
        }
    }
    // Of any file, and with any sky.
    if comes(Mesh::NAME) || comes(Sky::NAME) {
        shaders.extend(MODEL.iter().copied());
    }
    if kinds.contains(Mesh::NAME) || kinds.contains(Terrain::NAME) {
        shaders.insert("soft_model");
    }
    if !shaders.is_empty() {
        shaders.extend(VIEW.iter().copied());
    }
}

fn collect(base: &Base, map: &Map, brings: Option<&Brings>) -> Result<(Vec<String>, Vec<String>)> {
    let mut kinds = BTreeSet::new();
    let mut shaders = BTreeSet::new();
    let mut prefabs = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut visit = |path: &str, prefabs: &mut BTreeSet<String>| {
        base.scenes
            .visit_components(&base.types, path, |component| {
                kinds.insert(component.name());
                // Its parts can have any material.
                if base.types.mesh_types().iter().any(|kind| kind.name == component.name()) {
                    kinds.extend([Mesh::NAME, Material::NAME]);
                }
                if matches!(component.get::<Mesh>(), Some(Mesh::Model { .. })) {
                    shaders.extend(MODEL.iter().copied());
                }
                if let Some(sky) = component.get::<Sky>()
                    && sky.backdrop.unwrap_or_else(|| sky.naturalistic())
                {
                    shaders.extend(["soft_model", "soft_model_cut"]);
                }
                if let Some(scatter) = component.get::<Scatter>() {
                    prefabs.extend(scatter.prefabs.iter().cloned());
                    if !scatter.models.is_empty() {
                        shaders.extend(["soft", "rich", "rich_cut"]);
                    }
                }
            })
            .map_err(shown)
    };
    for scene in map.cells().filter_map(|cell| map.scene(cell)) {
        visit(&format!("scenes/{scene}.toml"), &mut prefabs)?;
    }
    // Whoever spawns one gets its fault there.
    let spawned: BTreeSet<_> = brings.into_iter().flat_map(|brings| brings.prefabs(&base.scenes)).collect();
    prefabs.extend(spawned.iter().cloned());
    // These are planted later. Ordinary prefab instances are already in the scene template.
    while let Some(name) = prefabs.pop_first() {
        if visited.insert(name.clone()) {
            let seen = visit(&format!("prefabs/{name}.toml"), &mut prefabs);
            if !spawned.contains(&name) {
                seen?;
            }
        }
    }
    add(&kinds, brings, &mut shaders);
    Ok((shaders.into_iter().map(str::to_owned).collect(), visited.into_iter().collect()))
}

#[derive(Reflect)]
struct Index {
    version: u32,
    maps: BTreeMap<String, Entry>,
}

#[derive(Reflect)]
struct Entry {
    files: u64,
    shaders: Vec<String>,
    planted: Vec<String>,
    check: u64,
}

// Catch a damaged list even if it still consists of valid shader names.
fn check(base: &Base, map: &Map, shaders: &[String], planted: &[String]) -> Result<u64> {
    let mut hash = StateHash::new();
    hash.bytes(map.name().as_bytes());
    hash.word(map.files_hash());
    hash.word(shaders.len() as u64);
    for name in shaders {
        hash.bytes(name.as_bytes());
    }
    // The map's files hash covers ordinary prefab instances. Only the prefabs
    // planted later need a separate check, including the parts they inherit.
    for name in planted {
        hash.bytes(name.as_bytes());
        base.scenes.visit_components(&base.types, &format!("prefabs/{name}.toml"), |component| {
            hash.bytes(component.name().as_bytes());
            component.item().hash_state(&mut hash);
        })?;
    }
    Ok(hash.finish())
}

#[cfg(not(feature = "packaged"))]
pub(crate) fn write(base: &Base, folder: &Path) -> Result<()> {
    let mut index = Index { version: VERSION, maps: BTreeMap::new() };
    for name in base.scenes.maps() {
        let map = base.scenes.map(&base.types, name).map_err(shown)?;
        let (shaders, planted) = collect(base, &map, None)?;
        let check = check(base, &map, &shaders, &planted).map_err(shown)?;
        let entry = Entry { files: map.files_hash(), shaders, planted, check };
        index.maps.insert(name.to_owned(), entry);
    }
    let path = folder.join(FILE);
    let result = if index.maps.is_empty() {
        // A previous export to this folder may have had maps.
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    } else {
        std::fs::write(&path, index.to_save().to_string())
    };
    result.map_err(|e| Fault::from(e).at(path.display().to_string(), 0).fix("export to a writable folder"))
}

/// Read an exported map's list, checking that it belongs to the same files.
pub(super) fn read(base: &Base, map: &Map) -> Result<Vec<String>> {
    let bad = |cause: &str| {
        Fault::new(format!("shader index for map `{}`: {cause}", map.name()))
            .at(FILE, 0)
            .fix("export the game again and keep map-shaders.json beside its matching assets.pack")
    };
    let bytes = std::fs::read(base.folder.join(FILE)).map_err(|e| bad(&e.to_string()))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| bad(&e.to_string()))?;
    let mut reader = Reader::strict();
    let index = Index::from_value(&value, &mut reader);
    reader.finish().map_err(|e| bad(&e.to_string()))?;
    let mut index = index.ok_or_else(|| bad("invalid contents"))?;
    if index.version != VERSION {
        return Err(bad(&format!("version {} instead of {VERSION}", index.version)));
    }
    let entry = index.maps.remove(map.name()).ok_or_else(|| bad("no entry for this map"))?;
    if entry.files != map.files_hash() {
        return Err(bad("the map files have changed"));
    }
    for name in &entry.shaders {
        if !FAMILIES.iter().any(|(_, family)| family.contains(&name.as_str())) {
            return Err(bad(&format!("unknown shader `{name}`")));
        }
    }
    let expected = check(base, map, &entry.shaders, &entry.planted).map_err(|e| bad(&e.to_string()))?;
    if !entry.shaders.is_sorted_by(|a, b| a < b) || entry.check != expected {
        return Err(bad("the shader list is damaged or out of date"));
    }
    Ok(entry.shaders)
}

#[cfg(all(test, not(feature = "packaged")))]
mod arrivals;
#[cfg(all(test, not(feature = "packaged")))]
mod tests;
