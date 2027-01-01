//! Which block lies where, in chunks that copies of a world share.
use agentengine_core::Vec3;
use agentengine_reflect::{Cost, Kind, Part, Reader, Reflect, Shape, Shapes, StateHash, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

/// Blocks along each side of a chunk. A change costs as much as the chunks that it touches.
pub const SIDE: i32 = 16;
pub(super) const ALL: usize = (SIDE * SIDE * SIDE) as usize;
/// 0 is air. Others are the place of a name, counted from 1.
pub(super) type Code = u16;
pub(super) const LAST: usize = Code::MAX as usize;
/// The name of a kind and its hash.
pub(super) type Named = (String, u64);

/// The cell of a block: to the right, up and back.
pub type Cell = [i32; 3];

/// One chunk. Nobody sees its codes outside of this module without the names that belong to them.
#[derive(Clone)]
pub(super) struct Chunk {
    /// X runs first, then Z, then Y, so that level ground is short to write.
    pub(super) cells: [Code; ALL],
    used: u32,
    /// Of its blocks by their names, and the codes that occur in it. Asked for the first time after a change.
    hash: OnceLock<(u64, Box<[Code]>)>,
}

/// The chunk of a cell and the place in it.
fn place_of(cell: Cell) -> (Cell, usize) {
    let [x, y, z] = cell.map(|n| n.rem_euclid(SIDE) as usize);
    (cell.map(|n| n.div_euclid(SIDE)), (y * SIDE as usize + z) * SIDE as usize + x)
}
/// The lowest cell of a chunk.
pub(super) fn corner(chunk: Cell) -> Cell {
    chunk.map(|n| n.saturating_mul(SIDE))
}
/// The cells of a chunk in the order in which it holds them, from its corner.
pub(super) fn within() -> impl Iterator<Item = Cell> {
    (0..SIDE).flat_map(|y| (0..SIDE).flat_map(move |z| (0..SIDE).map(move |x| [x, y, z])))
}

/// Which kind of block lies in which cell, from `[0, 0, 0]` on in all directions.
///
/// In a scene it is a list of boxes, one after the other. One without `kind` is dug out:
///
/// ```toml
/// blocks.cells = [
///     { at = [0, 0, 0], size = [64, 20, 64], kind = "stone" },
///     { at = [0, 20, 0], size = [64, 1, 64], kind = "grass" },
///     { at = [30, 18, 30], size = [4, 3, 4] },
/// ]
/// ```
///
/// A path such as `cells/3,20,-1` reads and changes one block.
#[derive(Clone, Default)]
pub struct Cells {
    chunks: BTreeMap<Cell, Arc<Chunk>>,
    /// The names with their hashes. Their order depends on the past, so nobody may see it.
    names: Vec<Named>,
}

impl Chunk {
    /// Its rows along X.
    pub(super) fn rows(&self) -> impl Iterator<Item = &[Code]> {
        self.cells.chunks_exact(SIDE as usize)
    }
    pub(super) fn code(&self, [x, y, z]: [usize; 3]) -> Code {
        self.cells[(y * SIDE as usize + z) * SIDE as usize + x]
    }
    pub(super) fn empty() -> Self {
        Self { cells: [0; ALL], used: 0, hash: OnceLock::new() }
    }

    fn put(&mut self, within: usize, code: Code) {
        let old = std::mem::replace(&mut self.cells[within], code);
        self.used = self.used + u32::from(old == 0) - u32::from(code == 0);
        self.hash = OnceLock::new();
    }
    /// Two chunks with the same blocks have the same, also when the names have other numbers.
    pub(super) fn hash(&self, names: &[Named]) -> u64 {
        self.summary(names).0
    }
    fn summary(&self, names: &[Named]) -> &(u64, Box<[Code]>) {
        self.hash.get_or_init(|| {
            let mut hash = StateHash::new();
            // The numbers in the order in which they come.
            let mut known: Vec<(Code, u64)> = vec![(0, 0)];
            let mut last = (0, 0);
            for four in self.cells.as_chunks::<4>().0 {
                let mut word = 0;
                for &code in four {
                    if code != last.0 {
                        let number = known.iter().position(|(own, _)| *own == code).unwrap_or_else(|| {
                            known.push((code, names[code as usize - 1].1));
                            known.len() - 1
                        });
                        last = (code, number as u64);
                    }
                    word = word << 16 | last.1;
                }
                hash.word(word);
            }
            known.iter().for_each(|(_, name)| hash.word(*name));
            (hash.finish(), known.into_iter().skip(1).map(|(code, _)| code).collect())
        })
    }
}

impl Cells {
    /// The kind of the block in a cell.
    pub fn get(&self, cell: Cell) -> Option<&str> {
        self.name(self.code(cell))
    }
    pub fn set(&mut self, cell: Cell, kind: &str) {
        let code = self.encode(kind);
        self.put(cell, code);
    }
    /// Take a block away. Answers with its kind.
    pub fn clear(&mut self, cell: Cell) -> Option<String> {
        let old = self.get(cell)?.to_owned();
        self.put(cell, 0);
        Some(old)
    }
    /// A box of blocks from its lowest cell.
    pub fn fill(&mut self, at: Cell, size: Cell, kind: &str) {
        let code = self.encode(kind);
        self.put_box(at, size, code);
    }
    pub fn clear_box(&mut self, at: Cell, size: Cell) {
        self.put_box(at, size, 0);
    }
    /// Put a block into each cell that has its middle in a ball. Middle and radius are in blocks, so the middle of the
    /// block `[3, 0, 2]` is at 3.5, 0.5, 2.5. The radius is at most 512.
    pub fn fill_ball(&mut self, middle: Vec3, radius: f32, kind: &str) {
        let code = self.encode(kind);
        let ball = Ball::new(middle, radius.min(512.));
        for cell in ball.cells(ball.low, ball.high) {
            self.put(cell, code);
        }
    }
    /// Take away what has its middle in a ball, as for [`fill_ball`](Self::fill_ball). Answers with what was there.
    pub fn clear_ball(&mut self, middle: Vec3, radius: f32) -> Vec<(Cell, String)> {
        let all: Vec<_> = self.in_ball(middle, radius).map(|(cell, kind)| (cell, kind.to_owned())).collect();
        all.iter().for_each(|(cell, _)| self.put(*cell, 0));
        all
    }

    /// The blocks that have their middle in a ball of any size, as for [`fill_ball`](Self::fill_ball), with their kinds.
    pub fn in_ball(&self, middle: Vec3, radius: f32) -> impl Iterator<Item = (Cell, &str)> {
        let ball = Ball::new(middle, radius);
        self.places_in(ball.low, ball.high).into_iter().flat_map(move |place| {
            let from = corner(place);
            let low = [0, 1, 2].map(|i| ball.low[i].max(from[i]));
            let high = [0, 1, 2].map(|i| ball.high[i].min(from[i].saturating_add(SIDE - 1)));
            ball.cells(low, high).filter_map(|cell| Some((cell, self.get(cell)?)))
        })
    }
    /// The chunks that hold something between two cells. In a wide and empty place it takes no longer than there are any.
    fn places_in(&self, low: Cell, high: Cell) -> Vec<Cell> {
        if (0..3).any(|i| low[i] > high[i]) {
            return Vec::new();
        }
        let (from, to) = (place_of(low).0, place_of(high).0);
        let count = |i: usize| (i64::from(to[i]) - i64::from(from[i]) + 1) as f64;
        if count(0) * count(1) * count(2) < self.chunks.len() as f64 {
            let row = |x: i32| (from[1]..=to[1]).flat_map(move |y| (from[2]..=to[2]).map(move |z| [x, y, z]));
            return (from[0]..=to[0]).flat_map(row).filter(|place| self.chunks.contains_key(place)).collect();
        }
        let is_in = |place: &&Cell| (1..3).all(|i| (from[i]..=to[i]).contains(&place[i]));
        let across = self.chunks.range([from[0], i32::MIN, i32::MIN]..=[to[0], i32::MAX, i32::MAX]);
        across.map(|(place, _)| place).filter(is_in).copied().collect()
    }

    /// All blocks with their kinds, chunk by chunk.
    pub fn iter(&self) -> impl Iterator<Item = (Cell, &str)> {
        self.chunks.iter().flat_map(move |(place, chunk)| {
            let from = corner(*place);
            let all = within().zip(&chunk.cells);
            all.filter_map(move |(at, code)| Some(([0, 1, 2].map(|i| from[i] + at[i]), self.name(*code)?)))
        })
    }
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }
    /// How many chunks have a block.
    pub fn chunks_in_all(&self) -> usize {
        self.chunks.len()
    }
    /// What the names of all kinds take, also of some that do not occur any more.
    pub fn bytes_of_names(&self) -> usize {
        self.names.iter().map(|(name, _)| name.len()).sum()
    }
    /// How many blocks there are.
    pub fn count(&self) -> usize {
        self.chunks.values().map(|chunk| chunk.used as usize).sum()
    }
    /// The names of all kinds that occur. Quick after the first time, unlike [`kinds`](Self::kinds).
    pub fn names(&self) -> BTreeSet<&str> {
        let mut used = vec![false; self.names.len() + 1];
        let codes = self.chunks.values().flat_map(|chunk| &chunk.summary(&self.names).1);
        codes.for_each(|code| used[*code as usize] = true);
        let named = self.names.iter().zip(used.into_iter().skip(1));
        named.filter(|(_, used)| *used).map(|((name, _), _)| name.as_str()).collect()
    }
    /// How many blocks there are of each kind.
    pub fn kinds(&self) -> BTreeMap<&str, usize> {
        let mut counts = vec![0; self.names.len() + 1];
        self.chunks.values().flat_map(|chunk| &chunk.cells).for_each(|code| counts[*code as usize] += 1);
        let named = self.names.iter().map(|(name, _)| name.as_str()).zip(counts.into_iter().skip(1));
        named.filter(|(_, count)| *count > 0).collect()
    }
    /// The lowest cell with a block and the size of the box around all.
    pub fn bounds(&self) -> Option<(Cell, Cell)> {
        let (mut low, mut high) = ([i32::MAX; 3], [i32::MIN; 3]);
        for (place, chunk) in &self.chunks {
            let from = corner(*place);
            // One in the middle adds nothing.
            if (0..3).all(|i| low[i] <= from[i] && high[i] >= from[i].saturating_add(SIDE - 1)) {
                continue;
            }
            for (at, _) in within().zip(&chunk.cells).filter(|(_, code)| **code != 0) {
                for i in 0..3 {
                    low[i] = low[i].min(from[i] + at[i]);
                    high[i] = high[i].max(from[i] + at[i]);
                }
            }
        }
        let size = [0, 1, 2].map(|i| high[i].saturating_sub(low[i]).saturating_add(1));
        (low[0] <= high[0]).then_some((low, size))
    }

    /// The places of all chunks with the hashes of their blocks.
    pub(super) fn hashes(&self) -> impl Iterator<Item = (Cell, u64)> + '_ {
        self.chunks.iter().map(|(place, chunk)| (*place, chunk.hash(&self.names)))
    }
    pub(super) fn chunks(&self) -> &BTreeMap<Cell, Arc<Chunk>> {
        &self.chunks
    }
    pub(super) fn named(&self) -> &[Named] {
        &self.names
    }
    /// So many names can be added without giving others new numbers.
    pub(super) fn have_room_for(&mut self, names: usize) {
        if self.names.len() + names > LAST {
            self.forget();
        }
    }
    /// Change one chunk. The second argument of `change` gives the code of a name.
    pub(super) fn change_chunk(&mut self, place: Cell, change: impl FnOnce(&mut Chunk, &mut dyn FnMut(&str) -> Code)) {
        let mut chunk = self.chunks.remove(&place).unwrap_or_else(|| Arc::new(Chunk::empty()));
        let own = Arc::make_mut(&mut chunk);
        change(own, &mut |name| self.encode(name));
        own.used = own.cells.iter().filter(|code| **code != 0).count() as u32;
        own.hash = OnceLock::new();
        if own.used > 0 {
            self.chunks.insert(place, chunk);
        }
    }
    pub(super) fn name(&self, code: Code) -> Option<&str> {
        Some(self.names.get((code as usize).checked_sub(1)?)?.0.as_str())
    }
    pub(super) fn code(&self, cell: Cell) -> Code {
        let (chunk, within) = place_of(cell);
        self.chunks.get(&chunk).map_or(0, |chunk| chunk.cells[within])
    }
    fn encode(&mut self, kind: &str) -> Code {
        if kind.is_empty() {
            return 0;
        }
        let known = self.names.iter().position(|(known, _)| known == kind);
        if known.is_none() && self.names.len() == LAST {
            self.forget();
        }
        let place = known.unwrap_or_else(|| {
            // A game that has so many kinds at once gets the last one again.
            if self.names.len() < LAST {
                let mut hash = StateHash::new();
                hash.bytes(kind.as_bytes());
                self.names.push((kind.to_owned(), hash.finish()));
            }
            self.names.len() - 1
        });
        place as Code + 1
    }
    /// Leave out the names that no block has any more.
    pub(super) fn forget(&mut self) {
        let used = self.names().into_iter().map(str::to_owned).collect::<BTreeSet<_>>();
        let mut codes = vec![0; self.names.len() + 1];
        let mut names = Vec::new();
        for (i, name) in std::mem::take(&mut self.names).into_iter().enumerate() {
            if used.contains(&name.0) {
                names.push(name);
                codes[i + 1] = names.len() as Code;
            }
        }
        self.names = names;
        for chunk in self.chunks.values_mut() {
            let chunk = Arc::make_mut(chunk);
            chunk.cells.iter_mut().for_each(|code| *code = codes[*code as usize]);
            chunk.hash = OnceLock::new();
        }
    }
    fn put(&mut self, cell: Cell, code: Code) {
        let (place, within) = place_of(cell);
        if self.chunks.get(&place).map_or(0, |chunk| chunk.cells[within]) == code {
            return;
        }
        let chunk = Arc::make_mut(self.chunks.entry(place).or_insert_with(|| Arc::new(Chunk::empty())));
        chunk.put(within, code);
        if chunk.used == 0 {
            self.chunks.remove(&place);
        }
    }
    /// The cells of a box, up to the end of the numbers. Nothing if a side is not above 0.
    fn put_box(&mut self, at: Cell, size: Cell, code: Code) {
        if size.iter().any(|side| *side <= 0) {
            return;
        }
        let end = [0, 1, 2].map(|i| at[i].saturating_add(size[i] - 1));
        if code == 0 {
            return self.places_in(at, end).into_iter().for_each(|place| self.put_in(place, at, end, 0));
        }
        let (from, to) = (place_of(at).0, place_of(end).0);
        for y in from[1]..=to[1] {
            for z in from[2]..=to[2] {
                for x in from[0]..=to[0] {
                    self.put_in([x, y, z], at, end, code);
                }
            }
        }
    }
    /// The cells of a box that lie in one chunk.
    fn put_in(&mut self, place: Cell, at: Cell, end: Cell, code: Code) {
        let base = corner(place);
        let low = [0, 1, 2].map(|i| (at[i].max(base[i]) - base[i]) as usize);
        let high = [0, 1, 2].map(|i| (i64::from(end[i]) - i64::from(base[i])).min(SIDE as i64 - 1) as usize);
        let side = SIDE as usize;
        let chunk = Arc::make_mut(self.chunks.entry(place).or_insert_with(|| Arc::new(Chunk::empty())));
        for y in low[1]..=high[1] {
            for z in low[2]..=high[2] {
                let row = (y * side + z) * side;
                chunk.cells[row + low[0]..=row + high[0]].fill(code);
            }
        }
        chunk.used = chunk.cells.iter().filter(|code| **code != 0).count() as u32;
        chunk.hash = OnceLock::new();
        if chunk.used == 0 {
            self.chunks.remove(&place);
        }
    }
}

