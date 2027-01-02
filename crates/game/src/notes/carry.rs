//! A kept state holds the values of its time, also of a file that was repaired since. So whoever goes back there would
//! try the old ones again.
//!
//! What a game has at its very start comes from files and code alone. Where that start is different now, and the kept
//! state still has the old value, the new one goes in. What play has changed stays as it was.
//!
//! Things are known by their names, because their numbers can be others in each start. None is made or taken away here:
//! each place of a world must be accounted for, and only a new game can do that.
use agentengine_reflect::serde_json::Map;
use agentengine_reflect::{Key as _, Value};
use agentengine_world::Entity;
use std::collections::BTreeMap;

/// What became of each difference of the two starts, as `wolf/walker/speed: 7.5 is 4 now`.
#[derive(Debug, Default, PartialEq)]
pub struct Carried {
    pub taken: Vec<String>,
    /// Play had changed it, or it can only come with a new game.
    pub left: Vec<String>,
    /// Why nobody can tell what was repaired, if that is so.
    pub unknown: Option<String>,
}

/// Stands before what a value names and this state does not have.
const NOWHERE: char = '\u{f8ff}';

/// `old` is the start of then, `new` that of now, and all three are what a game saves as its `state`.
pub fn carry(old: &Value, new: &Value, state: &mut Value) -> Carried {
    let mut told = Carried::default();
    if old == new {
        return told;
    }
    let (was, is, has) = (Things::of(old), Things::of(new), Things::of(state));
    // From here on all three use the numbers of the state.
    let (mut old, mut new) = (old.clone(), new.clone());
    renumber(&mut old, &|id| Some((*has.ids.get(was.names.get(id)?)?).to_owned()));
    renumber(&mut new, &|id| match is.names.get(id) {
        Some(name) => Some(has.ids.get(name).map_or_else(|| format!("{NOWHERE}{name}"), |id| (*id).to_owned())),
        // Without a name only the same thing at the same place is known.
        None => (is.nameless.contains_key(id) && is.nameless.get(id) != was.nameless.get(id))
            .then(|| format!("{NOWHERE}{id}")),
    });
    drop(has);
    both(&old, &new, state, "", &mut told);
    told
}

/// The entities of a saved world, or `None` if this is no world.
fn entities(world: &Value) -> Option<&Vec<Value>> {
    let all = world["entities"].as_array()?;
    let is_thing = |one: &Value| {
        one["id"].as_str().is_some_and(|id| id.starts_with(NOWHERE) || Entity::parse(id).is_some())
            && one["with"].is_object()
    };
    (world["free"].is_array() && all.iter().all(is_thing)).then_some(all)
}

/// The entities of all worlds in a state.
#[derive(Default)]
struct Things<'a> {
    names: BTreeMap<&'a str, &'a str>,
    ids: BTreeMap<&'a str, &'a str>,
    /// Those without a name, by their number.
    nameless: BTreeMap<&'a str, &'a Value>,
}
impl<'a> Things<'a> {
    fn of(state: &'a Value) -> Self {
        let (mut all, mut left) = (Self::default(), vec![state]);
        while let Some(value) = left.pop() {
            for one in entities(value).into_iter().flatten() {
                let Some(id) = one["id"].as_str() else { continue };
                match one["name"].as_str().filter(|name| !name.is_empty()) {
                    Some(name) => {
                        all.names.insert(id, name);
                        all.ids.insert(name, id);
                    }
                    None => drop(all.nameless.insert(id, one)),
                }
            }
            match value {
                Value::Object(fields) => left.extend(fields.values()),
                Value::Array(list) => left.extend(list),
                _ => {}
            }
        }
        all
    }
}

fn renumber(value: &mut Value, other: &impl Fn(&str) -> Option<String>) {
    match value {
        Value::String(text) => {
            if let Some(id) = other(text) {
                *text = id;
            }
        }
        Value::Object(fields) => {
            if fields.keys().any(|key| other(key).is_some()) {
                let all = std::mem::take(fields).into_iter();
                *fields = all.map(|(key, value)| (other(&key).unwrap_or(key), value)).collect();
            }
            fields.values_mut().for_each(|value| renumber(value, other));
        }
        Value::Array(list) => list.iter_mut().for_each(|value| renumber(value, other)),
        _ => {}
    }
}

/// Whether it names what is not there.
fn is_lost(value: &Value) -> bool {
    match value {
        Value::String(text) => text.starts_with(NOWHERE),
        Value::Object(fields) => fields.iter().any(|(key, value)| key.starts_with(NOWHERE) || is_lost(value)),
        Value::Array(list) => list.iter().any(is_lost),
        _ => false,
    }
}

fn both(old: &Value, new: &Value, state: &mut Value, at: &str, told: &mut Carried) {
    if old == new {
        return;
    }
    if let (Some(was), Some(is), Some(_)) = (entities(old), entities(new), entities(state)) {
        // What else a world has is which numbers are free, and that is right for what is in it.
        return worlds(was, is, state, told);
    }
    let (Value::Object(was), Value::Object(is), Value::Object(has)) = (old, new, &mut *state) else {
        if state == new {
            return;
        }
        if state != old {
            told.left.push(format!("{at}: {} is {} now, and {} there", short(old), short(new), short(state)));
        } else if is_lost(new) {
            told.left.push(format!("{at}: {} is {} now, which is not there", short(old), short(new)));
        } else {
            told.taken.push(format!("{at}: {} is {} now", short(old), short(new)));
            *state = new.clone();
        }
        return;
    };
    fields(was, is, has, at, &[], told);
}

