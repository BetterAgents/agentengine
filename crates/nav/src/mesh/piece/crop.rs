//! A cell keeps the part of each input that its tiles can see, including their margin.
use super::{Grid, Piece};
use agentengine_core::{Basis, Vec2, Vec3};
use std::sync::Arc;

fn touches((low, high): (Vec2, Vec2), a: Vec3, b: Vec3) -> bool {
    a.x <= high.x && a.z <= high.y && b.x >= low.x && b.z >= low.y
}

impl Piece {
    /// Keep entire triangles. Cutting their edges to the cell would change the samples on a seam.
    pub(in crate::mesh) fn crop(mut self, bounds: (Vec2, Vec2)) -> Option<Self> {
        if let Some(grid) = self.grid.take() {
            self.grid = grid.crop(bounds);
        }
        if self.zone {
            let (a, b) = self.bounds()?;
            return touches(bounds, a, b).then_some(self);
        }
        let mut indices = std::mem::take(&mut self.triangles);
        let mut next = 0;
        for at in (0..indices.len()).step_by(3) {
            let [a, b, c] = [0, 1, 2].map(|i| self.vertex(indices[at + i]));
            if touches(bounds, a.min(b).min(c), a.max(b).max(c)) {
                indices.copy_within(at..at + 3, next);
                next += 3;
            }
        }
        if next == 0 && self.grid.is_none() {
            return None;
        }
        if next < indices.len() {
            indices.truncate(next);
            indices.shrink_to_fit();
            let mut remap = vec![u32::MAX; self.vertices.len() / 3];
            let mut kept = Vec::new();
            for index in &mut indices {
                let id = &mut remap[*index as usize];
                if *id == u32::MAX {
                    *id = (kept.len() / 3) as u32;
                    kept.extend(self.vertex(*index).to_array());
                }
                *index = *id;
            }
            kept.shrink_to_fit();
            self.vertices = kept;
        }
        self.triangles = indices;
        Some(self)
    }
}

impl Grid {
    /// Find the first and last sample on each axis. On tilted ground a high corner
    /// can reach farther sideways than a low one, so check the squares themselves.
    fn rectangle(&self, bounds: (Vec2, Vec2)) -> Option<[u32; 4]> {
        if self.place.basis == Basis::IDENTITY && self.size.x > 0. && self.size.y > 0. {
            let axis = |count: u32, low, high, at: &dyn Fn(u32) -> f32| {
                let first = (0..count).find(|&i| at(i) >= low)?.saturating_sub(1);
                let last = ((0..count).rfind(|&i| at(i) <= high)? + 1).min(count - 1);
                Some((first, last))
            };
            let (x, right) = axis(self.columns, bounds.0.x, bounds.1.x, &|x| self.corner(x, 0).x)?;
            let (z, back) = axis(self.rows(), bounds.0.y, bounds.1.y, &|z| self.corner(0, z).z)?;
            return Some([x, z, right, back]);
        }
        let (mut x, mut z, mut right, mut back) = (self.columns, self.rows(), 0, 0);
        for j in 0..self.rows() - 1 {
            for i in 0..self.columns - 1 {
                let [a, b] = [i, i + 1].map(|i| self.corner(i, j));
                let [c, d] = [i, i + 1].map(|i| self.corner(i, j + 1));
                if touches(bounds, a.min(b).min(c).min(d), a.max(b).max(c).max(d)) {
                    (x, z, right, back) = (x.min(i), z.min(j), right.max(i + 1), back.max(j + 1));
                }
            }
        }
        (x < right).then_some([x, z, right, back])
    }

    fn crop(self: Arc<Self>, bounds: (Vec2, Vec2)) -> Option<Arc<Self>> {
        let [x, z, right, back] = self.rectangle(bounds)?;
        let columns = right + 1 - x;
        if columns == self.columns && back + 1 - z == self.rows() {
            return Some(self);
        }
        let mut heights = Vec::with_capacity((columns * (back + 1 - z)) as usize);
        for j in z..=back {
            let start = (j * self.columns + x) as usize;
            heights.extend_from_slice(&self.heights[start..start + columns as usize]);
        }
        let [left, top, width, depth] = self.window.unwrap_or([0, 0, self.columns, self.rows()]);
        let window = Some([left + x, top + z, width, depth]);
        Some(Arc::new(Self { columns, heights, window, place: self.place, size: self.size }))
    }
}
