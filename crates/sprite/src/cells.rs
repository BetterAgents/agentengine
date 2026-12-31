//! The cells of a tile map: which tile lies where, in chunks that copies of a world share.
use agentengine_reflect::{
    Cost, FieldShape, Kind, Part, Reader, Reflect, Shape, Shapes, StateHash, TypeKind, Value, json,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

/// What lies in a cell. A file and `set` can write it as text: `12` is tile 12 of the first set, `1:12xy` is
/// one of the second set, mirrored in both directions, and `grass` is the terrain of this name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub kind: TileKind,
    /// Which of the `sets` of the map has it.
    pub set: u8,
    /// Mirrored from left to right. Text: `x`.
    pub flip_x: bool,
    /// Mirrored from top to bottom. Text: `y`.
    pub flip_y: bool,
    /// Mirrored at the line from the upper left to the lower right, before the other two. Together they make
    /// quarter turns: `tx` is one to the right. Text: `t`.
    pub turn: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TileKind {
    /// The number of a frame in the sheet of the set, up to 65534.
    Number(u32),
    /// The neighbours decide which tile it is, see [`Terrain`](crate::Terrain).
    Terrain(String),
}

impl Tile {
    pub fn new(number: u32) -> Self {
        Self { kind: TileKind::Number(number), set: 0, flip_x: false, flip_y: false, turn: false }
    }
    pub fn terrain(name: &str) -> Self {
        Self { kind: TileKind::Terrain(name.to_owned()), ..Self::new(0) }
    }
    pub fn of_set(mut self, set: u8) -> Self {
        self.set = set;
        self
    }
    /// From text, as in a file. `None` when it cannot be a tile.
    pub fn parse(text: &str) -> Option<Self> {
        let (set, tile) = match text.split_once(':') {
            Some((set, tile)) => (set.parse().ok().filter(|set| *set < MISSING_SET)?, tile),
            None => (0, text),
        };
        let digits = tile.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            let fits = is_terrain_name(tile);
            return fits.then(|| Self::terrain(tile).of_set(set));
        }
        let mut read = Self::new(tile[..digits].parse().ok().filter(|n| *n <= LAST)?).of_set(set);
        for flag in tile[digits..].chars() {
            match flag {
                'x' => read.flip_x = true,
                'y' => read.flip_y = true,
                't' => read.turn = true,
                _ => return None,
            }
        }
        Some(read)
    }
}

/// Whether text can stand for a terrain among the tiles of a file.
pub(crate) fn is_terrain_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl From<u32> for Tile {
    fn from(number: u32) -> Self {
        Self::new(number)
    }
}
/// As in a file. Text that is no number is the name of a terrain.
impl From<&str> for Tile {
    fn from(text: &str) -> Self {
        Self::parse(text).unwrap_or_else(|| Self::terrain(text))
    }
}
impl fmt::Display for Tile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.set > 0 {
            write!(f, "{}:", self.set)?;
        }
        match &self.kind {
            TileKind::Terrain(name) => f.write_str(name),
            TileKind::Number(number) => {
                write!(f, "{number}")?;
                [(self.flip_x, "x"), (self.flip_y, "y"), (self.turn, "t")]
                    .iter()
                    .try_for_each(|(on, letter)| f.write_str(if *on { letter } else { "" }))
            }
        }
    }
}

/// Cells of a chunk from left to right, and from bottom to top.
pub(crate) const SIDE: i32 = 32;
pub(crate) const FLIP_X: u32 = 1 << 31;
pub(crate) const FLIP_Y: u32 = 1 << 30;
pub(crate) const TURN: u32 = 1 << 29;
pub(crate) const TERRAIN: u32 = 1 << 28;
/// Stands for tiles that do not exist.
pub(crate) const MISSING_SET: u8 = 255;
const LAST: u32 = 65534;

/// A cell as a number: the flags above, 8 bits for the set, and 16 for one more than the number of the
/// tile or of the terrain. 0 is empty.
pub(crate) type Code = u32;
pub(crate) fn set_of(code: Code) -> usize {
    (code >> 16 & 255) as usize
}
pub(crate) fn number_of(code: Code) -> usize {
    (code & 0xffff) as usize - 1
}

#[derive(Clone)]
pub(crate) struct Chunk {
    pub cells: [Code; (SIDE * SIDE) as usize],
    /// Of all cells, kept up to date with every change, so that the hash of a large map costs nothing.
    sum: u64,
    used: u32,
}

/// The place of a chunk: its row first, so that a map of them goes from bottom to top.
pub(crate) type ChunkPlace = (i32, i32);

pub(crate) fn place_of(x: i32, y: i32) -> (ChunkPlace, usize) {
    let within = y.rem_euclid(SIDE) * SIDE + x.rem_euclid(SIDE);
    ((y.div_euclid(SIDE), x.div_euclid(SIDE)), within as usize)
}

/// Which tile lies in which cell. Cell `[0, 0]` is at the place of the entity, and Y goes up. There is no
/// border: a map grows where a tile is set.
///
/// In a file the highest row comes first, like in a picture. With a `legend` a letter is a cell:
///
/// ```toml
/// rows = ["....", "..##", "####"]
/// legend = { "#" = "grass", "o" = 12 }      # A dot and a space are empty.
/// ```
///
/// The name of a terrain has at most 64 bytes.
///
/// A letter can stand for an entity instead: write `o = "."` here and `at = { letter = "o", rows = "$plan" }` there,
/// with the rows as one of the `values` of the scene.
///
/// Without one, tiles have spaces between them, and `5*3` is five times tile 3:
///
/// ```toml
/// at = [-2, 0]                              # The cell at the lower left, [0, 0] if it is not given.
/// rows = ["2*. 12 12x", "4*grass"]
/// ```
///
/// `5000*-` alone in a row is 5000 empty rows, so cells that lie far from each other are short too.
///
/// A path such as `cells/3,-1` reads and changes one cell.
#[derive(Clone, Default)]
pub struct Cells {
    chunks: BTreeMap<ChunkPlace, Arc<Chunk>>,
    /// Names, and what they add to the sum. The order depends on the past, so nobody may see it.
    terrains: Vec<(String, u64)>,
    /// About how long the text of all runs is, as `rows` writes them. Kept up to date, so that nobody goes through the
    /// cells to know what a map holds.
    text: usize,
}

