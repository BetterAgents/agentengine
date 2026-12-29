//! What a mod sees of the state: the values at the paths that it may read.
use super::rights::world_at;
use crate::any::AnyGame;
use agentengine_core::{Fault, Result};
use agentengine_mods::pack::MAX_READS;
use agentengine_reflect::{Map, Reflect, Value, find_within, fits};
use agentengine_world::World;

/// So many bytes of values at most. More would not reach the mod in one piece.
const LARGEST: usize = 1 << 20;

/// Where the world of a game is. A game can have it in another place later, or not at all for a while.
#[derive(Default)]
pub(super) struct Place(Option<Vec<String>>);

impl Place {
    pub fn follow(&mut self, game: &dyn AnyGame) {
        let is_there = self.0.as_deref().is_some_and(|keys| at(game, keys, &mut |_| ()));
        if !is_there {
            self.0 = world_at(game);
        }
    }
    pub fn keys(&self) -> Option<&[String]> {
        self.0.as_deref()
    }
}

/// Whether the world is there.
fn at(item: &dyn Reflect, keys: &[String], visit: &mut dyn FnMut(&World)) -> bool {
    let Some((key, rest)) = keys.split_first() else {
        let world = item.as_any().and_then(|any| any.downcast_ref());
        return world.map(visit).is_some();
    };
    let mut found = false;
    item.with_part(key, &mut |part| found = at(part, rest, visit));
    found
}

#[derive(Default)]
struct Found {
    all: Map<String, Value>,
    size: usize,
    /// So many parts of the state may still be looked at.
    left: usize,
}

impl Found {
    fn add(&mut self, path: String, value: Value) {
        self.size += path.len() + size(&value);
        self.all.insert(path, value);
    }
    fn is_full(&self) -> bool {
        self.left == 0 || self.all.len() > MAX_READS || self.size > LARGEST
    }
    /// What is at this path below `item`. What a right names can be away for a while, such as an entity.
    fn look(&mut self, item: &dyn Reflect, path: &str, before: &str) {
        for (path, value) in find_within(item, path, &mut self.left).unwrap_or_default() {
            self.add(format!("{before}{path}"), value);
        }
    }
}

/// About as many bytes as the value has on its way to the mod.
pub(super) fn size(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 1,
        Value::Number(_) => 9,
        Value::String(text) => 2 + text.len(),
        Value::Array(items) => 2 + items.iter().map(size).sum::<usize>(),
        Value::Object(map) => 2 + map.iter().map(|(key, value)| 2 + key.len() + size(value)).sum::<usize>(),
    }
}

/// Everything at these paths that is there now, each by its own path. It ends after `most` parts of the state.
pub(super) fn gather(paths: &[String], place: &Place, game: &dyn AnyGame, most: usize) -> Result<Map<String, Value>> {
    let mut found = Found { left: most, ..Found::default() };
    for path in paths {
        if !of_components(path, place, game, &mut found) {
            found.look(game, path, "");
        }
        if found.is_full() {
            let fix = "narrow `reads` in its mod.toml, or read what the game has counted already";
            let cause = if found.left == 0 {
                format!("what it reads is among more than {most} parts of the state")
            } else {
                format!("it reads more than {MAX_READS} values or 1 MB in a tick")
            };
            return Err(Fault::new(cause).fix(fix));
        }
    }
    Ok(found.all)
}

/// The same for a component of many entities. This way costs nothing for those that do not have it.
fn of_components(path: &str, place: &Place, game: &dyn AnyGame, found: &mut Found) -> bool {
    let Some(world) = place.keys() else { return false };
    let mut keys = path.splitn(world.len() + 3, '/');
    if !world.iter().all(|own| keys.next() == Some(own.as_str())) {
        return false;
    }
    let (Some(entity), Some(name), rest) = (keys.next(), keys.next(), keys.next()) else { return false };
    if !entity.contains('*') || name.contains('*') || ["id", "parent"].contains(&name) {
        return false;
    }
    let before = world.join("/");
    at(game, world, &mut |world| {
        world.each_named(name, &mut |one, item| {
            if found.is_full() {
                return;
            }
            found.left -= 1;
            let label = world.label(one);
            if !fits(entity, &label) {
                return;
            }
            let path = format!("{before}/{label}/{name}");
            match rest {
                None => found.look(item, "", &path),
                Some(rest) => found.look(item, rest, &format!("{path}/")),
            }
        });
    })
}
