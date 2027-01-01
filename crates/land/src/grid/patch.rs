//! What somebody else lacks of the same blocks, as bytes: for a room, where each player has a copy of the ground.
use super::cells::{ALL, Cell, Cells, Chunk, Code, LAST, Named, SIDE};
use agentengine_core::{Fault, Result};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A list of changes that takes more bytes than this is sent as the whole chunk, which packs well.
const LONG: usize = 768;
const RUNS: u8 = 0;
const SMALL: u8 = 1;
const LARGE: u8 = 2;

/// Bytes of names that a [`Heard`] takes in all. Nobody else can fill the memory with them.
const TEXT: usize = 1 << 20;

/// What one other copy has, as far as it was told. It shares the chunks of the blocks that it was made from.
#[derive(Clone, Default)]
pub struct Told {
    /// Nothing for a chunk of which it is not known what the other has.
    chunks: BTreeMap<Cell, Option<Arc<Chunk>>>,
    names: Vec<Named>,
    /// The numbers of the names that the other knows, from 1.
    numbers: BTreeMap<String, u32>,
    /// What these take in the memory of the other.
    size: usize,
}

impl Told {
    /// The other has just these.
    pub fn of(cells: &Cells) -> Self {
        let chunks = cells.chunks().iter().map(|(place, chunk)| (*place, Some(chunk.clone()))).collect();
        Self { chunks, names: cells.named().to_vec(), numbers: BTreeMap::new(), size: 0 }
    }

    /// What the names take that the other has, as its [`Heard::bytes`].
    pub fn bytes(&self) -> usize {
        self.size
    }
    /// The other forgets its [`Heard`] before the next [`write`](Self::write). So names do not add up for ever.
    pub fn forget_names(&mut self) {
        self.numbers.clear();
        self.size = 0;
    }

    /// The places of the chunks that differ. Quick where nobody has changed anything.
    pub fn lacks(&mut self, now: &Cells) -> Vec<Cell> {
        if !now.named().starts_with(&self.names) {
            // The names have other numbers now. Compare each chunk by what it means.
            for (place, own) in &mut self.chunks {
                let same = own.as_ref().is_some_and(|own| {
                    now.chunks().get(place).is_some_and(|new| own.hash(&self.names) == new.hash(now.named()))
                });
                *own = now.chunks().get(place).filter(|_| same).cloned();
            }
        }
        if self.names.len() != now.named().len() || !now.named().starts_with(&self.names) {
            self.names = now.named().to_vec();
        }
        let mut lacking = Vec::new();
        let (mut theirs, mut ours) = (self.chunks.iter_mut().peekable(), now.chunks().iter().peekable());
        loop {
            let (a, b) = (theirs.peek().map(|(place, _)| **place), ours.peek().map(|(place, _)| **place));
            let Some(place) = a.into_iter().chain(b).min() else { return lacking };
            let own = theirs.next_if(|(at, _)| **at == place).map(|(_, own)| own);
            let new = ours.next_if(|(at, _)| **at == place).map(|(_, new)| new);
            if let (Some(Some(own)), Some(new)) = (own, new) {
                if Arc::ptr_eq(own, new) {
                    continue;
                }
                if own.hash(&self.names) == new.hash(&self.names) && own.cells == new.cells {
                    *own = new.clone();
                    continue;
                }
            }
            lacking.push(place);
        }
    }

