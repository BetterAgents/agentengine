//! Distant render nodes live outside simulation. Keep the previous set through
//! an edit and replace only the changed tiles, in coordinate order.
use super::{BTreeMap, Base, Cell, FarModel, Fault, Inputs, Library, Map, Picture, Result, Tile, jobs};
use crate::stage::Stage;
use agentengine_render::{CellDetail, DistantBlock, DistantLevel, DrawCell, Node, NodeId, Scene, models};
use std::collections::{BTreeSet, HashSet};
use std::sync::mpsc::TryRecvError;

#[derive(PartialEq)]
struct Source {
    name: String,
    files: u64,
    version: u32,
    natural: bool,
}

struct Ready {
    key: u64,
    error: f32,
    nodes: Vec<Node>,
}

struct Held {
    key: u64,
    level: DistantLevel,
    nodes: Vec<NodeId>,
}

struct Change {
    tiles: BTreeSet<Tile>,
    replacements: Vec<(Tile, Ready)>,
}

#[derive(Default)]
pub(crate) struct Distant {
    source: Option<Source>,
    displayed: BTreeMap<Tile, Held>,
    live: BTreeSet<Tile>,
    job: Option<jobs::Pending<Result<Change>>>,
    queued: Option<(Inputs, bool)>,
    failed: Option<Fault>,
}

impl Picture {
    fn nodes(&self, library: &Library, natural: bool) -> Result<Vec<Node>> {
        fn model(data: &FarModel) -> Result<Node> {
            let atlas = crate::textures::convert("far", &data.atlas, &[])?;
            let materials = (0..data.model.materials.len())
                .map(|i| models::soft_material(&data.model, i, |_| Ok(atlas.clone())))
                .collect::<Result<Vec<_>>>()?;
            Ok(Node::from(models::mesh(&data.model, &materials)?))
        }
        let mut nodes = [&self.ground, &self.walls].into_iter().flatten().map(model).collect::<Result<Vec<_>>>()?;
        nodes.extend(self.trees.nodes(library, natural)?);
        Ok(nodes)
    }
}

impl Inputs {
    fn build(&self, previous: &BTreeMap<Tile, u64>, natural: bool) -> Result<Change> {
        let tiles = self.requests.iter().map(|r| r.tile).collect();
        let work: Vec<_> = self.requests.iter().filter(|r| previous.get(&r.tile) != Some(&r.key)).collect();
        let replacements = jobs::map(&work, |request| {
            let (cached, _) = self.tile(request)?;
            let error = cached.picture.edge();
            let mut nodes = cached.picture.nodes(&Library::with(self.library.clone()), natural)?;
            let origin = request.tile.origin(self.files.cell_size());
            for node in &mut nodes {
                node.transform.origin += origin;
            }
            Ok((request.tile, Ready { key: cached.key, error, nodes }))
        })
        .into_iter()
        .collect::<Result<_>>()?;
        Ok(Change { tiles, replacements })
    }
}

impl Distant {
    /// Keep the stable roots and their uploads when live materials are forgotten.
    pub fn retain(&self, scene: &mut Scene) {
        let kept: HashSet<_> = self.displayed.values().flat_map(|h| h.nodes.iter().copied()).collect();
        for id in scene.roots().to_vec() {
            if !kept.contains(&id) {
                scene.remove(id);
            }
        }
        scene.again.clear();
    }

    pub fn clear(stage: &mut Stage) {
        if let Some(layer) = stage.distant.take() {
            for held in layer.displayed.into_values() {
                for id in held.nodes {
                    stage.scene.remove(id);
                }
            }
            stage.scene.set_distant(Vec::new());
        }
    }

    /// A headless game can have finished a cook without drawing a new frame.
    /// Pick up that result here, but never judge an earlier set of files.
    pub fn check(stage: &mut Stage, base: &Base, map: &Map) -> Result<()> {
        let Some(source) = stage.distant.as_ref().and_then(|layer| layer.source.as_ref()) else {
            return Ok(());
        };
        let natural = source.natural;
        Self::sync(stage, base, map, natural, false)?;
        stage.distant.as_ref().map_or(Ok(()), |layer| layer.current())
    }

    pub(super) fn current(&self) -> Result<()> {
        if let Some(fault) = &self.failed {
            return Err(fault.clone());
        }
        if self.job.is_some() {
            return Err(Fault::new("the distant scenery is out of date")
                .fix("wait for the map cook to finish or run agentengine cook --far"));
        }
        Ok(())
    }

