//! Reading and changing state by path.
use crate::{Cost, Kind, Map, Reader, Reflect, StateHash, Value, exact};
use agentengine_core::{Fault, Result, closest};

/// Everything at `path`, each with its own path. Keys are joined by `/`. `*` stands for any
/// characters within one key, and may match nothing. The empty path is the whole.
pub fn find(root: &dyn Reflect, path: &str) -> Result<Vec<(String, Value)>> {
    visit(root, path, true, &mut |item| item.to_value())
}

/// Like [`find`], for a path that a stranger has written. Each part that is looked at or read takes one from `left`.
/// `None` if that was not enough. What is not there is no fault, and nobody looks for the name that was meant. `transient`
/// fields are not there: a save has none, so whoever sees them goes on differently after a load. A path past
/// [`is_cheap`](Reflect::is_cheap) is a fault.
pub fn find_within(root: &dyn Reflect, path: &str, left: &mut usize) -> Result<Option<Vec<(String, Value)>>> {
    let mut walk =
        Walk { look: &mut lasting, found: Vec::new(), left: Some(left), is_told: false, any: false, closed: None };
    let done = walk.go(root, &split(path), "", false);
    let (found, closed) = (walk.found, walk.closed);
    if let Some(fault) = closed {
        return Err(fault);
    }
    Ok(if *left == 0 { None } else { Some(done.map_or_else(|_| Vec::new(), |()| found)) })
}

/// Whether a stranger may go down this path: a fault if that is past [`is_cheap`](Reflect::is_cheap). What is not there is
/// no fault.
pub fn is_open(root: &dyn Reflect, path: &str) -> Result<()> {
    fn way(item: &dyn Reflect, keys: &[&str]) -> Result<()> {
        let Some((key, rest)) = keys.split_first() else { return Ok(()) };
        if !item.is_cheap(key) {
            return Err(closed(key));
        }
        let mut open = Ok(());
        item.with_part(key, &mut |part| open = way(part, rest));
        open
    }
    way(root, &split(path))
}
fn closed(key: &str) -> Fault {
    let key = &key[..key.floor_char_boundary(64)];
    Fault::new(format!("`{key}` is not there by itself: the engine would have to make all that is around it"))
        .fix("name the whole, or a part that it has by itself, such as one cell of a map")
}

/// Whether there is something at `path`. Each of its parts takes one from `left`, and one more for each 64 bytes of its
/// text, down to 0. So whoever has a limit knows before it reads or changes a large part.
pub fn weigh(root: &dyn Reflect, path: &str, cost: Cost, left: &mut usize) -> bool {
    down(root, &split(path), &mut |item| count(item, cost, left))
}

/// The same without a limit: how much a program holds of what is at `path`. A long name of its place counts too. 0 if
/// there is nothing.
pub fn held(root: &dyn Reflect, path: &str) -> usize {
    held_within(root, path, usize::MAX)
}
/// The same for whoever does not count further than `most`.
pub fn held_within(root: &dyn Reflect, path: &str, most: usize) -> usize {
    let mut left = most;
    if down(root, &split(path), &mut |item| count(item, Cost::Hold, &mut left)) {
        left = left.saturating_sub(path.rsplit('/').next().map_or(0, str::len) / 64);
    }
    most - left
}

/// Visit what is there without a word if it is not.
fn down(item: &dyn Reflect, keys: &[&str], visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
    let Some((key, rest)) = keys.split_first() else {
        visit(item);
        return true;
    };
    let mut found = false;
    item.with_part(key, &mut |part| found = down(part, rest, visit));
    found
}

/// A value without its `transient` fields.
fn lasting(item: &dyn Reflect) -> Value {
    fn is_whole(item: &dyn Reflect) -> bool {
        let mut whole = true;
        if item.part_kind() != Kind::Leaf {
            item.each_part(&mut |part| {
                whole = whole && (part.saved || !item.is_transient(part.key)) && is_whole(part.item);
            });
        }
        whole
    }
    if is_whole(item) {
        return item.to_value();
    }
    let mut parts = Vec::new();
    item.each_part(&mut |part| {
        if part.saved || !item.is_transient(part.key) {
            parts.push((part.key.to_owned(), lasting(part.item)));
        }
    });
    match item.part_kind() {
        Kind::List => parts.into_iter().map(|(_, value)| value).collect(),
        _ => Value::Object(parts.into_iter().collect::<Map<_, _>>()),
    }
}

fn count(item: &dyn Reflect, cost: Cost, left: &mut usize) {
    *left = left.saturating_sub(1 + item.more_bytes(cost) / 64);
    if *left > 0 && item.part_kind() != Kind::Leaf {
        item.each_part(&mut |part| {
            if *left > 0 {
                *left = left.saturating_sub(part.key.len() / 64);
                count(part.item, cost, left);
            }
        });
    }
}

/// Like [`find`], but only down to `depth`: `{12}` stands for an object with 12 parts.
/// Use it to look around in a large state.
pub fn outline(root: &dyn Reflect, path: &str, depth: usize) -> Result<Vec<(String, Value)>> {
    visit(root, path, true, &mut |item| shallow(item, depth))
}