    /// Write what the other lacks of one chunk from [`lacks`](Self::lacks). Afterwards it has it.
    pub fn write(&mut self, now: &Cells, place: Cell, out: &mut Vec<u8>) {
        let (empty, new) = (Chunk::empty(), now.chunks().get(&place));
        let old = match self.chunks.get(&place) {
            Some(Some(old)) => Some(&**old),
            Some(None) => None,
            None => Some(&empty),
        };
        let cells = &new.map_or(&empty, |new| &**new).cells;
        place.iter().for_each(|n| number(out, zigzag(*n)));
        let (mut runs, mut used) = (Vec::new(), Vec::<Code>::new());
        let mut at = 0;
        while let Some(old) = old
            && at < ALL
        {
            let code = cells[at];
            let end = (at..ALL).find(|i| cells[*i] != code || old.cells[*i] == code).unwrap_or(ALL);
            if end > at {
                runs.push((at, end - at, code));
            }
            at = end.max(at + 1);
        }
        // Three bytes at least for each.
        let is_whole = old.is_none() || runs.len() * 3 > LONG;
        let mut use_code = |code: Code| {
            if code != 0 && !used.contains(&code) {
                used.push(code);
            }
        };
        if is_whole {
            cells.chunk_by(|a, b| a == b).for_each(|run| use_code(run[0]));
        } else {
            runs.iter().for_each(|(.., code)| use_code(*code));
        }
        let name = |code: Code| now.name(code).unwrap_or_default();
        let fresh: Vec<&str> = used.iter().map(|code| name(*code)).filter(|n| !self.numbers.contains_key(*n)).collect();
        number(out, fresh.len() as u32);
        for name in fresh {
            number(out, name.len() as u32);
            out.extend(name.as_bytes());
            self.size += name.len() + size_of::<String>();
            self.numbers.insert(name.to_owned(), self.numbers.len() as u32 + 1);
        }
        let numbers = &self.numbers;
        let told = |code: Code| numbers.get(name(code)).copied().unwrap_or(0);
        if is_whole {
            out.push(if used.len() < 256 { SMALL } else { LARGE });
            number(out, used.len() as u32);
            used.iter().for_each(|code| number(out, told(*code)));
            let mut last = (0, 0);
            for &code in cells {
                if code != last.0 {
                    last = (code, used.iter().position(|own| *own == code).map_or(0, |at| at + 1));
                }
                if used.len() < 256 { out.push(last.1 as u8) } else { out.extend((last.1 as u16).to_le_bytes()) }
            }
        } else {
            out.push(RUNS);
            number(out, runs.len() as u32);
            let mut end = 0;
            for (at, long, code) in runs {
                number(out, (at - end) as u32);
                number(out, long as u32);
                number(out, told(code));
                end = at + long;
            }
        }
        match new {
            Some(new) => drop(self.chunks.insert(place, Some(new.clone()))),
            None => drop(self.chunks.remove(&place)),
        }
    }
}

/// The names that a [`Told`] on the other side has given so far.
#[derive(Clone, Debug, Default)]
pub struct Heard {
    names: Vec<String>,
    /// What they take in the memory.
    size: usize,
}