    pub fn sync(stage: &mut Stage, base: &Base, map: &Map, natural: bool, exact: bool) -> Result<()> {
        let layer = stage.distant.get_or_insert_with(Default::default);
        let version = base.library.version();
        let fresh = layer.source.as_ref().is_none_or(|s| s.name != map.name());
        let changed = fresh
            || layer
                .source
                .as_ref()
                .is_some_and(|s| s.version != version || s.files != map.files_hash() || s.natural != natural);
        let mut installed = false;
        if changed {
            let inputs = Inputs::new(base, map, cfg!(feature = "packaged"))?;
            // Opening the stock can also report unrelated edits, such as a broken animation.
            // Leave those with the editor. A tile must answer only for its own scenery.
            if !cfg!(feature = "packaged") {
                base.library.collect_stock_faults();
            }
            let reset = fresh || layer.source.as_ref().is_some_and(|s| s.natural != natural);
            layer.source = Some(Source { name: map.name().into(), files: map.files_hash(), version, natural });
            layer.failed = None;
            if fresh {
                layer.job = None;
                layer.queued = None;
                let change = inputs.build(&BTreeMap::new(), natural);
                layer.accept(change, &mut stage.scene, map.cell_size())?;
                installed = true;
            } else if layer.job.is_some() {
                // Save only the latest edit. One worker writes a cache at a time.
                layer.queued = Some((inputs, natural));
            } else {
                layer.start(inputs, natural, reset);
            }
        }
        while let Some(job) = layer.job.take() {
            let completed = if exact {
                job.collect()
            } else {
                match job.try_collect() {
                    Ok(change) => Some(change),
                    Err(TryRecvError::Empty) => {
                        layer.job = Some(job);
                        break;
                    }
                    Err(TryRecvError::Disconnected) => None,
                }
            };
            if let Some((next, natural)) = layer.queued.take() {
                layer.start(next, natural, true);
                continue;
            }
            let result = completed.unwrap_or_else(|| {
                Err(Fault::new("the distant scenery worker stopped")
                    .fix("run agentengine cook --far to check the map files"))
            });
            layer.accept(result, &mut stage.scene, map.cell_size())?;
            installed = true;
        }
        if let Some(fault) = &layer.failed {
            return Err(fault.clone());
        }
        if layer.job.is_some() {
            stage.faults.push(
                Fault::new(format!("warning: map {} shows its previous distant scenery during a cook", map.name()))
                    .fix("wait for the map cook to finish before judging the picture"),
            );
        }
        let live = map
            .live()
            .filter_map(|cell| match cell {
                Cell::Grid(x, z) if map.fully_present(cell) => Some(Tile { x: *x, z: *z, block: false }),
                _ => None,
            })
            .collect();
        if installed || layer.live != live {
            layer.live = live;
            stage.scene.set_distant(layer.blocks());
        }
        if installed || exact {
            let roots: Vec<_> = layer.displayed.values().flat_map(|h| h.nodes.iter().copied()).collect();
            stage.scene.order(&roots)?;
        }
        Ok(())
    }

    fn start(&mut self, inputs: Inputs, natural: bool, reset: bool) {
        let previous =
            if reset { BTreeMap::new() } else { self.displayed.iter().map(|(&tile, data)| (tile, data.key)).collect() };
        self.job = Some(jobs::Pending::isolated(move || inputs.build(&previous, natural)));
    }

    fn accept(&mut self, result: Result<Change>, scene: &mut Scene, size: f64) -> Result<()> {
        let change = result.inspect_err(|fault| self.failed = Some(fault.clone()))?;
        self.displayed.retain(|tile, data| {
            if change.tiles.contains(tile) {
                return true;
            }
            for &id in &data.nodes {
                scene.remove(id);
            }
            false
        });
        for (tile, ready) in change.replacements {
            if let Some(data) = self.displayed.remove(&tile) {
                for id in data.nodes {
                    scene.remove(id);
                }
            }
            let side = tile.side(size);
            let level = DistantLevel {
                name: format!("far/{}", tile.name()).into(),
                corner: [tile.x, tile.z].map(|n| f64::from(n) * side),
                error: ready.error,
                side,
            };
            let nodes = ready
                .nodes
                .into_iter()
                .map(|node| {
                    let id = scene.add(node);
                    scene.set_cell(id, Some(DrawCell { name: level.name.clone(), door: false }));
                    id
                })
                .collect();
            self.displayed.insert(tile, Held { key: ready.key, level, nodes });
        }
        Ok(())
    }

    fn blocks(&self) -> Vec<DistantBlock> {
        let mut children = BTreeMap::<Tile, Vec<CellDetail>>::new();
        for (&tile, data) in &self.displayed {
            if tile.block || data.nodes.is_empty() {
                continue;
            }
            children.entry(tile.block()).or_default().push(CellDetail {
                near: crate::scenery::cell(&Cell::Grid(tile.x, tile.z)).name,
                live: self.live.contains(&tile),
                far: data.level.clone(),
            });
        }
        children
            .into_iter()
            .filter_map(|(tile, cells)| {
                let parent = self.displayed.get(&tile)?;
                Some(DistantBlock { far: parent.level.clone(), cells })
            })
            .collect()
    }
}
