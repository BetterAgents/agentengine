//! The faces of the blocks of a chunk that no other block covers, equal ones beside each other as one.
use super::cells::{Code, corner};
use super::{Cell, Cells, SIDE};
use agentengine_core::{Vec2, Vec3};
use agentengine_reflect::{Reflect, StateHash};
use std::collections::BTreeMap;

const N: usize = SIDE as usize;
/// With a border, in which the neighbours lie.
const M: usize = N + 2;

/// A rectangle of block faces in a chunk, in one number: the side it looks to, its layer, and its place and size there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Face(pub u32);

/// The axes along a face, so that a turn from the first to the second is against the clock for who looks at its front.
const ALONG: [[usize; 2]; 3] = [[1, 2], [2, 0], [0, 1]];

impl Face {
    /// `way` is 0 and 1 for faces to the left and the right, 2 and 3 for down and up, 4 and 5 for north and south.
    fn new(way: usize, layer: usize, [i, j]: [usize; 2], [wide, high]: [usize; 2]) -> Self {
        let parts = [(way, 3), (layer, 4), (i, 4), (j, 4), (wide - 1, 4), (high - 1, 4)];
        Self(parts.into_iter().fold(0, |all, (part, bits)| all << bits | part as u32))
    }
    pub fn way(self) -> usize {
        (self.0 >> 20 & 7) as usize
    }
    /// Whether any number can be a face.
    pub fn is_face(self) -> bool {
        let part = |shift: u32| self.0 >> shift & 15;
        self.0 >> 23 == 0 && self.way() < 6 && part(12) + part(4) < 16 && part(8) + part(0) < 16
    }
    pub fn normal(self) -> Vec3 {
        [Vec3::LEFT, Vec3::RIGHT, Vec3::DOWN, Vec3::UP, Vec3::FORWARD, Vec3::BACK][self.way() % 6]
    }
    /// The corners in blocks from the corner of the chunk, against the clock for who looks at the front.
    pub fn corners(self) -> [[i32; 3]; 4] {
        let part = |shift: u32| (self.0 >> shift & 15) as i32;
        let (way, layer, i, j, wide, high) = (self.way() % 6, part(16), part(12), part(8), part(4) + 1, part(0) + 1);
        let (axis, out) = (way / 2, (way % 2) as i32);
        let [u, v] = ALONG[axis];
        let mut corners = [[i, j], [i + wide, j], [i + wide, j + high], [i, j + high]].map(|[a, b]| {
            let mut at = [0; 3];
            (at[axis], at[u], at[v]) = (layer + out, a, b);
            at
        });
        if out == 0 {
            corners.reverse();
        }
        corners
    }
    /// The place of a corner on a picture that lies on all faces to this side without a seam, in blocks from the cell
    /// `[0, 0, 0]`. It stands upright on the sides.
    pub fn uv(self, chunk: Cell, at: [i32; 3]) -> Vec2 {
        let [x, y, z] = [0, 1, 2].map(|i| f64::from(corner(chunk)[i]) + f64::from(at[i]));
        let (u, v) = match self.way() {
            0 => (z, -y),
            1 => (-z, -y),
            2 => (x, -z),
            3 => (x, z),
            4 => (-x, -y),
            _ => (x, -y),
        };
        Vec2::new(u as f32, v as f32)
    }
}

/// What can be seen of a chunk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Faces {
    /// By kind, and whether it is its top or the rest of it.
    pub parts: BTreeMap<(String, Seen), Vec<Face>>,
    /// The same surface whatever the kinds are, in fewer rectangles. For all who touch it.
    pub solid: Vec<Face>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Seen {
    Top,
    /// The four sides and what is below.
    Side,
}

/// In the order of the sides of a [`Face`].
const WAYS: [Cell; 6] = [[-1, 0, 0], [1, 0, 0], [0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1]];

fn step(from: Cell, way: Cell) -> Cell {
    [0, 1, 2].map(|i| from[i].saturating_add(way[i]))
}