type Fields = Map<String, Value>;

fn fields(was: &Fields, is: &Fields, has: &mut Fields, at: &str, skips: &[&str], told: &mut Carried) {
    for (key, is) in is.iter().filter(|(key, _)| !skips.contains(&key.as_str())) {
        let at = join(at, key);
        match (was.get(key), has.get_mut(key)) {
            (Some(was), Some(has)) => both(was, is, has, &at, told),
            (None, None) if is_lost(is) => {
                told.left.push(format!("{at}: {} is new, and not all of it is there", short(is)))
            }
            (None, None) => {
                told.taken.push(format!("{at}: {} is new", short(is)));
                has.insert(key.clone(), is.clone());
            }
            (Some(was), None) if was != is => told.left.push(format!("{at}: it was gone there")),
            (None, Some(has)) if has != is => {
                told.left.push(format!("{at}: {} is new, and {} there", short(is), short(has)));
            }
            _ => {}
        }
    }
    for (key, was) in was.iter().filter(|(key, _)| !is.contains_key(*key) && !skips.contains(&key.as_str())) {
        let at = join(at, key);
        if has.get(key) == Some(was) {
            told.taken.push(format!("{at}: it is gone now"));
            has.remove(key);
        } else if let Some(has) = has.get(key) {
            told.left.push(format!("{at}: it is gone now, and {} there", short(has)));
        }
    }
}

fn worlds(was: &[Value], is: &[Value], state: &mut Value, told: &mut Carried) {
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
            (Some(was), Some(has)) => fields(was, is, has, name, &["id", "name", "source_stamp"], told),
            (Some(was), None) if was["with"] != is["with"] => told.left.push(format!("{name}: it was gone there")),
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

fn join(at: &str, key: &str) -> String {
    // As `state` and `tune` name it: `wolf/walker/speed`, wherever the world is.
    match (at, key) {
        ("", key) => key.to_owned(),
        (at, "with") => at.to_owned(),
        _ => format!("{at}/{key}"),
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string().replace(NOWHERE, "");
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
        let told = carry(&old, &new, &mut state);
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
        let told = carry(&old, &new, &mut state);
        // Without the rock nobody would know whose its place is.
        assert_eq!(state, world(&[("0v0", "rock", json!({"solid": {}})), ("1v0", "crate", json!({"hp": 3}))]));
        assert!(told.taken == ["crate/red: it is gone now"] && told.left.len() == 1, "{told:?}");
        // The same start changes nothing.
        let before = state.clone();
        assert_eq!((carry(&old, &old, &mut state), state), (Carried::default(), before));
    }

    #[test]
    fn nobody_is_given_what_the_state_does_not_have() {
        let old = world(&[("0v0", "wolf", json!({"beast": {"prey": "1v0"}})), ("1v0", "hen", json!({}))]);
        // The new goose has the number that a hen has there.
        let goose = json!({"beast": {"prey": "1v0", "fears": {"1v0": 2, "2v0": 3}}});
        let new = world(&[("0v0", "wolf", goose), ("1v0", "goose", json!({})), ("2v0", "hen", json!({}))]);
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state);
        assert_eq!((state, told.taken.len()), (old.clone(), 0), "{:?}", told.left);
        assert!(told.left.iter().any(|one| one == "wolf/beast/prey: \"1v0\" is \"goose\" now, which is not there"));
        // What names a thing by its number in a table goes along with it.
        let new = world(&[
            ("0v0", "goose", json!({})),
            ("1v0", "wolf", json!({"beast": {"prey": "2v0", "fears": {"2v0": 3}}})),
            ("2v0", "hen", json!({})),
        ]);
        let mut state = old.clone();
        carry(&old, &new, &mut state);
        assert_eq!(state["world"]["entities"][0]["with"]["beast"], json!({"prey": "1v0", "fears": {"1v0": 3}}));
        // One without a name is only the same if it is the same.
        let old = world(&[("0v0", "wolf", json!({"prey": null})), ("1v0", "", json!({"hp": 1}))]);
        let mut new = world(&[("0v0", "wolf", json!({"prey": "1v0"})), ("1v0", "", json!({"hp": 1}))]);
        let mut state = old.clone();
        assert_eq!(carry(&old, &new, &mut state).taken, ["wolf/prey: null is \"1v0\" now"]);
        new["world"]["entities"][1]["with"]["hp"] = 2.into();
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state);
        assert!(state == old && told.left.len() == 2, "{told:?}");
    }

    #[test]
    fn a_list_of_the_game_is_no_world() {
        let state = |tasks: Value| json!({"tasks": tasks});
        let (one, two) = (json!({"name": "milk", "id": 1, "left": 3}), json!({"name": "milk", "id": 2, "left": 4}));
        let (old, new) = (state(json!([one, two])), state(json!([two, one])));
        let mut here = old.clone();
        carry(&old, &new, &mut here);
        assert_eq!(here, new);
        // The player has done something, and half of the new one would be neither.
        let mut here = state(json!([one]));
        assert_eq!(carry(&old, &new, &mut here).left.len(), 1);
        assert_eq!(here, state(json!([one])));
        // An `id` of the game is a value as any other.
        let mut here = json!({"door": {"id": 1}, "key": 5});
        carry(&json!({"door": {"id": 1}}), &json!({"door": {"id": 2}, "key": 7}), &mut here);
        assert_eq!(here, json!({"door": {"id": 2}, "key": 5}));
    }
}