/// The cells that have their middle in a ball are between these two.
#[derive(Clone, Copy)]
struct Ball {
    middle: [f64; 3],
    radius: f64,
    low: Cell,
    high: Cell,
}

impl Ball {
    /// Nothing is in one with a number that is none.
    fn new(middle: Vec3, radius: f32) -> Self {
        let radius = if middle.is_finite() && radius > 0. { f64::from(radius) } else { -1. };
        let middle = middle.to_array().map(f64::from);
        // A radius below 0 puts the highest below the lowest.
        let low = middle.map(|n| (n - radius - 0.5).ceil() as i32);
        Self { middle, radius, low, high: middle.map(|n| (n + radius - 0.5).floor() as i32) }
    }
    /// Those of them in a box from its lowest to its highest cell.
    fn cells(self, low: Cell, high: Cell) -> impl Iterator<Item = Cell> {
        let range = move |i: usize| low[i]..=high[i];
        let all = range(1).flat_map(move |y| range(2).flat_map(move |z| range(0).map(move |x| [x, y, z])));
        all.filter(move |cell| {
            let far: f64 = (0..3).map(|i| (f64::from(cell[i]) + 0.5 - self.middle[i]).powi(2)).sum();
            self.radius > 0. && far <= self.radius * self.radius
        })
    }
}

