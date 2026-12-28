//! A mesh built here is a rectangle. A streamed mesh keeps the rows of the
//! workers' rectangles separate, so a change can move a whole row at once.
use super::stream::Rows;
use super::tile::Portal;
use super::{NavMesh, Tile};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) enum Tiles {
    Grid(Arc<[Tile]>),
    Rows(Arc<Rows>),
}

impl Default for Tiles {
    fn default() -> Self {
        Self::Grid(Arc::default())
    }
}

impl Tiles {
    /// Only the builder and the editor of a prepared rectangle mutate tiles.
    pub(super) fn grid_mut(&mut self) -> &mut [Tile] {
        let Self::Grid(tiles) = self else { unreachable!("only a rectangle is built in place") };
        Arc::make_mut(tiles)
    }

    pub(super) fn into_grid(self) -> Arc<[Tile]> {
        let Self::Grid(tiles) = self else { unreachable!("a worker builds a rectangle") };
        tiles
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Grid(tiles) => tiles.len(),
            Self::Rows(rows) => rows.len(),
        }
    }

    #[cfg(test)]
    pub(super) fn iter(&self) -> impl Iterator<Item = &Tile> {
        (0..self.len()).map(|i| &self[i])
    }
}

impl std::ops::Index<usize> for Tiles {
    type Output = Tile;

    fn index(&self, i: usize) -> &Tile {
        match self {
            Self::Grid(tiles) => &tiles[i],
            Self::Rows(rows) => &rows[i],
        }
    }
}

impl NavMesh {
    /// Horizontal neighbours are consecutive even on a sparse map. For the
    /// other two sides, the corresponding run starts at exactly the same X.
    pub(super) fn destination(&self, tile: usize, portal: &Portal) -> u32 {
        let next = match &self.tiles {
            Tiles::Grid(_) => match portal.side {
                0 => tile - 1,
                1 => tile + self.count.0 as usize,
                2 => tile + 1,
                3 => tile - self.count.0 as usize,
                _ => tile,
            },
            Tiles::Rows(rows) => rows.destination(tile, portal.side),
        };
        next as u32
    }
}
