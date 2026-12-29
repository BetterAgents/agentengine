//! The material shaders and skin layouts of a whole map, before even the first grid cell arrives.
//! Keep the index beside the pack so it does not change the assets compared by peers.
use crate::base::{Base, shown};
use crate::{Camera, Light, Material, Mesh, Sky, Sway, Trail, Water};
use agentengine_animation::{Animator, Graph, twist::Skin};
use agentengine_core::{Fault, Result};
use agentengine_land::{Decal, Grass, Scatter, Terrain, TerrainLook};
use agentengine_particles::Emitter;
use agentengine_reflect::{Component, Reader, Reflect, StateHash, Value, serde_json};
use agentengine_render::skin::Blend;
use agentengine_scene::Map;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(feature = "packaged"))]
use std::path::Path;

const FILE: &str = "map-shaders.json";
// Change this when the choice of shaders changes, even if the file format stays the same.
const VERSION: u32 = 5;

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

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Names {
    shaders: Vec<String>,
    skins: Skins,
}

impl Names {
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.shaders.iter()
    }

    pub fn layouts(&self) -> impl Iterator<Item = (Blend, bool)> {
        let skins = &self.skins;
        [(skins.dual, (Blend::Dual, false)), (skins.linear8, (Blend::Linear, true)), (skins.dual8, (Blend::Dual, true))]
            .into_iter()
            .filter_map(|(needed, layout)| needed.then_some(layout))
    }

    pub fn covers(&self, next: &Self) -> bool {
        next.layouts().all(|layout| self.layouts().any(|loaded| loaded == layout))
            && next.iter().all(|name| self.shaders.binary_search(name).is_ok())
    }
}

/// Linear with four joints is always ready. The other layouts are opt-in.
#[derive(Default, Debug, PartialEq, Eq, Reflect)]
struct Skins {
    dual: bool,
    linear8: bool,
    dual8: bool,
    /// Check the blobs when reading an exported index, without decoding any models in play.
    inputs: Vec<String>,
}

fn skins(
    base: &Base,
    graphs: BTreeMap<String, BTreeSet<String>>,
    mut report: impl FnMut(Fault) -> Result<()>,
) -> Result<Skins> {
    let mut needed = Skins::default();
    if graphs.is_empty() {
        return Ok(needed);
    }
    let mut widths = BTreeMap::new();
    for (name, models) in graphs {
        let path = format!("{}/{name}.toml", crate::figures::FOLDER);
        let file = match base.library.graph_text(&name) {
            Ok(file) => file,
            Err(fault) => {
                report(fault)?;
                continue;
            }
        };
        let text = file.as_ref().map(|(_, text)| text.as_str());
        let Some(text) = text.or_else(|| crate::figures::source(&name)) else {
            report(
                Fault::new(format!("there is no graph `{name}`"))
                    .at(format!("assets/{path}"), 0)
                    .fix("write the graph or leave it out of the animator"),
            )?;
            continue;
        };
        let graph = match Graph::parse(&format!("assets/{path}"), text) {
            Ok(graph) => graph,
            Err(faults) => {
                for fault in faults {
                    report(fault)?;
                }
                continue;
            }
        };
        let figure = graph.figure;
        needed.inputs.push(path);
        for model in models {
            // Only an explicit request for eight joints needs to inspect the model at load or export.
            let eight = if figure.joints != 8 || model == "mannequin" {
                false
            } else if let Some(&wide) = widths.get(&model) {
                wide
            } else {
                let (path, file) = match base.library.find::<agentengine_assets::Model>(&model) {
                    Ok(found) => found,
                    Err(fault) => {
                        report(fault)?;
                        continue;
                    }
                };
                needed.inputs.push(path);
                widths.insert(model, file.eight_joints);
                file.eight_joints
            };
            match (figure.skin, eight) {
                (Skin::Linear, false) => {}
                (Skin::Linear, true) => needed.linear8 = true,
                (_, false) => needed.dual = true,
                (_, true) => needed.dual8 = true,
            }
        }
    }
    Ok(needed)
}

/// Ask once on loading a map and again after a change to its files. A development
/// session can use ordinary files or a fixed set of cooked files in a live room.
pub(crate) fn names(base: &Base, map: &Map) -> Result<Names> {
    if cfg!(feature = "packaged") {
        return read(base, map);
    }
    // Keep finding the layouts of valid edits even while a different graph is broken.
    let (shaders, _) = collect_with(base, map, |fault| {
        base.library.fault(fault);
        Ok(())
    })?;
    Ok(shaders)
}