impl PartialEq for Cells {
    fn eq(&self, other: &Self) -> bool {
        // The hashes are good for a quick no. A yes has to be sure.
        let same = |((a, one), (b, two)): ((&Cell, &Arc<Chunk>), (&Cell, &Arc<Chunk>))| {
            a == b
                && (Arc::ptr_eq(one, two) && self.names.as_ptr() == other.names.as_ptr()
                    || one.used == two.used
                        && one.hash(&self.names) == two.hash(&other.names)
                        && one.cells.iter().zip(&two.cells).all(|(a, b)| self.name(*a) == other.name(*b)))
        };
        self.chunks.len() == other.chunks.len() && self.chunks.iter().zip(&other.chunks).all(same)
    }
}

impl fmt::Debug for Cells {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cells").field("bounds", &self.bounds()).field("kinds", &self.kinds()).finish()
    }
}

/// So many bytes at most has the name of a kind that a stranger gives.
const NAME: usize = 64;
/// So many kinds at most can a stranger name, as all are compared with each other.
const FEW: usize = 1024;
/// A box in a file has at most so many blocks along a side.
const LONGEST: i32 = 1 << 20;
/// What a chunk takes: its cells, and its text, in which each cell can be a run of its own.
const HELD: usize = size_of::<Chunk>() + 2 * ALL;