impl Cells {
    pub fn get(&self, [x, y]: [i32; 2]) -> Option<Tile> {
        self.decode(self.code(x, y))
    }
    pub fn set(&mut self, cell: [i32; 2], tile: impl Into<Tile>) {
        let code = self.encode(&tile.into());
        self.put(cell, code);
    }
    pub fn clear(&mut self, cell: [i32; 2]) {
        self.put(cell, 0);
    }
    /// From the lower left cell: x, y, width and height.
    pub fn fill(&mut self, [x, y, width, height]: [i32; 4], tile: impl Into<Tile>) {
        let code = self.encode(&tile.into());
        // Up to the end of the numbers.
        let line = |from: i32, count: i32| (0..count).map_while(move |i| from.checked_add(i));
        for y in line(y, height) {
            for x in line(x, width) {
                self.put([x, y], code);
            }
        }
    }
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }
    /// How many cells have a tile.
    pub fn count(&self) -> usize {
        self.chunks.values().map(|chunk| chunk.used as usize).sum()
    }
    /// The smallest rectangle around all tiles: x, y, width and height. No side is longer than `i32::MAX`.
    pub fn bounds(&self) -> Option<[i32; 4]> {
        let (low, high) = self.ends()?;
        let long = |axis: usize| high[axis].saturating_sub(low[axis]).saturating_add(1);
        Some([low[0], low[1], long(0), long(1)])
    }
    /// The lowest and the highest X and Y of all tiles, also of those that are too far from each other for `bounds`.
    pub fn ends(&self) -> Option<([i32; 2], [i32; 2])> {
        let (mut low, mut high) = ([i32::MAX; 2], [i32::MIN; 2]);
        for ([x, y], _) in self.codes() {
            low = [low[0].min(x), low[1].min(y)];
            high = [high[0].max(x), high[1].max(y)];
        }
        (low[0] <= high[0]).then_some((low, high))
    }
    /// All tiles, chunk by chunk and always in the same order.
    pub fn iter(&self) -> impl Iterator<Item = ([i32; 2], Tile)> {
        self.codes().filter_map(|(cell, code)| Some((cell, self.decode(code)?)))
    }

    pub(crate) fn chunks(&self) -> &BTreeMap<ChunkPlace, Arc<Chunk>> {
        &self.chunks
    }
    pub(crate) fn terrain_names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.terrains.iter().map(|(name, _)| name.as_str())
    }
    pub(crate) fn code(&self, x: i32, y: i32) -> Code {
        let (chunk, within) = place_of(x, y);
        self.chunks.get(&chunk).map_or(0, |chunk| chunk.cells[within])
    }
    pub(crate) fn codes(&self) -> impl Iterator<Item = ([i32; 2], Code)> {
        self.chunks.iter().flat_map(|((cy, cx), chunk)| {
            let used = chunk.cells.iter().enumerate().filter(|(_, code)| **code != 0);
            used.map(move |(i, code)| ([cx * SIDE + i as i32 % SIDE, cy * SIDE + i as i32 / SIDE], *code))
        })
    }

    fn encode(&mut self, tile: &Tile) -> Code {
        let known = match &tile.kind {
            TileKind::Terrain(name) => self.terrains.iter().position(|(known, _)| known == name),
            TileKind::Number(_) => None,
        };
        self.encode_as(tile, known)
    }
    /// `known` is the number of its terrain, if the map has that already.
    fn encode_as(&mut self, tile: &Tile, known: Option<usize>) -> Code {
        let number = match &tile.kind {
            TileKind::Number(number) => (*number).min(LAST) + 1,
            TileKind::Terrain(name) => {
                let number = known.unwrap_or_else(|| {
                    let mut hash = StateHash::new();
                    hash.bytes(name.as_bytes());
                    self.terrains.push((name.clone(), hash.finish()));
                    self.terrains.len() - 1
                });
                TERRAIN | (number as u32 + 1)
            }
        };
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        let flags = flag(tile.flip_x, FLIP_X) | flag(tile.flip_y, FLIP_Y) | flag(tile.turn, TURN);
        flags | u32::from(tile.set) << 16 | number
    }
    fn decode(&self, code: Code) -> Option<Tile> {
        if code == 0 {
            return None;
        }
        let kind = match code & TERRAIN {
            0 => TileKind::Number(number_of(code) as u32),
            _ => TileKind::Terrain(self.terrains[number_of(code)].0.clone()),
        };
        let has = |bit: u32| code & bit != 0;
        Some(Tile { kind, set: set_of(code) as u8, flip_x: has(FLIP_X), flip_y: has(FLIP_Y), turn: has(TURN) })
    }

    fn put(&mut self, [x, y]: [i32; 2], code: Code) {
        let (place, within) = place_of(x, y);
        let there = self.chunks.get(&place);
        let old = there.map_or(0, |chunk| chunk.cells[within]);
        if old == code {
            return;
        }
        // Those beside it can lie in other chunks.
        let beside = |by: i32| match (there, x.rem_euclid(SIDE) + by) {
            (Some(chunk), 0..SIDE) => chunk.cells[within.wrapping_add_signed(by as isize)],
            (None, 0..SIDE) => 0,
            _ => x.checked_add(by).map_or(0, |x| self.code(x, y)),
        };
        let (left, right) = (beside(-1), beside(1));
        let runs = |code: Code| self.run_from(left, code) + self.run_from(code, right);
        let text = self.text + runs(code) - runs(old);
        let part = |code: Code| self.part_of_sum(within, code);
        let change = part(old) ^ part(code);
        let empty = || Arc::new(Chunk { cells: [0; (SIDE * SIDE) as usize], sum: 0, used: 0 });
        let chunk = Arc::make_mut(self.chunks.entry(place).or_insert_with(empty));
        chunk.cells[within] = code;
        chunk.sum ^= change;
        chunk.used = chunk.used + u32::from(old == 0) - u32::from(code == 0);
        if chunk.used == 0 {
            self.chunks.remove(&place);
        }
        self.text = text;
    }
    /// The text of the run that begins with this cell, if one does.
    fn run_from(&self, left: Code, code: Code) -> usize {
        let name = |code: Code| if code & TERRAIN == 0 { 0 } else { self.terrains[number_of(code)].0.len() };
        if code == 0 || code == left { 0 } else { RUN + name(code) }
    }
    /// The same for two maps with the same tiles, also when their terrains have other numbers.
    fn part_of_sum(&self, within: usize, code: Code) -> u64 {
        if code == 0 {
            return 0;
        }
        let mut hash = StateHash::new();
        hash.word(within as u64);
        match code & TERRAIN {
            0 => hash.word(code.into()),
            _ => {
                hash.word(u64::from(code & !0xffff));
                hash.word(self.terrains[number_of(code)].1);
            }
        }
        hash.finish()
    }

    /// The lower left cell, and the rows from the highest to the lowest. The work follows the cells and not the space
    /// between them.
    fn rows(&self) -> ([i32; 2], Vec<String>) {
        let Some(([left, low], [right, high])) = self.ends() else { return ([0, 0], Vec::new()) };
        let text = |(count, code): &(i64, Code)| {
            let tile = self.decode(*code).map_or(".".to_owned(), |tile| tile.to_string());
            if *count == 1 { tile } else { format!("{count}*{tile}") }
        };
        // What is empty at the end of a row needs no words, but an empty row does.
        let empty = text(&(i64::from(right) - i64::from(left) + 1, 0));
        let mut lines: BTreeMap<i32, Vec<(i32, &Arc<Chunk>)>> = BTreeMap::new();
        for ((cy, cx), chunk) in &self.chunks {
            lines.entry(*cy).or_default().push((*cx, chunk));
        }
        let (mut rows, mut above) = (Vec::new(), i64::from(high) + 1);
        for (cy, line) in lines.iter().rev() {
            for row in (0..SIDE).rev() {
                let mut runs: Vec<(i64, Code)> = Vec::new();
                let mut next = i64::from(left);
                for (cx, chunk) in line {
                    let cells = &chunk.cells[(row * SIDE) as usize..][..SIDE as usize];
                    for (i, code) in cells.iter().enumerate().filter(|(_, code)| **code != 0) {
                        let x = i64::from(*cx) * i64::from(SIDE) + i as i64;
                        if x > next {
                            runs.push((x - next, 0));
                        }
                        match runs.last_mut() {
                            Some((count, last)) if *last == *code && *count < LONGEST => *count += 1,
                            _ => runs.push((1, *code)),
                        }
                        next = x + 1;
                    }
                }
                if runs.is_empty() {
                    continue;
                }
                let y = i64::from(*cy) * i64::from(SIDE) + i64::from(row);
                match above - y - 1 {
                    gap if gap > MOST_EMPTY => rows.push(format!("{gap}{GAP}")),
                    gap => rows.extend(std::iter::repeat_n(empty.clone(), gap as usize)),
                }
                rows.push(runs.iter().map(text).collect::<Vec<_>>().join(" "));
                above = y;
            }
        }
        ([left, low], rows)
    }

    /// The same as `rows` with a `legend` in a file.
    pub(crate) fn read_rows(
        &mut self,
        [left, low]: [i32; 2],
        rows: &[&str],
        legend: Option<&Legend>,
        problem: &mut dyn FnMut(usize, String, String),
    ) {
        // A file can name many terrains, and each stands there often.
        let mut numbers: BTreeMap<String, usize> =
            self.terrains.iter().map(|(name, _)| name.clone()).zip(0..).collect();
        let mut encode = |cells: &mut Self, tile: &Tile| {
            let TileKind::Terrain(name) = &tile.kind else { return cells.encode_as(tile, None) };
            let known = numbers.get(name).copied();
            if known.is_none() {
                numbers.insert(name.clone(), cells.terrains.len());
            }
            cells.encode_as(tile, known)
        };
        let mut y = above(low, rows, legend.is_some());
        for (i, row) in rows.iter().enumerate() {
            let high = height(row, legend.is_some());
            y -= high.unwrap_or(1);
            let mut x = i64::from(left);
            if let Some(legend) = legend {
                for letter in row.chars() {
                    match meaning(legend, letter) {
                        Some(Some(tile)) => {
                            let code = encode(self, tile);
                            self.lay([x, y], 1, code);
                        }
                        None if !matches!(letter, '.' | ' ') => {
                            problem(
                                i,
                                format!("the legend has no `{letter}`"),
                                "add it, with \".\" as its tile if it only marks a place, or `\"*\" = \".\"` for all others".into(),
                            );
                        }
                        _ => {}
                    }
                    x += 1;
                }
                continue;
            }
            if high.is_some() {
                continue;
            }
            for token in row.split_whitespace() {
                let read = run(token).and_then(|(count, tile)| {
                    let tile = if tile == "." { None } else { Some(Tile::parse(tile)?) };
                    Some((count, tile))
                });
                let Some((count, tile)) = read else {
                    let fix = "write a number such as `12`, `1:12x`, `5*12`, the name of a terrain, or a dot; \
                               when every letter is a cell, add a `legend`";
                    problem(i, format!("`{token}` is not a tile"), fix.into());
                    continue;
                };
                if let Some(tile) = tile {
                    let code = encode(self, &tile);
                    self.lay([x, y], count, code);
                }
                x += count;
            }
        }
    }
    /// Cells beside each other. What lies outside of all numbers is left out.
    fn lay(&mut self, [x, y]: [i64; 2], count: i64, code: Code) {
        let Ok(y) = i32::try_from(y) else { return };
        for x in (x..x + count).map_while(|x| i32::try_from(x).ok()) {
            self.put([x, y], code);
        }
    }
}

