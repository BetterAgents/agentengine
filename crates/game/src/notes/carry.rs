//! A kept state holds the values of its time, also of a file that was repaired since. So whoever goes back there would
//! try the old ones again.
//!
//! What a game has at its very start comes from files and code alone. Where that start is different now, and the kept
//! state still has the old value, the new one goes in. What play has changed stays as it was.
//!
//! Things are known by their names, because their numbers can be others in each start. None is made or taken away here:
//! each place of a world must be accounted for, and only a new game can do that. And no number is written that means
//! something else there, for nobody can tell the number of a thing from a text of the game that looks like one.
use agentengine_reflect::serde_json::Map;
use agentengine_reflect::{Key as _, Value};
use agentengine_world::Entity;
use std::collections::{BTreeMap, BTreeSet};

/// What became of each difference of the two starts, as `wolf/walker/speed: 7.5 is 4 now`.
#[derive(Debug, Default, PartialEq)]
pub struct Carried {
    pub taken: Vec<String>,
    /// Play had changed it, or it can only come with a new game.
    pub left: Vec<String>,
    /// Why nobody can tell what was repaired, if that is so.
    pub unknown: Option<String>,
}

/// `old` is the start of then, `new` that of now, and all three are what a game saves as its `state`. A saved map has
/// only the numbers of its things, and `same_map` says that they still mean the same.
pub fn carry(old: &Value, new: &Value, state: &mut Value, same_map: bool) -> Carried {
    let mut told = Carried::default();
    if old == new {
        return told;
    }
    let mut worlds = Vec::new();
    numbers(old, new, state, &mut worlds);
    let gone = gone([old, new, state], same_map);
    Course { all: &worlds, here: &worlds, same_map, gone: gone.as_ref() }.both(old, new, state, "", &mut told);
    told
}

fn is_number(text: &str) -> bool {
    Entity::parse(text).is_some()
}

/// The entities of a saved world, or `None` if this is no world.
fn entities(world: &Value) -> Option<&Vec<Value>> {
    let all = world["entities"].as_array()?;
    let is_thing = |one: &Value| one["id"].as_str().is_some_and(is_number) && one["with"].is_object();
    (world["free"].is_array() && all.iter().all(is_thing)).then_some(all)
}

/// A map saves what is different from its files.
fn is_map(value: &Value) -> bool {
    value["map"].is_string() && ["hash", "present", "changes", "world"].iter().all(|key| !value[key].is_null())
}

/// A saved map names none of the things in its files. This is which of their numbers mean nothing in the state, or `None`
/// if nobody knows what any of them means.
fn gone([old, new, state]: [&Value; 3], same_map: bool) -> Option<BTreeSet<String>> {
    if [old, new, state].into_iter().any(is_map) {
        let is_same =
            same_map && ["map", "layout"].iter().all(|key| old[*key] == new[*key] && old[*key] == state[*key]);
        let all = state["removed"].as_array().into_iter().flatten();
        return is_same.then(|| all.filter_map(|id| id.as_str().map(str::to_owned)).collect());
    }
    let mut all = BTreeSet::new();
    let keys: BTreeSet<&String> =
        [old, new, state].iter().filter_map(|one| one.as_object()).flat_map(Map::keys).collect();
    for key in keys {
        all.extend(gone([&old[key], &new[key], &state[key]], same_map)?);
    }
    Some(all)
}

/// What the numbers of one world mean in the three states.
struct Numbers {
    /// Which world of the old start it is.
    of: *const Value,
    names: [BTreeMap<String, String>; 3],
    /// Those without a name that are not what they were.
    others: BTreeSet<String>,
    /// All that one of the two starts has, and what it ends with.
    known: BTreeSet<String>,
    /// All that the state has.
    there: BTreeSet<String>,
}
const OLD: usize = 0;
const NEW: usize = 1;
const STATE: usize = 2;

