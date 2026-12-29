//! Two levels of scenery derived from the files of a map. The game never reads
//! this data back into the world. Each file can be replaced independently.
mod bake;
mod cache;
mod display;

pub(crate) use display::Distant;

use crate::base::Base;
use crate::library::{self, Library};
use crate::scenery::distant::Trees;
use agentengine_assets::{FarModel, Kind};
use agentengine_core::{Fault, Result, Vec3, jobs};
use agentengine_reflect::{Reflect, StateHash};
use agentengine_scene::map::CellFiles;
use agentengine_scene::{Cell, Map};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Also change this when the meaning of an input or a default changes.
const VERSION: u64 = 2;
const SIDE: i32 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Tile {
    x: i32,
    z: i32,
    block: bool,
}

impl Tile {
    fn block(self) -> Self {
        Self { x: self.x.div_euclid(SIDE), z: self.z.div_euclid(SIDE), block: true }
    }

    fn side(self, size: f64) -> f64 {
        if self.block { size * f64::from(SIDE) } else { size }
    }

    fn origin(self, size: f64) -> Vec3 {
        let center = |n| ((f64::from(n) + 0.5) * self.side(size)) as f32;
        Vec3::new(center(self.x), 0., center(self.z))
    }

    fn name(self) -> String {
        let kind = if self.block { "block" } else { "cell" };
        format!("{kind}_{}_{}", self.x, self.z)
    }
}

pub(crate) fn stream_names(x: i32, z: i32) -> [String; 2] {
    let tile = Tile { x, z, block: false };
    [tile, tile.block()].map(|t| format!("far/{}", t.name()))
}

struct Request {
    tile: Tile,
    cells: Vec<Cell>,
    key: u64,
}

struct Inputs {
    files: CellFiles,
    margin: Option<Arc<World>>,
    doors: Vec<Entity>,
    library: library::Common,
    scenes: Arc<agentengine_scene::Scenes>,
    root: PathBuf,
    requests: Vec<Request>,
    packed: bool,
    /// A stock export cannot contain tiles for files installed later.
    layered: bool,
}

struct Picture {
    ground: Option<FarModel>,
    walls: Option<FarModel>,
    trees: Trees,
}

impl Picture {
    fn edge(&self) -> f32 {
        [&self.ground, &self.walls].into_iter().flatten().map(|model| model.edge).fold(0., f32::max)
    }
}

struct Cached {
    key: u64,
    picture: Picture,
}

fn folder(root: &Path, map: &str) -> PathBuf {
    let mut hash = StateHash::new();
    hash.bytes(map.as_bytes());
    root.join("far").join(format!("{:016x}", hash.finish()))
}

impl Inputs {
    fn new(base: &Base, map: &Map, packed: bool) -> Result<Self> {
        let (files, margin, margin_hash) = crate::cell_jobs::scenery(map)?;
        let mut tiles = BTreeMap::<Tile, Vec<Cell>>::new();
        for cell in files.cells() {
            let Cell::Grid(x, z) = *cell else { continue };
            let tile = Tile { x, z, block: false };
            tiles.entry(tile).or_default().push(cell.clone());
            tiles.entry(tile.block()).or_default().push(cell.clone());
        }
        let root = if packed { base.folder.clone() } else { base.folder.join(".x") };
        let root = folder(&root, files.name());
        #[cfg(feature = "mods")]
        let layers = base.library.mods().and_then(|layers| layers.digest());
        #[cfg(feature = "mods")]
        let layered = layers.is_some();
        #[cfg(not(feature = "mods"))]
        let layered = false;
        let mut common = StateHash::new();
        common.word(VERSION);
        // Two layers can both answer the same short name from different paths.
        // Sorted file lists alone cannot say which of them won.
        #[cfg(feature = "mods")]
        if let Some(digest) = layers {
            common.bytes(&digest);
        }
        common.word(files.cell_size().to_bits());
        common.word(margin_hash);
        let doors: Vec<_> = files.doors().collect();
        // A named finish or a change to a model, its pictures or a height
        // field can affect more than one cell. Scene inputs are local below.
        if !tiles.is_empty() {
            for kind in [Kind::Model, Kind::Texture, Kind::Numbers] {
                for path in base.library.list(kind, "") {
                    common.bytes(path.as_bytes());
                    let blob = base.library.asset_blob(kind, &path).ok_or_else(|| {
                        Fault::new(format!("asset {path} changed during the cook of map {}", files.name()))
                            .fix("finish saving the assets and run the cook again")
                    })?;
                    common.bytes(blob.as_bytes());
                }
            }
            let mut include = |path: &str, text: &str| {
                common.bytes(path.as_bytes());
                common.bytes(text.as_bytes());
            };
            for (_, path, text) in base.library.texts("materials")? {
                include(&path, &text);
            }
            if layered {
                for name in base.scenes.prefabs() {
                    let path = format!("prefabs/{name}.toml");
                    if let Some(text) = base.scenes.text(&path) {
                        include(&path, text);
                    }
                }
            } else {
                for (_, path, text) in base.library.texts("prefabs")? {
                    include(&path, &text);
                }
            }
        }
        let common = common.finish();
        let requests = tiles
            .into_iter()
            .map(|(tile, cells)| {
                let mut hash = StateHash::new();
                hash.word(common);
                hash.bytes(tile.name().as_bytes());
                for cell in &cells {
                    cell.hash_state(&mut hash);
                    hash.word(files.cell_hash(cell).unwrap_or_default());
                    // The map can mark an existing panel as an entrance. A
                    // handle renumbered by an edit elsewhere is still the same
                    // panel in this file.
                    for (i, id) in files.entities(cell).iter().enumerate() {
                        if doors.binary_search(id).is_ok() {
                            hash.word(i as u64);
                        }
                    }
                }
                Request { tile, cells, key: hash.finish() }
            })
            .collect();
        Ok(Self {
            files,
            margin,
            doors,
            library: base.library.common(),
            scenes: base.scenes.clone(),
            root,
            requests,
            packed,
            layered,
        })
    }
}

/// Run only for an explicit cook or an export. A room and its peers compare
/// the original assets, without the cache or the choice of rendering quality.
#[cfg(not(feature = "packaged"))]
pub(crate) fn cook(base: &Base, out: Option<&Path>) -> Result<serde_json::Value> {
    let (mut maps, mut cells, mut groups, mut bytes) = (0usize, 0usize, 0usize, 0usize);
    for name in base.scenes.maps() {
        let map = base.scenes.map(&base.types, name).map_err(crate::base::shown)?;
        let inputs = Inputs::new(base, &map, false)?;
        let root = out.map(|out| folder(out, name));
        let sizes = jobs::map(&inputs.requests, |request| -> Result<usize> {
            let (_, data) = inputs.tile(request)?;
            if let Some(root) = &root {
                cache::write(root, request.tile, &data)?;
            }
            Ok(data.len())
        });
        for (request, size) in inputs.requests.iter().zip(sizes) {
            bytes += size?;
            if request.tile.block {
                groups += 1;
            } else {
                cells += 1;
            }
        }
        maps += 1;
    }
    Ok(serde_json::json!({ "maps": maps, "cells": cells, "groups": groups, "bytes": bytes }))
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
