//! Connectivity inside a rectangle of tiles. A worker's row is a one-row
//! rectangle. Keep its local components and only join across its boundary
//! when the positions of the rows in the mesh change.
use super::{Index, Tile};

#[derive(Clone, Copy, Debug, Default)]
struct Start {
    poly: u32,
    door: u32,
    thin: u32,
}

#[derive(Debug)]
struct Crossing {
    from: u32,
    tile: u32,
    side: u8,
    to: u32,
}

#[derive(Debug)]
pub(super) struct Graph {
    /// The first numbers in each tile and one past the end.
    starts: Vec<Start>,
    /// Parents in the two forests, always the least number in a component at the root.
    island: Vec<u32>,
    thin: Vec<u32>,
    /// In polygon order, independent of which components eventually meet.
    size: Vec<f32>,
    thin_of: Vec<u32>,
    across: Vec<Crossing>,
    thin_across: Vec<Crossing>,
}

/// Follow the parts of a group up to the one that stands for all.
fn root(parent: &mut [u32], mut item: u32) -> u32 {
    while parent[item as usize] != item {
        parent[item as usize] = parent[parent[item as usize] as usize];
        item = parent[item as usize];
    }
    item
}
fn unite(parent: &mut [u32], a: u32, b: u32) {
    if parent[a as usize] == parent[b as usize] {
        return;
    }
    let (a, b) = (root(parent, a), root(parent, b));
    parent[a.max(b) as usize] = a.min(b);
}

impl Graph {
    fn empty(tiles: usize, polys: usize, thin: usize) -> Self {
        let mut starts = Vec::with_capacity(tiles + 1);
        starts.push(Start::default());
        Self {
            starts,
            island: Vec::with_capacity(polys),
            thin: Vec::with_capacity(thin),
            size: Vec::with_capacity(polys),
            thin_of: Vec::with_capacity(polys),
            across: Vec::new(),
            thin_across: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn storage(&self) -> usize {
        self.starts.capacity() * size_of::<Start>()
            + (self.island.capacity() + self.thin.capacity() + self.thin_of.capacity()) * size_of::<u32>()
            + self.size.capacity() * size_of::<f32>()
            + (self.across.capacity() + self.thin_across.capacity()) * size_of::<Crossing>()
    }

    fn end(&self) -> Start {
        *self.starts.last().unwrap()
    }

    pub(super) fn new(tiles: &[Tile], width: usize) -> Self {
        let mut graph = Self::empty(tiles.len(), 0, 0);
        for tile in tiles {
            let start = graph.end();
            graph.starts.push(Start {
                poly: start.poly + tile.polys.len() as u32,
                door: start.door + tile.links.portals.len() as u32,
                thin: start.thin + u32::from(tile.highest_thin) + 1,
            });
        }
        let end = graph.end();
        graph.island.extend(0..end.poly);
        graph.thin.extend(0..end.thin);
        graph.size.reserve_exact(end.poly as usize);
        graph.thin_of.reserve_exact(end.poly as usize);
        for (i, tile) in tiles.iter().enumerate() {
            let here = graph.starts[i];
            let other = |side| match side {
                1 if i + width < tiles.len() => Some(i + width),
                2 if i % width + 1 < width => Some(i + 1),
                4 => Some(i),
                _ => None,
            };
            for (local, poly) in tile.polys.iter().enumerate() {
                graph.size.push(poly.size);
                graph.thin_of.push(here.thin + u32::from(tile.thin_of[local]));
                let from = here.poly + local as u32;
                for portal in tile.portals_of(local) {
                    // Both tiles test the same pair of gates at the same
                    // heights. One direction suffices for connectivity, just
                    // as for the thin joins. Keep every portal for searches.
                    if matches!(portal.side, 0 | 3) {
                        continue;
                    }
                    if let Some(other) = other(portal.side) {
                        unite(&mut graph.island, from, graph.starts[other].poly + portal.poly);
                    } else {
                        graph.across.push(Crossing { from, tile: i as u32, side: portal.side, to: portal.poly });
                    }
                }
            }
            for &(side, a, b) in &tile.links.thin {
                let (from, to) = (here.thin + u32::from(a), u32::from(b));
                if let Some(other) = other(side) {
                    unite(&mut graph.thin, from, graph.starts[other].thin + to);
                } else {
                    graph.thin_across.push(Crossing { from, tile: i as u32, side, to });
                }
            }
        }
        graph
    }

    pub(super) fn join<'a>(
        rows: impl Iterator<Item = &'a Graph> + Clone,
        destination: impl Fn(usize, u8) -> usize,
    ) -> Self {
        let (mut tiles, mut polys, mut thin) = (0, 0, 0);
        for row in rows.clone() {
            tiles += row.starts.len() - 1;
            polys += row.island.len();
            thin += row.thin.len();
        }
        let mut graph = Self::empty(tiles, polys, thin);
        for row in rows.clone() {
            let base = graph.end();
            graph.starts.extend(row.starts[1..].iter().map(|s| Start {
                poly: s.poly + base.poly,
                door: s.door + base.door,
                thin: s.thin + base.thin,
            }));
            graph.island.extend(row.island.iter().map(|p| p + base.poly));
            graph.thin.extend(row.thin.iter().map(|p| p + base.thin));
            graph.thin_of.extend(row.thin_of.iter().map(|p| p + base.thin));
            graph.size.extend_from_slice(&row.size);
        }
        let mut first = 0;
        for row in rows {
            let base = graph.starts[first];
            let other = |edge: &Crossing| graph.starts[destination(first + edge.tile as usize, edge.side)];
            for edge in &row.across {
                unite(&mut graph.island, base.poly + edge.from, other(edge).poly + edge.to);
            }
            for edge in &row.thin_across {
                unite(&mut graph.thin, base.thin + edge.from, other(edge).thin + edge.to);
            }
            first += row.starts.len() - 1;
        }
        graph
    }

    pub(super) fn number(&self, index: &mut Index) {
        index.first = self.starts.iter().map(|s| s.poly).collect();
        index.doors = self.starts.iter().map(|s| s.door).collect();
        index.tile_of.clear();
        index.tile_of.reserve_exact(self.island.len());
        for (i, end) in self.starts[1..].iter().enumerate() {
            index.tile_of.resize(end.poly as usize, i as u32);
        }
        if index.tile_of.capacity() > index.tile_of.len() * 2 {
            index.tile_of.shrink_to_fit();
        }
    }

    /// Apply links before deciding which islands are large enough. Add sizes
    /// in polygon order, since changing the grouping can round a sum differently.
    pub(super) fn finish(mut self, index: &mut Index, smallest: f32) {
        for joint in &index.joints {
            unite(&mut self.island, joint.from, joint.to);
            unite(&mut self.thin, self.thin_of[joint.from as usize], self.thin_of[joint.to as usize]);
        }
        // A parent is always at or below its child. In increasing order
        // every earlier parent already holds its final root and running sum.
        for i in 0..self.island.len() {
            let parent = self.island[i] as usize;
            if parent != i {
                let root = self.island[parent];
                self.island[i] = root;
                let area = self.size[i];
                self.size[root as usize] += area;
            }
        }
        for joint in &index.joints {
            self.size[self.island[joint.from as usize] as usize] = f32::INFINITY;
        }
        for id in &mut self.island {
            *id = if self.size[*id as usize] < smallest { 0 } else { *id + 1 };
        }
        index.island = self.island;
        for id in &mut self.thin_of {
            *id = root(&mut self.thin, *id);
        }
        index.thin = self.thin_of;
    }
}