fn shallow(item: &dyn Reflect, depth: usize) -> Value {
    if item.part_kind() == Kind::Leaf {
        return item.to_value();
    }
    let mut parts = Vec::new();
    item.each_part(&mut |part| {
        parts.push((part.key.to_owned(), if depth == 0 { Value::Null } else { shallow(part.item, depth - 1) }));
    });
    match (item.part_kind(), depth) {
        (Kind::List, 0) => format!("[{}]", parts.len()).into(),
        (_, 0) => format!("{{{}}}", parts.len()).into(),
        (Kind::List, _) => parts.into_iter().map(|(_, value)| value).collect(),
        _ => Value::Object(parts.into_iter().collect::<Map<_, _>>()),
    }
}

/// What somebody has written to compare with the parts at `path`, as the state writes it: for an enum `You` is `you`.
/// `None` if not all of these parts are enums, so that the text counts as it is. `several` says that it is a list.
///
/// A name that no variant has is a fault. The two could never be equal, and nobody should wait for that.
pub fn meant(root: &dyn Reflect, path: &str, text: &str, several: bool) -> Result<Option<String>> {
    let (mut known, mut only) = (Vec::new(), true);
    visit(root, path, true, &mut |item| {
        only &= !item.variants().is_empty();
        known.extend(item.variants());
        Value::Null
    })?;
    known.sort_unstable();
    known.dedup();
    if !only || known.is_empty() {
        return Ok(None);
    }
    let name = |name: &str| {
        let cause = || format!("`{path}` is never `{name}`: it has no such variant");
        exact(&known, name).ok_or_else(|| Fault::new(cause()).fix(closest(name, known.iter().copied())))
    };
    let one = |value: Value| -> Result<Value> {
        Ok(match value {
            Value::String(text) => name(&text)?.into(),
            // With its data.
            Value::Object(map) if map.len() == 1 => {
                let pairs = map.into_iter().map(|(key, data)| Ok((name(&key)?.to_owned(), data)));
                Value::Object(pairs.collect::<Result<_>>()?)
            }
            Value::Null => Value::Null,
            other => name(&other.to_string())?.into(),
        })
    };
    let value = serde_json::from_str(text).unwrap_or_else(|_| Value::from(text));
    Ok(Some(match value {
        Value::Array(all) if several => all.into_iter().map(one).collect::<Result<Value>>()?.to_string(),
        value => match one(value)? {
            Value::String(name) => name,
            other => other.to_string(),
        },
    }))
}

type Look<'a> = &'a mut dyn FnMut(&dyn Reflect) -> Value;

/// `is_told` says whether somebody reads the fault. To look for the name that was meant takes time in a large state.
fn visit(root: &dyn Reflect, path: &str, is_told: bool, look: Look<'_>) -> Result<Vec<(String, Value)>> {
    let mut walk = Walk { look, found: Vec::new(), left: None, is_told, any: false, closed: None };
    walk.go(root, &split(path), "", false)?;
    Ok(walk.found)
}

fn split(path: &str) -> Vec<&str> {
    let path = path.trim_matches('/');
    if path.is_empty() { Vec::new() } else { path.split('/').collect() }
}

/// On the way through a state.
struct Walk<'a> {
    look: Look<'a>,
    found: Vec<(String, Value)>,
    /// So many parts may still be touched, if there is a limit.
    left: Option<&'a mut usize>,
    is_told: bool,
    /// The next part is one of those that a `*` stands for.
    any: bool,
    /// Why it did not go on.
    closed: Option<Fault>,
}

impl Walk<'_> {
    /// Whether there is time for one more part.
    fn spend(&mut self) -> bool {
        self.left.as_mut().is_none_or(|left| {
            **left = left.saturating_sub(1);
            **left > 0
        })
    }

    fn go(&mut self, item: &dyn Reflect, keys: &[&str], at: &str, starred: bool) -> Result<()> {
        let Some((key, rest)) = keys.split_first() else {
            if let Some(left) = &mut self.left {
                count(item, Cost::Show, left);
                if **left == 0 {
                    return Ok(());
                }
            }
            let value = (self.look)(item);
            self.found.push((at.to_owned(), value));
            return Ok(());
        };
        let join = |key: &str| if at.is_empty() { key.to_owned() } else { format!("{at}/{key}") };
        let mut result = Ok(());
        let any = std::mem::take(&mut self.any);
        if self.left.is_some() {
            if item.is_transient(key) {
                return if starred { Ok(()) } else { Err(Fault::new("")) };
            }
            if !item.is_cheap(key) {
                // Nobody has meant this one, and most have no parts at all.
                if any {
                    return Ok(());
                }
                self.closed = Some(closed(key));
                return Err(Fault::new(""));
            }
        }
        if key.contains('*') {
            item.each_part(&mut |part| {
                let is_seen = part.saved || self.left.is_none() || !item.is_transient(part.key);
                if result.is_ok() && self.spend() && is_seen && fits(key, part.key) {
                    self.any = true;
                    result = self.go(part.item, rest, &join(part.key), true);
                }
            });
            return result;
        }
        let here = item.with_part(key, &mut |part| {
            if self.spend() {
                result = self.go(part, rest, &join(key), starred);
            }
        });
        // Not every match of a star has all the parts.
        if here || starred {
            return result;
        }
        if !self.is_told {
            return Err(Fault::new(""));
        }
        let mut keys = Vec::new();
        item.each_part(&mut |part| keys.push(part.key.to_owned()));
        let place = if at.is_empty() { String::new() } else { format!(" in `{at}`") };
        let cause = if keys.is_empty() {
            format!("there is no `{key}`{place}: it has no parts")
        } else {
            format!("there is no `{key}`{place}")
        };
        Err(Fault::new(cause).fix(advice(key, keys.iter().map(String::as_str))))
    }
}

