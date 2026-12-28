//! A prefix is a run of complete rows and possibly one short row. Runs with
//! the same X line up, even when the map width rounds to different tile counts.
use super::{NavMesh, Plan, Stream, Tile, Tiles};
use crate::mesh::graph::Graph;
use std::sync::Arc;

#[derive(Debug, Default)]
pub(in crate::mesh) struct Rows {
    rows: Vec<Row<Arc<Run>>>,
    row_of: Vec<u32>,
}

#[derive(Debug)]
struct Row<T> {
    x: i32,
    z: i32,
    first: usize,
    /// Left, back, right, front. A missing row has number usize::MAX.
    beside: [usize; 4],
    data: T,
}

/// Everything in a run is independent of its place among the other rows.
#[derive(Debug)]
struct Run {
    tiles: Box<[Tile]>,
    graph: Graph,
}

struct Input<'a> {
    tiles: &'a [Tile],
    areas: Option<Arc<[u8]>>,
    before: usize,
    /// Same prepared or edited rectangle. Check the length and area numbers
    /// as well once this row has been found in the previous installation.
    same: bool,
}

impl Rows {
    pub(in crate::mesh) fn len(&self) -> usize {
        self.row_of.len()
    }

    /// Tile descriptors and the worker's table are counted with the tiles.
    #[cfg(test)]
    pub(in crate::mesh) fn storage(&self) -> usize {
        let arc = 2 * size_of::<usize>();
        size_of::<Self>()
            + arc
            + self.rows.capacity() * size_of::<Row<Arc<Run>>>()
            + self.row_of.capacity() * size_of::<u32>()
            + self.rows.iter().map(|r| size_of::<Run>() + arc + r.data.graph.storage()).sum::<usize>()
    }

    /// First tile at or after (Z, X), skipping gaps between rows or columns.
    pub(in crate::mesh) fn lower_bound(&self, x: i32, z: i32) -> usize {
        let end = self.rows.partition_point(|r| (r.z, r.x) <= (z, x));
        let Some(row) = self.rows[..end].last() else { return 0 };
        let len = row.data.tiles.len();
        row.first + if row.z == z { (x.abs_diff(row.x) as usize).min(len) } else { len }
    }

    pub(in crate::mesh) fn destination(&self, tile: usize, side: u8) -> usize {
        match side {
            0 => tile - 1,
            2 => tile + 1,
            4 => tile,
            _ => {
                let row = &self.rows[self.row_of[tile] as usize];
                self.rows[row.beside[side as usize]].first + (tile - row.first)
            }
        }
    }

    pub(in crate::mesh) fn graph(&self) -> Graph {
        Graph::join(self.rows.iter().map(|r| &r.data.graph), |tile, side| self.destination(tile, side))
    }

    pub(super) fn extent(&self) -> ((i32, i32), (i32, i32)) {
        let Some(first) = self.rows.first() else { return ((0, 0), (0, 0)) };
        let left = self.rows.iter().map(|r| r.x).min().unwrap();
        let right = self.rows.iter().map(|r| r.x + r.data.tiles.len() as i32).max().unwrap();
        ((left, first.z), (right - left, self.rows.last().unwrap().z - first.z + 1))
    }

    pub(super) fn join(mesh: &NavMesh, stream: &Stream, areas: &[String], total: usize) -> Self {
        let empty = Self::default();
        let old = match &mesh.tiles {
            Tiles::Rows(rows) => rows.as_ref(),
            Tiles::Grid(_) => &empty,
        };
        let mut input = Row::prefixes(stream, areas, mesh.stream.as_deref());
        let row_of = old.place(&mut input, total);
        let rows = input.iter().map(|r| r.install(&input, old, &mesh.plan)).collect();
        Self { rows, row_of }
    }