/// The letters of a kind in the text of a chunk, by its place among the names: `a`, `b`, .. `z`, `Aa`, `Ab`, .. `Az`, `Ba`,
/// .. and so on. The last letter is a small one, all before it are large.
fn letters(mut number: usize) -> String {
    let mut text = vec![b'a' + (number % 26) as u8];
    while number >= 26 {
        number = number / 26 - 1;
        text.push(b'A' + (number % 26) as u8);
    }
    text.reverse();
    String::from_utf8(text).expect("these are letters")
}

/// The runs of a chunk: `4096a`, or `12.3ab` for twelve cells of air, three blocks `a` and one `b`.
fn write_chunk(chunk: &Chunk, letters: &[String]) -> String {
    let mut text = String::new();
    for run in chunk.cells.chunk_by(|a, b| a == b) {
        if run.len() > 1 {
            text += &run.len().to_string();
        }
        text += &letters[run[0] as usize];
    }
    text
}

fn read_chunk(text: &str, codes: &[Code]) -> Result<Chunk, String> {
    let mut chunk = Chunk::empty();
    let (mut at, mut count, mut number) = (0, None::<usize>, 0usize);
    for letter in text.bytes() {
        let code = match letter {
            b'0'..=b'9' => {
                let next = count.unwrap_or(0) * 10 + usize::from(letter - b'0');
                if next > ALL {
                    return Err(format!("a run is longer than the {ALL} cells of a chunk"));
                }
                count = Some(next);
                continue;
            }
            b'A'..=b'Z' => {
                number = (number + usize::from(letter - b'A') + 1).saturating_mul(26);
                continue;
            }
            b'.' if number == 0 => 0,
            b'a'..=b'z' => {
                let place = number.saturating_add(usize::from(letter - b'a'));
                *codes.get(place).ok_or_else(|| format!("there is no kind number {place}, only {}", codes.len()))?
            }
            _ => return Err(format!("`{}` stands for no block", char::from(letter).escape_default())),
        };
        let run = count.take().unwrap_or(1);
        let cells = chunk.cells.get_mut(at..at + run).ok_or_else(|| format!("it has more than {ALL} cells"))?;
        cells.fill(code);
        chunk.used += if code == 0 { 0 } else { run as u32 };
        (at, number) = (at + run, 0);
    }
    if at != ALL || count.is_some() || number != 0 {
        return Err(format!("it has {at} cells and not {ALL}"));
    }
    Ok(chunk)
}