impl PartialEq for Cells {
    fn eq(&self, other: &Self) -> bool {
        let same = |((a, one), (b, two)): ((&ChunkPlace, &Arc<Chunk>), (&ChunkPlace, &Arc<Chunk>))| {
            a == b && (Arc::ptr_eq(one, two) || one.sum == two.sum && one.used == two.used)
        };
        self.chunks.len() == other.chunks.len()
            && self.chunks.iter().zip(&other.chunks).all(same)
            // The sums are good for a quick no. A yes has to be sure.
            && self.iter().eq(other.iter())
    }
}

impl fmt::Debug for Cells {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (at, rows) = self.rows();
        f.debug_struct("Cells").field("at", &at).field("rows", &rows).finish()
    }
}

/// So many bytes at most has the name of a terrain in a file: each run of cells is written with it.
const NAME: usize = 64;
/// So many terrains have a number, and so many can a stranger name, as all are compared with each other.
const TERRAINS: usize = LAST as usize;
const FEW: usize = 1024;
/// About what the text of a run takes besides the name of a terrain.
const RUN: usize = 8;
/// What the rows of a chunk take in the text, also the empty ones, of which few are written below each other.
const SHOWN: usize = (SIDE * SIDE) as usize;

/// Whether the map can have these terrains too, asked before anybody makes something of them. `known` says which ones it
/// has.
fn have_place<'a>(new: impl Iterator<Item = &'a str>, known: usize, reader: &mut Reader) -> bool {
    if !reader.is_strict() {
        return true;
    }
    let most = if reader.is_finite() { FEW } else { TERRAINS };
    let (new, mut bytes) = (new.collect::<BTreeSet<_>>(), 0);
    for name in &new {
        if name.len() > NAME {
            let begin = &name[..name.floor_char_boundary(20)];
            reader.problem(
                format!("`{begin}..` is too long: the name of a terrain has at most {NAME} bytes"),
                "give it a shorter one, here and in the file of the tiles",
            );
            return false;
        }
        bytes += size_of::<(String, u64)>() + name.len();
    }
    if !new.is_empty() && known + new.len() > most {
        reader.problem(format!("a map has at most {most} terrains here"), "name fewer, or divide the map");
        return false;
    }
    reader.make(bytes)
}
/// The name of the terrain in the text of a tile, without a look at the rest.
fn terrain_in(token: &str) -> Option<&str> {
    let tile = token.split_once('*').map_or(token, |(_, tile)| tile);
    let name = tile.split_once(':').map_or(tile, |(_, name)| name);
    is_terrain_name(name).then_some(name)
}