    /// Number rows, pair neighbours and find each row in the last installation.
    fn place(&self, input: &mut [Row<Input<'_>>], total: usize) -> Vec<u32> {
        let (mut above, mut before) = (0, 0);
        let mut row_of = Vec::with_capacity(total);
        for i in 0..input.len() {
            let (x, z) = (input[i].x, input[i].z);
            input[i].first = row_of.len();
            row_of.extend(std::iter::repeat_n(i as u32, input[i].data.tiles.len()));
            if i > 0 && input[i - 1].z == z && input[i - 1].x + input[i - 1].data.tiles.len() as i32 == x {
                input[i - 1].beside[2] = i;
                input[i].beside[0] = i - 1;
            }
            // Both the row above and the previous mesh advance in world order.
            while (input[above].z, input[above].x) < (z - 1, x) {
                above += 1;
            }
            if (input[above].z, input[above].x) == (z - 1, x) {
                input[above].beside[1] = i;
                input[i].beside[3] = above;
            }
            while self.rows.get(before).is_some_and(|r| (r.z, r.x) < (z, x)) {
                before += 1;
            }
            if let Some(was) = self.rows.get(before).filter(|r| (r.z, r.x) == (z, x)) {
                let here = &mut input[i].data;
                here.before = before;
                here.same &= here.tiles.len() == was.data.tiles.len() && here.areas == was.data.tiles[0].areas;
            } else {
                input[i].data.same = false;
            }
        }
        row_of
    }
}

impl<'a> Row<Input<'a>> {
    fn prefixes(stream: &'a Stream, areas: &[String], old: Option<&Stream>) -> Vec<Self> {
        let mut input = Vec::new();
        for (cell, (batch, count)) in &stream.live {
            let (source, names) = stream.ground(batch);
            let previous = old.and_then(|s| s.live.get(cell).map(|(b, _)| s.ground(b).0));
            let same = previous.is_some_and(|tiles| Arc::ptr_eq(tiles, source));
            let areas = (names != areas).then(|| {
                names.iter().map(|name| areas.iter().position(|n| n == name).unwrap_or(0) as u8).collect::<Arc<[_]>>()
            });
            let (x, z) = source[0].at;
            let width = (source.last().unwrap().at.0 - x + 1) as usize;
            for (j, tiles) in source[..*count].chunks(width).enumerate() {
                let data = Input { tiles, areas: areas.clone(), before: usize::MAX, same };
                input.push(Row { x, z: z + j as i32, first: 0, beside: [usize::MAX; 4], data });
            }
        }
        input.sort_unstable_by_key(|r| (r.z, r.x));
        input
    }

    fn install(&self, input: &[Self], old: &Rows, plan: &Plan) -> Row<Arc<Run>> {
        let before = old.rows.get(self.data.before);
        let unchanged = before.filter(|was| {
            self.data.same
                && self.beside.iter().zip(was.beside).all(|(&now, then)| {
                    input.get(now).map_or(then == usize::MAX, |other| other.data.same && other.data.before == then)
                })
        });
        let data = match unchanged {
            Some(row) => row.data.clone(),
            None => {
                let near = self.beside.map(|i| input.get(i).map(|row| row.data.tiles));
                let previous = before.map(|was| {
                    let near = was.beside.map(|i| old.rows.get(i).map(|row| &*row.data.tiles));
                    (&*was.data.tiles, near)
                });
                Arc::new(self.data.join(plan, near, previous))
            }
        };
        Row { x: self.x, z: self.z, first: self.first, beside: self.beside, data }
    }
}

type Neighbours<'a> = [Option<&'a [Tile]>; 4];

impl Input<'_> {
    /// Even on a changed row most tiles have the worker's neighbours, or
    /// exactly the same neighbours as on the previous step.
    fn join(&self, plan: &Plan, near: Neighbours<'_>, previous: Option<(&[Tile], Neighbours<'_>)>) -> Run {
        let tiles: Box<_> = self
            .tiles
            .iter()
            .enumerate()
            .map(|(x, tile)| {
                let around = neighbours(self.tiles, near, x);
                let joined = around.map(|n| n.is_some());
                let links = if joined == tile.joined {
                    tile.links.clone()
                } else {
                    let known = previous.and_then(|(tiles, before)| {
                        let was = tiles.get(x)?;
                        let prior = neighbours(tiles, before, x);
                        let same = Arc::ptr_eq(&tile.geometry, &was.geometry)
                            && (0..4).all(|s| match (around[s], prior[s]) {
                                (Some(a), Some(b)) => Arc::ptr_eq(&a.geometry, &b.geometry),
                                (None, None) => true,
                                _ => false,
                            });
                        same.then(|| was.links.clone())
                    });
                    known.unwrap_or_else(|| tile.connect(plan, around).into())
                };
                Tile { geometry: tile.geometry.clone(), links, joined, areas: self.areas.clone() }
            })
            .collect();
        let graph = Graph::new(&tiles, tiles.len());
        Run { tiles, graph }
    }
}