impl Numbers {
    fn of(world: &Value, three: [&[Value]; 3]) -> Self {
        let id = |one: &Value| one["id"].as_str().unwrap_or_default().to_owned();
        let name = |one: &Value| one["name"].as_str().filter(|name| !name.is_empty()).map(str::to_owned);
        let names = three.map(|all| all.iter().filter_map(|one| Some((id(one), name(one)?))).collect());
        let nameless = |all: &[Value]| -> BTreeMap<String, Value> {
            all.iter().filter(|one| name(one).is_none()).map(|one| (id(one), one["with"].clone())).collect()
        };
        let (was, is) = (nameless(three[OLD]), nameless(three[NEW]));
        let others = was.keys().chain(is.keys()).filter(|id| was.get(*id) != is.get(*id)).cloned().collect();
        let known = three[OLD].iter().chain(three[NEW]).map(id).collect();
        Self { of: world, names, others, known, there: three[STATE].iter().map(id).collect() }
    }
    /// Whether `old` of the old start is the thing `other` of the state with this number.
    fn same(&self, old: &str, other: &str, which: usize) -> bool {
        match (self.names[OLD].get(old), self.names[which].get(other)) {
            (Some(old), Some(other)) => old == other,
            (None, None) => old == other && (which == STATE || !self.others.contains(old)),
            // Play can have ended what it was, and the number still means that.
            _ => old == other && which == STATE,
        }
    }
    /// It means the same everywhere, so it can be written as it is.
    fn is_steady(&self, id: &str) -> bool {
        let [old, new, state] = self.names.each_ref().map(|names| names.get(id));
        let is_there = !self.known.contains(id) || self.there.contains(id);
        old == new && new == state && !self.others.contains(id) && is_there
    }
}

/// Of all worlds that the three have at the same place.
fn numbers(old: &Value, new: &Value, state: &Value, all: &mut Vec<Numbers>) {
    if let (Some(was), Some(is), Some(has)) = (entities(old), entities(new), entities(state)) {
        all.push(Numbers::of(old, [was, is, has]));
    } else if let (Value::Object(was), Value::Object(is), Value::Object(has)) = (old, new, state) {
        for (key, was) in was {
            if let (Some(is), Some(has)) = (is.get(key), has.get(key)) {
                numbers(was, is, has, all);
            }
        }
    }
}

/// On the way through the three states.
#[derive(Clone, Copy)]
struct Course<'a> {
    all: &'a [Numbers],
    /// The world around, or all of them outside of any.
    here: &'a [Numbers],
    same_map: bool,
    /// As [`gone`] tells it.
    gone: Option<&'a BTreeSet<String>>,
}