impl Cells {
    /// Bytes of a square of cells, for a reader that makes the map in another way.
    pub(crate) const CHUNK: usize = size_of::<Chunk>() + SHOWN;
    pub(crate) fn has_chunk(&self, [x, y]: [i32; 2]) -> bool {
        self.chunks.contains_key(&place_of(x, y).0)
    }
    /// The same question for one cell.
    fn may_set(&self, cell: [i32; 2], tile: &Tile, reader: &mut Reader) -> bool {
        let new = match &tile.kind {
            TileKind::Terrain(name) if self.terrain_names().all(|known| known != name) => Some(name.as_str()),
            _ => None,
        };
        have_place(new.into_iter(), self.terrains.len(), reader)
            && reader.make(if self.has_chunk(cell) { 0 } else { Self::CHUNK })
    }
}

pub(crate) type Legend = BTreeMap<char, Option<Tile>>;

/// So many tiles can stand in a file as one, such as `1000000*grass`.
const LONGEST: i64 = 1_000_000;
/// And so many empty cells: a row through all numbers.
const EVERY: i64 = 1 << 32;
/// Stands behind a number for so many empty rows, which have no other text.
const GAP: &str = "*-";
/// So many empty rows below each other are written one by one.
const MOST_EMPTY: i64 = 64;

/// What a letter stands for, if the legend knows it.
fn meaning(legend: &Legend, letter: char) -> Option<&Option<Tile>> {
    legend.get(&letter).or_else(|| legend.get(&'*').filter(|_| !matches!(letter, '.' | ' ')))
}
/// `5*grass`: how many, and what.
fn run(token: &str) -> Option<(i64, &str)> {
    let Some((count, tile)) = token.split_once('*') else { return Some((1, token)) };
    let most = if tile == "." { EVERY } else { LONGEST };
    Some((count.parse::<i64>().ok().filter(|count| (1..=most).contains(count))?, tile))
}
/// How many empty rows a text such as `5000*-` stands for. `None` for a row with cells.
fn height(row: &str, letters: bool) -> Option<i64> {
    let count = row.trim().strip_suffix(GAP).filter(|_| !letters)?;
    count.parse::<i64>().ok().filter(|count| (1..=EVERY).contains(count))
}
/// The row above the highest one.
fn above(low: i32, rows: &[&str], letters: bool) -> i64 {
    i64::from(low) + rows.iter().map(|row| height(row, letters).unwrap_or(1)).sum::<i64>()
}