/// `3,-20,7`.
fn cell(key: &str) -> Option<Cell> {
    let mut parts = key.split(',').map(|n| n.trim().parse().ok());
    let cell = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(cell)
}

/// One box of a scene file.
#[derive(Clone, Debug, PartialEq, Reflect)]
struct Filled {
    /// The lowest cell: to the right, up and back.
    at: Cell,
    /// How many blocks along each side.
    #[reflect(default)]
    size: Option<Cell>,
    /// Without one the box is dug out.
    #[reflect(default)]
    kind: Option<String>,
}

/// What a save holds.
#[derive(Reflect)]
struct Packed {
    /// The names of the kinds, which the chunks call `a`, `b` and so on.
    kinds: Vec<String>,
    /// By their place: 16 x 16 x 16 cells each, as runs.
    chunks: BTreeMap<String, String>,
}

impl Cells {
    fn packed(&self) -> Packed {
        let names = self.names();
        let place = |name: &str| names.iter().take_while(|other| **other < name).count();
        let mut text = vec![".".to_owned()];
        text.extend(self.names.iter().map(|(name, _)| letters(place(name))));
        let key = |[x, y, z]: &Cell| format!("{x},{y},{z}");
        Packed {
            kinds: names.iter().map(|name| (*name).to_owned()).collect(),
            chunks: self.chunks.iter().map(|(at, chunk)| (key(at), write_chunk(chunk, &text))).collect(),
        }
    }