impl std::ops::Index<usize> for Rows {
    type Output = Tile;

    fn index(&self, tile: usize) -> &Tile {
        let row = &self.rows[self.row_of[tile] as usize];
        &row.data.tiles[tile - row.first]
    }
}

fn neighbours<'a>(tiles: &'a [Tile], near: Neighbours<'a>, x: usize) -> [Option<&'a Tile>; 4] {
    [
        if x == 0 { near[0].and_then(|r| r.last()) } else { Some(&tiles[x - 1]) },
        near[1].and_then(|r| r.get(x)),
        tiles.get(x + 1).or_else(|| near[2].and_then(|r| r.first())),
        near[3].and_then(|r| r.get(x)),
    ]
}

#[test]
fn one_more_tile_moves_the_later_rows_without_rebuilding_them() {
    use crate::{NavMap, NavSettings, Piece};
    use agentengine_core::{Aabb, Vec3};

    let cells = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let map = NavMap::new(NavSettings::default(), 64., cells).unwrap();
    let [a, b, c, d] = cells.map(|cell| {
        let floor = Piece::block(Aabb::new(Vec3::new(-2., -1., -2.), Vec3::new(132., 1., 132.)));
        map.prepare(cell, [("floor", floor)], Default::default()).unwrap()
    });
    let mut mesh = map.mesh();
    let update = |mesh: &mut NavMesh, n| mesh.stream("ground", &map, [(&a, n), (&b, 25), (&c, 25), (&d, 25)]).unwrap();
    update(&mut mesh, 11);
    for n in [12, 11] {
        let copy = mesh.clone();
        update(&mut mesh, n);
        let (Tiles::Rows(old), Tiles::Rows(new)) = (&copy.tiles, &mesh.tiles) else { panic!("a map has rows") };
        assert_eq!(new.rows.len(), 18);
        let rebuilt: Vec<_> = old
            .rows
            .iter()
            .zip(&new.rows)
            .filter(|(a, b)| !Arc::ptr_eq(&a.data, &b.data))
            .map(|(_, b)| (b.x, b.z))
            .collect();
        assert_eq!(rebuilt, [(0, 1), (0, 2)]);
        assert_eq!(old.rows.last().unwrap().first.abs_diff(new.rows.last().unwrap().first), 1);
        for (i, tile) in mesh.tiles.iter().enumerate() {
            let (x, z) = tile.at;
            assert_eq!(new.lower_bound(x, z), i);
            for local in 0..tile.polys.len() {
                for portal in tile.portals_of(local).iter().filter(|p| p.side != 4) {
                    let (dx, dz) = super::SIDES[portal.side as usize];
                    let other = &new[mesh.destination(i, portal) as usize];
                    assert_eq!(other.at, (x + dx, z + dz));
                    assert!(
                        other
                            .portals_of(portal.poly as usize)
                            .iter()
                            .any(|back| { back.side == (portal.side + 2) % 4 && back.poly as usize == local })
                    );
                }
            }
        }
        let mut fresh = map.mesh();
        update(&mut fresh, n);
        assert_eq!(mesh.edges(), fresh.edges());
        assert_eq!(mesh.index.first, fresh.index.first);
        assert_eq!(mesh.index.doors, fresh.index.doors);
        assert_eq!(mesh.index.tile_of, fresh.index.tile_of);
        assert_eq!(mesh.index.island, fresh.index.island);
        assert_eq!(mesh.index.thin, fresh.index.thin);
    }
}