/// About the length of all runs in the text, as [`Cells::text`] counts it.
fn text(rows: &[&str], legend: Option<&Legend>) -> usize {
    let name = |letter: char| match legend.and_then(|legend| meaning(legend, letter)) {
        Some(Some(Tile { kind: TileKind::Terrain(name), .. })) => name.len(),
        _ => 0,
    };
    let long = |row: &&str| -> usize {
        if legend.is_none() {
            return row.split_whitespace().map(|token| RUN + token.len()).sum();
        }
        let mut last = None;
        row.chars().filter(|letter| last.replace(*letter) != Some(*letter)).map(|letter| RUN + name(letter)).sum()
    };
    rows.iter().map(long).sum()
}

/// The bytes for the chunks that these rows fill. Nothing if a tile lies outside of all numbers.
fn bytes([left, low]: [i32; 2], rows: &[&str], legend: Option<&Legend>) -> Option<usize> {
    let side = i64::from(SIDE);
    // The row of chunks, and the first and the last chunk in it.
    let mut filled: Vec<(i64, i64, i64)> = Vec::new();
    let mut fill = |x: i64, y: i64, count: i64| {
        let last = x + count - 1;
        if last.max(y) > i64::from(i32::MAX) {
            return None;
        }
        let (cy, from, to) = (y.div_euclid(side), x.div_euclid(side), last.div_euclid(side));
        match filled.last_mut() {
            Some((row, first, end)) if *row == cy && *first <= from && from <= *end + 1 => *end = to.max(*end),
            _ => filled.push((cy, from, to)),
        }
        Some(())
    };
    // Empty cells behind the last number are a mistake too.
    let last = i64::from(i32::MAX);
    let mut y = above(low, rows, legend.is_some());
    if y - 1 > last {
        return None;
    }
    for row in rows {
        let high = height(row, legend.is_some());
        y -= high.unwrap_or(1);
        let mut x = i64::from(left);
        if let Some(legend) = legend {
            for letter in row.chars() {
                if meaning(legend, letter).is_some_and(Option::is_some) {
                    fill(x, y, 1)?;
                }
                x += 1;
            }
        } else if high.is_none() {
            for (count, tile) in row.split_whitespace().filter_map(run) {
                if tile != "." {
                    fill(x, y, count)?;
                }
                x += count;
            }
        }
        if x - 1 > last {
            return None;
        }
    }
    filled.sort_unstable();
    let (mut chunks, mut done) = (0_i64, (i64::MIN, 0));
    for (cy, from, to) in filled {
        let from = if done.0 == cy { from.max(done.1 + 1) } else { from };
        if from <= to {
            chunks += to - from + 1;
            done = (cy, to);
        }
    }
    Some((chunks as usize).saturating_mul(Cells::CHUNK))
}

const PARTS: [&str; 3] = ["at", "rows", "legend"];