    /// Whether these kinds can be had too, asked before anybody makes something of them.
    fn have_place<'a>(known: usize, new: impl Iterator<Item = &'a str>, reader: &mut Reader) -> bool {
        let mut names = BTreeSet::new();
        for name in new {
            // What the game itself has named comes back from its save, however long it is.
            if name.is_empty() || reader.is_finite() && name.len() > NAME {
                let begin = &name[..name.floor_char_boundary(20)];
                let cause = format!("`{begin}` cannot be the name of a kind: it has {} bytes", name.len());
                reader.problem(cause, format!("use 1 to {NAME} bytes, here and in `kinds`"));
                return false;
            }
            names.insert(name);
        }
        let most = if reader.is_finite() { FEW } else { LAST };
        if known + names.len() > most {
            reader.problem(format!("blocks can have at most {most} kinds here"), "name fewer");
            return false;
        }
        reader.make(names.iter().map(|name| size_of::<(String, u64)>() + name.len()).sum())
    }

    fn from_packed(packed: &Packed, reader: &mut Reader) -> Option<Self> {
        if !Self::have_place(0, packed.kinds.iter().map(String::as_str), reader)
            || !reader.make(packed.chunks.len().saturating_mul(HELD))
        {
            return None;
        }
        let mut cells = Self::default();
        let codes: Vec<Code> = packed.kinds.iter().map(|name| cells.encode(name)).collect();
        for (key, text) in &packed.chunks {
            let read = match cell(key) {
                Some(place) if place.iter().all(|n| (i32::MIN / SIDE..=i32::MAX / SIDE).contains(n)) => {
                    read_chunk(text, &codes).map(|chunk| (place, chunk))
                }
                _ => Err("the place of a chunk is three whole numbers such as `2,0,-1`".to_owned()),
            };
            match read {
                Ok((place, chunk)) if chunk.used > 0 => drop(cells.chunks.insert(place, Arc::new(chunk))),
                Ok(_) => {}
                Err(cause) => {
                    let fix = "let the game write the chunks, or give a list of boxes in place of `kinds` and `chunks`";
                    reader.within("chunks", |r| r.within(key, |r| r.problem(cause, fix)));
                }
            }
        }
        Some(cells)
    }

    fn from_boxes(boxes: &[Filled], reader: &mut Reader) -> Option<Self> {
        if !Self::have_place(0, boxes.iter().filter_map(|one| one.kind.as_deref()), reader) {
            return None;
        }
        let mut cells = Self::default();
        for (nth, one) in boxes.iter().enumerate() {
            let size = one.size.unwrap_or([1; 3]);
            let is_wrong =
                (0..3).any(|i| !(1..=LONGEST).contains(&size[i]) || one.at[i].checked_add(size[i]).is_none());
            if is_wrong {
                let cause = format!("a box of {size:?} blocks at {:?} is not possible", one.at);
                let fix = format!("give each side 1 to {LONGEST} blocks, and a place that is not so far away");
                reader.within(&nth.to_string(), |r| r.problem(cause, fix));
                continue;
            }
            // Only what is new takes room. A box that is dug out takes none.
            if one.kind.is_some() {
                let chunks = |i: usize| {
                    let (low, high) = (one.at[i].div_euclid(SIDE), (one.at[i] + size[i] - 1).div_euclid(SIDE));
                    (high - low + 1) as usize
                };
                let all = (0..3).map(chunks).fold(1usize, usize::saturating_mul);
                if !reader.make(all.saturating_mul(HELD)) {
                    return None;
                }
            }
            match &one.kind {
                Some(kind) => cells.fill(one.at, size, kind),
                None => cells.clear_box(one.at, size),
            }
        }
        Some(cells)
    }
}