impl Heard {
    /// What its names take in the memory.
    pub fn bytes(&self) -> usize {
        self.size
    }
    /// Read one chunk of [`Told::write`]. Answers with its place. Nothing changes after a mistake.
    pub fn read(&mut self, cells: &mut Cells, bytes: &mut &[u8]) -> Result<Cell> {
        let mut place = [0; 3];
        for n in &mut place {
            let word = take_number(bytes)?;
            *n = (word >> 1) as i32 ^ -((word & 1) as i32);
            if !(i32::MIN / SIDE..=i32::MAX / SIDE).contains(n) {
                return Err(wrong());
            }
        }
        let (known, mut size) = (self.names.len(), self.size);
        let mut fresh = Vec::new();
        for _ in 0..below(take_number(bytes)?, ALL + 1)? {
            let long = below(take_number(bytes)?, ALL * 8)?;
            let name = std::str::from_utf8(take(bytes, long)?).map_err(|_| wrong())?;
            size += long + size_of::<String>();
            if name.is_empty() || known + fresh.len() >= LAST || size > TEXT {
                return Err(wrong());
            }
            fresh.push(name.to_owned());
        }
        let name = |names: &[String], number: u32| -> Result<Option<String>> {
            let Some(at) = (number as usize).checked_sub(1) else { return Ok(None) };
            let name = names.get(at).or_else(|| fresh.get(at.checked_sub(names.len())?));
            name.cloned().map(Some).ok_or_else(wrong)
        };
        let how = take(bytes, 1)?[0];
        let mut runs = Vec::new();
        let mut whole = None;
        if how == RUNS {
            let mut end = 0;
            for _ in 0..below(take_number(bytes)?, ALL + 1)? {
                let at = end + below(take_number(bytes)?, ALL)?;
                let long = below(take_number(bytes)?, ALL + 1)?;
                if long == 0 || at + long > ALL {
                    return Err(wrong());
                }
                runs.push((at, long, name(&self.names, take_number(bytes)?)?));
                end = at + long;
            }
        } else {
            let count = below(take_number(bytes)?, ALL + 1)?;
            let mut used = vec![None];
            for _ in 0..count {
                used.push(name(&self.names, take_number(bytes)?)?);
            }
            let places: Vec<usize> = match how {
                SMALL => take(bytes, ALL)?.iter().map(|at| usize::from(*at)).collect(),
                LARGE => {
                    take(bytes, ALL * 2)?.as_chunks().0.iter().map(|two| u16::from_le_bytes(*two).into()).collect()
                }
                _ => return Err(wrong()),
            };
            if places.iter().any(|at| *at > count) {
                return Err(wrong());
            }
            whole = Some((used, places));
        }
        self.names.extend(fresh);
        self.size = size;
        cells.have_room_for(ALL);
        cells.change_chunk(place, |chunk, code| match whole {
            Some((used, places)) => {
                let used: Vec<Code> = used.iter().map(|name| name.as_deref().map_or(0, &mut *code)).collect();
                chunk.cells.iter_mut().zip(places).for_each(|(cell, at)| *cell = used[at]);
            }
            None => {
                for (at, long, name) in &runs {
                    chunk.cells[*at..at + long].fill(name.as_deref().map_or(0, &mut *code));
                }
            }
        });
        Ok(place)
    }
}

impl Cells {
    /// The cells that are others than before, with what is in them now. Quick where both share their chunks.
    pub fn changes_since(&self, before: &Self) -> Vec<(Cell, Option<String>)> {
        let mut all = Vec::new();
        for place in Told::of(before).lacks(self) {
            let from = super::cells::corner(place);
            for within in super::cells::within() {
                let cell = [0, 1, 2].map(|i| from[i] + within[i]);
                let now = self.get(cell);
                if now != before.get(cell) {
                    all.push((cell, now.map(str::to_owned)));
                }
            }
        }
        all
    }
}