/// Whether `text` fits a pattern in which `*` stands for any characters.
pub fn fits(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = parts.next().and_then(|first| text.strip_prefix(first)) else { return false };
    let mut parts = parts.peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.is_empty()
}

/// Like [`closest`], for a part of a path. `player.health` is how the code of a program writes it.
pub(crate) fn advice<'a>(key: &str, known: impl Iterator<Item = &'a str> + Clone) -> String {
    match key.split_once('.') {
        Some((first, _)) if known.clone().any(|name| name == first) => {
            format!("a path is written with `/`: `{}`", key.replace('.', "/"))
        }
        _ => closest(key, known),
    }
}

/// Change what is at `path`. `text` is JSON or plain text. After a fault everything is as before.
pub fn write(root: &mut dyn Reflect, path: &str, text: &str) -> Result<()> {
    let plain = Value::String(text.to_owned());
    match serde_json::from_str::<Value>(text) {
        // `5` can also be a name.
        Ok(value) => write_value(root, path, &value).or_else(|fault| {
            if value.is_string() { Err(fault) } else { write_value(root, path, &plain).map_err(|_| fault) }
        }),
        Err(_) => write_value(root, path, &plain),
    }
}

/// Like [`write`], with a value.
pub fn write_value(root: &mut dyn Reflect, path: &str, value: &Value) -> Result<()> {
    write_with(root, path, value, Reader::strict())
}

/// Like [`write_value`], with a reader that knows more about the value or takes less.
pub fn write_with(root: &mut dyn Reflect, path: &str, value: &Value, mut reader: Reader) -> Result<()> {
    write_by(root, path, value, &mut reader)
}

/// The same for whoever wants to ask the reader afterwards what was made.
pub fn write_by(root: &mut dyn Reflect, path: &str, value: &Value, reader: &mut Reader) -> Result<()> {
    let keys = split(path);
    if path.contains('*') {
        return Err(Fault::new("only one part can be changed at a time").fix("use a path without `*`"));
    }
    let before = Seen::at(root, path, &keys);
    root.set_at(&keys, value, reader);
    // Many types have changed nothing then, and a type can count its changes.
    if !reader.problems().is_empty() && before != Seen::at(root, path, &keys) {
        if let Some(Seen { saved, transient }) = before {
            root.set_at(&keys, &saved, &mut Reader::tolerant());
            for (keys, value) in transient {
                let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                root.set_at(&keys, &value, &mut Reader::tolerant());
            }
        }
    }
    reader.check()
}

/// A part of the state, to put it back after a mistake.
#[derive(PartialEq)]
struct Seen {
    saved: Value,
    /// What a save leaves out, by its keys.
    transient: Vec<(Vec<String>, Value)>,
}

impl Seen {
    fn at(root: &dyn Reflect, path: &str, keys: &[&str]) -> Option<Self> {
        let mut transient = Vec::new();
        let saved = visit(root, path, false, &mut |item| {
            loose(item, &mut keys.iter().map(|key| (*key).to_owned()).collect(), &mut transient);
            item.to_save()
        });
        Some(Self { saved: saved.ok()?.pop()?.1, transient })
    }
}

/// All parts that are not saved, by their keys.
fn loose(item: &dyn Reflect, at: &mut Vec<String>, found: &mut Vec<(Vec<String>, Value)>) {
    if item.part_kind() == Kind::Leaf {
        return;
    }
    item.each_part(&mut |part| {
        at.push(part.key.to_owned());
        if part.saved {
            loose(part.item, at, found);
        } else {
            found.push((at.clone(), part.item.to_value()));
        }
        at.pop();
    });
}

/// The hash of a whole state.
pub fn state_hash(root: &dyn Reflect) -> u64 {
    let mut hash = StateHash::new();
    root.hash_state(&mut hash);
    hash.finish()
}

/// Which one of its variants an enum is at the moment, by its name as in JSON. `None` for what is no enum.
pub fn variant(item: &dyn Reflect) -> Option<String> {
    if item.variants().is_empty() {
        return None;
    }
    if item.part_kind() == Kind::Leaf {
        return match item.to_value() {
            Value::String(name) => Some(name),
            _ => None,
        };
    }
    let mut name = None;
    item.each_part(&mut |part| {
        name.get_or_insert_with(|| part.key.to_owned());
    });
    name
}