fn at([x, y, z]: [usize; 3]) -> usize {
    (y * M + z) * M + x
}

impl Cells {
    /// The places of all chunks with a block.
    pub fn places(&self) -> impl ExactSizeIterator<Item = Cell> + '_ {
        self.chunks().keys().copied()
    }
    /// The places of all chunks with a block, each with a hash of its blocks, its place and the six chunks around it: all
    /// that [`faces`](Self::faces) depends on. Only what has changed since the last time is hashed.
    pub fn surroundings(&self) -> Vec<(Cell, u64)> {
        let own: Vec<(Cell, u64)> = self.hashes().collect();
        // Who walks through the map in order meets the neighbours to one side in order too.
        let mut beside = WAYS.map(|_| 0);
        let all = own.iter().map(|(place, hash)| {
            let mut all = StateHash::new();
            place.hash_state(&mut all);
            all.word(*hash);
            for (next, way) in beside.iter_mut().zip(WAYS) {
                let wanted = step(*place, way);
                while own.get(*next).is_some_and(|(other, _)| *other < wanted) {
                    *next += 1;
                }
                all.word(own.get(*next).filter(|(other, _)| *other == wanted).map_or(0, |(_, hash)| *hash));
            }
            (*place, all.finish())
        });
        all.collect()
    }

    /// Work out what can be seen of a chunk.
    pub fn faces(&self, chunk: Cell) -> Faces {
        let mut faces = Faces::default();
        let Some(near) = self.near(chunk) else { return faces };
        let mut parts: Vec<(Code, Seen, Vec<Face>)> = Vec::new();
        for way in 0..6 {
            let seen = if way == 3 { Seen::Top } else { Seen::Side };
            let (axis, out) = (way / 2, way % 2);
            let [u, v] = ALONG[axis];
            for layer in 0..N {
                let mut open: [[Code; N]; N] = [[0; N]; N];
                let mut any = false;
                for (j, row) in open.iter_mut().enumerate() {
                    for (i, open) in row.iter_mut().enumerate() {
                        let mut cell = [0; 3];
                        (cell[axis], cell[u], cell[v]) = (layer + 1, i + 1, j + 1);
                        let own = near[at(cell)];
                        cell[axis] = layer + 2 * out;
                        if own != 0 && near[at(cell)] == 0 {
                            (*open, any) = (own, true);
                        }
                    }
                }
                if !any {
                    continue;
                }
                let solid = open.map(|row| row.map(|code| Code::from(code != 0)));
                rectangles(solid, |_, from, size| faces.solid.push(Face::new(way, layer, from, size)));
                rectangles(open, |code, from, size| {
                    let known = parts.iter().position(|(own, side, _)| (*own, *side) == (code, seen));
                    let place = known.unwrap_or_else(|| {
                        parts.push((code, seen, Vec::new()));
                        parts.len() - 1
                    });
                    parts[place].2.push(Face::new(way, layer, from, size));
                });
            }
        }
        let named = parts.into_iter().filter_map(|(code, seen, all)| Some(((self.name(code)?.to_owned(), seen), all)));
        faces.parts = named.collect();
        faces
    }

    /// The blocks of a chunk, and the layers of its neighbours that touch it. `None` if there is no block in it.
    fn near(&self, chunk: Cell) -> Option<Vec<Code>> {
        let own = self.chunks().get(&chunk)?;
        let mut near = vec![0; M * M * M];
        for (nth, row) in own.rows().enumerate() {
            let (y, z) = (nth / N, nth % N);
            near[at([1, y + 1, z + 1])..][..N].copy_from_slice(row);
        }
        for (way, place) in WAYS.map(|way| step(chunk, way)).into_iter().enumerate() {
            let Some(other) = self.chunks().get(&place).filter(|_| place != chunk) else { continue };
            let (axis, out) = (way / 2, way % 2);
            let [u, v] = ALONG[axis];
            for (i, j) in (0..N).flat_map(|i| (0..N).map(move |j| (i, j))) {
                let (mut from, mut to) = ([0; 3], [0; 3]);
                (from[axis], from[u], from[v]) = (if out == 0 { N - 1 } else { 0 }, i, j);
                (to[axis], to[u], to[v]) = (if out == 0 { 0 } else { N + 1 }, i + 1, j + 1);
                near[at(to)] = other.code(from);
            }
        }
        Some(near)
    }
}