impl Reflect for Cells {
    fn part_kind(&self) -> Kind {
        Kind::Leaf
    }
    fn to_value(&self) -> Value {
        let (at, rows) = self.rows();
        json!({ "at": at, "rows": rows })
    }
    fn more_bytes(&self, cost: Cost) -> usize {
        let names: usize = self.terrain_names().map(|name| size_of::<(String, u64)>() + name.len()).sum();
        names.saturating_add(match cost {
            // Copies share the chunks.
            Cost::Copy => self.chunks.len() * size_of::<(ChunkPlace, Arc<Chunk>)>(),
            Cost::Show => self.chunks.len() * SHOWN + self.text,
            Cost::Hold => self.chunks.len() * Self::CHUNK + self.text,
        })
    }
    fn to_save(&self) -> Value {
        self.to_value()
    }
    fn hash_state(&self, hash: &mut StateHash) {
        hash.word(self.chunks.len() as u64);
        for ((cy, cx), chunk) in &self.chunks {
            hash.int((*cy).into());
            hash.int((*cx).into());
            hash.word(chunk.sum);
        }
    }
    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        let (at, rows) = self.rows();
        visit(Part { key: "at", item: &at, saved: true });
        visit(Part { key: "rows", item: &rows, saved: true });
    }
    fn is_cheap(&self, key: &str) -> bool {
        cell(key).is_some()
    }
    fn with_part(&self, key: &str, visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
        if let Some(cell) = cell(key) {
            visit(&self.get(cell).map_or(".".to_owned(), |tile| tile.to_string()));
            return true;
        }
        let mut found = false;
        self.each_part(&mut |part| {
            if part.key == key {
                found = true;
                visit(part.item);
            }
        });
        found
    }
    fn set_at(&mut self, path: &[&str], value: &Value, reader: &mut Reader) {
        match path {
            [] => {
                if let Some(new) = Self::from_value(value, reader) {
                    *self = new;
                }
            }
            [key] if cell(key).is_some() => {
                let place = cell(key).expect("it was just one");
                match tile_from(value) {
                    Some(Some(tile)) => {
                        if self.may_set(place, &tile, reader) {
                            self.set(place, tile);
                        }
                    }
                    Some(None) => self.clear(place),
                    None => reader.expected("a tile such as 12, \"1:12x\" or \"grass\", or \".\"", value),
                }
            }
            _ => reader.problem(
                format!("`{}` cannot be changed alone", path.join("/")),
                "set one cell, such as `cells/3,-1`, or all `cells` with `at` and `rows`",
            ),
        }
    }
    fn copy_state(&self, _: &mut Reader) -> Option<Self> {
        Some(self.clone())
    }
    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        let only_rows = value.is_array() || value.is_string();
        let map = match value {
            Value::Object(map) => map.clone(),
            _ if only_rows => [("rows".to_owned(), value.clone())].into_iter().collect(),
            _ => {
                reader.expected("tiles, such as { rows = [\"..#\"], legend = { \"#\" = \"grass\" } }", value);
                return None;
            }
        };
        for key in map.keys().filter(|key| !PARTS.contains(&key.as_str())) {
            reader.unknown("Cells", key, &PARTS);
        }
        let at = map.get("at").map_or(Some([0, 0]), |at| reader.within("at", |r| <[i32; 2]>::from_value(at, r)))?;
        let rows = match map.get("rows") {
            None => Vec::new(),
            // Text with several lines. Those in a file rarely end where the text does.
            Some(Value::String(text)) => text.trim_matches('\n').trim_end().lines().map(str::to_owned).collect(),
            Some(rows) => reader.within("rows", |r| Vec::<String>::from_value(rows, r))?,
        };
        let legend = map.get("legend").map(|legend| reader.within("legend", |r| read_legend(legend, r)));
        let mut cells = Self::default();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let Some(bytes) = bytes(at, &rows, legend.as_ref()) else {
            reader
                .problem("the last cell lies too far away", "begin with a lower number in `at`, or write fewer cells");
            return None;
        };
        let drawn = legend.iter().flat_map(BTreeMap::values).flatten().filter_map(|tile| match &tile.kind {
            TileKind::Terrain(name) => Some(name.as_str()),
            TileKind::Number(_) => None,
        });
        let written = rows.iter().filter(|_| legend.is_none()).flat_map(|row| row.split_whitespace());
        if !have_place(drawn.chain(written.filter_map(terrain_in)), 0, reader)
            || !reader.make(bytes.saturating_add(text(&rows, legend.as_ref())))
        {
            return None;
        }
        cells.read_rows(at, &rows, legend.as_ref(), &mut |row, cause, fix| {
            reader.within("rows", |r| r.within(&row.to_string(), |r| r.problem(cause, fix)));
        });
        Some(cells)
    }
    fn when_absent(_: bool) -> Option<Self> {
        Some(Self::default())
    }
    fn describe(shapes: &mut Shapes) -> Shape {
        let field = |name, doc, shape| FieldShape {
            name,
            doc,
            shape,
            default: Some(Value::Null),
            min: None,
            max: None,
            transient: false,
            added: false,
        };
        let doc = "Which tile lies in which cell. Set one with a path such as `cells/3,-1`.";
        shapes.named(std::any::type_name::<Self>(), "Cells", doc, |_| {
            let text = || Box::new(Shape::Text);
            let rows = "From the highest to the lowest. Tiles with spaces between: `12`, `1:12x`, `5*12`, a terrain \
                        such as `grass`, or a dot. `5*-` alone in a row is five empty rows. With a legend every \
                        letter is a cell.";
            TypeKind::Struct {
                list: false,
                fields: vec![
                    field("at", "The cell at the lower left.", Shape::Array(Box::new(Shape::Whole("i32")), 2)),
                    field("rows", rows, Shape::List(text())),
                    field(
                        "legend",
                        "The tile that a letter stands for. `\".\"` is none: the letter marks a place for an entity. The letter \
                         `*` stands for all that are not named, but a dot stays empty: name it as `\".\"` for a tile there.",
                        Shape::Map(text()),
                    ),
                ],
            }
        })
    }
}

