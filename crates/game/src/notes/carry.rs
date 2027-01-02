//! A kept state holds the values of its time, also of a file that was repaired since. So whoever goes back there would
//! try the old ones again.
//!
//! What a game has at its very start comes from files and code alone. Where that start is different now, and the kept
//! state still has the old value, the new one goes in. What play has changed stays as it was.
use agentengine_reflect::Value;
use std::collections::BTreeMap;

/// What became of each difference of the two starts, as `world/wolf/walker/speed: 7.5 is 4 now`.
#[derive(Debug, Default, PartialEq)]
pub struct Carried {
    pub taken: Vec<String>,
    /// Play had changed it, or it can only come with a new game.
    pub left: Vec<String>,
}

/// An entity has a number, which can be another one in each start.
const ID: &str = "id";

/// `old` is the start of then, `new` that of now, and all three are what a game saves as its `state`.
pub fn carry(old: &Value, new: &Value, state: &mut Value) -> Carried {
    let (mut told, mut now) = (Carried::default(), new.clone());
    let names: BTreeMap<String, String> = numbers(old).into_iter().map(|(number, name)| (name, number)).collect();
    let numbers = numbers(new);
    // A thing that is new in a file moves the numbers of all behind it, and that is no change of whoever names one.
    renumber(&mut now, &|number| names.get(numbers.get(number)?));
    both(old, &now, state, "", &mut told);
    told
}

/// The name of each entity by its number, such as `3v0`.
fn numbers(state: &Value) -> BTreeMap<String, String> {
    let (mut all, mut left) = (BTreeMap::new(), vec![state]);
    while let Some(value) = left.pop() {
        match value {
            Value::Object(fields) => {
                if let (Some(id), Some(name)) = (value[ID].as_str(), value["name"].as_str())
                    && !name.is_empty()
                {
                    all.insert(id.to_owned(), name.to_owned());
                }
                left.extend(fields.values());
            }
            Value::Array(list) => left.extend(list),
            _ => {}
        }
    }
    all
}

fn renumber<'a>(value: &mut Value, other: &impl Fn(&str) -> Option<&'a String>) {
    match value {
        Value::String(text) => {
            if let Some(number) = other(text) {
                text.clone_from(number);
            }
        }
        Value::Object(fields) => fields.values_mut().for_each(|value| renumber(value, other)),
        Value::Array(list) => list.iter_mut().for_each(|value| renumber(value, other)),
        _ => {}
    }
}

fn both(old: &Value, new: &Value, state: &mut Value, at: &str, told: &mut Carried) {
    if old == new {
        return;
    }
    if let (Some(was), Some(is)) = (named(old), named(new))
        && named(state).is_some()
    {
        return entities(&was, &is, state, at, told);
    }
    let (Value::Object(was), Value::Object(is), Value::Object(has)) = (old, new, &mut *state) else {
        if state == old {
            told.taken.push(format!("{at}: {} is {} now", short(old), short(new)));
            *state = new.clone();
        } else if state != new {
            told.left.push(format!("{at}: {} is {} now, and {} there", short(old), short(new), short(state)));
        }
        return;
    };
    for (key, is) in is.iter().filter(|(key, _)| *key != ID) {
        let at = join(at, key);
        match (was.get(key), has.get_mut(key)) {
            (Some(was), Some(has)) => both(was, is, has, &at, told),
            (None, None) => {
                told.taken.push(format!("{at}: {} is new", short(is)));
                has.insert(key.clone(), is.clone());
            }
            (Some(was), None) if was != is => told.left.push(format!("{at}: it was gone there")),
            _ => {}
        }
    }
    for (key, was) in was.iter().filter(|(key, _)| !is.contains_key(*key)) {
        let at = join(at, key);
        if has.get(key) == Some(was) {
            told.taken.push(format!("{at}: it is gone now"));
            has.remove(key);
        } else if has.contains_key(key) {
            told.left.push(format!("{at}: it is gone now, and {} there", short(&has[key])));
        }
    }
}

/// The things of a list in which each has a name, such as the entities of a world. `None` for any other value.
fn named(list: &Value) -> Option<Vec<(&str, &Value)>> {
    let all = list.as_array().filter(|all| !all.is_empty() && all.iter().any(|one| one["name"].is_string()))?;
    Some(all.iter().filter_map(|one| Some((one["name"].as_str()?, one))).filter(|(name, _)| !name.is_empty()).collect())
}

fn entities(was: &[(&str, &Value)], is: &[(&str, &Value)], state: &mut Value, at: &str, told: &mut Carried) {
    let find = |all: &[(&str, &Value)], name: &str| all.iter().position(|(own, _)| *own == name);
    let Some(all) = state.as_array_mut() else { return };
    for (name, is) in is {
        let (at, has) = (join(at, name), all.iter_mut().find(|one| one["name"] == *name));
        match (find(was, name), has) {
            (Some(i), Some(has)) => both(was[i].1, is, has, &at, told),
            (Some(i), None) if was[i].1 != *is => told.left.push(format!("{at}: it was gone there")),
            // It needs a number that nobody has, and its children too.
            (None, None) => told.left.push(format!("{at}: it is new, and comes with a new game")),
            _ => {}
        }
    }
    for (name, was) in was.iter().filter(|(name, _)| find(is, name).is_none()) {
        let Some(i) = all.iter().position(|one| one["name"] == *name) else { continue };
        let at = join(at, name);
        if all[i]["with"] == was["with"] {
            told.taken.push(format!("{at}: it is gone now"));
            all.remove(i);
        } else {
            told.left.push(format!("{at}: it is gone now, and play had changed it"));
        }
    }
}

fn join(at: &str, key: &str) -> String {
    // The components of an entity lie in `with`, and no path says that.
    match (at, key) {
        ("", key) | ("state", key) => key.to_owned(),
        (at, "entities" | "with") => at.to_owned(),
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
        json!({"world": {"entities": all.collect::<Vec<_>>()}, "lives": 3})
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
        assert_eq!(told.taken, ["world/wolf/walker/speed: 9.0 is 6.0 now", "world/wolf/sound: \"growl\" is new"]);
        let left = told.left.join("\n");
        assert!(
            told.left.len() == 4 && left.contains("world/hedge: it is new") && left.contains("lives: 3 is 5"),
            "{left}"
        );
    }

    #[test]
    fn what_is_gone_goes_unless_play_has_changed_it() {
        let old = world(&[("1v0", "rock", json!({"solid": {}})), ("2v0", "crate", json!({"hp": 3, "red": true}))]);
        let new = world(&[("1v0", "crate", json!({"hp": 3}))]);
        let mut state = old.clone();
        let told = carry(&old, &new, &mut state);
        assert_eq!(state, world(&[("2v0", "crate", json!({"hp": 3}))]), "{told:?}");
        let mut state = world(&[("1v0", "rock", json!({"solid": {}, "hot": 1}))]);
        assert_eq!(carry(&old, &new, &mut state).left.len(), 2);
        // The same start changes nothing.
        let before = state.clone();
        assert_eq!((carry(&old, &old, &mut state), state), (Carried::default(), before));
    }
}