/// Cover all cells of a layer that are not 0 with rectangles of one number.
fn rectangles(mut open: [[Code; N]; N], mut found: impl FnMut(Code, [usize; 2], [usize; 2])) {
    for j in 0..N {
        let mut i = 0;
        while i < N {
            let code = open[j][i];
            if code == 0 {
                i += 1;
                continue;
            }
            let wide = open[j][i..].iter().take_while(|other| **other == code).count();
            let same = |row: &&mut [Code; N]| row[i..i + wide].iter().all(|other| *other == code);
            let mut high = 0;
            for row in open[j..].iter_mut().take_while(same) {
                row[i..i + wide].fill(0);
                high += 1;
            }
            found(code, [i, j], [wide, high]);
            i += wide;
        }
    }
}

/// Of a surface, for a name that stands for it.
pub fn hash(faces: &[Face]) -> u64 {
    let mut hash = StateHash::new();
    hash.word(faces.len() as u64);
    faces.chunks(2).for_each(|two| hash.word(two.iter().fold(0, |word, face| word << 32 | u64::from(face.0))));
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Every face of every block that is free, once, as its cell and its way.
    fn free(cells: &Cells, chunk: Cell) -> BTreeSet<(Cell, usize, Option<String>)> {
        let base = corner(chunk);
        let all = super::super::cells::within().map(|at| [0, 1, 2].map(|i| base[i] + at[i]));
        all.filter(|cell| cells.get(*cell).is_some())
            .flat_map(|cell| (0..6).map(move |way| (cell, way)))
            .filter(|(cell, way)| {
                let mut beside = *cell;
                beside[way / 2] += if way % 2 == 0 { -1 } else { 1 };
                cells.get(beside).is_none()
            })
            .map(|(cell, way)| (cell, way, cells.get(cell).map(str::to_owned)))
            .collect()
    }
    /// The same from rectangles. Panics if two cover one place.
    fn covered(chunk: Cell, faces: &[Face], kind: Option<&str>) -> BTreeSet<(Cell, usize, Option<String>)> {
        let mut all = BTreeSet::new();
        for face in faces {
            assert!(face.is_face());
            let corners = face.corners();
            let [low, high] = [i32::min, i32::max]
                .map(|pick| [0, 1, 2].map(|i| corners.iter().map(|at| at[i]).reduce(pick).unwrap()));
            let axis = face.way() / 2;
            let (mut low, mut high) = (low, high);
            // The block behind the face.
            low[axis] -= (face.way() % 2) as i32;
            high[axis] = low[axis] + 1;
            for x in low[0]..high[0] {
                for y in low[1]..high[1] {
                    for z in low[2]..high[2] {
                        let base = corner(chunk);
                        let cell = [base[0] + x, base[1] + y, base[2] + z];
                        assert!(all.insert((cell, face.way(), kind.map(str::to_owned))), "{cell:?} twice");
                    }
                }
            }
            let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(corners[i].map(|n| n as f32)));
            assert!((b - a).cross(c - a).dot(face.normal()) > 0., "{face:?} looks to the other side");
        }
        all
    }

    #[test]
    fn every_free_face_is_there_once_and_looks_outwards() {
        let mut cells = Cells::default();
        cells.fill([-5, -5, -5], [30, 12, 28], "stone");
        cells.fill([-5, 7, -5], [30, 1, 28], "grass");
        let mut seed = 7u32;
        for _ in 0..2500 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let cell = [(seed >> 8 & 31) as i32 - 6, (seed >> 14 & 15) as i32 - 6, (seed >> 20 & 31) as i32 - 6];
            match seed >> 28 & 3 {
                0 => cells.set(cell, "ore"),
                _ => drop(cells.clear(cell)),
            }
        }
        let mut count = 0;
        for chunk in cells.places() {
            let faces = cells.faces(chunk);
            let wanted = free(&cells, chunk);
            let by_kind: Vec<_> = faces.parts.iter().map(|((kind, _), all)| covered(chunk, all, Some(kind))).collect();
            count += wanted.len();
            assert_eq!(by_kind.iter().map(BTreeSet::len).sum::<usize>(), wanted.len());
            assert_eq!(by_kind.into_iter().flatten().collect::<BTreeSet<_>>(), wanted);
            let solid: BTreeSet<_> =
                covered(chunk, &faces.solid, None).into_iter().map(|(at, way, _)| (at, way)).collect();
            assert_eq!(solid, wanted.into_iter().map(|(at, way, _)| (at, way)).collect());
            for ((_, seen), all) in &faces.parts {
                assert!(all.iter().all(|face| (face.way() == 3) == (*seen == Seen::Top)));
            }
        }
        assert!(count > 2000);
    }

    #[test]
    fn a_change_shows_in_the_surroundings_of_its_chunk_and_the_six_beside_it() {
        let mut cells = Cells::default();
        cells.fill([-16, -16, -16], [48, 48, 48], "stone");
        let before = cells.surroundings();
        assert_eq!(before.iter().map(|(at, _)| *at).collect::<Vec<_>>(), cells.places().collect::<Vec<_>>());
        assert_eq!(before.iter().map(|(_, hash)| hash).collect::<BTreeSet<_>>().len(), 27, "each has its place");
        let mut other = cells.clone();
        other.clear([8, 8, 8]);
        let changed = |other: &Cells| -> BTreeSet<Cell> {
            before.iter().zip(other.surroundings()).filter(|(a, b)| *a != b).map(|(a, _)| a.0).collect()
        };
        let wanted = WAYS.into_iter().chain([[0, 0, 0]]).collect::<BTreeSet<_>>();
        assert_eq!(changed(&other), wanted);
        other.set([8, 8, 8], "stone");
        assert_eq!(other.surroundings(), before);
        // A chunk that goes away leaves its neighbours with a free side.
        other.clear_box([0, 0, 0], [16, 16, 16]);
        assert_eq!(other.surroundings().len(), 26);
    }

    #[test]
    fn level_ground_is_one_rectangle() {
        let mut cells = Cells::default();
        cells.fill([0, 0, 0], [48, 48, 48], "stone");
        assert_eq!(cells.faces([1, 1, 1]), Faces::default());
        assert_eq!(cells.faces([1, 2, 1]).solid.len(), 1);
        let faces = cells.faces([0, 0, 0]);
        assert_eq!((faces.solid.len(), faces.parts.len()), (3, 1));
        // Another kind divides what is seen and not what is touched.
        cells.set([20, 47, 20], "ore");
        let faces = cells.faces([1, 2, 1]);
        assert_eq!((faces.solid.len(), faces.parts.len()), (1, 2));
        assert_eq!(cells.faces([9, 9, 9]), Faces::default());
    }

    #[test]
    fn a_picture_goes_on_over_the_edge_of_a_chunk() {
        let mut cells = Cells::default();
        cells.fill([0, 0, 0], [32, 1, 1], "stone");
        for way in [2, 3, 4, 5] {
            let [left, right] = [[0, 0, 0], [1, 0, 0]].map(|chunk| {
                let face = *cells.faces(chunk).solid.iter().find(|face| face.way() == way).unwrap();
                (face, chunk)
            });
            let uv = |(face, chunk): (Face, Cell), x: i32| {
                let at = face.corners().into_iter().filter(|at| at[0] == x).min().unwrap();
                face.uv(chunk, at)
            };
            assert_eq!(uv(left, 16), uv(right, 0), "{way}");
        }
    }
}