/// `3,-1`.
fn cell(key: &str) -> Option<[i32; 2]> {
    let (x, y) = key.split_once(',')?;
    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
}
/// `Some(None)` is empty.
fn tile_from(value: &Value) -> Option<Option<Tile>> {
    match value {
        Value::Null => Some(None),
        Value::String(text) if text == "." || text.is_empty() => Some(None),
        Value::String(text) => Tile::parse(text).map(Some),
        other => other.as_u64().filter(|n| *n <= LAST.into()).map(|n| Some(Tile::new(n as u32))),
    }
}
fn read_legend(value: &Value, reader: &mut Reader) -> Legend {
    let mut legend = Legend::new();
    let Some(map) = value.as_object() else {
        reader.expected("letters with their tiles, such as { \"#\" = \"grass\" }", value);
        return legend;
    };
    for (key, value) in map {
        reader.within(key, |reader| {
            let mut letters = key.chars();
            match (letters.next(), letters.next(), tile_from(value)) {
                (Some(letter), None, Some(tile)) => drop(legend.insert(letter, tile)),
                (_, _, None) => reader.expected("a tile such as 12, \"1:12x\" or \"grass\"", value),
                _ => reader.problem("a letter of the legend is one letter", "name each kind of tile with one letter"),
            }
        });
    }
    legend
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::{parse, state_hash, write};

    fn from_stranger(value: &Value, room: usize) -> Result<(Cells, usize), String> {
        let mut reader = Reader::strict().finite().room(room);
        let read = Cells::from_value(value, &mut reader);
        let made = reader.made();
        reader.finish().map_err(|fault| fault.to_string()).map(|()| (read.unwrap(), made))
    }

    /// `1000000*12` is short, and one tile far away costs no more than one nearby.
    #[test]
    fn one_cell_pays_for_what_the_map_grows_by() {
        let set = |cells: &mut Cells, path: &str, value: &str, room: usize| {
            let mut reader = Reader::strict().room(room);
            cells.set_at(&[path], &json!(value), &mut reader);
            (reader.made(), reader.finish().map_err(|fault| fault.to_string()))
        };
        let mut cells = Cells::default();
        let chunk = Cells::CHUNK;
        assert_eq!(set(&mut cells, "3,3", "1", chunk), (chunk, Ok(())));
        assert_eq!(set(&mut cells, "4,3", "2", 0), (0, Ok(())));
        for far in ["70,70", "2147483647,0", "0,2147483647", "-2147483648,0", "2147483646,-2147483648"] {
            let before = cells.clone();
            let (made, fault) = set(&mut cells, far, "1", chunk - 1);
            assert!(made == 0 && fault.is_err() && cells == before, "{far}");
            assert_eq!(set(&mut cells, far, "1", chunk), (chunk, Ok(())));
        }
        // To take one away needs no room.
        assert_eq!(set(&mut cells, "70,70", ".", 0), (0, Ok(())));
        assert_eq!(cells.count(), 6);
        let (_, fault) = set(&mut cells, "5,3", &"a".repeat(65), 1 << 20);
        assert!(fault.unwrap_err().contains("at most 64 bytes") && cells.terrains.is_empty());
    }

    #[test]
    fn a_text_names_no_end_of_terrains() {
        let names = |count: usize| (0..count).map(|n| format!("t{n}")).collect::<Vec<_>>();
        for (count, fits) in [(FEW, true), (FEW + 1, false), (70_000, false)] {
            let read = from_stranger(&json!([names(count).join(" ")]), 512 << 20);
            assert_eq!(read.is_ok(), fits, "{count}");
            let letters = ('\u{4e00}'..).take(count.min(20_000));
            let legend: BTreeMap<_, _> = letters.map(String::from).zip(names(count)).collect();
            let read = from_stranger(&json!({ "rows": ["."], "legend": legend }), 512 << 20);
            assert_eq!(read.is_ok(), fits, "{count}");
        }
        // The game itself has more, and none is compared with all others.
        let many: Cells = parse(&json!([names(TERRAINS).join(" ")])).unwrap();
        assert_eq!((many.terrains.len(), many.get([0, 0])), (TERRAINS, Some(Tile::terrain("t0"))));
        let fault = parse::<Cells>(&json!([names(TERRAINS + 1).join(" ")])).unwrap_err();
        assert!(fault.cause.contains("at most 65534 terrains"), "{}", &fault.cause[..80]);
        let mut full = from_stranger(&json!([names(FEW).join(" ")]), 1 << 20).unwrap().0;
        full.set([1, 1], "of the game");
        for (name, fits) in [("t7", true), ("more", false)] {
            let mut reader = Reader::strict().finite();
            full.set_at(&["0,0"], &json!(name), &mut reader);
            assert_eq!(reader.finish().is_ok(), fits);
        }
    }

    fn text_of(cells: &Cells) -> usize {
        cells.codes().map(|([x, y], code)| cells.run_from(cells.code(x - 1, y), code)).sum()
    }
    /// Also when tiles come and go in any order, and at the edges of the chunks.
    #[test]
    fn the_length_of_the_text_stays_right() {
        let mut cells = Cells::default();
        let mut seed = 1_u32;
        for step in 0..20_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [x, y] = [seed >> 8 & 127, seed >> 16 & 3].map(|at| at as i32 - 50);
            match seed >> 24 & 3 {
                0 => cells.clear([x, y]),
                1 => cells.set([x, y], "grass"),
                number => cells.set([x, y], number),
            }
            if step % 1000 == 0 {
                assert_eq!(cells.text, text_of(&cells));
            }
        }
        cells.fill([-50, -50, 128, 4], 1);
        assert_eq!(cells.text, 4 * RUN);
        for x in [i32::MIN, i32::MAX] {
            cells.set([x, 0], 1);
            cells.clear([x, 0]);
        }
        (-50..78).for_each(|x| (-50..-46).for_each(|y| cells.clear([x, y])));
        assert_eq!((cells.text, cells.is_empty()), (0, true));
    }

    /// Whoever counts for a limit must not find less than there is.
    #[test]
    fn a_map_is_counted_for_what_it_holds_and_shows() {
        let long = "a".repeat(NAME);
        let checkered =
            |n: usize| (0..64).map(|x| if (x + n).is_multiple_of(2) { '#' } else { 'o' }).collect::<String>();
        let rows: Vec<String> = (0..64).map(checkered).collect();
        for value in [
            json!({ "rows": rows, "legend": { "#": long, "o": 1 } }),
            json!({ "rows": rows, "legend": { "*": long } }),
            json!({ "rows": vec!["1 31*. 2"; 40] }),
            json!({ "rows": vec!["2000*7"; 9], "at": [-5, -5] }),
            json!([(0..500).map(|n| format!("name{n}")).collect::<Vec<_>>().join(" ")]),
            json!({ "rows": ["1", "", "2"] }),
            json!({ "rows": vec!["1"].into_iter().chain(vec!["."; 95]).cycle().take(960).collect::<Vec<_>>() }),
        ] {
            let (cells, made) = from_stranger(&value, 512 << 20).unwrap();
            let memory = cells.chunks.len() * size_of::<Chunk>();
            let text = cells.to_value().to_string().len();
            let held = cells.more_bytes(Cost::Hold);
            assert_eq!(cells.text, text_of(&cells));
            assert!(held >= memory + text / 2 && made >= held, "{made}, {held}, {memory}, {text}");
            assert!(2 * cells.more_bytes(Cost::Show) >= text, "{} {text}", cells.more_bytes(Cost::Show));
            assert!(from_stranger(&value, made - 1).is_err());
        }
    }

    #[test]
    fn tiles_are_text_and_back() {
        for text in ["0", "12", "1:12xy", "7t", "grass", "2:cave_wall"] {
            assert_eq!(Tile::parse(text).unwrap().to_string(), text);
        }
        for text in ["", ".", "12q", "x:3", "255:1", "70000", "*", "3 4"] {
            assert_eq!(Tile::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_map_in_a_file() {
        let drawn: Cells = parse(&json!({
            "at": [-1, 2], "rows": ["..o", "####"], "legend": { "#": "grass", "o": 12 }
        }))
        .unwrap();
        assert_eq!(drawn.get([1, 3]), Some(Tile::new(12)));
        assert_eq!(drawn.get([-1, 2]), Some(Tile::terrain("grass")));
        assert_eq!(drawn.bounds(), Some([-1, 2, 4, 2]));
        assert_eq!(drawn.to_value(), json!({ "at": [-1, 2], "rows": ["2*. 12", "4*grass"] }));
        let again: Cells = parse(&drawn.to_save()).unwrap();
        assert_eq!((state_hash(&again), &again), (state_hash(&drawn), &drawn));

        let wrong = parse::<Cells>(&json!({ "rows": ["12 1q", "..##"] })).unwrap_err().to_string();
        assert!(wrong.contains("rows/0: `1q` is not a tile") && wrong.contains("add a `legend`"), "{wrong}");
        let others: Cells = parse(&json!({ "rows": ["#?.x"], "legend": { "#": 1, "*": "." } })).unwrap();
        assert_eq!(others.bounds(), Some([0, 0, 1, 1]), "all other letters are for something else");
        let wrong = parse::<Cells>(&json!({ "rows": ["#?"], "legend": { "#": 1 } })).unwrap_err().to_string();
        assert!(wrong.contains("rows/0: the legend has no `?`"), "{wrong}");
    }

    #[test]
    fn the_text_of_a_map_follows_its_cells() {
        // What is empty between and beside the tiles, and all of a row that is.
        let mut cells = Cells::default();
        cells.fill([-2, 0, 40, 1], "grass");
        cells.set([35, 3], 7);
        cells.set([36, 3], "7x");
        cells.set([-2, 3], 7);
        let rows = json!(["7 36*. 7 7x", "40*.", "40*.", "40*grass"]);
        assert_eq!(cells.to_value(), json!({ "at": [-2, 0], "rows": rows }));
        // One column has rows without a number.
        let mut cells = Cells::default();
        cells.set([5, -1], 1);
        cells.set([5, 1], 1);
        assert_eq!(cells.to_value(), json!({ "at": [5, -1], "rows": ["1", ".", "1"] }));
        // Only a long way without any rows is written in one.
        let high = MOST_EMPTY as i32;
        cells.set([5, high + 2], 1);
        assert_eq!(cells.to_value()["rows"].as_array().unwrap().len(), 4 + MOST_EMPTY as usize);
        cells.set([5, high + 3], 1);
        cells.clear([5, high + 2]);
        assert_eq!(cells.to_value()["rows"], json!(["1", format!("{}*-", MOST_EMPTY + 1), "1", ".", "1"]));
    }

    #[test]
    fn cells_at_both_ends_of_the_numbers_are_saved() {
        let ends = [i32::MIN, i32::MIN + 1, -1, 0, i32::MAX - 1, i32::MAX];
        let mut cells = Cells::default();
        for x in ends {
            for y in ends {
                cells.set([x, y], if x == y { Tile::terrain("grass") } else { Tile::new(3) });
            }
        }
        assert_eq!(cells.bounds(), Some([i32::MIN, i32::MIN, i32::MAX, i32::MAX]));
        assert!(format!("{cells:?}").len() < 2000);
        let again: Cells = parse(&cells.to_save()).unwrap();
        assert_eq!((state_hash(&again), &again), (state_hash(&cells), &cells));
        for one in [[i32::MAX; 2], [i32::MIN; 2], [i32::MIN, i32::MAX]] {
            let mut cells = Cells::default();
            cells.fill([one[0], one[1], 2, 2], 3);
            assert_eq!(parse::<Cells>(&cells.to_save()).unwrap(), cells);
        }

        // What lies behind the last number is told, also where it is empty.
        let last = i32::MAX;
        let read = |rows: Value| parse::<Cells>(&json!({ "at": [last, last], "rows": rows }));
        assert_eq!(read(json!(["1"])).unwrap().count(), 1);
        for rows in [["1 1"].as_slice(), &["1", "1"], &["1", "4294967296*-"], &["5*-", "1"], &["1 3*."]] {
            let rows = json!(rows);
            assert!(read(rows).unwrap_err().to_string().contains("too far away"));
        }
        // Many tiles in few letters still need their memory.
        let wide = vec!["1000000*1"; 200];
        let wrong = parse::<Cells>(&json!({ "rows": wide })).unwrap_err().to_string();
        assert!(wrong.contains("there is room for"), "{wrong}");
        let wrong = parse::<Cells>(&json!({ "rows": ["1", "5*- 1", "0*-"] })).unwrap_err().to_string();
        assert!(wrong.contains("`5*-` is not a tile") && wrong.contains("`0*-` is not a tile"), "{wrong}");
    }

    #[test]
    fn one_cell_by_its_path() {
        let mut cells = Cells::default();
        write(&mut cells, "-40,70", "\"3x\"").unwrap();
        assert_eq!(cells.get([-40, 70]).unwrap().to_string(), "3x");
        assert_eq!(agentengine_reflect::find(&cells, "-40,70").unwrap()[0].1, json!("3x"));
        write(&mut cells, "-40,70", "\".\"").unwrap();
        assert!(cells.is_empty());
        assert_eq!(cells, Cells::default());
    }

    #[test]
    fn the_hash_only_knows_the_tiles() {
        // The way to a map must not matter, and terrains get their numbers by the way.
        let (mut one, mut two) = (Cells::default(), Cells::default());
        one.fill([-3, -3, 6, 6], "grass");
        one.set([0, 0], "stone");
        two.set([0, 0], "stone");
        two.set([50, 50], 3);
        for y in (-3..3).rev() {
            for x in -3..3 {
                if [x, y] != [0, 0] {
                    two.set([x, y], "grass");
                }
            }
        }
        assert!(one != two && state_hash(&one) != state_hash(&two));
        two.clear([50, 50]);
        assert_eq!((state_hash(&one), &one), (state_hash(&two), &two));
        let before = one.clone();
        one.set([1, 1], "stone");
        assert!(before != one && before == two);
    }
}