/// What an agent sees: how many blocks there are, and not each of them.
#[derive(Reflect)]
struct View {
    /// The lowest cell with a block.
    at: Option<Cell>,
    /// Of the box around all blocks.
    size: Option<Cell>,
    /// How many there are of each kind.
    count: BTreeMap<String, usize>,
}

impl Reflect for Cells {
    fn part_kind(&self) -> Kind {
        Kind::Object
    }
    fn to_save(&self) -> Value {
        self.packed().to_save()
    }
    fn hash_state(&self, hash: &mut StateHash) {
        hash.word(self.chunks.len() as u64);
        for (place, chunk) in &self.chunks {
            place.iter().for_each(|n| hash.int((*n).into()));
            hash.word(chunk.hash(&self.names));
        }
    }
    fn more_bytes(&self, cost: Cost) -> usize {
        let names: usize = self.names.iter().map(|(name, _)| size_of::<(String, u64)>() + name.len()).sum();
        names.saturating_add(match cost {
            // Copies share the chunks.
            Cost::Copy => self.chunks.len() * size_of::<(Cell, Arc<Chunk>)>(),
            // Each cell is looked at to count them.
            Cost::Show => self.chunks.len() * 256,
            Cost::Hold => self.chunks.len() * HELD,
        })
    }
    fn is_cheap(&self, key: &str) -> bool {
        cell(key).is_some()
    }
    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        let (at, size) = self.bounds().unzip();
        let count = self.kinds().into_iter().map(|(name, count)| (name.to_owned(), count)).collect();
        View { at, size, count }.each_part(visit);
    }
    fn with_part(&self, key: &str, visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
        if let Some(cell) = cell(key) {
            visit(&self.get(cell).unwrap_or(".").to_owned());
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
                match value {
                    Value::Null => drop(self.clear(place)),
                    Value::String(text) if text == "." || text.is_empty() => drop(self.clear(place)),
                    Value::String(kind) => {
                        let new = Some(kind.as_str()).filter(|kind| self.names.iter().all(|(known, _)| known != kind));
                        let room = if self.chunks.contains_key(&place_of(place).0) { 0 } else { HELD };
                        let known = new.map_or(0, |_| self.names().len());
                        if Self::have_place(known, new.into_iter(), reader) && reader.make(room) {
                            self.set(place, kind);
                        }
                    }
                    _ => reader.expected("the name of a kind such as \"stone\", or \".\" for air", value),
                }
            }
            _ => reader.problem(
                format!("`{}` cannot be changed alone", path.join("/")),
                "set one cell, such as `cells/3,20,-1`, or all `cells` as a list of boxes",
            ),
        }
    }
    fn copy_state(&self, _: &mut Reader) -> Option<Self> {
        Some(self.clone())
    }
    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        match value {
            Value::Object(map) if map.contains_key("chunks") || map.contains_key("kinds") => {
                Packed::from_value(value, reader).and_then(|packed| Self::from_packed(&packed, reader))
            }
            Value::Object(map) if map.is_empty() => Some(Self::default()),
            Value::Array(_) => {
                Vec::<Filled>::from_value(value, reader).and_then(|boxes| Self::from_boxes(&boxes, reader))
            }
            _ => {
                let what = "a list of boxes, such as [{ at = [0, 0, 0], size = [64, 8, 64], kind = \"stone\" }]";
                reader.expected(what, value);
                None
            }
        }
    }
    fn when_absent(_: bool) -> Option<Self> {
        Some(Self::default())
    }
    fn describe(shapes: &mut Shapes) -> Shape {
        Vec::<Filled>::describe(shapes)
    }
}

#[cfg(test)]
mod tests;