fn wrong() -> Fault {
    Fault::new("a patch of blocks makes no sense").fix("use the same engine on both sides")
}
fn below(number: u32, most: usize) -> Result<usize> {
    let number = number as usize;
    if number < most { Ok(number) } else { Err(wrong()) }
}
fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
    let (head, rest) = bytes.split_at_checked(count).ok_or_else(wrong)?;
    *bytes = rest;
    Ok(head)
}
fn zigzag(n: i32) -> u32 {
    (n << 1 ^ n >> 31) as u32
}
/// Seven bits in each byte, and the highest says that there are more.
fn number(out: &mut Vec<u8>, mut n: u32) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn take_number(bytes: &mut &[u8]) -> Result<u32> {
    let mut n = 0u32;
    for shift in (0..32).step_by(7) {
        let byte = take(bytes, 1)?[0];
        if shift == 28 && byte > 15 {
            return Err(wrong());
        }
        n |= u32::from(byte & 127) << shift;
        if byte < 128 {
            return Ok(n);
        }
    }
    Err(wrong())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_core::Vec3;
    use agentengine_reflect::state_hash;

    struct Random(u64);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (self.0 >> 33) as usize % n
        }
    }

    fn send(told: &mut Told, heard: &mut Heard, from: &Cells, to: &mut Cells) -> usize {
        let mut bytes = Vec::new();
        let places = told.lacks(from);
        places.iter().for_each(|place| told.write(from, *place, &mut bytes));
        let mut rest = &bytes[..];
        for place in places {
            assert_eq!(heard.read(to, &mut rest).unwrap(), place);
        }
        assert!(rest.is_empty() && told.lacks(from).is_empty());
        assert!(told.bytes() == heard.bytes());
        bytes.len()
    }

    #[test]
    fn a_copy_follows_whatever_happens() {
        let mut ours = Cells::default();
        ours.fill([-20, -20, -20], [40, 20, 40], "stone");
        let mut theirs = ours.clone();
        let (mut told, mut heard) = (Told::of(&ours), Heard::default());
        let mut random = Random(3);
        assert_eq!(send(&mut told, &mut heard, &ours, &mut theirs), 0);
        ours.clear([3, -1, 2]);
        let one = send(&mut told, &mut heard, &ours, &mut theirs);
        assert!(one <= 10, "{one} bytes for a block");
        for turn in 0..200 {
            let at = [0; 3].map(|_| random.below(60) as f32 - 30.);
            match turn % 4 {
                0 => drop(ours.clear_ball(Vec3::from(at), 6.)),
                1 => ours.fill(at.map(|n| n as i32), [3, 9, 2], ["gold", "earth", "planks"][turn / 4 % 3]),
                2 => (0..50).for_each(|n| ours.set([n % 7 * 2, n % 5, n], &format!("kind{}", n * turn as i32 % 31))),
                _ => drop(ours.clear(at.map(|n| n as i32))),
            }
            if turn % 50 == 49 {
                // As after 65,535 kinds.
                ours.forget();
                told.forget_names();
                heard = Heard::default();
            }
            send(&mut told, &mut heard, &ours, &mut theirs);
            assert!(ours == theirs, "turn {turn}");
        }
        assert_eq!(state_hash(&ours), state_hash(&theirs));
        ours = Cells::default();
        send(&mut told, &mut heard, &ours, &mut theirs);
        assert!(theirs.is_empty());
    }

    #[test]
    fn a_chunk_of_a_thousand_kinds_goes_whole() {
        let mut ours = Cells::default();
        (0..4096).for_each(|n| ours.set([n % 16, n / 256, n / 16 % 16], &format!("k{}", n % 1000)));
        let (mut told, mut heard, mut theirs) = (Told::default(), Heard::default(), Cells::default());
        send(&mut told, &mut heard, &ours, &mut theirs);
        assert!(ours == theirs);
    }

    #[test]
    fn what_makes_no_sense_changes_nothing() {
        let mut ours = Cells::default();
        ours.fill([0; 3], [9, 3, 9], "stone");
        ours.set([1, 2, 3], "gold");
        let mut bytes = Vec::new();
        Told::default().write(&ours, [0; 3], &mut bytes);
        for cut in 0..bytes.len() {
            let (mut cells, mut heard) = (Cells::default(), Heard::default());
            assert!(heard.read(&mut cells, &mut &bytes[..cut]).is_err());
            assert!(cells.is_empty() && heard.names.is_empty());
        }
        let mut random = Random(1);
        for _ in 0..20_000 {
            let mut other = bytes.clone();
            let at = random.below(other.len());
            other[at] = random.below(256) as u8;
            let _ = Heard::default().read(&mut Cells::default(), &mut &other[..]);
        }
    }

    #[test]
    fn it_tells_which_cells_are_others() {
        let mut before = Cells::default();
        before.fill([0; 3], [40, 3, 40], "stone");
        let mut now = before.clone();
        assert!(now.changes_since(&before).is_empty());
        now.clear([33, 1, 2]);
        now.set([5, 7, 5], "gold");
        assert_eq!(now.changes_since(&before), [([5, 7, 5], Some("gold".into())), ([33, 1, 2], None)]);
    }
}