fn declared(base: &Base) -> (BTreeSet<String>, BTreeSet<(String, String)>) {
    let settings = crate::Settings::by(base.kind);
    (settings.map_prefabs.into_iter().collect(), settings.map_figures.into_iter().collect())
}

#[cfg(not(feature = "packaged"))]
fn collect(base: &Base, map: &Map) -> Result<(Names, Vec<String>)> {
    collect_with(base, map, Err)
}

fn collect_with(base: &Base, map: &Map, mut report: impl FnMut(Fault) -> Result<()>) -> Result<(Names, Vec<String>)> {
    let mut kinds = BTreeSet::new();
    let mut shaders = BTreeSet::new();
    let mut graphs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let (mut prefabs, figures) = declared(base);
    for fault in base.library.check_figures(&figures) {
        report(fault)?;
    }
    for (model, graph) in figures {
        kinds.insert(Animator::NAME);
        if !model.is_empty() && !graph.is_empty() {
            graphs.entry(graph).or_default().insert(model);
        }
    }
    let mut visited = BTreeSet::new();
    let mut visit = |path: &str, prefabs: &mut BTreeSet<String>| {
        base.scenes
            .visit_components(&base.types, path, |component| {
                kinds.insert(component.name());
                if let Some(animator) = component.get::<Animator>()
                    && !animator.graph.is_empty()
                    && !animator.model.is_empty()
                {
                    graphs.entry(animator.graph.clone()).or_default().insert(animator.model.clone());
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
    // Planted or spawned later. Ordinary instances are already in the scene template.
    while let Some(name) = prefabs.pop_first() {
        if visited.insert(name.clone()) {
            visit(&format!("prefabs/{name}.toml"), &mut prefabs)?;
        }
    }
    for &(kind, family) in FAMILIES {
        if kinds.contains(kind) {
            shaders.extend(family.iter().copied());
        }
    }
    if kinds.contains(Mesh::NAME) || kinds.contains(Terrain::NAME) {
        shaders.insert("soft_model");
    }
    if !shaders.is_empty() {
        shaders.extend(VIEW.iter().copied());
    }
    let names =
        Names { shaders: shaders.into_iter().map(str::to_owned).collect(), skins: skins(base, graphs, report)? };
    Ok((names, visited.into_iter().collect()))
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
    skins: Skins,
    planted: Vec<String>,
    check: u64,
}

// Catch a damaged list even if it still consists of valid shader names.
fn check(base: &Base, map: &Map, names: &Names, planted: &[String]) -> Result<u64> {
    let mut hash = StateHash::new();
    hash.bytes(map.name().as_bytes());
    hash.word(map.files_hash());
    hash.word(names.shaders.len() as u64);
    for name in names.iter() {
        hash.bytes(name.as_bytes());
    }
    names.skins.hash_state(&mut hash);
    if !names.skins.inputs.is_empty() {
        let assets = base.library.assets();
        for path in &names.skins.inputs {
            let blob = assets.as_ref().and_then(|assets| assets.blob(path));
            hash.bytes(blob.as_deref().unwrap_or_default().as_bytes());
        }
    }
    // A change to the game's declarations can require a new layout with the same pack.
    let (prefabs, figures) = declared(base);
    hash.word(prefabs.len() as u64);
    for name in prefabs {
        hash.word(name.len() as u64);
        hash.bytes(name.as_bytes());
    }
    hash.word(figures.len() as u64);
    for (model, graph) in figures {
        for name in [model, graph] {
            hash.word(name.len() as u64);
            hash.bytes(name.as_bytes());
        }
    }
    // The map's files hash covers ordinary instances. Check the others separately,
    // including the parts they inherit.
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
        let (names, planted) = collect(base, &map)?;
        let check = check(base, &map, &names, &planted).map_err(shown)?;
        let entry = Entry { files: map.files_hash(), shaders: names.shaders, skins: names.skins, planted, check };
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
pub(super) fn read(base: &Base, map: &Map) -> Result<Names> {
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
    let names = Names { shaders: entry.shaders, skins: entry.skins };
    let expected = check(base, map, &names, &entry.planted).map_err(|e| bad(&e.to_string()))?;
    if !names.shaders.is_sorted_by(|a, b| a < b) || entry.check != expected {
        return Err(bad("the shader list is damaged or out of date"));
    }
    Ok(names)
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