impl Course<'_> {
    fn same_text(&self, old: &str, other: &str, which: usize) -> bool {
        if is_number(old) && is_number(other) && !self.here.is_empty() {
            self.here.iter().all(|world| world.same(old, other, which))
        } else {
            old == other
        }
    }
    /// Whether the value of the old start means the same as that of another state.
    fn same(&self, old: &Value, other: &Value, which: usize) -> bool {
        match (old, other) {
            (Value::String(old), Value::String(other)) => self.same_text(old, other, which),
            (Value::Array(old), Value::Array(other)) => {
                old.len() == other.len() && old.iter().zip(other).all(|(old, other)| self.same(old, other, which))
            }
            (Value::Object(old), Value::Object(other)) => {
                old.len() == other.len()
                    && old.iter().all(|(key, old)| {
                        self.key(key, other, which).is_some_and(|key| self.same(old, &other[&key], which))
                    })
            }
            _ => old == other,
        }
    }
    /// The same key in a table of another state.
    fn key(&self, old: &str, other: &Fields, which: usize) -> Option<String> {
        if !is_number(old) || self.here.is_empty() {
            return other.contains_key(old).then(|| old.to_owned());
        }
        other.keys().find(|key| self.same_text(old, key, which)).cloned()
    }
    fn is_steady_text(&self, text: &str) -> bool {
        !is_number(text)
            || self.gone.is_some_and(|gone| !gone.contains(text)) && self.all.iter().all(|world| world.is_steady(text))
    }
    fn is_steady(&self, value: &Value) -> bool {
        match value {
            Value::String(text) => self.is_steady_text(text),
            Value::Object(all) => all.iter().all(|(key, value)| self.is_steady_text(key) && self.is_steady(value)),
            Value::Array(all) => all.iter().all(|value| self.is_steady(value)),
            _ => true,
        }
    }

    /// A table by the numbers of things, if it is one. Where they mean something else, it goes as a whole or not at all: the
    /// game can also have texts that look like them, and the value of one would get to another.
    fn has_steady_keys(&self, all: &Fields) -> bool {
        all.keys().all(|key| self.is_steady_text(key))
    }

    fn both(&self, old: &Value, new: &Value, state: &mut Value, at: &str, told: &mut Carried) {
        if let (Some(was), Some(is), Some(_)) = (entities(old), entities(new), entities(state)) {
            let here = self.all.iter().position(|world| std::ptr::eq(world.of, old));
            let here = here.map_or(self.here, |at| &self.all[at..=at]);
            // What else a world has is which numbers are free, and that is right for what is in it.
            return Course { here, ..*self }.worlds(was, is, state, told);
        }
        if is_map(old) && is_map(new) && is_map(state) {
            return self.map(old, new, state, at, told);
        }
        if self.same(old, new, NEW) {
            return;
        }
        if let (Value::Object(was), Value::Object(is), Value::Object(has)) = (old, new, &mut *state)
            && [was, is, has].into_iter().all(|all| self.has_steady_keys(all))
        {
            return self.fields(was, is, has, at, &[], told);
        }
        let is_steady = self.is_steady(new);
        if state == new && is_steady {
            return;
        }
        if !self.same(old, state, STATE) {
            told.left.push(format!("{at}: {} is {} now, and {} there", short(old), short(new), short(state)));
        } else if is_steady {
            told.taken.push(format!("{at}: {} is {} now", short(old), short(new)));
            *state = new.clone();
        } else {
            told.left.push(format!(
                "{at}: {} is {} now, which is not there",
                self.spoken(old, OLD),
                self.spoken(new, NEW)
            ));
        }
    }

    /// Nothing in it says which thing has which number, and it refuses to load with other files than its own.
    fn map(&self, old: &Value, new: &Value, state: &mut Value, at: &str, told: &mut Carried) {
        let name = state["map"].as_str().unwrap_or_default().to_owned();
        let is_same = |key: &str| old[key] == new[key] && old[key] == state[key];
        if !self.same_map || !is_same("map") || !is_same("layout") {
            return told.left.push(format!("map {name}: it has other things now, so nobody knows which is which"));
        }
        if let (Value::Object(was), Value::Object(is), Value::Object(has)) = (old, new, &mut *state) {
            self.fields(was, is, has, at, &["hash"], told);
        }
        if old["hash"] != new["hash"] {
            told.taken.push(format!("map {name}: it has what its files say now, but for what play has changed"));
            state["hash"] = new["hash"].clone();
        }
    }

    fn fields(&self, was: &Fields, is: &Fields, has: &mut Fields, at: &str, skips: &[&str], told: &mut Carried) {
        let is_ours = |key: &String| !skips.contains(&key.as_str());
        for (key, was) in was.iter().filter(|(key, _)| is_ours(key)) {
            let at = join(at, key);
            match (is.get(key), has.get_mut(key)) {
                (Some(is), Some(state)) => self.both(was, is, state, &at, told),
                (Some(is), None) if !self.same(was, is, NEW) => told.left.push(format!("{at}: it was gone there")),
                (None, Some(state)) if self.same(was, state, STATE) => {
                    told.taken.push(format!("{at}: it is gone now"));
                    has.remove(key);
                }
                (None, Some(state)) => told.left.push(format!("{at}: it is gone now, and {} there", short(state))),
                _ => {}
            }
        }
        for (key, is) in is.iter().filter(|(key, _)| is_ours(key) && !was.contains_key(*key)) {
            let at = join(at, key);
            match has.get(key) {
                _ if !self.is_steady(is) => {
                    told.left.push(format!("{at}: {} is new, and not all of it is there", self.spoken(is, NEW)));
                }
                None => {
                    told.taken.push(format!("{at}: {} is new", short(is)));
                    has.insert(key.clone(), is.clone());
                }
                Some(has) if has != is => {
                    told.left.push(format!("{at}: {} is new, and {} there", short(is), short(has)))
                }
                Some(_) => {}
            }
        }
    }

    fn worlds(&self, was: &[Value], is: &[Value], state: &mut Value, told: &mut Carried) {
        fn named(all: &[Value]) -> BTreeMap<&str, &Fields> {
            let all = all.iter().filter_map(|one| Some((one["name"].as_str()?, one.as_object()?)));
            all.filter(|(name, _)| !name.is_empty()).collect()
        }
        let all = state["entities"].as_array_mut().into_iter().flatten();
        let mut has: BTreeMap<String, &mut Fields> =
            all.filter_map(|one| Some((one["name"].as_str()?.to_owned(), one.as_object_mut()?))).collect();
        let (then, now) = (named(was), named(is));
        for (name, is) in &now {
            match (then.get(name), has.get_mut(*name)) {
                // The stamp says from which file it came, and a name is how it was found.
                (Some(was), Some(has)) => self.fields(was, is, has, name, &["id", "name", "source_stamp"], told),
                (Some(was), None) if !self.same(&was["with"], &is["with"], NEW) => {
                    told.left.push(format!("{name}: it was gone there"));
                }
                (None, None) => told.left.push(format!("{name}: it is new, and comes with a new game")),
                (None, Some(_)) => told.left.push(format!("{name}: it is new, and play has another one of this name")),
                _ => {}
            }
        }
        for name in then.keys().filter(|name| !now.contains_key(*name) && has.contains_key(**name)) {
            told.left.push(format!("{name}: a new game does not have it any more"));
        }
        let nameless = |all: &[Value]| {
            let all = all.iter().filter(|one| one["name"].as_str().is_none_or(str::is_empty));
            let mut all: Vec<String> = all.map(|one| one["with"].to_string()).collect();
            all.sort();
            all
        };
        if nameless(was) != nameless(is) {
            told.left.push("things without a name are different, and nobody knows which is which".into());
        }
    }

    /// With the names of things in place of their numbers, which are others in each start.
    fn spoken(&self, value: &Value, which: usize) -> String {
        fn say(course: &Course<'_>, value: &mut Value, which: usize) {
            let name = |id: &str| course.here.iter().find_map(|world| world.names[which].get(id)).cloned();
            match value {
                Value::String(text) => *text = name(text).unwrap_or_else(|| std::mem::take(text)),
                Value::Array(all) => all.iter_mut().for_each(|value| say(course, value, which)),
                Value::Object(all) => {
                    let all_of = std::mem::take(all).into_iter().map(|(key, mut value)| {
                        say(course, &mut value, which);
                        (name(&key).unwrap_or(key), value)
                    });
                    *all = all_of.collect();
                }
                _ => {}
            }
        }
        let mut value = value.clone();
        say(self, &mut value, which);
        short(&value)
    }
}

type Fields = Map<String, Value>;

fn join(at: &str, key: &str) -> String {
    // As `state` and `tune` name it: `wolf/walker/speed`, wherever the world is.
    match (at, key) {
        ("", key) => key.to_owned(),
        (at, "with") => at.to_owned(),
        _ => format!("{at}/{key}"),
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(60) {
        Some((end, _)) => format!("{}..", &text[..end]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::json;

    fn world(all: &[(&str, &str, Value)]) -> Value {
        let all = all.iter().map(|(id, name, with)| json!({"id": id, "name": name, "with": with}));
        json!({"world": {"entities": all.collect::<Vec<_>>(), "free": []}, "lives": 3})
    }

    #[test]
    fn what_was_repaired_goes_in_and_what_was_played_stays() {
        let wolf = |speed: f64, bite: i32| json!({"walker": {"speed": speed, "goal": "2v0"}, "beast": {"bite": bite}});
        let old = world(&[("1v0", "wolf", wolf(9., 4)), ("2v0", "hero", json!({"at": [0, 0]}))]);
        // A new thing stands first, so that all others have another number.
        let mut new = world(&[
            ("1v0", "hedge", json!({"solid": {}})),
            ("2v0", "wolf", json!({"walker": {"speed": 6., "goal": "3v0"}, "beast": {"bite": 2}, "sound": "growl"})),
            ("3v0", "hero", json!({"at": [5, 0]})),
        ]);
        new["lives"] = 5.into();
        let mut state = world(&[("2v0", "hero", json!({"at": [7, 1]})), ("1v0", "wolf", wolf(9., 3))]);
        state["lives"] = 1.into();
        let told = carry(&old, &new, &mut state, false);
        let wolf = &state["world"]["entities"][1]["with"];
        assert_eq!(*wolf, json!({"walker": {"speed": 6., "goal": "2v0"}, "beast": {"bite": 3}, "sound": "growl"}));
        assert_eq!(state["world"]["entities"][0]["with"]["at"], json!([7, 1]));
        assert_eq!(told.taken, ["wolf/walker/speed: 9.0 is 6.0 now", "wolf/sound: \"growl\" is new"]);
        let left = told.left.join("\n");
        assert!(told.left.len() == 4 && left.contains("hedge: it is new") && left.contains("lives: 3 is 5"), "{left}");
    }

    #[test]
    fn a_world_keeps_all_its_things() {
        let old = world(&[("0v0", "rock", json!({"solid": {}})), ("1v0", "crate", json!({"hp": 3, "red": true}))]);
        let mut new = world(&[("0v0", "crate", json!({"hp": 3}))]);
        new["world"]["free"] = json!(["1v0"]);
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        // Without the rock nobody would know whose its place is.
        assert_eq!(state, world(&[("0v0", "rock", json!({"solid": {}})), ("1v0", "crate", json!({"hp": 3}))]));
        assert!(told.taken == ["crate/red: it is gone now"] && told.left.len() == 1, "{told:?}");
        // The same start changes nothing.
        let before = state.clone();
        assert_eq!((carry(&old, &old, &mut state, false), state), (Carried::default(), before));
    }

    #[test]
    fn nobody_is_given_what_the_state_does_not_have() {
        let old = world(&[("0v0", "wolf", json!({"beast": {"prey": "1v0"}})), ("1v0", "hen", json!({}))]);
        // The new goose has the number that a hen has there.
        let goose = json!({"beast": {"prey": "1v0", "fears": {"1v0": 2, "2v0": 3}}, "speed": 4});
        let new = world(&[("0v0", "wolf", goose), ("1v0", "goose", json!({})), ("2v0", "hen", json!({}))]);
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        // What is right for itself comes all the same.
        assert_eq!(told.taken, ["wolf/speed: 4 is new"]);
        let wolf = &state["world"]["entities"][0]["with"];
        assert_eq!(*wolf, json!({"beast": {"prey": "1v0"}, "speed": 4}), "{:?}", told.left);
        assert!(told.left.iter().any(|one| one == "wolf/beast/prey: \"hen\" is \"goose\" now, which is not there"));
        // A table that names a thing by its number, with one that is not there.
        let old = world(&[("0v0", "wolf", json!({"fears": {}, "speed": 9})), ("1v0", "hen", json!({}))]);
        let wolf = json!({"fears": {"2v0": 1, "1v0": 2}, "speed": 4});
        let new = world(&[("0v0", "wolf", wolf), ("1v0", "hen", json!({})), ("2v0", "goose", json!({}))]);
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        assert_eq!(state["world"]["entities"][0]["with"], json!({"fears": {}, "speed": 4}), "{told:?}");
        assert!(told.left.iter().any(|one| one.starts_with("wolf/fears: ") && one.contains("goose")), "{told:?}");
        // One without a name is only the same if it is the same.
        let old = world(&[("0v0", "wolf", json!({"prey": null})), ("1v0", "", json!({"hp": 1}))]);
        let mut new = world(&[("0v0", "wolf", json!({"prey": "1v0"})), ("1v0", "", json!({"hp": 1}))]);
        let mut state = old.clone();
        assert_eq!(carry(&old, &new, &mut state, false).taken, ["wolf/prey: null is \"1v0\" now"]);
        new["world"]["entities"][1]["with"]["hp"] = 2.into();
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        assert!(state == old && told.left.len() == 2, "{told:?}");
    }

    #[test]
    fn a_text_that_looks_like_a_number_stays_what_it_is() {
        let wolf = |speed: i32| json!({"walker": {"speed": speed}, "label": "1v0", "marks": {"1v0": 1}});
        let old = world(&[("0v0", "wolf", wolf(9)), ("1v0", "hen", json!({}))]);
        let new = world(&[("0v0", "hen", json!({})), ("1v0", "wolf", wolf(3))]);
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        assert_eq!(state["world"]["entities"][0]["with"], wolf(3), "{told:?}");
        assert_eq!(told.taken, ["wolf/walker/speed: 9 is 3 now"]);
    }

    #[test]
    fn a_table_by_numbers_goes_as_a_whole_or_not_at_all() {
        // These are words of the game, and hen and goose have changed places.
        let one = |a: i32, b: i32, ids: [&str; 2]| {
            let wolf = json!({"marks": {"1v0": a, "2v0": b}, "speed": a});
            world(&[("0v0", "wolf", wolf), (ids[0], "hen", json!({})), (ids[1], "goose", json!({}))])
        };
        let (old, new) = (one(1, 2, ["1v0", "2v0"]), one(5, 2, ["2v0", "1v0"]));
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        let wolf = &state["world"]["entities"][0]["with"];
        assert_eq!(*wolf, json!({"marks": {"1v0": 1, "2v0": 2}, "speed": 5}), "{told:?}");
        assert!(told.left.iter().any(|one| one.starts_with("wolf/marks: ")), "{told:?}");
        // Where all stay in their places each value goes by itself.
        let new = one(5, 2, ["1v0", "2v0"]);
        let mut state = old.clone();
        state["world"]["entities"][0]["with"]["marks"]["2v0"] = 7.into();
        carry(&old, &new, &mut state, false);
        assert_eq!(state["world"]["entities"][0]["with"]["marks"], json!({"1v0": 5, "2v0": 7}));
    }

    #[test]
    fn nobody_is_told_of_a_thing_that_has_ended() {
        let one = |prey: Value| world(&[("0v0", "wolf", json!({"prey": prey})), ("1v0", "", json!({"hp": 1}))]);
        let (old, new) = (one(Value::Null), one("1v0".into()));
        let mut state = world(&[("0v0", "wolf", json!({"prey": null}))]);
        let before = state.clone();
        let told = carry(&old, &new, &mut state, false);
        assert!(state == before && told.left.iter().any(|one| one.starts_with("wolf/prey: ")), "{told:?}");
    }

    #[test]
    fn each_world_has_numbers_of_its_own() {
        let two = |town: Value, wood: Value| json!({"town": town["world"], "wood": wood["world"], "seen": "0v0"});
        let pair = |ids: [&str; 2], names: [&str; 2], friend: &str| {
            world(&[(ids[0], names[0], json!({"friend": friend, "hp": 1})), (ids[1], names[1], json!({}))])
        };
        let town = pair(["0v0", "1v0"], ["smith", "cook"], "1v0");
        let wood = pair(["0v0", "1v0"], ["wolf", "hen"], "1v0");
        let old = two(town.clone(), wood.clone());
        // Only the wood is in another order.
        let mut new = two(town, pair(["1v0", "0v0"], ["wolf", "hen"], "0v0"));
        new["town"]["entities"][0]["with"]["hp"] = 2.into();
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state, false);
        assert_eq!(told.taken, ["smith/hp: 1 is 2 now"]);
        let mut wanted = old.clone();
        wanted["town"]["entities"][0]["with"]["hp"] = 2.into();
        assert_eq!(state, wanted);
        // Outside of both nobody knows whose number it is.
        assert!(told.left.len() == 1 && told.left[0].starts_with("seen: "), "{told:?}");
    }

    #[test]
    fn a_map_keeps_its_numbers_or_stays_as_it_was() {
        let map = |hash: u32, changes: Value, hp: i32| {
            let world = json!({"entities": [{"id": "9v0", "name": "ball", "with": {"hp": hp}}], "free": []});
            json!({"map": {"map": "level", "hash": hash, "present": [], "changes": changes, "world": world}})
        };
        let (old, new) = (map(1, json!({}), 5), map(2, json!({}), 4));
        let mut state = map(1, json!({"0v0": {"edits": [7]}}), 5);
        let before = state.clone();
        let told = carry(&old, &new, &mut state, false);
        assert!(state == before && told.taken.is_empty() && told.left[0].contains("map level"), "{told:?}");
        let told = carry(&old, &new, &mut state, true);
        assert_eq!(state, map(2, json!({"0v0": {"edits": [7]}}), 4));
        assert!(told.taken.len() == 2 && told.left.is_empty(), "{told:?}");
        // The game has read its files anew in between, and has an order of its own.
        let mut state = map(1, json!({}), 5);
        state["map"]["layout"] = json!([{"first": "1v0", "len": 1}]);
        assert!(carry(&old, &new, &mut state, true).taken.is_empty());
    }

    #[test]
    fn what_points_into_a_map_goes_only_where_its_numbers_mean_the_same() {
        let game = |hash: u32, goal: Value, removed: Value| {
            let world = json!({"entities": [], "free": []});
            let map = json!({"map": "level", "hash": hash, "layout": [], "present": [], "removed": removed, "changes": {},
                "world": world});
            json!({"map": map, "goal": goal})
        };
        let (old, new) = (game(1, Value::Null, json!([])), game(2, "1v0".into(), json!([])));
        for (removed, same_map, goal) in
            [(json!([]), false, Value::Null), (json!(["1v0"]), true, Value::Null), (json!([]), true, "1v0".into())]
        {
            let mut state = game(1, Value::Null, removed);
            let told = carry(&old, &new, &mut state, same_map);
            assert_eq!(state["goal"], goal, "{told:?}");
            assert_eq!(told.left.iter().any(|one| one.starts_with("goal: ")), goal.is_null(), "{told:?}");
        }
    }

    #[test]
    fn a_list_of_the_game_is_no_world() {
        let state = |tasks: Value| json!({"tasks": tasks});
        let (one, two) = (json!({"name": "milk", "id": 1, "left": 3}), json!({"name": "milk", "id": 2, "left": 4}));
        let (old, new) = (state(json!([one, two])), state(json!([two, one])));
        let mut here = old.clone();
        carry(&old, &new, &mut here, false);
        assert_eq!(here, new);
        // The player has done something, and half of the new one would be neither.
        let mut here = state(json!([one]));
        assert_eq!(carry(&old, &new, &mut here, false).left.len(), 1);
        assert_eq!(here, state(json!([one])));
        // An `id` of the game is a value as any other.
        let mut here = json!({"door": {"id": 1}, "key": 5});
        carry(&json!({"door": {"id": 1}}), &json!({"door": {"id": 2}, "key": 7}), &mut here, false);
        assert_eq!(here, json!({"door": {"id": 2}, "key": 5}));
    }
}
